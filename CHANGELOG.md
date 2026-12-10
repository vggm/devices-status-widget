# Changelog

All notable changes to this project are documented here. Versions follow [SemVer](https://semver.org/).

## [Unreleased]

## v0.3.0 — 2026-12-10

### ✨ Features
- add setup and picker texts
- add data folder cleanup and delayed folder removal
- add the device picker model
- add install paths and uninstall entry logic
- create and remove the start menu shortcut
- find and stop a running widget
- copy the exe and write the uninstall entry
- add choose devices and uninstall to the menu
- add the device picker window
- decide how the exe starts
- install, update and uninstall from the exe
- add install step texts
- choose devices and uninstall from the widget
- keep the strip order when choosing devices

### 🐛 Fixes
- escape typographic quotes in the folder removal command
- never remove relative data folder paths
- keep the app building with the new menu choices
- picker window state aliasing, row ticks and close handling
- run the folder removal outside the install folder
- keep the saved devices, translate setup messages and restart the old widget on failure
- widget picker, auto list, uninstall and registration fixes
- report HyperX only when its dongle is present
- keep automatic mode on update, close error box before removal, drop legacy autostart on uninstall
- skip autostart migration when not registering, use the picker class constant
- remove the Mark of the Web from the installed exe
- clear the headset reading when its dongle is unplugged
- keep automatic mode only in update mode

### ♻️ Refactors
- move registry helpers to their own module
- move device readers out of the app module

### Other
- add self-installer design
- add self-installer implementation plan
- scaffold install modules in dsw-system
- scaffold self-installer modules in the app
- isolate the uninstall key test with its own key and a drop guard
- put the non-Windows reg stubs on separate lines
- document the built-in installer
- embed a common controls manifest
- cover a locked folder in remove_dirs
- single unconditional re-export in reg
- run ci on every work branch
- match architecture, README and menu docs to the installer
- say the installed exe registers only a missing Apps entry
- run ci on hotfix and release branches
- fix indentation in setup
- verify the readme against the installer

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
