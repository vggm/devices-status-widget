# Linux plan

Goal: the same capsules on Linux desktops. What carries over and what has to be written:

| Piece | Windows today | Linux |
|---|---|---|
| Readings, layout, palette, i18n | `dsw-core`, `dsw-view::layout` | reuse as is |
| HyperX / Logitech protocols | `dsw-hyperx`, `dsw-logitech` over the `HidApi` trait | reuse; `SystemHid` works through hidapi's hidraw backend (needs a udev rule granting the user access to the receivers) |
| Bluetooth battery | SetupAPI device properties | BlueZ `org.bluez.Battery1` over D-Bus, or UPower (`org.freedesktop.UPower`) which also covers some HID++ devices |
| Drawing | Direct2D/DirectWrite into a layered window | tiny-skia/cosmic-text, or the panel's own widgets |
| Showing it | child window of the taskbar | there is no common taskbar to embed into: a StatusNotifierItem (tray) icon per device or one composite icon works on KDE and most panels; GNOME needs a Shell extension (JS) talking to a small daemon |
| Autostart | HKCU Run | `~/.config/autostart/devices-status-widget.desktop` |
| Config / log | `%APPDATA%` / `%LOCALAPPDATA%` | `$XDG_CONFIG_HOME` / `$XDG_STATE_HOME` |
| OS language | `GetUserDefaultUILanguage` | `LANG` / `LC_MESSAGES` (`dsw_core::i18n::lang_from_locale`) |

Suggested order:
1. Split the app into a platform-independent "engine" (readers, merge, state) and a Windows front
   end, so a Linux front end can reuse the engine.
2. Linux readers: hidraw via hidapi (udev rule in `packaging/linux/`), BlueZ battery via `zbus`.
3. A tray front end (StatusNotifierItem via `ksni`) rendering the capsules as icons with tiny-skia.
4. Optional GNOME Shell extension.
