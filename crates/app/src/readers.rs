//! Device readers shared by the widget and the setup window.
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dsw_core::Reading;
use dsw_hyperx::{query_hyperx, HyperxState, SystemHid};
use dsw_logitech::{query_logitech, LogitechState};
use dsw_system::bluetooth::{dedupe, read_bt_devices};

use crate::logfile;

/// Time the HyperX headset has to answer a battery request.
const HYPERX_TIMEOUT_MS: i32 = 1500;

/// `dedupe(slow + fast)`.
pub(crate) fn merge_readings(slow: &[Reading], fast: Option<&Reading>) -> Vec<Reading> {
    let mut v: Vec<Reading> = slow.to_vec();
    v.extend(fast.cloned());
    dedupe(v)
}

pub(crate) fn read_slow(state: &Mutex<LogitechState>) -> Vec<Reading> {
    let mut out = Vec::new();
    match catch_unwind(AssertUnwindSafe(read_bt_devices)) {
        Ok(v) => out.extend(v),
        Err(_) => logfile::write("reader failed: bluetooth"),
    }
    // The lock is held during the query (up to ~4 s): the event listener waits.
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    match catch_unwind(AssertUnwindSafe(|| query_logitech(&SystemHid, &mut guard))) {
        Ok(v) => out.extend(v),
        Err(_) => logfile::write("reader failed: logitech"),
    }
    out
}

pub(crate) fn read_fast(state: &mut HyperxState) -> Vec<Reading> {
    match catch_unwind(AssertUnwindSafe(|| query_hyperx(&SystemHid, state, HYPERX_TIMEOUT_MS))) {
        Ok(r) => r.into_iter().collect(),
        Err(_) => {
            logfile::write("HyperX reader failed");
            vec![]
        }
    }
}

/// A thread that runs the slow and the fast reads every `every` (the first one right away) and
/// sends the merged list, until the flag is set or the receiver is dropped.
pub fn spawn_poller(every: Duration) -> (Receiver<Vec<Reading>>, Arc<AtomicBool>) {
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let spawned = std::thread::Builder::new().name("poller".into()).spawn(move || {
        let logi = Mutex::new(LogitechState::default());
        let mut hyperx = HyperxState::default();
        while !flag.load(Ordering::Relaxed) {
            let started = Instant::now();
            let slow = read_slow(&logi);
            let fast = read_fast(&mut hyperx);
            if flag.load(Ordering::Relaxed) || tx.send(merge_readings(&slow, fast.first())).is_err() {
                break;
            }
            while started.elapsed() < every && !flag.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
    if let Err(e) = spawned {
        logfile::write(&format!("poller: could not create the thread: {e}"));
    }
    (rx, stop)
}
