//! Reading summary for the log, and the "only changes or slow reads" criterion.
use dsw_core::Reading;
use std::time::Duration;

/// `id=NN⚡, id2=—, id3=⚡` (the last: charging with no level) (or `(none)` when there are no readings).
pub fn summary(readings: &[Reading]) -> String {
    let parts: Vec<String> = readings
        .iter()
        .map(|r| {
            let p = match (r.connected, r.percent) {
                (true, Some(p)) => p.to_string(),
                (true, None) if r.charging => String::new(),
                _ => "—".to_string(),
            };
            format!("{}={}{}", r.id, p, if r.charging { "⚡" } else { "" })
        })
        .collect();
    if parts.is_empty() {
        "(none)".to_string()
    } else {
        parts.join(", ")
    }
}

/// Reads slower than this are always logged.
pub const SLOW_READ: Duration = Duration::from_secs(1);

/// Decides whether a read is logged: only if the summary changed or it took more than 1 s.
#[derive(Default)]
pub struct ChangeGate {
    last: String,
}

impl ChangeGate {
    /// Returns the line to log (`0.12s summary`) or `None`.
    pub fn line(&mut self, took: Duration, summary: &str) -> Option<String> {
        if summary != self.last || took > SLOW_READ {
            self.last = summary.to_string();
            Some(format!("{:.2}s {}", took.as_secs_f64(), summary))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsw_core::Kind;

    fn r(id: &str, pct: Option<u8>, charging: bool, connected: bool) -> Reading {
        let mut x = Reading::off(id, id, Kind::Mouse);
        x.percent = pct;
        x.charging = charging;
        x.connected = connected;
        x
    }

    #[test]
    fn format() {
        assert_eq!(summary(&[]), "(none)");
        let v = [r("a", Some(80), true, true), r("b", None, false, false), r("c", Some(5), false, true)];
        assert_eq!(summary(&v), "a=80⚡, b=—, c=5");
        assert_eq!(summary(&[r("d", Some(50), false, false)]), "d=—");
        // connected and charging with no level: only the bolt
        assert_eq!(summary(&[r("e", None, true, true)]), "e=⚡");

    }

    #[test]
    fn only_changes_or_slow() {
        let mut g = ChangeGate::default();
        let fast = Duration::from_millis(120);
        assert_eq!(g.line(fast, "a=1").as_deref(), Some("0.12s a=1"));
        assert_eq!(g.line(fast, "a=1"), None);
        assert!(g.line(Duration::from_millis(1500), "a=1").is_some());
        assert!(g.line(Duration::from_secs(1), "a=1").is_none()); // exactly 1 s does not count
        assert!(g.line(fast, "a=2").is_some());
        assert_eq!(g.line(fast, "a=2"), None);
    }
}
