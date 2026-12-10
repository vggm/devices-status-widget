# Architecture

The widget started as a Python prototype (not published); this Rust version replaced it, still
reads the `config.json` it wrote and migrates its "BateriaBarra" autostart entry.

Cargo workspace, one crate per concern. Platform-independent logic is plain Rust and tested on
Linux; Windows-only code sits behind `#[cfg(windows)]`.

| Crate | Role | Platform |
|---|---|---|
| `dsw-core` | `Reading`, `Kind`, `Tier`; the `HidApi`/`HidDevice` traits; UI texts (`i18n`) | any |
| `dsw-hyperx` | HyperX Cloud Flight protocol; `SystemHid`, the process-wide hidapi wrapper | protocol: any · `SystemHid`: any hidapi platform |
| `dsw-logitech` | HID++ 2.0 over LIGHTSPEED/Bolt/Unifying receivers; battery event decoding | any |
| `dsw-system` | Bluetooth battery (SetupAPI), config file, autostart (HKCU Run), OS language; install (folder, Apps entry, exe copy), registry and Start-menu shortcut helpers, data-folder cleanup | Windows (config: any) |
| `dsw-shell` | Taskbar geometry/theme, embedding the window into `Shell_TrayWnd`, `UpdateLayeredWindow` | Windows |
| `dsw-view` | Palette, layout (pure), rendering with Direct2D/DirectWrite | layout: any · render: Windows |
| `devices-status-widget` | The app: message loop, timers, reader threads, menu, tooltip, logging; setup/update/uninstall flows and the device picker window | Windows |

## Data flow

```
reader threads ──PostMessage──▶ UI thread ──▶ layout ──▶ render (D2D) ──▶ UpdateLayeredWindow
  slow   (60 s): Bluetooth + Logitech poll                 ▲
  hyperx  (5 s): HyperX headset                            │
  listener     : Logitech battery events (live)            └── watch (1 s): theme, re-embed, place
  taskbar (5 s): taskbar button positions (UI Automation)
```

- Readers never overlap themselves; a reader that panics is caught and logged.
- `SystemHid` serialises hidapi enumeration and waits for in-flight requests before enumerating,
  because `hid_enumerate` opens every HID device and was measured to make an in-flight HyperX
  reply get lost. The Logitech listener's permanent handle is excluded from that gate.
- The strip takes the first spot clear of the taskbar's buttons (Widgets, Start, app and tray
  icons), read with UI Automation on a worker thread: from the left corner on a centered taskbar,
  from the tray leftwards on a left-aligned one. Without that information it uses the fixed spot.
- Without a `visible` list in the config (first run) every device that reports a level is added.
- The strip is a `WS_CHILD` of the taskbar so it is hidden exactly when the taskbar is (full-screen
  apps). After an Explorer restart the window dies with the old taskbar and is recreated.
- Everything talking to devices is **read-only**: only getters (HID++ ROOT/feature getters, the
  HyperX battery request). No settings are ever written.

## Install and start modes

The one exe installs, updates and uninstalls itself (no admin rights). What it does depends on how
it is started:

| Start | Result |
|---|---|
| Not the installed exe, no arguments | Setup window: install, or update when an install exists |
| Installed exe, widget not running | The widget |
| Installed exe, widget already running | The running widget opens its device window; the new process exits |
| `--uninstall` | Uninstall, after asking for confirmation |
| `--uninstall --quiet` | Uninstall with no confirmation and no message boxes (errors included) |
| `--portable` | The widget runs where it is, without installing |

An exe counts as installed when it is the install folder's exe, the one the uninstall key points to
or the one the Start-with-Windows value points to. An exe started from the install folder that finds
the Apps entry (uninstall key) missing (a 0.2.x user who updated by copying) silently registers
it, together with the Start-menu shortcut. The menu's **Uninstall…** starts `<exe> --uninstall`, which asks for confirmation.

Install pieces, all under the user profile: the exe in `%LOCALAPPDATA%\Programs\DevicesStatusWidget\`;
the uninstall key `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\DevicesStatusWidget`;
the Start-menu shortcut `Devices Status Widget.lnk`; the Run value. Uninstall also removes the
settings and log folders, the old `%APPDATA%\BateriaBarra` folder and the legacy `BateriaBarra`
autostart entries (Run value, Task Manager mark, Startup shortcut). The install folder is deleted
by a hidden `powershell.exe` (`Wait-Process -Timeout 30`, then `Remove-Item -LiteralPath`) once the
process ends, scheduled after any error box is closed.

Setup talks to a running widget through its message window `DevicesStatusWidgetMsg`:

| Message | Effect |
|---|---|
| `WM_APP + 6` | Quit (as the menu's Quit) |
| `WM_APP + 7` | Open the device window |

Stopping a running widget: post `WM_APP + 6`, wait 3 s on that process, terminate exactly that
process if it is still there (widgets up to 0.2.3 ignore the message), wait 2 s, then wait up to
3 s for the single-instance mutex to disappear. The device window polls every 5 s while open.

## Hardware notes

- G502 X PLUS asleep: answers a ping after 1.0–1.6 s; empty receiver slots answer error 0x08 at
  once on the short collection. 0x04/0x09 = paired but unreachable.
- Logitech devices push UNIFIED_BATTERY events (function 0, sw_id 0) on every 1 % change while
  charging and immediately on plug/unplug of external power.
- HyperX Cloud Flight reports battery voltage in mV (big-endian); > 4107 mV means charging; the
  percentage curve comes from HeadsetControl.
