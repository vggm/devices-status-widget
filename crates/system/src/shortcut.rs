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
