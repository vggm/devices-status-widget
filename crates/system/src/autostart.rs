//! Start with Windows: value `<name>` in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! holding the quoted path of the exe.
//!
//! Windows launches the Run key about 20 s before the Startup folder, which is why it is used
//! instead of the `<name>.lnk` shortcut of earlier versions; `migrate` converts that shortcut
//! (from the Python version or the first Rust version) into the Run value and deletes it. It also
//! migrates the identity of the old (Spanish-named) app: the Run value / shortcut `BateriaBarra`.
//! If the user disables it in Task Manager (StartupApproved\Run) it counts as disabled; enabling
//! it from the widget clears that mark.
use std::io;
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "DevicesStatusWidget";
/// Names used by older versions (Run value and Startup-folder shortcut), migrated by `migrate`.
pub const LEGACY_APP_NAMES: [&str; 1] = ["BateriaBarra"];
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// Where autostart lives: registry keys (under HKCU) and the old Startup folder.
/// Tests use their own keys and folders so they never touch the real ones.
#[derive(Clone, Debug)]
pub struct Places {
    pub run_key: String,
    pub approved_key: String,
    pub startup_dir: PathBuf,
    /// Old app names (Run value and `<name>.lnk`) that `migrate_at` converts.
    pub legacy_names: Vec<String>,
}

impl Places {
    pub fn real() -> Places {
        Places {
            run_key: RUN_KEY.into(),
            approved_key: APPROVED_KEY.into(),
            startup_dir: startup_dir(),
            legacy_names: LEGACY_APP_NAMES.iter().map(|s| s.to_string()).collect(),
        }
    }
}

/// The user's Startup folder (based on APPDATA): only used to migrate the old shortcut.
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

/// Compares two paths the Windows way: case-insensitive, `/` = `\` and no `\\?\` prefix.
pub fn same_path(a: &str, b: &str) -> bool {
    fn norm(s: &str) -> String {
        let s = s.trim().trim_matches('"');
        let s = s.strip_prefix(r"\\?\").unwrap_or(s);
        s.replace('/', "\\").to_lowercase()
    }
    let (a, b) = (norm(a), norm(b));
    !a.is_empty() && a == b
}

/// Command stored in Run: the quoted exe path, without arguments.
pub fn run_command(target: &Path) -> String {
    let s = target.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    format!("\"{s}\"")
}

/// Does the Run command launch exactly `target` without arguments?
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

/// StartupApproved mark: an odd first byte = disabled in Task Manager.
pub fn approved_disabled(data: &[u8]) -> bool {
    data.first().is_some_and(|b| b & 1 == 1)
}

/// Start with Windows is active for `target`.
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

/// Enables or disables start with Windows for `name`; `target` is the exe to launch.
/// In both cases the old shortcut in the Startup folder is deleted.
pub fn set_autostart(name: &str, enabled: bool, target: &Path) -> io::Result<()> {
    set_autostart_at(&Places::real(), name, enabled, target)
}

pub fn set_autostart_at(p: &Places, name: &str, enabled: bool, target: &Path) -> io::Result<()> {
    let result = if enabled {
        reg::write_string(&p.run_key, name, &run_command(target)).map(|()| {
            // Enabling from the widget overrides a Task Manager "disabled" mark.
            reg::delete_value(&p.approved_key, name);
        })
    } else {
        reg::delete_value(&p.run_key, name);
        Ok(())
    };
    remove_shortcut(&p.startup_dir, name);
    result
}

/// Migration to the Run value. Autostart is considered to have been on, and is rewritten as
/// just the Run value `name` pointing to `target`, if any of these exist: the old shortcut
/// `<name>.lnk` (wherever it points), a Run value of `name` that launches another program, or an
/// old-identity Run value / shortcut (`Places::legacy_names`, any target; these are removed).
/// With nothing previous, nothing is enabled. Returns `Ok(true)` if anything changed.
pub fn migrate(name: &str, target: &Path) -> io::Result<bool> {
    migrate_at(&Places::real(), name, target)
}

pub fn migrate_at(p: &Places, name: &str, target: &Path) -> io::Result<bool> {
    let had_shortcut = shortcut_path_in(&p.startup_dir, name).exists();
    let run = reg::read_string(&p.run_key, name);
    let run_wrong = run.as_deref().is_some_and(|c| !command_is(c, target));
    let had_legacy = p.legacy_names.iter().any(|l| {
        reg::read_string(&p.run_key, l).is_some() || shortcut_path_in(&p.startup_dir, l).exists()
    });
    if !had_shortcut && !run_wrong && !had_legacy {
        return Ok(false);
    }
    set_autostart_at(p, name, true, target)?;
    // Only after the new value is in place: drop the old identity (and its Task Manager mark).
    for l in p.legacy_names.iter().filter(|l| l.as_str() != name) {
        reg::delete_value(&p.run_key, l);
        reg::delete_value(&p.approved_key, l);
        remove_shortcut(&p.startup_dir, l);
    }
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
        // SAFETY: first call only to learn the size.
        let err = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), flags, None, None, Some(&mut size))
        };
        if err.is_err() || size == 0 || size > 64 * 1024 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        // SAFETY: buf has exactly `size` bytes.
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
        // SAFETY: data lives for the duration of the call; the size is data's size in bytes (with the trailing 0).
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
        err.ok().map_err(|e| io::Error::other(format!("write {key}\\{name}: {e}")))
    }

    /// Deletes the value if it exists (does not fail if it is missing).
    pub fn delete_value(key: &str, name: &str) {
        // SAFETY: strings valid for the duration of the call.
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
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
    pub fn delete_value(_key: &str, _name: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    const TEST_NAME: &str = "DevicesStatusWidgetTest";
    #[cfg(windows)]
    const TEST_LEGACY: &str = "BateriaBarraTest";

    #[test]
    fn app_name_is_devices_status_widget() {
        assert_eq!(APP_NAME, "DevicesStatusWidget");
        assert_eq!(LEGACY_APP_NAMES, ["BateriaBarra"]);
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
        let exe = Path::new(r"C:\Users\x\AppData\Local\Programs\DevicesStatusWidget\DevicesStatusWidget.exe");
        assert!(command_is(&run_command(exe), exe));
        assert!(command_is(
            r#"  "c:\users\x\appdata\local\programs\devicesstatuswidget\devicesstatuswidget.exe"  "#,
            exe
        ));
        assert!(command_is(r"C:\Users\x\AppData\Local\Programs\DevicesStatusWidget\DevicesStatusWidget.exe", exe));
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

    #[test]
    fn real_places_include_legacy_name() {
        assert_eq!(Places::real().legacy_names, vec!["BateriaBarra".to_string()]);
    }

    /// Own keys and folder for the tests: never the real ones.
    #[cfg(windows)]
    fn test_places(tag: &str) -> Places {
        let base = format!(r"Software\DevicesStatusWidgetTest\{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(format!("dsw-auto-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Places {
            run_key: format!(r"{base}\Run"),
            approved_key: format!(r"{base}\Approved"),
            startup_dir: dir,
            legacy_names: vec![TEST_LEGACY.to_string()],
        }
    }

    #[cfg(windows)]
    fn cleanup(p: &Places) {
        use windows::core::HSTRING;
        use windows::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
        let base = p.run_key.trim_end_matches(r"\Run");
        assert!(base.starts_with(r"Software\DevicesStatusWidgetTest\"));
        // SAFETY: deletes only this test's subkey (and the test root if it is left empty).
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(base));
            let _ = windows::Win32::System::Registry::RegDeleteKeyW(
                HKEY_CURRENT_USER,
                &HSTRING::from(r"Software\DevicesStatusWidgetTest"),
            );
        }
        let _ = std::fs::remove_dir_all(&p.startup_dir);
    }

    #[cfg(windows)]
    #[test]
    fn enable_disable_cycle_in_test_key() {
        let p = test_places("cycle");
        let exe = std::env::current_exe().unwrap();
        let before = is_autostart_at(&p, TEST_NAME, &exe);
        set_autostart_at(&p, TEST_NAME, true, &exe).unwrap();
        let on = is_autostart_at(&p, TEST_NAME, &exe);
        let stored = reg::read_string(&p.run_key, TEST_NAME);
        let other = is_autostart_at(&p, TEST_NAME, Path::new(r"C:\other\python.exe"));
        set_autostart_at(&p, TEST_NAME, false, &exe).unwrap();
        let off = is_autostart_at(&p, TEST_NAME, &exe);
        let gone = reg::read_string(&p.run_key, TEST_NAME).is_none();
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
        set_autostart_at(&p, TEST_NAME, true, &exe).unwrap();
        // What Task Manager writes when disabling: 03 + FILETIME.
        write_binary(&p.approved_key, TEST_NAME, &[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
        let disabled = !is_autostart_at(&p, TEST_NAME, &exe);
        set_autostart_at(&p, TEST_NAME, true, &exe).unwrap();
        let again = is_autostart_at(&p, TEST_NAME, &exe);
        let mark_gone = reg::read_binary(&p.approved_key, TEST_NAME).is_none();
        cleanup(&p);
        assert!(disabled);
        assert!(again && mark_gone);
    }

    #[cfg(windows)]
    fn write_binary(key: &str, name: &str, data: &[u8]) {
        use windows::core::HSTRING;
        use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_BINARY};
        // SAFETY: data lives for the duration of the call.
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

    /// Old shortcut (Python or first Rust version) -> Run value and no .lnk.
    #[cfg(windows)]
    #[test]
    fn migrate_old_shortcut_to_run_value() {
        let p = test_places("mig");
        let exe = std::env::current_exe().unwrap();
        let lnk = shortcut_path_in(&p.startup_dir, TEST_NAME);
        std::fs::write(&lnk, b"test lnk").unwrap();
        let migrated = migrate_at(&p, TEST_NAME, &exe).unwrap();
        let on = is_autostart_at(&p, TEST_NAME, &exe);
        let lnk_gone = !lnk.exists();
        let again = migrate_at(&p, TEST_NAME, &exe).unwrap();
        cleanup(&p);
        assert!(migrated && on && lnk_gone);
        assert!(!again, "already migrated: not redone");
    }

    #[cfg(windows)]
    #[test]
    fn migrate_repoints_run_value_of_other_program_and_noop_when_nothing() {
        let p = test_places("mig2");
        let exe = std::env::current_exe().unwrap();
        let nothing = migrate_at(&p, TEST_NAME, &exe).unwrap();
        let none_created = reg::read_string(&p.run_key, TEST_NAME).is_none();
        reg::write_string(&p.run_key, TEST_NAME, r#""C:\venv\pythonw.exe" -m bateria_barra.main"#).unwrap();
        let migrated = migrate_at(&p, TEST_NAME, &exe).unwrap();
        let on = is_autostart_at(&p, TEST_NAME, &exe);
        cleanup(&p);
        assert!(!nothing && none_created, "with nothing previous, autostart is not enabled");
        assert!(migrated && on);
    }

    /// Old Run value (any target) -> new Run value to the current exe; old value removed.
    #[cfg(windows)]
    #[test]
    fn migrate_legacy_run_value() {
        let p = test_places("legrun");
        let exe = std::env::current_exe().unwrap();
        reg::write_string(&p.run_key, TEST_LEGACY, r#""C:\old\BateriaBarra.exe""#).unwrap();
        // Task Manager mark of the old value must go too.
        write_binary(&p.approved_key, TEST_LEGACY, &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let migrated = migrate_at(&p, TEST_NAME, &exe).unwrap();
        let on = is_autostart_at(&p, TEST_NAME, &exe);
        let old_gone = reg::read_string(&p.run_key, TEST_LEGACY).is_none();
        let mark_gone = reg::read_binary(&p.approved_key, TEST_LEGACY).is_none();
        let again = migrate_at(&p, TEST_NAME, &exe).unwrap();
        cleanup(&p);
        assert!(migrated && on && old_gone && mark_gone);
        assert!(!again);
    }

    /// Old Startup-folder shortcut `BateriaBarra.lnk` (any target) -> new Run value, no .lnk.
    #[cfg(windows)]
    #[test]
    fn migrate_legacy_shortcut() {
        let p = test_places("leglnk");
        let exe = std::env::current_exe().unwrap();
        let lnk = shortcut_path_in(&p.startup_dir, TEST_LEGACY);
        std::fs::write(&lnk, b"test lnk").unwrap();
        let migrated = migrate_at(&p, TEST_NAME, &exe).unwrap();
        let on = is_autostart_at(&p, TEST_NAME, &exe);
        let lnk_gone = !lnk.exists();
        cleanup(&p);
        assert!(migrated && on && lnk_gone);
    }

    /// Both old Run value and old shortcut at once: both removed.
    #[cfg(windows)]
    #[test]
    fn migrate_legacy_both() {
        let p = test_places("legboth");
        let exe = std::env::current_exe().unwrap();
        let lnk = shortcut_path_in(&p.startup_dir, TEST_LEGACY);
        std::fs::write(&lnk, b"test lnk").unwrap();
        reg::write_string(&p.run_key, TEST_LEGACY, &run_command(&exe)).unwrap();
        let migrated = migrate_at(&p, TEST_NAME, &exe).unwrap();
        let on = is_autostart_at(&p, TEST_NAME, &exe);
        let clean = !lnk.exists() && reg::read_string(&p.run_key, TEST_LEGACY).is_none();
        cleanup(&p);
        assert!(migrated && on && clean);
    }

    #[cfg(windows)]
    #[test]
    fn disable_is_idempotent() {
        let p = test_places("idem");
        let exe = std::env::current_exe().unwrap();
        set_autostart_at(&p, TEST_NAME, false, &exe).unwrap();
        set_autostart_at(&p, TEST_NAME, false, &exe).unwrap();
        cleanup(&p);
    }
}
