//! Registro en `%LOCALAPPDATA%\BateriaBarra\bateria.log` con rotación (300 kB, 1 copia).
//! Formato de línea como `%(asctime)s %(threadName)s %(message)s` de Python.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const MAX_BYTES: u64 = 300_000;

/// Fecha y hora local descompuestas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millis: u32,
}

impl Stamp {
    /// Como `asctime` de Python: `2026-12-08 12:34:56,789`.
    pub fn asctime(&self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02},{:03}",
            self.year, self.month, self.day, self.hour, self.minute, self.second, self.millis
        )
    }

    /// Descompone segundos Unix (UTC) en fecha civil.
    #[cfg(any(test, not(windows)))]
    pub fn from_unix_utc(secs: i64, millis: u32) -> Stamp {
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        // Algoritmo de Howard Hinnant (civil_from_days).
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
        Stamp {
            year,
            month,
            day,
            hour: (rem / 3600) as u32,
            minute: (rem % 3600 / 60) as u32,
            second: (rem % 60) as u32,
            millis,
        }
    }

    #[cfg(windows)]
    pub fn now() -> Stamp {
        use windows::Win32::System::SystemInformation::GetLocalTime;
        // SAFETY: GetLocalTime solo devuelve una estructura por valor.
        let t = unsafe { GetLocalTime() };
        Stamp {
            year: i32::from(t.wYear),
            month: u32::from(t.wMonth),
            day: u32::from(t.wDay),
            hour: u32::from(t.wHour),
            minute: u32::from(t.wMinute),
            second: u32::from(t.wSecond),
            millis: u32::from(t.wMilliseconds),
        }
    }

    #[cfg(not(windows))]
    pub fn now() -> Stamp {
        let d = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Stamp::from_unix_utc(d.as_secs() as i64, d.subsec_millis())
    }
}

/// Una línea del registro, con salto de línea final.
pub fn format_line(stamp: &Stamp, thread: &str, msg: &str) -> String {
    format!("{} {} {}\n", stamp.asctime(), thread, msg)
}

/// Fichero de registro con rotación (como `RotatingFileHandler(maxBytes, backupCount=1)`).
pub struct RotatingLog {
    path: PathBuf,
    max_bytes: u64,
    file: Option<File>,
    size: u64,
}

impl RotatingLog {
    pub fn open(path: &Path, max_bytes: u64) -> io::Result<RotatingLog> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut log = RotatingLog { path: path.to_path_buf(), max_bytes, file: None, size: 0 };
        log.reopen(false)?;
        Ok(log)
    }

    fn reopen(&mut self, truncate: bool) -> io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.create(true);
        if truncate {
            opts.write(true).truncate(true);
        } else {
            opts.append(true);
        }
        let f = opts.open(&self.path)?;
        self.size = f.metadata().map(|m| m.len()).unwrap_or(0);
        self.file = Some(f);
        Ok(())
    }

    fn backup_path(&self) -> PathBuf {
        let mut s = self.path.clone().into_os_string();
        s.push(".1");
        PathBuf::from(s)
    }

    fn rollover(&mut self) -> io::Result<()> {
        self.file = None; // cierra
        let bak = self.backup_path();
        let _ = fs::remove_file(&bak);
        // Si no se puede renombrar (fichero abierto por otro), se vacía el actual.
        let renamed = fs::rename(&self.path, &bak).is_ok();
        self.reopen(!renamed)
    }

    pub fn write_line(&mut self, line: &str) -> io::Result<()> {
        if self.file.is_none() {
            self.reopen(false)?;
        }
        if self.size + line.len() as u64 >= self.max_bytes {
            self.rollover()?;
        }
        if let Some(f) = self.file.as_mut() {
            f.write_all(line.as_bytes())?;
            self.size += line.len() as u64;
        }
        Ok(())
    }
}

/// `%LOCALAPPDATA%\BateriaBarra\bateria.log`
pub fn default_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("BateriaBarra").join("bateria.log")
}

static LOGGER: OnceLock<Mutex<RotatingLog>> = OnceLock::new();

/// Activa el registro global. Si no se puede abrir el fichero la app sigue sin registro.
pub fn init(path: &Path) -> io::Result<()> {
    let log = RotatingLog::open(path, MAX_BYTES)?;
    let _ = LOGGER.set(Mutex::new(log));
    Ok(())
}

/// Escribe una línea (no hace nada si el registro no está activo).
pub fn write(msg: &str) {
    let Some(m) = LOGGER.get() else { return };
    let thread = std::thread::current();
    let line = format_line(&Stamp::now(), match thread.name() {
            Some("main") | None => "MainThread",
            Some(n) => n,
        }, msg);
    if let Ok(mut log) = m.lock() {
        let _ = log.write_line(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bb_app_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d.join("bateria.log")
    }

    #[test]
    fn asctime_como_python() {
        let s = Stamp { year: 2026, month: 12, day: 8, hour: 9, minute: 5, second: 7, millis: 42 };
        assert_eq!(s.asctime(), "2026-12-08 09:05:07,042");
        assert_eq!(format_line(&s, "lento", "hola"), "2026-12-08 09:05:07,042 lento hola\n");
    }

    #[test]
    fn unix_a_civil() {
        let s = Stamp::from_unix_utc(0, 0);
        assert_eq!((s.year, s.month, s.day, s.hour), (1970, 1, 1, 0));
        // 2024-02-29 12:34:56 UTC
        let s = Stamp::from_unix_utc(1_709_210_096, 5);
        assert_eq!((s.year, s.month, s.day, s.hour, s.minute, s.second, s.millis), (2024, 2, 29, 12, 34, 56, 5));
    }

    #[test]
    fn rota_con_una_copia() {
        let p = tmp("rota");
        let mut log = RotatingLog::open(&p, 100).unwrap();
        for i in 0..20 {
            log.write_line(&format!("linea numero {i:02}\n")).unwrap();
        }
        let bak = log.backup_path();
        assert!(bak.exists());
        assert!(fs::metadata(&p).unwrap().len() < 100);
        assert!(fs::metadata(&bak).unwrap().len() < 100);
        assert!(!p.with_file_name("bateria.log.2").exists());
        assert!(fs::read_to_string(&p).unwrap().contains("linea numero 19"));
        let _ = fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn reabre_en_modo_append() {
        let p = tmp("append");
        RotatingLog::open(&p, MAX_BYTES).unwrap().write_line("a\n").unwrap();
        RotatingLog::open(&p, MAX_BYTES).unwrap().write_line("b\n").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "a\nb\n");
        let _ = fs::remove_dir_all(p.parent().unwrap());
    }
}
