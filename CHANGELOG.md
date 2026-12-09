# Changelog

All notable changes to this project are documented here. Versions follow [SemVer](https://semver.org/).

## [Unreleased]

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
