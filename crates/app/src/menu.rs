//! Context menu (pure logic): the entries and behaviour of the original Python
//! `contextMenuEvent`, `_toggle_visible` and `_on_autostart`, plus the language submenu.
use dsw_core::i18n::{native_name, tr, Lang, Language, Text};

pub const CMD_REFRESH: u32 = 1;
pub const CMD_AUTOSTART: u32 = 2;
pub const CMD_QUIT: u32 = 3;
/// Language entries use `CMD_LANG_BASE + index` into `Language::ALL`.
pub const CMD_LANG_BASE: u32 = 10;
/// Devices use `CMD_DEVICE_BASE + index` into the entry list.
pub const CMD_DEVICE_BASE: u32 = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Separator,
    /// `radio`: when checked, drawn with a radio bullet instead of a check mark.
    Item { cmd: u32, label: String, checked: bool, enabled: bool, radio: bool },
    Submenu { label: String, items: Vec<MenuItem> },
}

/// What the user picks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuChoice {
    /// Check (`on`) or uncheck a device.
    Toggle { id: String, on: bool },
    Refresh,
    /// New desired state of "Start with Windows".
    Autostart(bool),
    /// New language setting.
    SetLanguage(Language),
    Quit,
}

/// Label of a language entry: "Automatic (system)" is translated, the others use their native name.
fn language_label(ui: Lang, language: Language) -> String {
    match language {
        Language::Auto => tr(ui, Text::MenuLanguageAuto).to_string(),
        Language::En => native_name(Lang::En).to_string(),
        Language::Es => native_name(Lang::Es).to_string(),
    }
}

/// `entries` = `(id, name)` as returned by `menu_entries` of dsw-view. `ui` is the effective UI
/// language; `current` is the language setting (radio-checked in the submenu).
pub fn build_menu(
    ui: Lang,
    entries: &[(String, String)],
    visible: &[String],
    autostart: bool,
    current: Language,
) -> Vec<MenuItem> {
    let item = |cmd, label: &str, checked, enabled| MenuItem::Item {
        cmd,
        label: label.to_string(),
        checked,
        enabled,
        radio: false,
    };
    let mut v = vec![item(0, tr(ui, Text::MenuShow), false, false)];
    for (i, (id, name)) in entries.iter().enumerate() {
        v.push(item(CMD_DEVICE_BASE + i as u32, name, visible.contains(id), true));
    }
    v.push(MenuItem::Separator);
    v.push(item(CMD_REFRESH, tr(ui, Text::MenuRefresh), false, true));
    v.push(item(CMD_AUTOSTART, tr(ui, Text::MenuStartWithWindows), autostart, true));
    let languages = Language::ALL
        .iter()
        .enumerate()
        .map(|(i, &l)| MenuItem::Item {
            cmd: CMD_LANG_BASE + i as u32,
            label: language_label(ui, l),
            checked: l == current,
            enabled: true,
            radio: true,
        })
        .collect();
    v.push(MenuItem::Submenu { label: tr(ui, Text::MenuLanguage).to_string(), items: languages });
    v.push(MenuItem::Separator);
    v.push(item(CMD_QUIT, tr(ui, Text::MenuQuit), false, true));
    v
}

/// Translates the command returned by `TrackPopupMenu` (0 = closed without choosing).
pub fn decode(cmd: u32, entries: &[(String, String)], visible: &[String], autostart: bool) -> Option<MenuChoice> {
    match cmd {
        CMD_REFRESH => Some(MenuChoice::Refresh),
        CMD_AUTOSTART => Some(MenuChoice::Autostart(!autostart)),
        CMD_QUIT => Some(MenuChoice::Quit),
        c if (CMD_LANG_BASE..CMD_LANG_BASE + Language::ALL.len() as u32).contains(&c) => {
            Some(MenuChoice::SetLanguage(Language::ALL[(c - CMD_LANG_BASE) as usize]))
        }
        c if c >= CMD_DEVICE_BASE => {
            let (id, _) = entries.get((c - CMD_DEVICE_BASE) as usize)?;
            Some(MenuChoice::Toggle { id: id.clone(), on: !visible.contains(id) })
        }
        _ => None,
    }
}

/// In Win32 menus `&` marks an accelerator: it is doubled to show it literally.
pub fn escape_label(s: &str) -> String {
    s.replace('&', "&&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<(String, String)> {
        vec![("a".into(), "Mouse A".into()), ("b".into(), "Headset & B".into())]
    }

    fn label(m: &MenuItem) -> &str {
        match m {
            MenuItem::Item { label, .. } | MenuItem::Submenu { label, .. } => label,
            MenuItem::Separator => "-",
        }
    }

    #[test]
    fn structure_matches_the_original() {
        let m = build_menu(Lang::En, &entries(), &["a".to_string()], true, Language::Auto);
        let labels: Vec<&str> = m.iter().map(label).collect();
        assert_eq!(
            labels,
            ["Show", "Mouse A", "Headset & B", "-", "Refresh now", "Start with Windows", "Language", "-", "Quit"]
        );
        assert!(matches!(&m[0], MenuItem::Item { enabled: false, .. }));
        assert!(matches!(&m[1], MenuItem::Item { checked: true, cmd: 100, .. }));
        assert!(matches!(&m[2], MenuItem::Item { checked: false, cmd: 101, .. }));
        assert!(matches!(&m[5], MenuItem::Item { checked: true, cmd: CMD_AUTOSTART, .. }));
    }

    #[test]
    fn texts_follow_the_ui_language() {
        let m = build_menu(Lang::Es, &entries(), &[], false, Language::Es);
        let labels: Vec<&str> = m.iter().map(label).collect();
        assert_eq!(labels[0], "Mostrar");
        assert_eq!(labels[4], "Actualizar ahora");
        assert_eq!(labels[5], "Arrancar con Windows");
        assert_eq!(labels[6], "Idioma");
        assert_eq!(labels[8], "Salir");
    }

    #[test]
    fn language_submenu_radio_checks_the_current_setting() {
        for current in Language::ALL {
            let m = build_menu(Lang::En, &entries(), &[], false, current);
            let MenuItem::Submenu { items, .. } = &m[6] else { panic!("expected a submenu") };
            let labels: Vec<&str> = items.iter().map(label).collect();
            assert_eq!(labels, ["Automatic (system)", "English", "Español"]);
            for (item, l) in items.iter().zip(Language::ALL) {
                assert!(matches!(item, MenuItem::Item { checked, radio: true, .. } if *checked == (l == current)));
            }
        }
        let m = build_menu(Lang::Es, &entries(), &[], false, Language::Auto);
        let MenuItem::Submenu { items, .. } = &m[6] else { panic!("expected a submenu") };
        assert_eq!(label(&items[0]), "Automático (sistema)");
    }

    #[test]
    fn decodes() {
        let e = entries();
        let vis = vec!["a".to_string()];
        assert_eq!(decode(100, &e, &vis, false), Some(MenuChoice::Toggle { id: "a".into(), on: false }));
        assert_eq!(decode(101, &e, &vis, false), Some(MenuChoice::Toggle { id: "b".into(), on: true }));
        assert_eq!(decode(102, &e, &vis, false), None);
        assert_eq!(decode(0, &e, &vis, false), None);
        assert_eq!(decode(CMD_REFRESH, &e, &vis, false), Some(MenuChoice::Refresh));
        assert_eq!(decode(CMD_AUTOSTART, &e, &vis, false), Some(MenuChoice::Autostart(true)));
        assert_eq!(decode(CMD_AUTOSTART, &e, &vis, true), Some(MenuChoice::Autostart(false)));
        assert_eq!(decode(CMD_QUIT, &e, &vis, false), Some(MenuChoice::Quit));
        assert_eq!(decode(CMD_LANG_BASE, &e, &vis, false), Some(MenuChoice::SetLanguage(Language::Auto)));
        assert_eq!(decode(CMD_LANG_BASE + 1, &e, &vis, false), Some(MenuChoice::SetLanguage(Language::En)));
        assert_eq!(decode(CMD_LANG_BASE + 2, &e, &vis, false), Some(MenuChoice::SetLanguage(Language::Es)));
        assert_eq!(decode(CMD_LANG_BASE + 3, &e, &vis, false), None);
    }

    #[test]
    fn escapes_ampersand() {
        assert_eq!(escape_label("Headset & B"), "Headset && B");
    }
}
