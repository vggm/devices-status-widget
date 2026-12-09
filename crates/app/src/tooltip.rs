//! Tooltip of the capsule under the mouse. Pure logic here; the Win32 control is `host::Tooltip`.

/// What to do with the tooltip after a mouse move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TipAction {
    None,
    Show { text: String, x: i32, y: i32 },
    /// Same capsule with the tooltip visible, but the text changed (e.g. "Read N s ago").
    SetText(String),
    Hide,
}

/// Remembers which capsule has the tooltip visible, so it is not repositioned on every move.
#[derive(Default)]
pub struct TipTracker {
    shown: Option<(String, String)>, // (key, text)
}

impl TipTracker {
    /// `hit` = (capsule key, text) under the mouse, or `None` if there is none.
    /// `cursor` is in screen coordinates.
    pub fn update(&mut self, hit: Option<(&str, String)>, cursor: (i32, i32)) -> TipAction {
        match hit {
            Some((key, text)) => {
                match &self.shown {
                    Some((k, t)) if k == key => {
                        if *t == text {
                            TipAction::None
                        } else {
                            self.shown = Some((key.to_string(), text.clone()));
                            TipAction::SetText(text)
                        }
                    }
                    _ => {
                        self.shown = Some((key.to_string(), text.clone()));
                        TipAction::Show { text, x: cursor.0, y: cursor.1 }
                    }
                }
            }
            None => self.leave(),
        }
    }

    pub fn is_shown(&self) -> bool {
        self.shown.is_some()
    }

    /// The mouse left the window or a menu was opened.
    pub fn leave(&mut self) -> TipAction {
        if self.shown.take().is_some() {
            TipAction::Hide
        } else {
            TipAction::None
        }
    }
}

/// Top-left corner of the tooltip: centred on the cursor, above it if the cursor is in the lower
/// half of the monitor (taskbar at the bottom) and below otherwise; always inside the monitor.
/// `monitor` = (left, top, right, bottom); `size` = (width, height) of the tooltip.
pub fn tip_position(cursor: (i32, i32), size: (i32, i32), monitor: (i32, i32, i32, i32)) -> (i32, i32) {
    const GAP: i32 = 16;
    let (ml, mt, mr, mb) = monitor;
    let (w, h) = size;
    let mut x = cursor.0 - w / 2;
    let lower_half = cursor.1 > (mt + mb) / 2;
    let mut y = if lower_half { cursor.1 - h - GAP } else { cursor.1 + GAP + 8 };
    x = x.min(mr - w).max(ml);
    y = y.min(mb - h).max(mt);
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_once_per_capsule() {
        let mut t = TipTracker::default();
        assert_eq!(t.update(None, (0, 0)), TipAction::None);
        let a = t.update(Some(("a", "A\nx".into())), (10, 20));
        assert_eq!(a, TipAction::Show { text: "A\nx".into(), x: 10, y: 20 });
        assert_eq!(t.update(Some(("a", "A\nx".into())), (12, 20)), TipAction::None);
        assert_eq!(t.update(Some(("a", "A\ny".into())), (12, 20)), TipAction::SetText("A\ny".into()));
        assert!(matches!(t.update(Some(("b", "B".into())), (50, 20)), TipAction::Show { .. }));
        assert_eq!(t.update(None, (90, 20)), TipAction::Hide);
        assert_eq!(t.update(None, (91, 20)), TipAction::None);
        assert!(matches!(t.update(Some(("b", "B".into())), (50, 20)), TipAction::Show { .. }));
        assert_eq!(t.leave(), TipAction::Hide);
        assert_eq!(t.leave(), TipAction::None);
    }

    #[test]
    fn position() {
        let mon = (0, 0, 1920, 1080);
        // taskbar at the bottom: the tooltip goes above the cursor
        let (x, y) = tip_position((1000, 1060), (200, 60), mon);
        assert_eq!(x, 900);
        assert!(y + 60 < 1060);
        // taskbar at the top: below
        let (_, y) = tip_position((1000, 10), (200, 60), mon);
        assert!(y > 10);
        // stays inside the monitor
        assert_eq!(tip_position((5, 1060), (200, 60), mon).0, 0);
        assert_eq!(tip_position((1915, 1060), (200, 60), mon).0, 1720);
        // secondary monitor with a negative origin
        let (x, _) = tip_position((-1900, 1060), (200, 60), (-1920, 0, 0, 1080));
        assert!(x >= -1920);
    }
}
