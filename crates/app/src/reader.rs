//! Lector en segundo plano: ejecuta una lectura (HID / SetupAPI pueden tardar) en su propio hilo,
//! sin solaparse consigo mismo, y avisa al hilo de la interfaz cuando hay resultado.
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
    /// Hace llegar el aviso al hilo de la interfaz (p. ej. `PostMessage`).
    notify: NotifyFn,
    /// Texto del resultado para el registro (`summary`).
    describe: DescribeFn<T>,
    busy: Mutex<Option<Instant>>, // Some(inicio) mientras hay una lectura en curso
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

    /// Lanza una lectura. Devuelve `false` (y lo registra) si la anterior sigue en curso.
    pub fn start(&self) -> bool {
        {
            let mut busy = lock(&self.inner.busy);
            if let Some(since) = *busy {
                logfile::write(&format!(
                    "{}: sigue ocupado desde hace {:.1}s, se salta",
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
            logfile::write(&format!("{}: no se pudo crear el hilo: {e}", self.inner.name));
            self.inner.release();
            return false;
        }
        true
    }

    /// Último resultado entregado (una sola vez). Se llama desde el hilo de la interfaz tras el aviso.
    pub fn take(&self) -> Option<T> {
        lock(&self.inner.result).take()
    }

    #[cfg(test)]
    pub fn is_busy(&self) -> bool {
        lock(&self.inner.busy).is_some()
    }

    /// Espera a que termine la lectura en curso (para cerrar sin cortar una llamada C).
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
        Err(_) => logfile::write("lectura falló"),
    }
    inner.release();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    #[test]
    fn entrega_resultado_y_avisa() {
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
    fn salta_si_sigue_ocupado() {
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
        assert!(!r.start(), "segunda lectura debe saltarse");
        assert!(!r.wait_idle(Duration::from_millis(50)), "sigue ocupado");
        release_tx.send(()).unwrap();
        assert!(r.wait_idle(Duration::from_secs(5)));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(r.start(), "tras terminar se puede volver a lanzar");
        let _ = release_tx.send(());
        assert!(r.wait_idle(Duration::from_secs(5)));
    }

    #[test]
    fn un_panico_no_deja_el_lector_bloqueado() {
        let n = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&n);
        let r = Reader::new(
            "t",
            move || {
                if c.fetch_add(1, Ordering::SeqCst) == 0 {
                    panic!("lector roto");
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
    fn wait_idle_sin_lectura_vuelve_al_instante() {
        let r = Reader::new("t", || 0u8, |v| v.to_string(), || {});
        assert!(r.wait_idle(Duration::from_millis(10)));
    }
}
