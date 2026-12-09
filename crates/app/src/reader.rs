//! Background reader: runs a read (HID / SetupAPI can be slow) on its own thread,
//! never overlapping itself, and notifies the UI thread when a result is ready.
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::logfile;
use crate::summary::ChangeGate;

type ReadFn<T> = Box<dyn FnMut() -> T + Send>;
type NotifyFn = Box<dyn Fn() + Send + Sync>;
type DescribeFn<T> = Box<dyn Fn(&T) -> String + Send + Sync>;

struct Inner<T> {
    name: String,
    read: Mutex<ReadFn<T>>,
    /// Delivers the notification to the UI thread (e.g. `PostMessage`).
    notify: NotifyFn,
    /// Result text for the log (`summary`).
    describe: DescribeFn<T>,
    busy: Mutex<Option<Instant>>, // Some(start) while a read is in progress
    idle: Condvar,
    result: Mutex<Option<T>>,
    gate: Mutex<ChangeGate>,
}

pub struct Reader<T> {
    inner: Arc<Inner<T>>,
}

fn lock<U>(m: &Mutex<U>) -> MutexGuard<'_, U> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl<T: Send + 'static> Reader<T> {
    pub fn new(
        name: &str,
        read: impl FnMut() -> T + Send + 'static,
        describe: impl Fn(&T) -> String + Send + Sync + 'static,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Reader<T> {
        Reader {
            inner: Arc::new(Inner {
                name: name.to_string(),
                read: Mutex::new(Box::new(read)),
                notify: Box::new(notify),
                describe: Box::new(describe),
                busy: Mutex::new(None),
                idle: Condvar::new(),
                result: Mutex::new(None),
                gate: Mutex::new(ChangeGate::default()),
            }),
        }
    }

    /// Starts a read. Returns `false` (and logs it) if the previous one is still running.
    pub fn start(&self) -> bool {
        {
            let mut busy = lock(&self.inner.busy);
            if let Some(since) = *busy {
                logfile::write(&format!(
                    "{}: still busy since {:.1}s ago, skipping",
                    self.inner.name,
                    since.elapsed().as_secs_f64()
                ));
                return false;
            }
            *busy = Some(Instant::now());
        }
        let inner = Arc::clone(&self.inner);
        let spawned = std::thread::Builder::new()
            .name(self.inner.name.clone())
            .spawn(move || run(&inner));
        if let Err(e) = spawned {
            logfile::write(&format!("{}: could not create the thread: {e}", self.inner.name));
            self.inner.release();
            return false;
        }
        true
    }

    /// Last delivered result (only once). Called from the UI thread after the notification.
    pub fn take(&self) -> Option<T> {
        lock(&self.inner.result).take()
    }

    #[cfg(test)]
    pub fn is_busy(&self) -> bool {
        lock(&self.inner.busy).is_some()
    }

    /// Waits for the current read to finish (so shutdown does not cut a C call short).
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let guard = lock(&self.inner.busy);
        let (guard, _) = self
            .inner
            .idle
            .wait_timeout_while(guard, timeout, |b| b.is_some())
            .unwrap_or_else(|e| e.into_inner());
        guard.is_none()
    }
}

impl<T> Inner<T> {
    fn release(&self) {
        *lock(&self.busy) = None;
        self.idle.notify_all();
    }
}

fn run<T>(inner: &Arc<Inner<T>>) {
    let started = lock(&inner.busy).unwrap_or_else(Instant::now);
    let outcome = catch_unwind(AssertUnwindSafe(|| (lock(&inner.read))()));
    match outcome {
        Ok(value) => {
            let took = started.elapsed();
            let text = (inner.describe)(&value);
            if let Some(line) = lock(&inner.gate).line(took, &text) {
                logfile::write(&line);
            }
            *lock(&inner.result) = Some(value);
            (inner.notify)();
        }
        Err(_) => logfile::write("read failed"),
    }
    inner.release();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    #[test]
    fn delivers_result_and_notifies() {
        let notified = Arc::new(AtomicUsize::new(0));
        let n = Arc::clone(&notified);
        let r = Reader::new("t", || 42u32, |v| v.to_string(), move || {
            n.fetch_add(1, Ordering::SeqCst);
        });
        assert!(r.start());
        assert!(r.wait_idle(Duration::from_secs(5)));
        assert_eq!(notified.load(Ordering::SeqCst), 1);
        assert_eq!(r.take(), Some(42));
        assert_eq!(r.take(), None);
        assert!(!r.is_busy());
    }

    #[test]
    fn skips_if_still_busy() {
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        let r = Reader::new(
            "t",
            move || {
                c.fetch_add(1, Ordering::SeqCst);
                let _ = started_tx.send(());
                let _ = release_rx.lock().map(|rx| rx.recv_timeout(Duration::from_secs(5)));
                7u8
            },
            |v| v.to_string(),
            || {},
        );
        assert!(r.start());
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(r.is_busy());
        assert!(!r.start(), "second read must be skipped");
        assert!(!r.wait_idle(Duration::from_millis(50)), "still busy");
        release_tx.send(()).unwrap();
        assert!(r.wait_idle(Duration::from_secs(5)));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(r.start(), "can start again after finishing");
        let _ = release_tx.send(());
        assert!(r.wait_idle(Duration::from_secs(5)));
    }

    #[test]
    fn a_panic_does_not_leave_the_reader_blocked() {
        let n = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&n);
        let r = Reader::new(
            "t",
            move || {
                if c.fetch_add(1, Ordering::SeqCst) == 0 {
                    panic!("broken reader");
                }
                1u8
            },
            |v| v.to_string(),
            || {},
        );
        assert!(r.start());
        assert!(r.wait_idle(Duration::from_secs(5)));
        assert_eq!(r.take(), None);
        assert!(r.start());
        assert!(r.wait_idle(Duration::from_secs(5)));
        assert_eq!(r.take(), Some(1));
    }

    #[test]
    fn wait_idle_without_a_read_returns_immediately() {
        let r = Reader::new("t", || 0u8, |v| v.to_string(), || {});
        assert!(r.wait_idle(Duration::from_millis(10)));
    }
}
