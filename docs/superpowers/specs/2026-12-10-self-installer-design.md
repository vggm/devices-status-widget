# Self-installing executable with a device picker — design

Date: 2026-12-10 · Status: approved by Víctor

## Intent

Today installing the widget means copying PowerShell commands from the README (or moving the exe
by hand), and a new user only discovers which devices are shown through the right-click menu.
Víctor wants a real install experience instead: the person downloads **one file**, opens it, sees
**the devices the widget can know about on their PC**, ticks the ones they want as capsules and
installs. Devices that cannot be known yet are handled with a message asking the user to connect
or turn them on, so the app detects them and they can be ticked.

It is for anyone who finds the project on GitHub, not only for Víctor's own hardware: nothing in
the flow may assume HyperX or Logitech devices.

## Goals

- One download (`devices-status-widget.exe`, the current release asset). Opening it from anywhere
  that is not the install folder shows a **setup window**; no PowerShell, no admin rights.
- The setup window lists the devices the widget can know about, each with a checkbox, and updates
  live while it is open as devices are connected or turned on.
- **Install** copies the exe to the install folder, saves the chosen devices, sets "Start with
  Windows" as chosen, registers the app in *Settings → Apps* and starts it.
- The same device list is available later from the widget's menu (**Choose devices…**).
- Uninstall from *Settings → Apps* or from the widget's menu (**Uninstall…**) removes everything.
- Opening a newer downloaded exe over an existing install updates it, keeping the settings.

## Non-goals

- Code signing (SmartScreen still warns on the first run, as today).
- MSI, winget, a separate `Setup.exe`, per-machine (all users) installs.
- Reading the list of devices paired to a USB receiver while they are off (new protocol work).
  A receiver device appears when it is reachable, like any other detected device.
- Remembering devices that were plugged in once but are not present now (USB history).

## Anti-goals (a failure even if it works)

- Asking for administrator rights or showing a UAC prompt.
- Leaving files, registry values or a Start-menu entry behind after uninstalling.
- Writing anything to a device: detection stays read-only, as everywhere in the project.
- Changing the id of an existing device or losing an existing user's `config.json`.
- Brand-specific wording or behaviour in the setup window.

## Constraints

- Rust workspace as it is; Windows code behind `#[cfg(windows)]`, pure logic testable on Linux
  (see `CONTRIBUTING.md`). Release built by `release.yml` on `windows-latest` (MSVC) and locally
  in the `dsw-build` image (MinGW): whatever is added must build in both.
- User-visible texts in `dsw_core::i18n`, English and Spanish.
- Existing behaviour to keep: single instance (`DevicesStatusWidget_SingleInstance` mutex),
  autostart through `HKCU\…\Run` value `DevicesStatusWidget` (the `autostart` module), config in
  `%APPDATA%\DevicesStatusWidget\config.json` with its automatic mode (no `visible` list = add
  detected devices), log in `%LOCALAPPDATA%\DevicesStatusWidget\`.

## Approaches considered

| | Approach | Trade-off |
|---|---|---|
| **A (chosen)** | The exe installs itself: a setup window on first run, `--uninstall` and menu entries for the rest | One file, the picker reuses the existing detection and updates live; install, update and self-deletion are ours to write |
| B | A classic Inno Setup `Setup.exe`, the picker inside the program on first launch | Familiar wizard, the tool handles closing and uninstalling; two release files and a new tool in CI (not preinstalled on the Windows runners), and the picker lives in the program anyway |
| C | The picker inside the Inno Setup wizard, fed by `exe --list-devices` | Dropped: duplicates the detection and cannot show devices appearing while the wizard is open |

Víctor chose **A**.

## Decided with Víctor

- Approach A: the exe installs itself; the device list is in the program.
- The list shows what can be known: the Bluetooth devices Windows has paired (even when they are
  off) plus whatever is connected and detected right now, from any reader.
- When a device is not in the list, a message tells the user to connect or turn on the devices
  they want; the app detects them and they appear in the list to be ticked.
- Not tied to HyperX or Logitech: those are only today's readers.

## Design

### Modes, by how the exe is started

| Start | What happens |
|---|---|
| Not an installed exe, no arguments | Setup window in **install** mode (or **update** mode when an install exists) |
| An installed exe, no arguments, widget not running | The widget, as today |
| An installed exe, no arguments, widget already running | The running widget opens its **Choose devices** window; the new process exits |
| `--uninstall` (from *Settings → Apps*) | Confirmation, then uninstall |
| `--portable` | The widget runs from where it is, without installing (development, testing) |

Install folder: `%LOCALAPPDATA%\Programs\DevicesStatusWidget\devices-status-widget.exe` (the
path the README already recommends).

*Claude's call:* an exe counts as **installed** when its path is the install folder's exe, or the
exe the uninstall key points to, or the exe the "Start with Windows" Run value points to (paths
compared with the existing `autostart::same_path`). The Run-value case keeps existing users who
start the widget at login from another folder working: they never see the setup window at boot.

**An install exists** (update mode) when the install folder's exe exists or the uninstall key does.
If the uninstall key's `DisplayVersion` is newer than the running exe's version, the window warns
("A newer version, X, is installed") and still allows replacing it.

### The device window (one window, three uses)

Same window for install, update and **Choose devices…**; only the title, the checkbox for "Start
with Windows" and the main button change.

```
┌ Devices Status Widget — Setup ───────────────────────────┐
│ Choose the devices to show in the taskbar                 │
│ ┌───────────────────────────────────────────────────────┐ │
│ │ [x] G502 X PLUS                    74 %               │ │
│ │ [x] HyperX Cloud Flight            off                │ │
│ │ [ ] Xbox Wireless Controller       off                │ │
│ └───────────────────────────────────────────────────────┘ │
│ Don't see a device? Connect it or turn it on: it appears  │
│ here within a few seconds.                                │
│ [x] Start with Windows                                    │
│                                   [ Cancel ]  [ Install ] │
└───────────────────────────────────────────────────────────┘
```

- **Rows**: the union of (1) Bluetooth devices Windows has paired that report a battery level,
  connected or not (`read_bt_devices` already returns them, off ones without a percentage),
  (2) every reading the readers currently produce (Logitech, HyperX and any future reader),
  (3) ids already in the config's `visible` list (shown as off when not detected). One row per
  reading id, named like the menu does today; the status column shows the percentage or "off".
- **Live updates** while the window is open: the readers poll every 5 s instead of 60 s; new rows
  are appended, existing rows update their status, ticks are never changed by a refresh.
- Bluetooth devices that are off are listed because Windows keeps their battery property after
  they disconnect (documented in `crates/system/src/bluetooth.rs`); a paired device that never
  reported a battery level does not appear.
- *Claude's call:* in choose mode the window uses the widget's own readers (the app switches its
  slow timer to 5 s while the window is open and back afterwards). In install and update mode the
  setup process runs its own readers; if a widget is running at the same time, both read the same
  devices for the short time the window is open. HID reads are shared on Windows and HID++ replies
  carry the requester's software id, so the worst case is an occasional missed reading, which the
  next poll fixes.
- **Pre-ticked**: in install mode, the devices that are connected at the moment a row first
  appears; in update and choose modes, the current `visible` list (or, in automatic mode, what is
  shown now).
- **Empty list**: the hint text reads "No devices found yet. Connect or turn on the devices you
  want to see: they appear here within a few seconds." Install stays enabled.
- **Saving the choice**: the ticked ids, in list order, become `visible`. If nothing is ticked,
  the config keeps automatic mode (no `visible` list), so devices are added as they are detected.
- **Start with Windows**: shown in install and update modes, ticked by default in install mode and
  reflecting the current state in update mode; not shown in choose mode (the menu already has it).
- Buttons: install mode **Install**, update mode **Update**, choose mode **Save**; **Cancel**
  closes without changing anything (in install mode the exe then exits).

### Install (and update)

1. If the widget is running (mutex taken), ask it to quit and wait until the mutex is free (see
   [Talking to the running widget](#talking-to-the-running-widget)).
2. Copy the running exe over the install folder's exe (create the folder; copy to a temporary
   name and rename, so a failed copy never leaves half an exe).
3. Save the config (as above), keeping the language setting.
4. Set "Start with Windows" for the installed exe (`autostart::set_autostart`).
5. Write `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\DevicesStatusWidget`:
   `DisplayName` "Devices Status Widget", `DisplayVersion` (crate version), `Publisher`
   "Devices Status Widget", `DisplayIcon` (installed exe), `InstallLocation`, `UninstallString`
   `"<installed exe>" --uninstall`, `QuietUninstallString` (same, with `--quiet`), `NoModify` 1,
   `NoRepair` 1, `EstimatedSize` (KB).
6. Create a Start-menu shortcut `Devices Status Widget.lnk` in the user's Programs folder.
7. Start the installed exe and exit.

The downloaded exe is left where it was (the user may delete it).

*Claude's call* on failures: if stopping the running widget, copying the exe or saving the config
fails, show an error, stop and leave the previous install as it was (the copy goes through a
temporary file, so the old exe is only replaced by a complete one). If "Start with Windows", the
uninstall key or the shortcut fail, carry on, start the widget and show one warning listing what
failed; every failure is also written to the log.

### Uninstall

`--uninstall` or the menu entry. Asks for confirmation ("Remove Devices Status Widget and its
settings?") unless `--quiet`. Then:

1. Ask the running widget to quit and wait for the mutex (as in install).
2. Remove the Run value and its Task Manager mark (`set_autostart(…, false, …)` plus
   `StartupApproved\Run`), the uninstall key and the Start-menu shortcut.
3. Delete `%APPDATA%\DevicesStatusWidget` and `%LOCALAPPDATA%\DevicesStatusWidget`, and the old
   `%APPDATA%\BateriaBarra` config folder if it is still there (*Claude's call*: it belongs to
   the app's earlier name and would otherwise be left behind).
4. Delete the install folder: the exe cannot delete itself while running, so it starts a hidden
   `cmd.exe` that waits for the process to end and then removes the folder, and exits.

### Talking to the running widget

The running widget already owns a message-only window (class `DevicesStatusWidgetMsg`). Another
process finds it with `FindWindowEx(HWND_MESSAGE, …)` and posts:
- `WM_APP + 6`: quit (same as the menu's Quit);
- `WM_APP + 7`: open the Choose devices window.

*Claude's call:* versions up to 0.2.3 do not know `WM_APP + 6`. To stop a running widget, post it,
wait up to 3 s for the single-instance mutex to be released, and if it is still taken, terminate
the process that owns that message window (its id from `GetWindowThreadProcessId`; never any other
process). The strip is a child window of the taskbar, which Windows destroys with its process. If
even that fails within 2 s more, show the error and stop.

### Menu

Add **Choose devices…** (opens the device window in choose mode) and **Uninstall…** (before
Quit). The per-device checkable entries stay.

### Existing users

Someone who already runs the exe from the install folder keeps working: on start, if the uninstall
key is missing, the widget writes it and the shortcut silently, so it appears in *Settings → Apps*.
Someone who runs it from another folder sees the setup window once; installing rewrites "Start
with Windows" to the new path (the existing autostart migration).

### README

Replace the PowerShell install and uninstall blocks with: download the exe, open it, tick your
devices, Install; uninstall from *Settings → Apps*. Keep the checksum mention and the SmartScreen
note.

### Testing

- Pure logic, on Linux: start-mode decision, the row list (union, order, status, pre-tick rules,
  ticks surviving refreshes), config result (ticked ids or automatic mode), uninstall key values,
  command-line parsing.
- Windows tests on the real machine with test names and folders (like the autostart tests do):
  registry writes and removals, copy-and-rename, shortcut create/remove.
- By hand: install from Downloads, update over a running widget, Choose devices from the menu,
  uninstall from *Settings → Apps*, with a light and a dark theme and at 100 % and 150 % scale.

## Calls made by Claude (to check)

- What counts as an installed exe (including the Run-value case) and what marks an existing
  install; a newer installed version is warned about, not blocked.
- Uninstall deletes the settings and the log too, and the old `BateriaBarra` config folder.
- Choose devices uses the widget's own readers; setup runs its own, alongside a running widget.
- Stopping an old widget falls back to terminating its process.
- Install failures: essential steps stop and keep the old install; the rest warn and continue.
- A Start-menu shortcut is created, so the widget can be started again after quitting it.
- `--portable` and `--quiet` command-line options.

## Left to the builder

- How the window is built (native Win32 controls are the expectation: a list view with checkboxes
  and two columns), its exact size, fonts and DPI handling — it must look like a normal Windows 11
  dialog (common controls v6), follow the display scale and be usable with the keyboard.
- How common controls v6 are enabled for both toolchains (e.g. an embedded application manifest).
- Module boundaries (a new crate or modules inside `app`/`system`), names of internal functions.
- The exact wait and retry times when asking the running widget to quit.
- The exact English and Spanish wording beyond the texts quoted here.
