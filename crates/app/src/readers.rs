//! Device readers shared by the widget and the setup window.
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;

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
        Ok(r) => vec![r],
        Err(_) => {
            logfile::write("HyperX reader failed");
            vec![]
        }
    }
}
