//! System part of Devices Status Widget: Bluetooth (battery), configuration, autostart.
pub mod autostart;
pub mod bluetooth;
pub mod cleanup;
pub mod config;
pub mod install;
pub mod reg;
pub mod shortcut;

/// The OS UI language (Windows: `GetUserDefaultUILanguage`), used to resolve `Language::Auto`.
#[cfg(windows)]
pub fn os_lang() -> dsw_core::i18n::Lang {
    use windows::Win32::Globalization::GetUserDefaultUILanguage;
    // SAFETY: no arguments, no pointers; returns the LANGID.
    let langid = unsafe { GetUserDefaultUILanguage() };
    dsw_core::i18n::lang_from_langid(langid)
}

/// Non-Windows builds have no OS language lookup: English.
#[cfg(not(windows))]
pub fn os_lang() -> dsw_core::i18n::Lang {
    dsw_core::i18n::Lang::En
}
