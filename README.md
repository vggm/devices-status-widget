# Devices Status Widget

A tiny widget that lives inside the Windows 11 taskbar and shows the battery level of your
wireless peripherals as small capsules — headset, mouse, gamepad — so you never have to open
another app to know whether something needs charging.

- **Inside the taskbar**, not floating over it: it hides with the taskbar in full-screen apps
  and follows it when Explorer restarts.
- **At a glance**: neutral when fine, amber at 15–30 %, red below 15 %, animated stripes and a
  bolt while charging, "—" when a device is off.
- **Live**: charging state changes on Logitech devices show up within a second.
- **Light and dark taskbars**, crisp at any display scale.
- **English or Spanish** UI (follows the system language, or pick one in the menu).
- One ~600 kB executable, no runtime to install, no telemetry, read-only access to devices.

## Supported devices

| Device | How it's read |
|---|---|
| Any Bluetooth device that reports its battery to Windows (controllers, earbuds, mice…) | Windows device properties |
| Logitech mice/keyboards on a LIGHTSPEED, Bolt or Unifying receiver | HID++ 2.0 (UNIFIED_BATTERY / BATTERY_STATUS), plus live battery events |
| HyperX Cloud Flight Wireless | Vendor HID report (battery voltage → percentage) |

Other wireless headsets use their own protocols and are not supported yet — contributions welcome.

## Install (Windows 11)

1. Download `devices-status-widget.exe` from the [latest release](../../releases/latest).
2. Put it in a permanent folder, e.g. `%LOCALAPPDATA%\Programs\DevicesStatusWidget\`
   (the "Start with Windows" entry points at the exe, so don't run it from Downloads).
3. Run it. The executable is not signed yet, so SmartScreen will warn the first time:
   *More info → Run anyway*.
4. On first run it shows every device it finds. Right-click the capsules to choose which devices
   to show, turn on **Start with Windows**, or change the language.

Settings live in `%APPDATA%\DevicesStatusWidget\config.json`, the log in
`%LOCALAPPDATA%\DevicesStatusWidget\widget.log`.

## Building

The workspace cross-compiles to Windows from a Docker image, so nothing but Docker is needed on
the host:

```powershell
.\scripts\dev.ps1 image      # once: build the dsw-build image
.\scripts\dev.ps1 test       # platform-independent tests (Linux)
.\scripts\dev.ps1 checkwin   # clippy for the Windows target
.\scripts\dev.ps1 wintest    # Windows tests, run on this PC (some touch real hardware read-only)
.\scripts\dev.ps1 build      # dist\devices-status-widget.exe
```

With a native Rust toolchain on Windows, `cargo build --release -p devices-status-widget` works
too (that's what CI does).

See [docs/architecture.md](docs/architecture.md) for how it works and
[docs/linux.md](docs/linux.md) for the Linux plan.

## Contributing

Branches follow git-flow: work happens on `feature/*` and `fix/*` branches off `develop`;
`main` only receives releases, tagged `vX.Y.Z`. Pushing a tag builds the executable and
publishes a GitHub release.
