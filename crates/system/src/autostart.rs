//! Arranque con Windows: valor `<nombre>` en `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! con la ruta del exe entre comillas.
//!
//! Windows lanza la clave Run unos 20 s antes que la carpeta Inicio, por eso se usa en vez del
//! acceso directo `<nombre>.lnk` de versiones anteriores; `migrate` convierte ese acceso directo
//! (sea el de la versión Python o el de la primera versión Rust) en el valor Run y lo borra.
//! Si el usuario lo desactiva en el Administrador de tareas (StartupApproved\Run), cuenta como
//! desactivado; al activarlo desde la tira se quita esa marca.
use std::io;
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "BateriaBarra";
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// Dónde vive el arranque: claves del registro (bajo HKCU) y carpeta Inicio antigua.
/// Los tests usan claves y carpetas propias para no tocar las reales.
#[derive(Clone, Debug)]
pub struct Places {
    pub run_key: String,
    pub approved_key: String,
    pub startup_dir: PathBuf,
}

impl Places {
    pub fn real() -> Places {
        Places {
            run_key: RUN_KEY.into(),
            approved_key: APPROVED_KEY.into(),
            startup_dir: startup_dir(),
        }
    }
}

/// Carpeta Inicio del usuario (según APPDATA): solo para migrar el acceso directo antiguo.
pub fn startup_dir() -> PathBuf {
    let base = match std::env::var_os("APPDATA") {
        Some(b) if !b.is_empty() => PathBuf::from(b),
        _ => std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_default()
            .join("AppData")
            .join("Roaming"),
    };
    startup_dir_in(&base)
}

pub fn startup_dir_in(appdata: &Path) -> PathBuf {
    appdata
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Startup")
}

pub fn shortcut_path_in(startup: &Path, name: &str) -> PathBuf {
    startup.join(format!("{name}.lnk"))
}

/// Compara dos rutas como Windows: sin distinguir mayúsculas, `/` = `\` y sin prefijo `\\?\`.
pub fn same_path(a: &str, b: &str) -> bool {
    fn norm(s: &str) -> String {
        let s = s.trim().trim_matches('"');
        let s = s.strip_prefix(r"\\?\").unwrap_or(s);
        s.replace('/', "\\").to_lowercase()
    }
    let (a, b) = (norm(a), norm(b));
    !a.is_empty() && a == b
}

/// Orden que se guarda en Run: la ruta del exe entre comillas, sin argumentos.
pub fn run_command(target: &Path) -> String {
    let s = target.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    format!("\"{s}\"")
}

/// ¿La orden de Run lanza exactamente `target` sin argumentos?
pub fn command_is(command: &str, target: &Path) -> bool {
    let c = command.trim();
    let path = match c.strip_prefix('"') {
        Some(rest) => match rest.split_once('"') {
            Some((p, tail)) if tail.trim().is_empty() => p,
            _ => return false,
        },
        None => c,
    };
    same_path(path, &target.to_string_lossy())
}

/// Marca de StartupApproved: el primer byte impar = desactivado en el Administrador de tareas.
pub fn approved_disabled(data: &[u8]) -> bool {
    data.first().is_some_and(|b| b & 1 == 1)
}

/// Arranque con Windows activo para `target`.
pub fn is_autostart(name: &str, target: &Path) -> bool {
    is_autostart_at(&Places::real(), name, target)
}

pub fn is_autostart_at(p: &Places, name: &str, target: &Path) -> bool {
    let Some(cmd) = reg::read_string(&p.run_key, name) else {
        return false;
    };
    let disabled = reg::read_binary(&p.approved_key, name).is_some_and(|d| approved_disabled(&d));
    command_is(&cmd, target) && !disabled
}

/// Activa o desactiva el arranque con Windows para `name`; `target` es el exe a lanzar.
/// En los dos casos se borra el acceso directo antiguo de la carpeta Inicio.
pub fn set_autostart(name: &str, enabled: bool, target: &Path) -> io::Result<()> {
    set_autostart_at(&Places::real(), name, enabled, target)
}

pub fn set_autostart_at(p: &Places, name: &str, enabled: bool, target: &Path) -> io::Result<()> {
    let result = if enabled {
        reg::write_string(&p.run_key, name, &run_command(target)).map(|()| {
            // Activar desde la tira anula un "desactivado" del Administrador de tareas.
            reg::delete_value(&p.approved_key, name);
        })
    } else {
        reg::delete_value(&p.run_key, name);
        Ok(())
    };
    remove_shortcut(&p.startup_dir, name);
    result
}

/// Migración al valor Run: si existe el acceso directo antiguo (apunte a donde apunte) o el
/// valor Run lanza otro programa, se deja solo el valor Run hacia `target`.
/// Sin nada previo no se activa nada. Devuelve `Ok(true)` si cambió algo.
pub fn migrate(name: &str, target: &Path) -> io::Result<bool> {
    migrate_at(&Places::real(), name, target)
}

pub fn migrate_at(p: &Places, name: &str, target: &Path) -> io::Result<bool> {
    let had_shortcut = shortcut_path_in(&p.startup_dir, name).exists();
    let run = reg::read_string(&p.run_key, name);
    let run_wrong = run.as_deref().is_some_and(|c| !command_is(c, target));
    if !had_shortcut && !run_wrong {
        return Ok(false);
    }
    set_autostart_at(p, name, true, target)?;
    Ok(true)
}

fn remove_shortcut(startup: &Path, name: &str) {
    let _ = std::fs::remove_file(shortcut_path_in(startup, name));
}

#[cfg(windows)]
mod reg {
    use std::io;

    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY,
        RRF_RT_REG_SZ,
    };

    fn read_raw(key: &str, name: &str, flags: windows::Win32::System::Registry::REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
        let (k, n) = (HSTRING::from(key), HSTRING::from(name));
        let mut size: u32 = 0;
        // SAFETY: primera llamada solo para conocer el tamaño.
        let err = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), flags, None, None, Some(&mut size))
        };
        if err.is_err() || size == 0 || size > 64 * 1024 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        // SAFETY: buf tiene exactamente `size` bytes.
        let err = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                PCWSTR(k.as_ptr()),
                PCWSTR(n.as_ptr()),
                flags,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if err.is_err() {
            return None;
        }
        buf.truncate(size as usize);
        Some(buf)
    }

    pub fn read_string(key: &str, name: &str) -> Option<String> {
        let bytes = read_raw(key, name, RRF_RT_REG_SZ)?;
        let (pairs, _) = bytes.as_chunks::<2>();
        let wide: Vec<u16> = pairs.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
        Some(String::from_utf16_lossy(&wide[..end]))
    }

    pub fn read_binary(key: &str, name: &str) -> Option<Vec<u8>> {
        read_raw(key, name, RRF_RT_REG_BINARY)
    }

    pub fn write_string(key: &str, name: &str, value: &str) -> io::Result<()> {
        let (k, n) = (HSTRING::from(key), HSTRING::from(name));
        let data: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: data vive durante la llamada; el tamaño es el de data en bytes (con el 0 final).
        let err = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(k.as_ptr()),
                PCWSTR(n.as_ptr()),
                REG_SZ.0,
                Some(data.as_ptr().cast()),
                (data.len() * 2) as u32,
            )
        };
        err.ok().map_err(|e| io::Error::other(format!("escribir {key}\\{name}: {e}")))
    }

    /// Borra el valor si existe (no falla si no está).
    pub fn delete_value(key: &str, name: &str) {
        // SAFETY: cadenas válidas durante la llamada.
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name)) };
    }
}

#[cfg(not(windows))]
mod reg {
    use std::io;
    pub fn read_string(_key: &str, _name: &str) -> Option<String> {
        None
    }
    pub fn read_binary(_key: &str, _name: &str) -> Option<Vec<u8>> {
        None
    }
    pub fn write_string(_key: &str, _name: &str, _value: &str) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "solo Windows"))
    }
    pub fn delete_value(_key: &str, _name: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_name_matches_python() {
        assert_eq!(APP_NAME, "BateriaBarra");
    }

    #[test]
    fn shortcut_in_startup_folder() {
        let appdata = Path::new("base");
        let lnk = shortcut_path_in(&startup_dir_in(appdata), "X");
        assert_eq!(
            lnk,
            appdata.join("Microsoft").join("Windows").join("Start Menu").join("Programs").join("Startup").join("X.lnk")
        );
    }

    #[test]
    fn same_path_is_windows_like() {
        assert!(same_path(r"C:\A\b.exe", r"c:\a\B.EXE"));
        assert!(same_path(r"\\?\C:\a\b.exe", "C:/a/b.exe"));
        assert!(!same_path(r"C:\a\b.exe", r"C:\a\c.exe"));
        assert!(!same_path("", ""));
    }

    #[test]
    fn run_command_is_quoted_path() {
        assert_eq!(run_command(Path::new(r"C:\Program Files\B\B.exe")), r#""C:\Program Files\B\B.exe""#);
        assert_eq!(run_command(Path::new(r"\\?\C:\a\b.exe")), r#""C:\a\b.exe""#);
    }

    #[test]
    fn command_matching() {
        let exe = Path::new(r"C:\Users\x\AppData\Local\Programs\BateriaBarra\BateriaBarra.exe");
        assert!(command_is(&run_command(exe), exe));
        assert!(command_is(r#"  "c:\users\x\appdata\local\programs\bateriabarra\bateriabarra.exe"  "#, exe));
        assert!(command_is(r"C:\Users\x\AppData\Local\Programs\BateriaBarra\BateriaBarra.exe", exe));
        assert!(!command_is(r#""C:\venv\pythonw.exe" -m bateria_barra.main"#, exe));
        assert!(!command_is(&format!("{} --x", run_command(exe)), exe));
        assert!(!command_is("", exe));
    }

    #[test]
    fn approved_flag() {
        assert!(!approved_disabled(&[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(approved_disabled(&[0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(!approved_disabled(&[]));
    }

    /// Claves y carpeta propias de los tests: nunca las reales.
    #[cfg(windows)]
    fn test_places(tag: &str) -> Places {
        let base = format!(r"Software\BateriaBarraTest\{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(format!("bb-auto-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Places { run_key: format!(r"{base}\Run"), approved_key: format!(r"{base}\Approved"), startup_dir: dir }
    }

    #[cfg(windows)]
    fn cleanup(p: &Places) {
        use windows::core::HSTRING;
        use windows::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
        let base = p.run_key.trim_end_matches(r"\Run");
        assert!(base.starts_with(r"Software\BateriaBarraTest\"));
        // SAFETY: borra solo la subclave de este test (y la raíz de pruebas si queda vacía).
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(base));
            let _ = windows::Win32::System::Registry::RegDeleteKeyW(
                HKEY_CURRENT_USER,
                &HSTRING::from(r"Software\BateriaBarraTest"),
            );
        }
        let _ = std::fs::remove_dir_all(&p.startup_dir);
    }

    #[cfg(windows)]
    #[test]
    fn enable_disable_cycle_in_test_key() {
        let p = test_places("cycle");
        let exe = std::env::current_exe().unwrap();
        let before = is_autostart_at(&p, "BateriaBarraTest", &exe);
        set_autostart_at(&p, "BateriaBarraTest", true, &exe).unwrap();
        let on = is_autostart_at(&p, "BateriaBarraTest", &exe);
        let stored = reg::read_string(&p.run_key, "BateriaBarraTest");
        let other = is_autostart_at(&p, "BateriaBarraTest", Path::new(r"C:\otro\python.exe"));
        set_autostart_at(&p, "BateriaBarraTest", false, &exe).unwrap();
        let off = is_autostart_at(&p, "BateriaBarraTest", &exe);
        let gone = reg::read_string(&p.run_key, "BateriaBarraTest").is_none();
        cleanup(&p);
        assert!(!before);
        assert!(on);
        assert_eq!(stored.as_deref(), Some(run_command(&exe).as_str()));
        assert!(!other);
        assert!(!off && gone);
    }

    #[cfg(windows)]
    #[test]
    fn task_manager_disable_counts_and_enable_clears_it() {
        let p = test_places("approved");
        let exe = std::env::current_exe().unwrap();
        set_autostart_at(&p, "BateriaBarraTest", true, &exe).unwrap();
        // Lo que escribe el Administrador de tareas al desactivar: 03 + FILETIME.
        write_binary(&p.approved_key, "BateriaBarraTest", &[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
        let disabled = !is_autostart_at(&p, "BateriaBarraTest", &exe);
        set_autostart_at(&p, "BateriaBarraTest", true, &exe).unwrap();
        let again = is_autostart_at(&p, "BateriaBarraTest", &exe);
        let mark_gone = reg::read_binary(&p.approved_key, "BateriaBarraTest").is_none();
        cleanup(&p);
        assert!(disabled);
        assert!(again && mark_gone);
    }

    #[cfg(windows)]
    fn write_binary(key: &str, name: &str, data: &[u8]) {
        use windows::core::HSTRING;
        use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_BINARY};
        // SAFETY: data vive durante la llamada.
        let err = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                &HSTRING::from(name),
                REG_BINARY.0,
                Some(data.as_ptr().cast()),
                data.len() as u32,
            )
        };
        assert!(err.is_ok());
    }

    /// Acceso directo antiguo (Python o Rust 1.ª versión) -> valor Run y sin .lnk.
    #[cfg(windows)]
    #[test]
    fn migrate_old_shortcut_to_run_value() {
        let p = test_places("mig");
        let exe = std::env::current_exe().unwrap();
        let lnk = shortcut_path_in(&p.startup_dir, "BateriaBarraTest");
        std::fs::write(&lnk, b"lnk de prueba").unwrap();
        let migrated = migrate_at(&p, "BateriaBarraTest", &exe).unwrap();
        let on = is_autostart_at(&p, "BateriaBarraTest", &exe);
        let lnk_gone = !lnk.exists();
        let again = migrate_at(&p, "BateriaBarraTest", &exe).unwrap();
        cleanup(&p);
        assert!(migrated && on && lnk_gone);
        assert!(!again, "ya migrado: no se rehace");
    }

    #[cfg(windows)]
    #[test]
    fn migrate_repoints_run_value_of_other_program_and_noop_when_nothing() {
        let p = test_places("mig2");
        let exe = std::env::current_exe().unwrap();
        let nothing = migrate_at(&p, "BateriaBarraTest", &exe).unwrap();
        let none_created = reg::read_string(&p.run_key, "BateriaBarraTest").is_none();
        reg::write_string(&p.run_key, "BateriaBarraTest", r#""C:\venv\pythonw.exe" -m bateria_barra.main"#).unwrap();
        let migrated = migrate_at(&p, "BateriaBarraTest", &exe).unwrap();
        let on = is_autostart_at(&p, "BateriaBarraTest", &exe);
        cleanup(&p);
        assert!(!nothing && none_created, "sin nada previo no se activa el arranque");
        assert!(migrated && on);
    }

    #[cfg(windows)]
    #[test]
    fn disable_is_idempotent() {
        let p = test_places("idem");
        let exe = std::env::current_exe().unwrap();
        set_autostart_at(&p, "BateriaBarraTest", false, &exe).unwrap();
        set_autostart_at(&p, "BateriaBarraTest", false, &exe).unwrap();
        cleanup(&p);
    }
}
