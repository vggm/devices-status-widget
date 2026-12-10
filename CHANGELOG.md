# Changelog

All notable changes to this project are documented here. Versions follow [SemVer](https://semver.org/).

## [Unreleased]

## v0.2.3 — 2026-12-10

### Other
- accept standard changelog headings in release notes
- restructure readme and add install steps
- add architecture diagram

## [0.2.2] — 2026-12-10

### Added
- GPL-3.0 license, contributing guide and issue templates, ready for the public repository.

### Changed
- README rewritten for new users: screenshots, menu, files, uninstall and troubleshooting.

## [0.2.1] — 2026-12-10

### Fixed
- On a new PC (no config yet) the widget shows the devices it finds instead of two fixed ones;
  the list is saved once devices are picked from the menu.
- Logitech Bolt (C548) and the other LIGHTSPEED (C539, C53A, C53D, C53F, C541, C545, C54D) and
  Unifying (C532) receivers are now read; receivers are found with a single HID enumeration.
- The strip no longer covers the Widgets (weather) button, the Windows 10 Start button or other
  taskbar buttons: it reads where they are (UI Automation, every 5 s) and takes the first free spot.

## [0.2.0] — 2026-12-09

### Added
- English UI with an optional Spanish translation (menu → Language; follows the system language by default).
- Live Logitech battery events: plugging/unplugging the charger shows up within a second.
- Autostart through the `HKCU\…\Run` key (starts ~20 s earlier than the Startup folder).
- Migration from the previous "BateriaBarra" names (config, autostart).
- Project setup: README, architecture and Linux docs, CI and release workflows (both can also be started by hand).

### Changed
- Project renamed to **Devices Status Widget**; crates `dsw-*`, binary `devices-status-widget`.

## [0.1.0] — 2026-12-08

First Rust version (port of the Python prototype): capsules embedded in the Windows 11 taskbar for
HyperX Cloud Flight, Logitech HID++ receivers and Bluetooth devices.
