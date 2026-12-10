//! Install folder, the "Apps" uninstall entry and copying the executable.
use std::path::{Path, PathBuf};

use crate::autostart::{self, same_path};
use crate::reg;

pub const EXE_NAME: &str = "devices-status-widget.exe";
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\DevicesStatusWidget";

const DISPLAY_NAME: &str = "Devices Status Widget";

/// `<local_appdata>\Programs\DevicesStatusWidget`.
pub fn install_dir_in(local_appdata: &Path) -> PathBuf {
    local_appdata.join("Programs").join("DevicesStatusWidget")
}

/// The install folder of the current user (`LOCALAPPDATA`, else `USERPROFILE\AppData\Local`).
pub fn install_dir() -> PathBuf {
    let base = match std::env::var_os("LOCALAPPDATA") {
        Some(b) if !b.is_empty() => PathBuf::from(b),
        _ => std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_default()
            .join("AppData")
            .join("Local"),
    };
    install_dir_in(&base)
}

pub fn installed_exe() -> PathBuf {
    install_dir().join(EXE_NAME)
}

/// The program part of a command line: the quoted text if it starts with `"`, else up to the
/// first space. `None` if empty.
pub fn exe_from_command(cmd: &str) -> Option<String> {
    let c = cmd.trim();
    let prog = match c.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(""),
        None => c.split(' ').next().unwrap_or(""),
    };
    (!prog.is_empty()).then(|| prog.to_string())
}

/// Is `exe` the installed copy: the default exe or the program of the uninstall / Run command?
pub fn is_installed_exe(
    exe: &Path,
    default_exe: &Path,
    uninstall_cmd: Option<&str>,
    run_cmd: Option<&str>,
) -> bool {
    let e = exe.to_string_lossy();
    same_path(&e, &default_exe.to_string_lossy())
        || [uninstall_cmd, run_cmd]
            .into_iter()
            .flatten()
            .filter_map(exe_from_command)
            .any(|p| same_path(&e, &p))
}

/// `is_installed_exe` with the real default exe, `UninstallString` and Run value.
pub fn is_installed_exe_now(exe: &Path) -> bool {
    let uninstall = reg::read_string(UNINSTALL_KEY, "UninstallString");
    let run = reg::read_string(autostart::RUN_KEY, autostart::APP_NAME);
    is_installed_exe(exe, &installed_exe(), uninstall.as_deref(), run.as_deref())
}

/// There is an install: the installed exe exists or the uninstall key does.
pub fn install_exists() -> bool {
    installed_exe().exists() || reg::key_exists(UNINSTALL_KEY)
}

/// `DisplayVersion` of the uninstall entry.
pub fn installed_version() -> Option<String> {
    reg::read_string(UNINSTALL_KEY, "DisplayVersion")
}

/// `a` > `b`, comparing dot-separated numbers; any non-numeric part gives `false`.
pub fn version_newer(a: &str, b: &str) -> bool {
    fn parts(s: &str) -> Option<Vec<u64>> {
        s.trim().split('.').map(|p| p.parse::<u64>().ok()).collect()
    }
    let (Some(mut a), Some(mut b)) = (parts(a), parts(b)) else {
        return false;
    };
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegValue {
    Str(String),
    Dword(u32),
}

/// The values of the uninstall entry, in the order they are written.
pub fn uninstall_values(exe: &Path, version: &str, size_kb: u32) -> Vec<(&'static str, RegValue)> {
    let lossy = exe.to_string_lossy();
    let exe = lossy.strip_prefix(r"\\?\").unwrap_or(&lossy);
    // The folder by hand: the path is a Windows one even when this runs on another OS (tests).
    let dir = exe.rfind(['\\', '/']).map_or("", |i| &exe[..i]);
    let s = |v: &str| RegValue::Str(v.to_string());
    vec![
        ("DisplayName", s(DISPLAY_NAME)),
        ("DisplayVersion", s(version)),
        ("Publisher", s(DISPLAY_NAME)),
        ("DisplayIcon", s(exe)),
        ("InstallLocation", s(dir)),
        ("UninstallString", RegValue::Str(format!("\"{exe}\" --uninstall"))),
        ("QuietUninstallString", RegValue::Str(format!("\"{exe}\" --uninstall --quiet"))),
        ("NoModify", RegValue::Dword(1)),
        ("NoRepair", RegValue::Dword(1)),
        ("EstimatedSize", RegValue::Dword(size_kb)),
    ]
}

/// Copies `src` to `dst` (creating the folder): to `<dst>.new` first and then renamed over `dst`,
/// so a failure never leaves a half-written exe. On failure `<dst>.new` is removed.
#[cfg(windows)]
pub fn copy_exe(src: &Path, dst: &Path) -> std::io::Result<()> {
    let dir = dst.parent().ok_or_else(|| std::io::Error::other("no folder in the destination"))?;
    std::fs::create_dir_all(dir)?;
    let mut name = dst.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    let tmp = dst.with_file_name(name);
    let result = std::fs::copy(src, &tmp).and_then(|_| std::fs::rename(&tmp, dst));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    } else {
        remove_mark_of_the_web(dst);
    }
    result
}

/// `std::fs::copy` copies the `Zone.Identifier` stream (the "downloaded from the internet" mark)
/// too; the installed exe must not carry it. A missing stream is the normal case, and a failure
/// to remove it must not fail the install.
#[cfg(windows)]
fn remove_mark_of_the_web(file: &Path) {
    let mut stream = file.as_os_str().to_os_string();
    stream.push(":Zone.Identifier");
    let _ = std::fs::remove_file(PathBuf::from(stream));
}

/// Writes the uninstall entry under `key`; the size is the exe's, rounded up to KB.
#[cfg(windows)]
pub fn write_uninstall_key_at(key: &str, exe: &Path, version: &str) -> std::io::Result<()> {
    let size_kb = u32::try_from(std::fs::metadata(exe)?.len().div_ceil(1024)).unwrap_or(u32::MAX);
    for (name, value) in uninstall_values(exe, version, size_kb) {
        match value {
            RegValue::Str(s) => reg::write_string(key, name, &s)?,
            RegValue::Dword(d) => reg::write_dword(key, name, d)?,
        }
    }
    Ok(())
}

#[cfg(windows)]
pub fn write_uninstall_key(exe: &Path, version: &str) -> std::io::Result<()> {
    write_uninstall_key_at(UNINSTALL_KEY, exe, version)
}

/// Removes the uninstall entry under `key` (a missing key is not an error).
#[cfg(windows)]
pub fn remove_uninstall_key_at(key: &str) -> std::io::Result<()> {
    reg::delete_key_tree(key)
}

#[cfg(windows)]
pub fn remove_uninstall_key() -> std::io::Result<()> {
    remove_uninstall_key_at(UNINSTALL_KEY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn install_dir_is_under_programs() {
        let d = install_dir_in(Path::new(r"C:\Users\x\AppData\Local"));
        assert_eq!(d, Path::new(r"C:\Users\x\AppData\Local").join("Programs").join("DevicesStatusWidget"));
    }

    #[test]
    fn exe_from_command_cases() {
        assert_eq!(exe_from_command(r#""C:\a b\x.exe" --uninstall"#).as_deref(), Some(r"C:\a b\x.exe"));
        assert_eq!(exe_from_command(r"C:\x.exe --y").as_deref(), Some(r"C:\x.exe"));
        assert_eq!(exe_from_command(""), None);
    }

    #[test]
    fn is_installed_exe_cases() {
        let default = Path::new(r"C:\Users\x\AppData\Local\Programs\DevicesStatusWidget\devices-status-widget.exe");
        let other_case =
            Path::new(r"c:\users\X\appdata\local\programs\devicesstatuswidget\DEVICES-STATUS-WIDGET.EXE");
        assert!(is_installed_exe(other_case, default, None, None));
        assert!(is_installed_exe(
            Path::new(r"D:\tools\DSW.EXE"),
            default,
            None,
            Some(r#""D:\Tools\dsw.exe""#)
        ));
        assert!(is_installed_exe(
            Path::new(r"D:\tools\dsw.exe"),
            default,
            Some(r#""D:\Tools\dsw.exe" --uninstall"#),
            None
        ));
        let unrelated = Path::new(r"E:\other\x.exe");
        assert!(!is_installed_exe(
            unrelated,
            default,
            Some(r#""D:\Tools\dsw.exe" --uninstall"#),
            Some(r#""D:\Tools\dsw.exe""#)
        ));
    }

    #[test]
    fn version_newer_cases() {
        assert!(version_newer("0.10.0", "0.9.9"));
        assert!(!version_newer("0.2.3", "0.2.3"));
        assert!(version_newer("1.0", "0.9.9"));
        assert!(!version_newer("x.1", "0.1"));
        assert!(!version_newer("0.1", "x.1"));
    }

    #[test]
    fn uninstall_values_quote_paths() {
        let exe = Path::new(
            r"C:\Users\José O'Neil\AppData\Local\Programs\DevicesStatusWidget\devices-status-widget.exe",
        );
        let v = uninstall_values(exe, "0.2.3", 1234);
        let names: Vec<&str> = v.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names,
            [
                "DisplayName",
                "DisplayVersion",
                "Publisher",
                "DisplayIcon",
                "InstallLocation",
                "UninstallString",
                "QuietUninstallString",
                "NoModify",
                "NoRepair",
                "EstimatedSize"
            ]
        );
        let s = |n: &str| match &v.iter().find(|(k, _)| *k == n).unwrap().1 {
            RegValue::Str(s) => s.clone(),
            RegValue::Dword(d) => panic!("{n} is a dword {d}"),
        };
        let exe_s = exe.to_string_lossy().to_string();
        assert_eq!(s("DisplayName"), "Devices Status Widget");
        assert_eq!(s("DisplayVersion"), "0.2.3");
        assert_eq!(s("Publisher"), "Devices Status Widget");
        assert_eq!(s("DisplayIcon"), exe_s);
        assert_eq!(s("InstallLocation"), r"C:\Users\José O'Neil\AppData\Local\Programs\DevicesStatusWidget");
        assert_eq!(s("UninstallString"), format!("\"{exe_s}\" --uninstall"));
        assert_eq!(s("QuietUninstallString"), format!("\"{exe_s}\" --uninstall --quiet"));
        assert_eq!(v[7].1, RegValue::Dword(1));
        assert_eq!(v[8].1, RegValue::Dword(1));
        assert_eq!(v[9].1, RegValue::Dword(1234));
    }

    #[test]
    fn uninstall_values_strip_verbatim_prefix() {
        let v = uninstall_values(Path::new(r"\\?\C:\a\x.exe"), "1", 1);
        assert_eq!(v[3].1, RegValue::Str(r"C:\a\x.exe".into()));
        assert_eq!(v[4].1, RegValue::Str(r"C:\a".into()));
    }

    #[cfg(windows)]
    #[test]
    fn copy_exe_creates_folder_and_replaces() {
        let root = std::env::temp_dir().join(format!("dsw-inst-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let src = root.join("src.exe");
        let dst = root.join("sub").join("deeper").join(EXE_NAME);
        std::fs::write(&src, b"first").unwrap();
        copy_exe(&src, &dst).unwrap();
        let first = std::fs::read(&dst).unwrap();
        std::fs::write(&src, b"second version").unwrap();
        copy_exe(&src, &dst).unwrap();
        let second = std::fs::read(&dst).unwrap();
        let left_new = dst.with_file_name(format!("{EXE_NAME}.new")).exists();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(first, b"first");
        assert_eq!(second, b"second version");
        assert!(!left_new);
    }

    #[cfg(windows)]
    #[test]
    fn copy_exe_drops_the_mark_of_the_web() {
        let root = std::env::temp_dir().join(format!("dsw-inst-motw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let src = root.join("src.exe");
        let dst = root.join("out").join(EXE_NAME);
        std::fs::write(&src, b"exe").unwrap();
        let mark = |f: &Path| {
            let mut s = f.as_os_str().to_os_string();
            s.push(":Zone.Identifier");
            PathBuf::from(s)
        };
        std::fs::write(mark(&src), b"[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
        // Precondition: the plain copy carries the stream (so the test proves the removal).
        let plain = root.join("plain.exe");
        std::fs::copy(&src, &plain).unwrap();
        let carried = std::fs::read(mark(&plain)).is_ok();
        copy_exe(&src, &dst).unwrap();
        let on_dst = std::fs::read(mark(&dst));
        let content = std::fs::read(&dst).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(carried, "std::fs::copy no longer copies the stream: the test checks nothing");
        assert_eq!(content, b"exe");
        assert_eq!(on_dst.unwrap_err().kind(), std::io::ErrorKind::NotFound);
    }

    /// Removes only this test's own key (and the shared test root, only if it is left empty).
    #[cfg(windows)]
    struct KeyGuard(String);

    #[cfg(windows)]
    impl Drop for KeyGuard {
        fn drop(&mut self) {
            use windows::core::HSTRING;
            use windows::Win32::System::Registry::{RegDeleteKeyW, HKEY_CURRENT_USER};
            assert!(self.0.starts_with(r"Software\DevicesStatusWidgetTest\"));
            let _ = remove_uninstall_key_at(&self.0);
            // SAFETY: non-recursive; fails (ignored) while other tests still have keys under the root.
            let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, &HSTRING::from(r"Software\DevicesStatusWidgetTest")) };
        }
    }

    #[cfg(windows)]
    #[test]
    fn uninstall_key_roundtrip() {
        let key = format!(r"Software\DevicesStatusWidgetTest\Uninstall-{}", std::process::id());
        let _guard = KeyGuard(key.clone());
        let exe = std::env::current_exe().unwrap();
        write_uninstall_key_at(&key, &exe, "9.8.7").unwrap();
        assert_eq!(crate::reg::read_string(&key, "DisplayVersion").as_deref(), Some("9.8.7"));
        assert!(crate::reg::read_string(&key, "UninstallString").unwrap().ends_with("--uninstall"));
        assert!(crate::reg::key_exists(&key));
        remove_uninstall_key_at(&key).unwrap();
        assert!(!crate::reg::key_exists(&key));
        assert!(remove_uninstall_key_at(&key).is_ok());
    }
}
