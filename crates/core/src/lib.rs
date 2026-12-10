//! Shared types: battery readings, the HID interface the readers use, and UI translations.
use std::time::SystemTime;

/// Which icon a capsule shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Mouse,
    Headset,
    Gamepad,
    Other,
}

/// Visual level: <15 red, 15–30 amber, otherwise neutral; no percentage = off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Ok,
    Mid,
    Low,
    Off,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    /// Stable id, stored in the user's config (do not change existing ids).
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub percent: Option<u8>,
    pub charging: bool,
    pub connected: bool,
    pub read_at: SystemTime,
}

impl Reading {
    /// An "off / disconnected" reading stamped with the current time.
    pub fn off(id: impl Into<String>, name: impl Into<String>, kind: Kind) -> Reading {
        Reading {
            id: id.into(),
            name: name.into(),
            kind,
            percent: None,
            charging: false,
            connected: false,
            read_at: SystemTime::now(),
        }
    }
}

pub fn tier(percent: Option<u8>) -> Tier {
    match percent {
        None => Tier::Off,
        Some(p) if p < 15 => Tier::Low,
        Some(p) if p <= 30 => Tier::Mid,
        Some(_) => Tier::Ok,
    }
}

pub mod hid {
    //! Minimal interface over hidapi, so the protocols can be tested with fake devices.
    use std::io;

    /// One HID collection as hidapi enumerates it (on Windows, one per top-level collection).
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct HidInfo {
        pub path: String,
        pub vendor_id: u16,
        pub product_id: u16,
        pub usage_page: u16,
        pub usage: u16,
        pub interface_number: i32,
    }

    pub trait HidDevice: Send {
        /// Same as hid_write: the first byte is the report id.
        fn write(&mut self, data: &[u8]) -> io::Result<usize>;
        /// Same as hid_read_timeout: 0 bytes = nothing arrived within `timeout_ms`.
        fn read_timeout(&mut self, buf: &mut [u8], timeout_ms: i32) -> io::Result<usize>;
    }

    pub trait HidApi: Send + Sync {
        fn enumerate(&self, vendor_id: u16, product_id: u16) -> Vec<HidInfo>;
        fn open(&self, path: &str) -> io::Result<Box<dyn HidDevice>>;

        /// Like `open`, for a handle kept open indefinitely (the Logitech event listener).
        /// Implementations that make `enumerate` wait for open devices (see `SystemHid`) must not
        /// count these, or every enumeration would stall. Default: same as `open`.
        fn open_untracked(&self, path: &str) -> io::Result<Box<dyn HidDevice>> {
            self.open(path)
        }
    }
}

pub mod i18n {
    //! User-facing texts. English is the default; Spanish is available. The language setting
    //! is stored in the config as "auto" | "en" | "es"; "auto" follows the OS UI language.

    /// The user's choice, as stored in the config.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
    pub enum Language {
        #[default]
        Auto,
        En,
        Es,
    }

    /// A concrete language to render texts in.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Lang {
        En,
        Es,
    }

    impl Language {
        pub const ALL: [Language; 3] = [Language::Auto, Language::En, Language::Es];

        pub fn code(self) -> &'static str {
            match self {
                Language::Auto => "auto",
                Language::En => "en",
                Language::Es => "es",
            }
        }

        /// Unknown codes are `None` (callers fall back to `Auto`).
        pub fn from_code(code: &str) -> Option<Language> {
            match code.trim().to_ascii_lowercase().as_str() {
                "auto" => Some(Language::Auto),
                "en" => Some(Language::En),
                "es" => Some(Language::Es),
                _ => None,
            }
        }

        /// `os_lang` is the OS UI language (only consulted for `Auto`).
        pub fn resolve(self, os_lang: Lang) -> Lang {
            match self {
                Language::Auto => os_lang,
                Language::En => Lang::En,
                Language::Es => Lang::Es,
            }
        }
    }

    /// Maps a Windows LANGID (or any id whose low 10 bits are the primary language) to a Lang:
    /// Spanish (LANG_SPANISH = 0x0A) → Es, everything else → En.
    pub fn lang_from_langid(langid: u16) -> Lang {
        if langid & 0x3FF == 0x0A {
            Lang::Es
        } else {
            Lang::En
        }
    }

    /// Maps a POSIX locale such as "es_ES.UTF-8" (for a future Linux port) to a Lang.
    pub fn lang_from_locale(locale: &str) -> Lang {
        if locale.trim().to_ascii_lowercase().starts_with("es") {
            Lang::Es
        } else {
            Lang::En
        }
    }

    /// Every fixed user-facing string.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Text {
        /// Disabled title of the device list in the context menu.
        MenuShow,
        MenuRefresh,
        MenuStartWithWindows,
        /// Submenu title.
        MenuLanguage,
        /// "Automatic (system language)" entry of the language submenu.
        MenuLanguageAuto,
        MenuQuit,
        /// Tooltip second line for a device that is off.
        OffOrDisconnected,
        Charging,
        NotCharging,
        /// Tooltip line of a device that is charging and does not report its level.
        ChargingNoLevel,
        /// Context-menu entry that reopens the device picker.
        MenuChooseDevices,
        MenuUninstall,
        PickerTitleSetup,
        PickerTitleChoose,
        PickerHeading,
        PickerHint,
        /// Shown when no device has been read yet.
        PickerEmpty,
        PickerColumnDevice,
        PickerColumnBattery,
        /// Battery cell of a device that is off.
        PickerOff,
        /// Battery cell of a device that is charging and does not report its level.
        PickerCharging,
        ButtonInstall,
        ButtonUpdate,
        ButtonSave,
        ButtonCancel,
        UninstallConfirm,
        InstallError,
        InstallWarning,
        UninstallError,
        StopWidgetFailed,
        /// Name of the "Settings > Apps" entry, in a list of failed install steps.
        AppsEntry,
        /// Name of the Start-menu shortcut, in a list of failed install steps.
        StartMenuShortcut,
        /// Name of the widget's start, in a list of failed install steps.
        StartWidgetStep,
    }

    pub fn tr(lang: Lang, text: Text) -> &'static str {
        use Text::*;
        match (lang, text) {
            (Lang::En, MenuShow) => "Show",
            (Lang::Es, MenuShow) => "Mostrar",
            (Lang::En, MenuRefresh) => "Refresh now",
            (Lang::Es, MenuRefresh) => "Actualizar ahora",
            (Lang::En, MenuStartWithWindows) => "Start with Windows",
            (Lang::Es, MenuStartWithWindows) => "Arrancar con Windows",
            (Lang::En, MenuLanguage) => "Language",
            (Lang::Es, MenuLanguage) => "Idioma",
            (Lang::En, MenuLanguageAuto) => "Automatic (system)",
            (Lang::Es, MenuLanguageAuto) => "Automático (sistema)",
            (Lang::En, MenuQuit) => "Quit",
            (Lang::Es, MenuQuit) => "Salir",
            (Lang::En, OffOrDisconnected) => "Off or disconnected",
            (Lang::Es, OffOrDisconnected) => "Apagado o desconectado",
            (Lang::En, Charging) => "charging",
            (Lang::Es, Charging) => "cargando",
            (Lang::En, NotCharging) => "not charging",
            (Lang::Es, NotCharging) => "sin cargar",
            (Lang::En, ChargingNoLevel) => "Charging (level shown when unplugged)",
            (Lang::Es, ChargingNoLevel) => "Cargando (el nivel se ve al desenchufar)",
            (Lang::En, MenuChooseDevices) => "Choose devices…",
            (Lang::Es, MenuChooseDevices) => "Elegir dispositivos…",
            (Lang::En, MenuUninstall) => "Uninstall…",
            (Lang::Es, MenuUninstall) => "Desinstalar…",
            (Lang::En, PickerTitleSetup) => "Devices Status Widget — Setup",
            (Lang::Es, PickerTitleSetup) => "Devices Status Widget — Instalación",
            (Lang::En, PickerTitleChoose) => "Devices Status Widget — Devices",
            (Lang::Es, PickerTitleChoose) => "Devices Status Widget — Dispositivos",
            (Lang::En, PickerHeading) => "Choose the devices to show in the taskbar",
            (Lang::Es, PickerHeading) => "Elige los dispositivos que verás en la barra de tareas",
            (Lang::En, PickerHint) => {
                "Don't see a device? Connect it or turn it on: it appears here within a few seconds."
            }
            (Lang::Es, PickerHint) => {
                "¿No ves un dispositivo? Conéctalo o enciéndelo: aparecerá aquí en unos segundos."
            }
            (Lang::En, PickerEmpty) => {
                "No devices found yet. Connect or turn on the devices you want to see: they appear here within a few seconds."
            }
            (Lang::Es, PickerEmpty) => {
                "Aún no hay dispositivos. Conecta o enciende los que quieras ver: aparecerán aquí en unos segundos."
            }
            (Lang::En, PickerColumnDevice) => "Device",
            (Lang::Es, PickerColumnDevice) => "Dispositivo",
            (Lang::En, PickerColumnBattery) => "Battery",
            (Lang::Es, PickerColumnBattery) => "Batería",
            (Lang::En, PickerOff) => "off",
            (Lang::Es, PickerOff) => "apagado",
            (Lang::En, PickerCharging) => "charging",
            (Lang::Es, PickerCharging) => "cargando",
            (Lang::En, ButtonInstall) => "Install",
            (Lang::Es, ButtonInstall) => "Instalar",
            (Lang::En, ButtonUpdate) => "Update",
            (Lang::Es, ButtonUpdate) => "Actualizar",
            (Lang::En, ButtonSave) => "Save",
            (Lang::Es, ButtonSave) => "Guardar",
            (Lang::En, ButtonCancel) => "Cancel",
            (Lang::Es, ButtonCancel) => "Cancelar",
            (Lang::En, UninstallConfirm) => "Remove Devices Status Widget and its settings?",
            (Lang::Es, UninstallConfirm) => "¿Quitar Devices Status Widget y su configuración?",
            (Lang::En, InstallError) => "Could not install:",
            (Lang::Es, InstallError) => "No se pudo instalar:",
            (Lang::En, InstallWarning) => "Installed, but some steps failed:",
            (Lang::Es, InstallWarning) => "Instalado, pero algunos pasos fallaron:",
            (Lang::En, UninstallError) => "Could not remove everything:",
            (Lang::Es, UninstallError) => "No se pudo quitar todo:",
            (Lang::En, StopWidgetFailed) => "The running widget could not be closed.",
            (Lang::Es, StopWidgetFailed) => "No se pudo cerrar el widget que está en marcha.",
            (Lang::En, AppsEntry) => "Entry in Settings \u{2192} Apps",
            (Lang::Es, AppsEntry) => "Entrada en Configuración \u{2192} Aplicaciones",
            (Lang::En, StartMenuShortcut) => "Start menu shortcut",
            (Lang::Es, StartMenuShortcut) => "Acceso directo del menú Inicio",
            (Lang::En, StartWidgetStep) => "Starting the widget",
            (Lang::Es, StartWidgetStep) => "Arranque del widget",
        }
    }

    /// Warning shown when the installed version is newer than the running one.
    pub fn newer_installed(lang: Lang, installed: &str) -> String {
        match lang {
            Lang::En => format!(
                "A newer version, {installed}, is installed. Continuing replaces it with this one."
            ),
            Lang::Es => format!(
                "Hay instalada una versión más nueva, la {installed}. Si continúas, se sustituirá por esta."
            ),
        }
    }

    /// Name of a language in its own language, for the language submenu.
    pub fn native_name(lang: Lang) -> &'static str {
        match lang {
            Lang::En => "English",
            Lang::Es => "Español",
        }
    }

    /// Tooltip line "Read N s ago".
    pub fn read_ago(lang: Lang, secs: u64) -> String {
        match lang {
            Lang::En => format!("Read {secs} s ago"),
            Lang::Es => format!("Leído hace {secs} s"),
        }
    }

    /// Tooltip line "NN % · charging".
    pub fn percent_line(lang: Lang, percent: u8, charging: bool) -> String {
        let state = tr(lang, if charging { Text::Charging } else { Text::NotCharging });
        format!("{percent} % · {state}")
    }
}

#[cfg(test)]
mod tests {
    use super::i18n::*;
    use super::*;

    #[test]
    fn tiers() {
        assert_eq!(tier(None), Tier::Off);
        assert_eq!(tier(Some(0)), Tier::Low);
        assert_eq!(tier(Some(14)), Tier::Low);
        assert_eq!(tier(Some(15)), Tier::Mid);
        assert_eq!(tier(Some(30)), Tier::Mid);
        assert_eq!(tier(Some(31)), Tier::Ok);
        assert_eq!(tier(Some(100)), Tier::Ok);
    }

    #[test]
    fn language_codes_round_trip() {
        for l in Language::ALL {
            assert_eq!(Language::from_code(l.code()), Some(l));
        }
        assert_eq!(Language::from_code(" ES "), Some(Language::Es));
        assert_eq!(Language::from_code("fr"), None);
        assert_eq!(Language::default(), Language::Auto);
    }

    #[test]
    fn resolve_and_os_detection() {
        assert_eq!(Language::Auto.resolve(Lang::Es), Lang::Es);
        assert_eq!(Language::En.resolve(Lang::Es), Lang::En);
        assert_eq!(Language::Es.resolve(Lang::En), Lang::Es);
        assert_eq!(lang_from_langid(0x0C0A), Lang::Es); // es-ES
        assert_eq!(lang_from_langid(0x080A), Lang::Es); // es-MX
        assert_eq!(lang_from_langid(0x0409), Lang::En); // en-US
        assert_eq!(lang_from_langid(0x040C), Lang::En); // fr-FR
        assert_eq!(lang_from_locale("es_ES.UTF-8"), Lang::Es);
        assert_eq!(lang_from_locale("en_GB.UTF-8"), Lang::En);
    }

    #[test]
    fn texts() {
        assert_eq!(tr(Lang::En, Text::MenuQuit), "Quit");
        assert_eq!(tr(Lang::Es, Text::MenuQuit), "Salir");
        assert_eq!(read_ago(Lang::En, 5), "Read 5 s ago");
        assert_eq!(read_ago(Lang::Es, 5), "Leído hace 5 s");
        assert_eq!(percent_line(Lang::En, 80, true), "80 % · charging");
        assert_eq!(percent_line(Lang::Es, 80, false), "80 % · sin cargar");
    }

    #[test]
    fn new_texts_exist_in_both_languages() {
        use Text::*;
        let all = [
            MenuChooseDevices,
            MenuUninstall,
            PickerTitleSetup,
            PickerTitleChoose,
            PickerHeading,
            PickerHint,
            PickerEmpty,
            PickerColumnDevice,
            PickerColumnBattery,
            PickerOff,
            PickerCharging,
            ChargingNoLevel,
            ButtonInstall,
            ButtonUpdate,
            ButtonSave,
            ButtonCancel,
            UninstallConfirm,
            InstallError,
            InstallWarning,
            UninstallError,
            StopWidgetFailed,
            AppsEntry,
            StartMenuShortcut,
            StartWidgetStep,
        ];
        for t in all {
            let en = tr(Lang::En, t);
            let es = tr(Lang::Es, t);
            assert!(!en.is_empty() && !es.is_empty(), "{t:?} empty");
            assert_ne!(en, es, "{t:?} same in both languages");
        }
    }

    #[test]
    fn newer_installed_formats_version() {
        assert_eq!(
            newer_installed(Lang::En, "0.4.0"),
            "A newer version, 0.4.0, is installed. Continuing replaces it with this one."
        );
        assert_eq!(
            newer_installed(Lang::Es, "0.4.0"),
            "Hay instalada una versión más nueva, la 0.4.0. Si continúas, se sustituirá por esta."
        );
    }
}
