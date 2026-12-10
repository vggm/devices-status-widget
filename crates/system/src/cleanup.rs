//! Removing the widget's data folders, and its install folder after the process exits.
use std::path::{Path, PathBuf};

/// The data folders removed on uninstall (roaming, local, and the legacy BateriaBarra one).
pub fn data_dirs_in(appdata: &Path, local_appdata: &Path) -> Vec<PathBuf> {
    // A folder whose root is not absolute (unset or empty variable) is left out, so nothing
    // is ever removed relative to the current directory.
    vec![
        appdata.join("DevicesStatusWidget"),
        local_appdata.join("DevicesStatusWidget"),
        appdata.join("BateriaBarra"),
    ]
    .into_iter()
    .filter(|p| p.is_absolute())
    .collect()
}

/// The data folders of the current user (`APPDATA`, `LOCALAPPDATA`).
pub fn data_dirs() -> Vec<PathBuf> {
    let appdata = PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default());
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default());
    data_dirs_in(&appdata, &local)
}

/// Removes each folder; missing ones are fine. Returns one message per folder that exists
/// and could not be removed, and keeps going after a failure.
pub fn remove_dirs(dirs: &[PathBuf]) -> Vec<String> {
    let mut failures = Vec::new();
    for dir in dirs {
        if !dir.is_absolute() {
            failures.push(format!("{}: not an absolute path, skipped", dir.display()));
            continue;
        }
        if !dir.exists() {
            continue;
        }
        if let Err(e) = std::fs::remove_dir_all(dir) {
            failures.push(format!("{}: {e}", dir.display()));
        }
    }
    failures
}

/// The command that waits for process `pid` to exit and then deletes `dir`.
pub fn removal_command(dir: &Path, pid: u32) -> (String, Vec<String>) {
    // PowerShell treats the ASCII quote and the typographic ones (U+2018..U+201B) as
    // single-quote delimiters inside '...': double each with itself.
    let mut quoted = String::new();
    for c in dir.display().to_string().chars() {
        quoted.push(c);
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            quoted.push(c);
        }
    }
    let script = format!(
        "Wait-Process -Id {pid} -Timeout 30 -ErrorAction SilentlyContinue; \
         Remove-Item -LiteralPath '{quoted}' -Recurse -Force -ErrorAction SilentlyContinue"
    );
    (
        "powershell.exe".to_string(),
        ["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command"]
            .iter()
            .map(|s| s.to_string())
            .chain(std::iter::once(script))
            .collect(),
    )
}

/// Spawns the removal command without a console window and without waiting for it.
#[cfg(windows)]
pub fn schedule_dir_removal(dir: &Path, pid: u32) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let (program, args) = removal_command(dir, pid);
    std::process::Command::new(program)
        .args(args)
        // Not the caller's working folder: a folder in use cannot be removed.
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abs(name: &str) -> PathBuf {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        Path::new(root).join(name)
    }

    #[test]
    fn data_dirs_are_the_three_folders() {
        let (r, l) = (abs("r"), abs("l"));
        let d = data_dirs_in(&r, &l);
        assert_eq!(
            d,
            vec![
                r.join("DevicesStatusWidget"),
                l.join("DevicesStatusWidget"),
                r.join("BateriaBarra"),
            ]
        );
    }

    #[test]
    fn data_dirs_in_leaves_out_relative_roots() {
        assert!(data_dirs_in(Path::new(""), Path::new("")).is_empty());
        let l = abs("l");
        assert_eq!(
            data_dirs_in(Path::new(""), &l),
            vec![l.join("DevicesStatusWidget")]
        );
    }

    #[test]
    fn remove_dirs_refuses_relative_paths() {
        let rel = PathBuf::from(format!("dsw-rel-test-{}", std::process::id()));
        std::fs::create_dir_all(&rel).unwrap();
        let msgs = remove_dirs(std::slice::from_ref(&rel));
        assert_eq!(msgs.len(), 1, "{msgs:?}");
        assert!(rel.exists());
        std::fs::remove_dir_all(&rel).unwrap();
    }

    #[test]
    fn removal_command_escapes_quotes() {
        let dir = Path::new("C:\\Users\\José O'Neil\\AppData\\Local\\Programs\\DevicesStatusWidget");
        let (prog, args) = removal_command(dir, 4242);
        assert_eq!(prog, "powershell.exe");
        assert_eq!(
            &args[..5],
            ["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command"]
        );
        assert_eq!(
            args[5],
            "Wait-Process -Id 4242 -Timeout 30 -ErrorAction SilentlyContinue; Remove-Item -LiteralPath 'C:\\Users\\José O''Neil\\AppData\\Local\\Programs\\DevicesStatusWidget' -Recurse -Force -ErrorAction SilentlyContinue"
        );
        assert_eq!(args.len(), 6);
    }

    #[test]
    fn removal_command_escapes_typographic_quotes() {
        let dir = Path::new("C:\\Users\\O\u{2019}Neil\\X\u{2018}\u{201A}\u{201B}");
        let (_, args) = removal_command(dir, 7);
        assert_eq!(
            args[5],
            "Wait-Process -Id 7 -Timeout 30 -ErrorAction SilentlyContinue; Remove-Item -LiteralPath 'C:\\Users\\O\u{2019}\u{2019}Neil\\X\u{2018}\u{2018}\u{201A}\u{201A}\u{201B}\u{201B}' -Recurse -Force -ErrorAction SilentlyContinue"
        );
    }

    #[test]
    fn remove_dirs_skips_missing_and_reports_failures() {
        let base = std::env::temp_dir().join(format!("dsw-cleanup-test-{}", std::process::id()));
        let existing = base.join("exists");
        std::fs::create_dir_all(&existing).unwrap();
        std::fs::write(existing.join("f.txt"), "x").unwrap();
        let missing = base.join("missing");
        let msgs = remove_dirs(&[existing.clone(), missing]);
        assert!(msgs.is_empty(), "{msgs:?}");
        assert!(!existing.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A folder with a file held open without delete sharing is reported (once), and the folders
    /// after it are still removed.
    #[cfg(windows)]
    #[test]
    fn remove_dirs_reports_a_locked_folder_and_continues() {
        use std::os::windows::fs::OpenOptionsExt;
        let base = std::env::temp_dir().join(format!("dsw-cleanup-locked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let a = base.join("a");
        let b = base.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("f.txt"), "x").unwrap();
        let held = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(0)
            .open(a.join("locked.txt"))
            .unwrap();
        let msgs = remove_dirs(&[a.clone(), b.clone()]);
        let a_exists = a.exists();
        let b_exists = b.exists();
        drop(held);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(msgs.len(), 1, "{msgs:?}");
        assert!(msgs[0].starts_with(&a.display().to_string()), "{msgs:?}");
        assert!(a_exists);
        assert!(!b_exists);
    }
}
