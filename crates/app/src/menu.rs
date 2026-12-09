//! Menú contextual (lógica pura): mismas entradas y comportamiento que `contextMenuEvent`,
//! `_toggle_visible` y `_on_autostart` de `widget.py`.

pub const CMD_REFRESH: u32 = 1;
pub const CMD_AUTOSTART: u32 = 2;
pub const CMD_QUIT: u32 = 3;
/// Los dispositivos usan `CMD_DEVICE_BASE + índice` en la lista de entradas.
pub const CMD_DEVICE_BASE: u32 = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Separator,
    Item { cmd: u32, label: String, checked: bool, enabled: bool },
}

/// Lo que elige el usuario.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuChoice {
    /// Marcar (`on`) o desmarcar un dispositivo.
    Toggle { id: String, on: bool },
    Refresh,
    /// Nuevo estado deseado de "Arrancar con Windows".
    Autostart(bool),
    Quit,
}

/// `entries` = `(id, nombre)` como devuelve `menu_entries` de dsw-view.
pub fn build_menu(entries: &[(String, String)], visible: &[String], autostart: bool) -> Vec<MenuItem> {
    let item = |cmd, label: &str, checked, enabled| MenuItem::Item { cmd, label: label.to_string(), checked, enabled };
    let mut v = vec![MenuItem::Item { cmd: 0, label: "Mostrar".into(), checked: false, enabled: false }];
    for (i, (id, name)) in entries.iter().enumerate() {
        v.push(MenuItem::Item {
            cmd: CMD_DEVICE_BASE + i as u32,
            label: name.clone(),
            checked: visible.contains(id),
            enabled: true,
        });
    }
    v.push(MenuItem::Separator);
    v.push(item(CMD_REFRESH, "Actualizar ahora", false, true));
    v.push(item(CMD_AUTOSTART, "Arrancar con Windows", autostart, true));
    v.push(MenuItem::Separator);
    v.push(item(CMD_QUIT, "Salir", false, true));
    v
}

/// Traduce el comando devuelto por `TrackPopupMenu` (0 = se cerró sin elegir).
pub fn decode(cmd: u32, entries: &[(String, String)], visible: &[String], autostart: bool) -> Option<MenuChoice> {
    match cmd {
        CMD_REFRESH => Some(MenuChoice::Refresh),
        CMD_AUTOSTART => Some(MenuChoice::Autostart(!autostart)),
        CMD_QUIT => Some(MenuChoice::Quit),
        c if c >= CMD_DEVICE_BASE => {
            let (id, _) = entries.get((c - CMD_DEVICE_BASE) as usize)?;
            Some(MenuChoice::Toggle { id: id.clone(), on: !visible.contains(id) })
        }
        _ => None,
    }
}

/// En los menús de Win32 `&` marca un acelerador: se duplica para mostrarlo literal.
pub fn escape_label(s: &str) -> String {
    s.replace('&', "&&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<(String, String)> {
        vec![("a".into(), "Ratón A".into()), ("b".into(), "Casco & B".into())]
    }

    fn label(m: &MenuItem) -> &str {
        match m {
            MenuItem::Item { label, .. } => label,
            MenuItem::Separator => "-",
        }
    }

    #[test]
    fn estructura_igual_que_python() {
        let m = build_menu(&entries(), &["a".to_string()], true);
        let labels: Vec<&str> = m.iter().map(label).collect();
        assert_eq!(
            labels,
            ["Mostrar", "Ratón A", "Casco & B", "-", "Actualizar ahora", "Arrancar con Windows", "-", "Salir"]
        );
        assert!(matches!(&m[0], MenuItem::Item { enabled: false, .. }));
        assert!(matches!(&m[1], MenuItem::Item { checked: true, cmd: 100, .. }));
        assert!(matches!(&m[2], MenuItem::Item { checked: false, cmd: 101, .. }));
        assert!(matches!(&m[5], MenuItem::Item { checked: true, cmd: CMD_AUTOSTART, .. }));
    }

    #[test]
    fn decodifica() {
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
    }

    #[test]
    fn escapa_ampersand() {
        assert_eq!(escape_label("Casco & B"), "Casco && B");
    }
}
