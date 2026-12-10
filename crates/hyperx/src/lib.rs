//! Battery reader for the HyperX Cloud Flight Wireless (USB receiver 0951:16C4).
//!
//! Protocol: write 0x21 0xFF 0x05 + zeros (20 bytes) to the vendor collection
//! usage_page 0xFF53 / usage 0x0303 of interface 3, and it answers with a 20-byte
//! report `21 FF 05 <mV high> <mV low> ...`. The other reports (volume, mute,
//! power) arrive unsolicited and are ignored.
//!
//! While charging the headset does not report its level: above `CHARGING_ABOVE_MV` the voltage is
//! the charger's. A charging headset is therefore reported as connected and charging with no
//! percentage (`percent: None, charging: true`).
use std::time::{Duration, Instant};

use dsw_core::hid::{HidApi, HidDevice, HidInfo};
use dsw_core::{Kind, Reading};

pub const VID: u16 = 0x0951;
pub const PID: u16 = 0x16C4;
pub const HYPERX_ID: &str = "hyperx-cloud-flight";
pub const HYPERX_NAME: &str = "HyperX Cloud Flight Wireless";

const PREFIX: [u8; 3] = [0x21, 0xFF, 0x05];
/// Above this voltage (mV) the headset is charging.
const CHARGING_ABOVE_MV: u16 = 0x100B; // 4107
const PLAUSIBLE_MV: std::ops::RangeInclusive<u16> = 2500..=5000;

/// The false "full" reading of a headset that was just plugged in is only filtered when the last
/// real level is below this.
const PLUG_IN_BELOW: u8 = 97;
/// Most consecutive false "full" readings that are hidden (about 10 s at the 5 s poll).
const MAX_SUPPRESSED: u8 = 2;

/// Right after plugging in, the voltage passes the curve's 100 % before it passes the charging
/// threshold, which would show a false "full, not charging". So the last real level, whether a
/// charging reading has been seen since, and how many such readings were hidden are remembered.
/// Any off reading or missing dongle resets all of it.
#[derive(Debug, Default)]
pub struct HyperxState {
    /// Last not-charging percentage accepted as a real level; `None` after a reset.
    last_level: Option<u8>,
    /// A charging reading was seen since that level: the next not-charging one is a new level.
    charged_since_level: bool,
    /// Consecutive false "full" readings hidden so far.
    suppressed: u8,
}

impl HyperxState {
    /// A not-charging reading of exactly 100 % after a level below 97 %, with no charge seen since.
    fn is_plug_in_artifact(&self, percent: u8) -> bool {
        percent == 100
            && !self.charged_since_level
            && self.suppressed < MAX_SUPPRESSED
            && self.last_level.is_some_and(|l| l < PLUG_IN_BELOW)
    }
}

fn request() -> [u8; 20] {
    let mut r = [0u8; 20];
    r[..3].copy_from_slice(&PREFIX);
    r
}

fn estimate_percent(mv: u16) -> u8 {
    let mv = f64::from(mv);
    let pct = if mv <= 3648.0 {
        0.00125 * mv
    } else if mv > 3975.0 {
        100.0
    } else {
        0.000_000_025_475_05 * mv.powi(4) - 0.000_390_029_9 * mv.powi(3) + 2.238_321 * mv.powi(2)
            - 5706.256 * mv
            + 5_452_299.0
    };
    // Round half to even (as the first version did, so readings do not change).
    pct.round_ties_even().clamp(0.0, 100.0) as u8
}

/// (percent, charging), or `None` if the report is not a battery report.
pub fn parse_battery_report(data: &[u8]) -> Option<(u8, bool)> {
    if data.len() < 5 || data[..3] != PREFIX {
        return None;
    }
    let mv = (u16::from(data[3]) << 8) | u16::from(data[4]);
    if !PLAUSIBLE_MV.contains(&mv) {
        return None;
    }
    Some((estimate_percent(mv), mv > CHARGING_ABOVE_MV))
}

fn candidates(api: &dyn HidApi) -> Vec<HidInfo> {
    let mut infos: Vec<HidInfo> = api
        .enumerate(VID, PID)
        .into_iter()
        .filter(|d| d.interface_number == 3 && d.usage_page >= 0xFF00)
        .collect();
    // The collection that answers is 0xFF53 / 0x0303: it goes first (the sort is stable).
    infos.sort_by_key(|d| if d.usage_page == 0xFF53 { 0 } else { 1 });
    infos
}

fn ask(api: &dyn HidApi, path: &str, timeout: Duration) -> Option<(u8, bool)> {
    let mut dev: Box<dyn HidDevice> = api.open(path).ok()?;
    dev.write(&request()).ok()?;
    // The deadline only counts the wait for the answer: opening may wait for the
    // shared hidapi lock (another reader) and must not eat into the time.
    let deadline = Instant::now() + timeout;
    let mut buf = [0u8; 64];
    loop {
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        let remaining_ms = deadline.duration_since(now).as_millis().max(1) as i32;
        let n = dev.read_timeout(&mut buf, remaining_ms.min(500)).ok()?;
        if n == 0 {
            continue;
        }
        if let Some(parsed) = parse_battery_report(&buf[..n.min(buf.len())]) {
            return Some(parsed);
        }
    }
}

fn off() -> Reading {
    Reading::off(HYPERX_ID, HYPERX_NAME, Kind::Headset)
}

/// Queries the headset. Never fails: any error returns "off". With no dongle at all (no matching
/// HID device) there is nothing to report and it returns `None`.
pub fn query_hyperx(api: &dyn HidApi, state: &mut HyperxState, timeout_ms: i32) -> Option<Reading> {
    let candidates = candidates(api);
    if candidates.is_empty() {
        *state = HyperxState::default();
        return None;
    }
    let timeout = Duration::from_millis(timeout_ms.max(0) as u64);
    for info in candidates {
        if let Some((percent, charging)) = ask(api, &info.path, timeout) {
            let percent = if charging {
                state.charged_since_level = true;
                state.suppressed = 0;
                None
            } else if state.is_plug_in_artifact(percent) {
                state.suppressed += 1;
                None
            } else {
                *state = HyperxState { last_level: Some(percent), ..Default::default() };
                Some(percent)
            };
            let charging = percent.is_none();
            return Some(Reading {
                id: HYPERX_ID.into(),
                name: HYPERX_NAME.into(),
                kind: Kind::Headset,
                percent,
                charging,
                connected: true,
                read_at: std::time::SystemTime::now(),
            });
        }
    }
    *state = HyperxState::default();
    Some(off())
}

#[cfg(windows)]
mod system {
    use std::ffi::CString;
    use std::io;
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    use dsw_core::hid::{HidApi, HidDevice, HidInfo};

    /// Real HID on top of the `hidapi` crate (single shared context).
    pub struct SystemHid;

    /// Open device. While any is open, `enumerate` waits (see `GATE`).
    struct SysDevice {
        dev: hidapi::HidDevice,
        /// Counted in the gate (`open`); those from `open_untracked` are not.
        tracked: bool,
    }

    fn err(e: hidapi::HidError) -> io::Error {
        io::Error::other(e.to_string())
    }

    impl HidDevice for SysDevice {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.dev.write(data).map_err(err)
        }
        fn read_timeout(&mut self, buf: &mut [u8], timeout_ms: i32) -> io::Result<usize> {
            self.dev.read_timeout(buf, timeout_ms).map_err(err)
        }
    }

    impl Drop for SysDevice {
        fn drop(&mut self) {
            if !self.tracked {
                return;
            }
            let mut n = GATE.0.lock().unwrap_or_else(|e| e.into_inner());
            *n = n.saturating_sub(1);
            GATE.1.notify_all();
        }
    }

    /// Devices currently open in the process. Root cause of the startup failure:
    /// `hid_enumerate` briefly opens ALL HID devices to read their attributes; if
    /// another thread enumerates while the headset has a request in flight, the
    /// answer arrives more than 1 s late or is lost. That is why `enumerate` waits
    /// until no devices are open (and keeps the gate closed while it enumerates, so
    /// `open` cannot start halfway through).
    static GATE: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());
    /// Wait cap (avoids deadlocks if a single thread enumerates with devices open).
    const GATE_WAIT: Duration = Duration::from_secs(4);

    /// Single hidapi context for the process: the readers (HyperX, Logitech) run on
    /// different threads and this serializes them instead of letting them compete. If
    /// creation fails the failure is not stored: it is retried on the next call.
    static CONTEXT: Mutex<Option<hidapi::HidApi>> = Mutex::new(None);

    /// Runs `f` with the context; the second argument says it was just created
    /// (so its device list is already up to date).
    fn with_api<T>(f: impl FnOnce(&mut hidapi::HidApi, bool) -> io::Result<T>) -> io::Result<T> {
        let mut guard = CONTEXT.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = guard.is_none();
        if fresh {
            *guard = Some(hidapi::HidApi::new().map_err(err)?);
        }
        match guard.as_mut() {
            Some(api) => f(api, fresh),
            None => Err(io::Error::other("hidapi unavailable")),
        }
    }

    impl HidApi for SystemHid {
        fn enumerate(&self, vendor_id: u16, product_id: u16) -> Vec<HidInfo> {
            let (lock, cv) = &GATE;
            let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let (_gate, _) = cv
                .wait_timeout_while(guard, GATE_WAIT, |n| *n > 0)
                .unwrap_or_else(|e| e.into_inner());
            let res = with_api(|api, fresh| {
                if !fresh {
                    api.refresh_devices().map_err(err)?;
                }
                Ok(api
                    .device_list()
                    .filter(|d| {
                        (vendor_id == 0 || d.vendor_id() == vendor_id)
                            && (product_id == 0 || d.product_id() == product_id)
                    })
                    .map(|d| HidInfo {
                        path: d.path().to_string_lossy().into_owned(),
                        vendor_id: d.vendor_id(),
                        product_id: d.product_id(),
                        usage_page: d.usage_page(),
                        usage: d.usage(),
                        interface_number: d.interface_number(),
                    })
                    .collect())
            });
            res.unwrap_or_default()
        }

        fn open(&self, path: &str) -> io::Result<Box<dyn HidDevice>> {
            let c = CString::new(path).map_err(io::Error::other)?;
            // It is counted before opening, waiting if an enumeration is in progress.
            *GATE.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
            let dev = with_api(|api, _| api.open_path(&c).map_err(err));
            match dev {
                Ok(d) => Ok(Box::new(SysDevice { dev: d, tracked: true }) as Box<dyn HidDevice>),
                Err(e) => {
                    let mut n = GATE.0.lock().unwrap_or_else(|e| e.into_inner());
                    *n = n.saturating_sub(1);
                    GATE.1.notify_all();
                    Err(e)
                }
            }
        }

        /// Opens without counting in the gate. For the permanent handle of the Logitech event
        /// listener: if it counted, `enumerate` would always wait the full 4 s (`GATE_WAIT`). It
        /// does wait for an enumeration in progress to finish (the gate lock), but it is not
        /// registered. Accepted trade-off: an enumeration with this handle open may make us
        /// miss an event (the 60 s read covers it).
        fn open_untracked(&self, path: &str) -> io::Result<Box<dyn HidDevice>> {
            let c = CString::new(path).map_err(io::Error::other)?;
            drop(GATE.0.lock().unwrap_or_else(|e| e.into_inner()));
            let d = with_api(|api, _| api.open_path(&c).map_err(err))?;
            Ok(Box::new(SysDevice { dev: d, tracked: false }) as Box<dyn HidDevice>)
        }
    }
}

#[cfg(windows)]
pub use system::SystemHid;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    fn report(state: u8, value: u8) -> Vec<u8> {
        let mut v = vec![0x21, 0xFF, 0x05, state, value];
        v.extend([0u8; 15]);
        v
    }

    fn mv(m: u16) -> Vec<u8> {
        report((m >> 8) as u8, (m & 0xFF) as u8)
    }

    #[test]
    fn parse_observed_on() {
        assert_eq!(parse_battery_report(&report(0x0F, 0xBE)), Some((100, false)));
    }

    #[test]
    fn parse_voltage_curve() {
        assert_eq!(parse_battery_report(&mv(3975)), Some((100, false)));
        assert_eq!(parse_battery_report(&mv(3950)), Some((93, false)));
        assert_eq!(parse_battery_report(&mv(3800)), Some((55, false)));
        assert_eq!(parse_battery_report(&mv(3750)), Some((36, false)));
        assert_eq!(parse_battery_report(&mv(3700)), Some((16, false)));
        assert_eq!(parse_battery_report(&mv(4030)), Some((100, false)));
    }

    #[test]
    fn parse_very_low_is_still_a_reading_not_off() {
        assert_eq!(parse_battery_report(&mv(3500)), Some((4, false)));
    }

    #[test]
    fn parse_charging_threshold() {
        assert_eq!(parse_battery_report(&mv(4107)), Some((100, false)));
        assert!(parse_battery_report(&mv(4108)).unwrap().1);
    }

    #[test]
    fn parse_ignores_other_reports() {
        assert_eq!(parse_battery_report(&[0x65, 0x04]), None);
        assert_eq!(parse_battery_report(&[]), None);
        assert_eq!(parse_battery_report(&report(0x42, 5)), None);
    }

    #[test]
    fn parse_real_charging_capture() {
        let mut d = vec![0x21, 0xFF, 0x05, 0x10, 0x3C];
        d.extend([0u8; 15]);
        let r = parse_battery_report(&d).unwrap();
        assert!(r.1);
    }

    #[derive(Default)]
    struct Fake {
        infos: Vec<HidInfo>,
        reads: Mutex<VecDeque<Vec<u8>>>,
        fail_open: bool,
        closed: Arc<AtomicUsize>,
    }

    struct FakeDev {
        reads: Vec<Vec<u8>>,
        closed: Arc<AtomicUsize>,
    }

    impl Drop for FakeDev {
        fn drop(&mut self) {
            self.closed.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl HidDevice for FakeDev {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            let mut exp = vec![0x21, 0xFF, 0x05];
            exp.extend([0u8; 17]);
            assert_eq!(data, exp.as_slice());
            Ok(data.len())
        }
        fn read_timeout(&mut self, buf: &mut [u8], _t: i32) -> io::Result<usize> {
            if self.reads.is_empty() {
                // Avoids a busy loop: simulates hidapi's wait.
                std::thread::sleep(Duration::from_millis(5));
                return Ok(0);
            }
            let d = self.reads.remove(0);
            buf[..d.len()].copy_from_slice(&d);
            Ok(d.len())
        }
    }

    impl HidApi for Fake {
        fn enumerate(&self, _v: u16, _p: u16) -> Vec<HidInfo> {
            self.infos.clone()
        }
        fn open(&self, _path: &str) -> io::Result<Box<dyn HidDevice>> {
            if self.fail_open {
                return Err(io::Error::other("busy"));
            }
            let reads = self.reads.lock().unwrap().drain(..).collect();
            Ok(Box::new(FakeDev { reads, closed: self.closed.clone() }))
        }
    }

    fn info() -> HidInfo {
        HidInfo {
            path: "x".into(),
            vendor_id: VID,
            product_id: PID,
            usage_page: 0xFF53,
            usage: 0x0303,
            interface_number: 3,
        }
    }

    /// `query_hyperx` for a test with a dongle present.
    fn q(api: &dyn HidApi, state: &mut HyperxState, timeout_ms: i32) -> Reading {
        query_hyperx(api, state, timeout_ms).expect("dongle present")
    }

    #[test]
    fn slow_open_does_not_eat_the_timeout() {
        struct Slow(Fake);
        impl HidApi for Slow {
            fn enumerate(&self, v: u16, p: u16) -> Vec<HidInfo> {
                self.0.enumerate(v, p)
            }
            fn open(&self, path: &str) -> io::Result<Box<dyn HidDevice>> {
                std::thread::sleep(Duration::from_millis(400));
                self.0.open(path)
            }
        }
        let api = Slow(fake(vec![report(0x0F, 0xCC)]));
        let r = q(&api, &mut HyperxState::default(), 200);
        assert!(r.connected && r.percent == Some(100));
    }

    fn fake(reads: Vec<Vec<u8>>) -> Fake {
        Fake { infos: vec![info()], reads: Mutex::new(reads.into()), ..Default::default() }
    }

    #[test]
    fn query_no_dongle_is_no_reading() {
        let api = Fake::default();
        assert!(query_hyperx(&api, &mut HyperxState::default(), 100).is_none());
        // A HID device of another interface is not a dongle either.
        let mut i = info();
        i.interface_number = 0;
        let api = Fake { infos: vec![i], ..Default::default() };
        assert!(query_hyperx(&api, &mut HyperxState::default(), 100).is_none());
    }

    #[test]
    fn query_dongle_without_headset_is_off() {
        let api = fake(vec![]);
        let r = query_hyperx(&api, &mut HyperxState::default(), 100).unwrap();
        assert!(!r.connected && r.percent.is_none());
        assert_eq!(r.id, "hyperx-cloud-flight");
        assert_eq!(r.kind, Kind::Headset);
    }

    #[test]
    fn query_no_answer() {
        let api = fake(vec![]);
        let r = q(&api, &mut HyperxState::default(), 300);
        assert!(!r.connected && r.percent.is_none());
        assert!(api.closed.load(Ordering::SeqCst) >= 1);
    }

    #[test]
    fn query_open_fails() {
        let api = Fake { fail_open: true, ..fake(vec![]) };
        let r = q(&api, &mut HyperxState::default(), 100);
        assert!(!r.connected && r.percent.is_none());
    }

    #[test]
    fn query_wrong_interface_ignored() {
        let mut i = info();
        i.interface_number = 0;
        let api = Fake { infos: vec![i], ..Default::default() };
        assert!(query_hyperx(&api, &mut HyperxState::default(), 100).is_none());
    }

    #[test]
    fn query_skips_unsolicited_reports() {
        let api = fake(vec![vec![0x65, 0x04], vec![0x64, 0x01], report(0x0F, 0xCC)]);
        let r = q(&api, &mut HyperxState::default(), 1000);
        assert!(r.connected && r.percent == Some(100) && !r.charging);
        assert_eq!(api.closed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn query_charging_has_no_level() {
        let api = fake(vec![report(0x10, 0x20)]);
        let r = q(&api, &mut HyperxState::default(), 1000);
        assert!(r.connected && r.percent.is_none() && r.charging);
    }

    #[test]
    fn charging_never_reports_the_old_level() {
        let mut st = HyperxState::default();
        // 3800 mV discharging -> 55 %; then charging has no level at all.
        assert_eq!(q(&fake(vec![mv(3800)]), &mut st, 1000).percent, Some(55));
        let r = q(&fake(vec![report(0x10, 0x3C)]), &mut st, 1000);
        assert!(r.connected && r.charging && r.percent.is_none());
    }

    #[test]
    fn plug_in_false_full_reading_is_charging() {
        let mut st = HyperxState::default();
        assert_eq!(q(&fake(vec![mv(3880)]), &mut st, 1000).percent, Some(78));
        // The voltage passes the curve's 100 % before the charging threshold.
        let b = q(&fake(vec![mv(4000)]), &mut st, 1000);
        assert!(b.percent.is_none() && b.charging && b.connected);
        let c = q(&fake(vec![mv(4200)]), &mut st, 1000);
        assert!(c.percent.is_none() && c.charging);
        // After charging, the next not-charging reading is the new level.
        let d = q(&fake(vec![mv(3960)]), &mut st, 1000);
        assert!(!d.charging && d.percent == Some(95));
    }

    #[test]
    fn false_full_reading_is_suppressed_at_most_twice() {
        let mut st = HyperxState::default();
        assert_eq!(q(&fake(vec![mv(3880)]), &mut st, 1000).percent, Some(78));
        for _ in 0..2 {
            let r = q(&fake(vec![mv(4000)]), &mut st, 1000);
            assert!(r.percent.is_none() && r.charging);
        }
        let r = q(&fake(vec![mv(4000)]), &mut st, 1000);
        assert!(!r.charging && r.percent == Some(100));
    }

    #[test]
    fn off_resets_the_filter() {
        let mut st = HyperxState::default();
        let low = q(&fake(vec![mv(3700)]), &mut st, 1000);
        assert!(low.percent.is_some_and(|p| p < 97));
        let off = q(&fake(vec![]), &mut st, 100);
        assert!(!off.connected && off.percent.is_none());
        // Charged while off: the first reading is accepted whatever it is.
        let r = q(&fake(vec![mv(4000)]), &mut st, 1000);
        assert!(!r.charging && r.percent == Some(100));
    }

    #[test]
    fn no_dongle_resets_the_filter() {
        let mut st = HyperxState::default();
        assert_eq!(q(&fake(vec![mv(3880)]), &mut st, 1000).percent, Some(78));
        assert!(query_hyperx(&Fake::default(), &mut st, 100).is_none());
        let r = q(&fake(vec![mv(4000)]), &mut st, 1000);
        assert!(!r.charging && r.percent == Some(100));
    }

    #[test]
    fn mid_curve_rise_is_accepted() {
        let mut st = HyperxState::default();
        assert_eq!(q(&fake(vec![mv(3750)]), &mut st, 1000).percent, Some(36));
        let r = q(&fake(vec![mv(3810)]), &mut st, 1000);
        assert!(!r.charging && r.percent == Some(59));
    }

    #[test]
    fn device_dies_mid_read() {
        struct Dying;
        impl HidDevice for Dying {
            fn write(&mut self, d: &[u8]) -> io::Result<usize> {
                Ok(d.len())
            }
            fn read_timeout(&mut self, _b: &mut [u8], _t: i32) -> io::Result<usize> {
                Err(io::Error::other("gone"))
            }
        }
        struct A;
        impl HidApi for A {
            fn enumerate(&self, _: u16, _: u16) -> Vec<HidInfo> {
                vec![info()]
            }
            fn open(&self, _: &str) -> io::Result<Box<dyn HidDevice>> {
                Ok(Box::new(Dying))
            }
        }
        let r = q(&A, &mut HyperxState::default(), 1000);
        assert!(!r.connected && r.percent.is_none());
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn real_headset() {
        let r = q(&SystemHid, &mut HyperxState::default(), 1500);
        println!("HYPERX REAL: {r:?}");
    }

    /// A handle opened with `open_untracked` does not hold back `enumerate`; a normal one does
    /// (the gate waits up to `GATE_WAIT`). Uses any HID collection that can be opened (it only
    /// opens, never reads or writes); with none, the test checks nothing.
    #[cfg(windows)]
    #[test]
    fn untracked_open_does_not_stall_enumerate() {
        let all = SystemHid.enumerate(0, 0);
        let opened = all.iter().find_map(|i| SystemHid.open_untracked(&i.path).ok().map(|d| (i.clone(), d)));
        let Some((info, dev)) = opened else {
            println!("no openable HID collections: test skipped");
            return;
        };
        let t = Instant::now();
        SystemHid.enumerate(info.vendor_id, info.product_id);
        let free = t.elapsed();
        drop(dev);
        assert!(free < Duration::from_secs(2), "enumerate waited {free:?} with an untracked handle");
        let tracked = SystemHid.open(&info.path).expect("open with tracking");
        let t = Instant::now();
        SystemHid.enumerate(info.vendor_id, info.product_id);
        let gated = t.elapsed();
        drop(tracked);
        assert!(gated >= Duration::from_secs(3), "with a tracked handle it had to wait for the gate ({gated:?})");
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn concurrent_enumerate_is_consistent() {
        let run = || {
            std::thread::spawn(|| {
                let mut v = Vec::new();
                for _ in 0..5 {
                    let mut l = SystemHid.enumerate(VID, PID);
                    l.sort_by(|a, b| a.path.cmp(&b.path));
                    v.push(l);
                }
                v
            })
        };
        let (t1, t2) = (run(), run());
        let (a, b) = (t1.join().unwrap(), t2.join().unwrap());
        assert!(!a[0].is_empty(), "no headset connected");
        for l in a.iter().chain(b.iter()) {
            assert_eq!(l, &a[0]);
        }
    }

    #[cfg(windows)]
    mod trace {
        use super::*;
        use std::sync::OnceLock;

        fn t0() -> Instant {
            static T: OnceLock<Instant> = OnceLock::new();
            *T.get_or_init(Instant::now)
        }
        pub fn log(who: &str, msg: String) {
            println!("[{:>6} ms] {who}: {msg}", t0().elapsed().as_millis());
        }

        pub struct Traced(pub &'static str);
        struct TDev(&'static str, Box<dyn HidDevice>);
        impl HidDevice for TDev {
            fn write(&mut self, d: &[u8]) -> io::Result<usize> {
                let r = self.1.write(d);
                log(self.0, format!("write {} bytes -> {r:?}", d.len()));
                r
            }
            fn read_timeout(&mut self, b: &mut [u8], t: i32) -> io::Result<usize> {
                let r = self.1.read_timeout(b, t);
                let shown = match &r {
                    Ok(n) => format!("{:02x?}", &b[..(*n).min(8)]),
                    Err(_) => String::new(),
                };
                log(self.0, format!("read({t}ms) -> {r:?} {shown}"));
                r
            }
        }
        impl HidApi for Traced {
            fn enumerate(&self, v: u16, p: u16) -> Vec<HidInfo> {
                log(self.0, format!("enumerate {v:04x}:{p:04x} begin"));
                let r = SystemHid.enumerate(v, p);
                log(self.0, format!("enumerate end: {} collections", r.len()));
                r
            }
            fn open(&self, path: &str) -> io::Result<Box<dyn HidDevice>> {
                log(self.0, "open begin".into());
                let r = SystemHid.open(path);
                log(self.0, format!("open end ok={}", r.is_ok()));
                r.map(|d| Box::new(TDev(self.0, d)) as Box<dyn HidDevice>)
            }
        }
    }

    /// Reproduces the app startup: a "slow" reader (Logitech style) and HyperX at the same time.
    /// Run in a fresh process each time.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn startup_repro() {
        use trace::{log, Traced};
        log("main", "start".into());
        // The app's real slow reader: Bluetooth + Logitech (with untraced SystemHid).
        let slow = std::thread::spawn(|| {
            let t = Instant::now();
            let mode = std::env::var("HX_SLOW").unwrap_or_else(|_| "both".into());
            if mode != "logi" {
                let bt = dsw_system::bluetooth::read_bt_devices();
                log("slow ", format!("bluetooth ready: {} readings, {} ms", bt.len(), t.elapsed().as_millis()));
            }
            if mode != "bt" {
                let mut st = dsw_logitech::LogitechState::default();
                let lg = dsw_logitech::query_logitech(&Traced("logi "), &mut st);
                log("slow ", format!("logitech ready: {} readings, {} ms", lg.len(), t.elapsed().as_millis()));
            }
        });
        let r = q(&Traced("hyper"), &mut HyperxState::default(), 1500);
        log("hyper", format!("RESULT {:?} {:?}", r.percent, r.connected));
        slow.join().unwrap();
        assert!(r.connected, "first HyperX reading failed");
    }
}
