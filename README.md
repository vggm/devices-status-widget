# Devices Status Widget

[![CI](https://github.com/vggm/devices-status-widget/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/vggm/devices-status-widget/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/vggm/devices-status-widget)](https://github.com/vggm/devices-status-widget/releases/latest)
[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)

A tiny widget that lives inside the Windows 11 taskbar and shows the battery level of your
wireless peripherals as small capsules (headset, mouse, gamepad), so you never have to open
another app to know whether something needs charging.

<p>
  <img src="docs/screenshot-dark.png" alt="The widget on a dark taskbar: a mouse at 74 % and a headset at 78 %">
  &nbsp;&nbsp;
  <img src="docs/screenshot-light.png" alt="The widget on a light taskbar: a mouse at 74 % and a headset at 77 %">
</p>

## Features

- **Inside the taskbar**, not floating over it: it hides with the taskbar in full-screen apps,
  follows it when Explorer restarts and keeps clear of the taskbar's own buttons (Widgets, Start,
  app icons).
- **At a glance**: neutral when fine, amber at 15–30 %, red below 15 %, animated stripes and a
  bolt while charging, "—" when a device is off. Hover a capsule for details.
- **Live**: charging changes on Logitech devices show up within a second.
- **Light and dark taskbars**, crisp at any display scale.
- **English or Spanish** UI (follows the system language, or pick one in the menu).
- **Small and private**: one ~550 kB executable, no installer or runtime, no network access, no
  telemetry. Devices are only ever read, never configured.

## Supported devices

| Device | How it's read |
|---|---|
| Any Bluetooth device that reports its battery to Windows (controllers, earbuds, mice…) | Windows device properties |
| Logitech mice and keyboards on a LIGHTSPEED, Bolt or Unifying receiver | HID++ 2.0 battery features, plus live battery events |
| HyperX Cloud Flight Wireless | Vendor HID report (battery voltage → percentage) |

A Bluetooth device works if Windows shows its battery under *Settings → Bluetooth & devices*.
Other wireless headsets use their own protocols and are not supported yet: see
[CONTRIBUTING.md](CONTRIBUTING.md) to request or add one.

## Install

Requires Windows 11 (x64).

1. Download `devices-status-widget.exe` from the [latest release](https://github.com/vggm/devices-status-widget/releases/latest)
   (a `.sha256` checksum is published next to it).
2. Put it in a permanent folder, e.g. `%LOCALAPPDATA%\Programs\DevicesStatusWidget\`.
   "Start with Windows" points at the exe, so don't run it from Downloads.
3. Run it. The executable is not signed yet, so SmartScreen warns the first time:
   *More info → Run anyway*.

On first run it shows every device it finds. **Right-click** the capsules to:

- choose which devices to show (your choice is remembered, including devices that are off),
- refresh now,
- turn on **Start with Windows**,
- change the language, or quit.

To update, quit the widget from its menu and replace the exe.

## Files

| What | Where |
|---|---|
| Settings | `%APPDATA%\DevicesStatusWidget\config.json` |
| Log (rotated, small) | `%LOCALAPPDATA%\DevicesStatusWidget\widget.log` |
| Start with Windows | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `DevicesStatusWidget` |

**Uninstall:** turn off *Start with Windows* in the menu, quit, then delete the exe and the two
`DevicesStatusWidget` folders above.

## Troubleshooting

- **A device is missing:** right-click and check it in the menu; it only appears there once it
  has been detected. Bluetooth devices need to be paired and to report their battery to Windows;
  Logitech devices need to be on their receiver (not on a cable or Bluetooth).
- **"—" on a device:** it is off, asleep or out of range. Logitech devices can take a minute to
  report after waking up.
- **Something else:** the log (see [Files](#files)) records every read and error; please attach
  the relevant lines when [opening an issue](https://github.com/vggm/devices-status-widget/issues).

## Building from source

The workspace cross-compiles to Windows from a Docker image, so only Docker is needed:

```powershell
.\scripts\dev.ps1 image      # once: build the dsw-build image
.\scripts\dev.ps1 test       # platform-independent tests (Linux)
.\scripts\dev.ps1 checkwin   # clippy for the Windows target
.\scripts\dev.ps1 wintest    # Windows tests, run on this PC (some read real hardware)
.\scripts\dev.ps1 build      # dist\devices-status-widget.exe
```

With a native Rust toolchain on Windows, `cargo build --release -p devices-status-widget` works
too (that's what CI does).

- [docs/architecture.md](docs/architecture.md): how it works, crate by crate.
- [docs/linux.md](docs/linux.md): the plan for a Linux version.
- [CHANGELOG.md](CHANGELOG.md): what changed in each release.

## Contributing

Bug reports, device requests and pull requests are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Devices Status Widget is free software, released under the
[GNU General Public License v3.0 only](LICENSE).
