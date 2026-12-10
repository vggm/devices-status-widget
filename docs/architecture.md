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
| `dsw-system` | Bluetooth battery (SetupAPI), config file, autostart (HKCU Run), OS language | Windows (config: any) |
| `dsw-shell` | Taskbar geometry/theme, embedding the window into `Shell_TrayWnd`, `UpdateLayeredWindow` | Windows |
| `dsw-view` | Palette, layout (pure), rendering with Direct2D/DirectWrite | layout: any · render: Windows |
| `devices-status-widget` | The app: message loop, timers, reader threads, menu, tooltip, logging | Windows |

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

## Hardware notes

- G502 X PLUS asleep: answers a ping after 1.0–1.6 s; empty receiver slots answer error 0x08 at
  once on the short collection. 0x04/0x09 = paired but unreachable.
- Logitech devices push UNIFIED_BATTERY events (function 0, sw_id 0) on every 1 % change while
  charging and immediately on plug/unplug of external power.
- HyperX Cloud Flight reports battery voltage in mV (big-endian); > 4107 mV means charging; the
  percentage curve comes from HeadsetControl.
