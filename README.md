# Devices Status Widget

[![CI](https://github.com/vggm/devices-status-widget/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/vggm/devices-status-widget/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/vggm/devices-status-widget)](https://github.com/vggm/devices-status-widget/releases/latest)
[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)

The battery level of your wireless mouse, headset and gamepad, shown as small capsules inside the
Windows 11 taskbar.

<p>
  <img src="docs/screenshot-dark.png" alt="The widget on a dark taskbar: a mouse at 74 % and a headset at 78 %">
  &nbsp;&nbsp;
  <img src="docs/screenshot-light.png" alt="The widget on a light taskbar: a mouse at 74 % and a headset at 77 %">
</p>

![Architecture](docs/architecture.svg)

## What it does

- Shows one capsule per device: an icon and the battery percentage.
- Colours at a glance: neutral when fine, amber at 15–30 %, red below 15 %; animated stripes and
  a bolt while charging; "—" when the device is off.
- Lives **inside** the taskbar: it hides with it in full-screen apps, follows it when Explorer
  restarts and keeps clear of the taskbar's own buttons (Widgets, Start, app icons).
- Works on light and dark taskbars, at any display scale, in English or Spanish.
- Only reads devices: it never changes a setting, has no network access and no telemetry.

| Device | How it is read |
|---|---|
| Any Bluetooth device whose battery Windows shows (pads, earbuds, mice…) | Windows device properties |
| Logitech mice and keyboards on a LIGHTSPEED, Bolt or Unifying receiver | HID++ 2.0, plus live battery events |
| HyperX Cloud Flight Wireless | Vendor HID report |

## How it works

- Reader threads poll the devices: Bluetooth and Logitech every 60 s (Logitech also pushes
  charging changes live), the HyperX headset every 5 s.
- The widget is a child window of the taskbar, so Windows hides and moves it with the taskbar.
- Every 5 s it reads where the taskbar's buttons are (UI Automation) and takes the first free spot.
- The capsules are drawn with Direct2D at the taskbar's scale and follow its light or dark theme.

Details, crate by crate: [docs/architecture.md](docs/architecture.md).

## Tech stack

| Layer | Technology | Why |
|---|---|---|
| Language | Rust | One small executable with no runtime to install |
| Windows integration | Win32 via `windows-rs` | Taskbar embedding, registry, SetupAPI, UI Automation |
| Drawing | Direct2D and DirectWrite | Crisp capsules at any display scale |
| Device access | `hidapi` | Talks to the Logitech receivers and the HyperX dongle |
| Build | Docker image cross-compiling with MinGW, GitHub Actions | Builds with nothing but Docker on the host; releases are built from tags |

## Status

| | |
|---|---|
| Version | [Latest release](https://github.com/vggm/devices-status-widget/releases/latest), see the [CHANGELOG](CHANGELOG.md) |
| Platform | Windows 11, x64 |
| Signing | Not signed yet: SmartScreen warns on first run |
| Linux | Planned: [docs/linux.md](docs/linux.md) |

## Getting started

### Install

**With PowerShell** (downloads the latest release, checks its checksum and starts it):

```powershell
$ProgressPreference = 'SilentlyContinue'
$dir  = "$env:LOCALAPPDATA\Programs\DevicesStatusWidget"
$exe  = "$dir\devices-status-widget.exe"
$base = 'https://github.com/vggm/devices-status-widget/releases/latest/download'
New-Item -ItemType Directory -Force $dir | Out-Null
Invoke-WebRequest "$base/devices-status-widget.exe" -OutFile $exe
Invoke-WebRequest "$base/devices-status-widget.exe.sha256" -OutFile "$exe.sha256"
$sum = (Get-Content "$exe.sha256").Split(' ')[0]
if ((Get-FileHash $exe).Hash -ne $sum) { Remove-Item $exe; throw 'Checksum mismatch' }
Start-Process $exe
```

**By hand:**

1. Download `devices-status-widget.exe` from the [latest release](https://github.com/vggm/devices-status-widget/releases/latest).
2. Move it to a folder it can stay in, e.g. `%LOCALAPPDATA%\Programs\DevicesStatusWidget\`
   ("Start with Windows" points at this file, so not Downloads).
3. Double-click it. The first time SmartScreen warns because the file is not signed:
   *More info → Run anyway*.

### First run

The capsules appear in the taskbar (in the left corner of a centered taskbar, next to the tray on a
left-aligned one) with every device that reports a battery level.
**Right-click** them to choose which devices to show, turn on **Start with Windows**, refresh,
change the language or quit. Hover a capsule to see its name and when it was last read.

**To update**, quit the widget from its menu and install again the same way; settings are kept.

### Uninstall

Quit the widget from its menu, then:

```powershell
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion'
Remove-ItemProperty "$run\Run", "$run\Explorer\StartupApproved\Run" -Name DevicesStatusWidget -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force "$env:LOCALAPPDATA\Programs\DevicesStatusWidget", "$env:APPDATA\DevicesStatusWidget", "$env:LOCALAPPDATA\DevicesStatusWidget" -ErrorAction SilentlyContinue
```

### Where things are

| What | Where |
|---|---|
| Settings | `%APPDATA%\DevicesStatusWidget\config.json` |
| Log | `%LOCALAPPDATA%\DevicesStatusWidget\widget.log` |
| Start with Windows | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `DevicesStatusWidget` |

### Troubleshooting

- **A device is missing:** a Bluetooth device must show its battery under *Settings → Bluetooth &
  devices*; a Logitech device must be connected through its receiver. Check it in the menu.
- **"—" on a device:** it is off, asleep or out of range; it comes back on the next read.
- **Anything else:** [open an issue](https://github.com/vggm/devices-status-widget/issues/new/choose)
  with the relevant lines of the log.

### Build from source

With Docker: `.\scripts\dev.ps1 image` once, then `.\scripts\dev.ps1 build` (the exe lands in
`dist\`). With Rust on Windows: `cargo build --release -p devices-status-widget`. More in
[CONTRIBUTING.md](CONTRIBUTING.md).

## Repository layout

| Path | Content |
|---|---|
| `crates/app` | The program: message loop, timers, reader threads, menu, tooltip, log |
| `crates/core` | Shared types (readings, device kinds, HID traits) and UI texts |
| `crates/hyperx`, `crates/logitech` | Device protocols |
| `crates/system` | Bluetooth battery, config file, Start with Windows |
| `crates/shell` | Taskbar position, theme and embedding |
| `crates/view` | Layout and Direct2D drawing |
| `docker/`, `scripts/` | Build image and the `dev.ps1` helper |
| `docs/` | Architecture, Linux plan, diagram and screenshots |

## Documentation

- [docs/architecture.md](docs/architecture.md): how it works, crate by crate.
- [docs/linux.md](docs/linux.md): the plan for a Linux version.
- [CONTRIBUTING.md](CONTRIBUTING.md): reporting problems, requesting devices, development setup.
- [CHANGELOG.md](CHANGELOG.md): what changed in each release.

Released under the [GNU General Public License v3.0 only](LICENSE).

<!-- readme-verified: 2026-12-10 @ 22e3745 -->
