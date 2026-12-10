//! The Start-menu shortcut.
use std::path::{Path, PathBuf};

/// `<appdata>\Microsoft\Windows\Start Menu\Programs\Devices Status Widget.lnk`.
pub fn start_menu_shortcut_in(appdata: &Path) -> PathBuf {
    appdata
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Devices Status Widget.lnk")
}

/// The Start-menu shortcut of the current user (`APPDATA`).
pub fn start_menu_shortcut() -> PathBuf {
    start_menu_shortcut_in(&PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()))
}

#[cfg(windows)]
fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

/// Creates (or overwrites) the `.lnk` at `lnk` pointing at `target`, with the target's
/// folder as working directory. Initializes COM (apartment-threaded) on the calling thread.
#[cfg(windows)]
pub fn create_shortcut(lnk: &Path, target: &Path) -> std::io::Result<()> {
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    let to_io = |e: windows::core::Error| std::io::Error::other(e.to_string());
    // S_OK and S_FALSE (already initialized) are fine; RPC_E_CHANGED_MODE means the thread is
    // already in another apartment, which ShellLink also accepts. The result is ignored on
    // purpose and COM is not uninitialized: the thread keeps its apartment until it ends.
    // SAFETY: plain COM initialization on the calling thread.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if let Some(parent) = lnk.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let target_w = wide(target);
    let dir_w = wide(target.parent().unwrap_or_else(|| Path::new("")));
    let lnk_w = wide(lnk);
    // SAFETY: all wide strings are NUL-terminated and outlive the calls.
    unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(to_io)?;
        link.SetPath(PCWSTR(target_w.as_ptr())).map_err(to_io)?;
        link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr())).map_err(to_io)?;
        let file: IPersistFile = link.cast().map_err(to_io)?;
        file.Save(PCWSTR(lnk_w.as_ptr()), true).map_err(to_io)?;
    }
    Ok(())
}

/// Deletes the shortcut; a missing file is not an error.
#[cfg(windows)]
pub fn remove_shortcut(lnk: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(lnk) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn shortcut_create_and_remove() {
        let dir = std::env::temp_dir().join(format!("dsw-shortcut-test-{}", std::process::id()));
        let lnk = start_menu_shortcut_in(&dir);
        let target = std::env::current_exe().unwrap();
        create_shortcut(&lnk, &target).unwrap();
        assert!(lnk.exists());
        remove_shortcut(&lnk).unwrap();
        assert!(!lnk.exists());
        remove_shortcut(&lnk).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_path_in_start_menu() {
        let root = Path::new("C:\\Users\\a\\AppData\\Roaming");
        let expected = root
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Devices Status Widget.lnk");
        assert_eq!(start_menu_shortcut_in(root), expected);
    }
}
