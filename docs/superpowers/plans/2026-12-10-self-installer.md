# Self-installing executable Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `devices-status-widget.exe` installs, updates and uninstalls itself, with a device picker
window used both at install time and later from the menu.

**Architecture:** Pure logic (start decision, picker rows, uninstall-key values, command lines) in
modules tested on Linux; Windows-only pieces (registry, file copy, shortcut, picker window,
talking to the running widget) behind `#[cfg(windows)]`. `main.rs` decides the start mode and
calls the setup, uninstall or widget path. Install primitives live in `dsw-system`; the picker,
setup flow and process control live in the app crate.

**Tech Stack:** Rust 2021 workspace, `windows` 0.101 (Win32: registry, COM `IShellLinkW`,
common controls ListView), `embed-resource` build dependency for the common-controls-v6 manifest.

**Spec:** `docs/superpowers/specs/2026-12-10-self-installer-design.md` (read it before any task).

## Global Constraints

- Install folder: `%LOCALAPPDATA%\Programs\DevicesStatusWidget\devices-status-widget.exe`.
- Uninstall key: `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\DevicesStatusWidget`.
- Start-menu shortcut: `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Devices Status Widget.lnk`.
- Data folders removed on uninstall: `%APPDATA%\DevicesStatusWidget`, `%LOCALAPPDATA%\DevicesStatusWidget`, `%APPDATA%\BateriaBarra`.
- Messages to the running widget: `WM_APP + 6` quit, `WM_APP + 7` open the device picker; message window class `DevicesStatusWidgetMsg`; single-instance mutex `DevicesStatusWidget_SingleInstance`.
- Command-line options: `--uninstall`, `--quiet` (with `--uninstall`), `--portable`.
- No administrator rights, no UAC; devices are only read; existing reading ids and `config.json` format unchanged.
- Every user-visible text goes through `dsw_core::i18n` in English and Spanish; nothing brand-specific (HyperX, Logitech) in the setup texts.
- Pure modules compile and test on Linux; Windows code behind `#[cfg(windows)]`; no clippy warnings for the Windows target.
- Build and test with `scripts\dev.ps1` (Docker image `dsw-build`); each parallel task uses its own `-Slot <task-id>`.
- Git: follow the `github-standard` skill — commits `<type>: <emoji> <description>` in English (`feat: ✨`, `refactor: ♻️`, `test: ✅`, `docs: 📝`, `chore: 🔧` for build files), one logical change per commit, `git add` file by file and `git commit` in a separate call, never `-A`/`-am`, no `Co-Authored-By`.

## Review Focus

1. A user profile path with spaces, an apostrophe or non-ASCII letters (`C:\Users\José O'Neil`): every command line (UninstallString, the folder-removal command) must quote and escape it. → tests in Task 2 and Task 3.
2. Updating over a running widget from 0.2.3 or older, which ignores `WM_APP + 6`: setup must fall back to terminating exactly that process, never fail silently. → Task 5 test for the process lookup; manual check in Task 11.
3. A refresh while the user is ticking rows: a tick or untick must never be undone by new readings, and rows never reorder. → Task 4 tests.
4. Opening the installed exe while the widget runs (double-click, Start-menu shortcut): never two widgets; the running one opens the picker. → Task 8 `decide` tests.
5. Uninstall when some data folders do not exist or a file is locked: missing folders are not errors; a locked one is reported, the rest is still removed. → Task 3 tests.

## Execution waves

| Wave | Tasks (parallel inside a wave, each in its own worktree) |
|---|---|
| 0 | Task 0 (controller, on `feat/self-installer`) |
| A | Task 1, Task 2, Task 3, Task 4, Task 5 |
| B | Task 6, Task 7 |
| C | Task 8, then Task 9; Task 10 in parallel with both |
| D | Task 11 (controller) |

Each wave's branches are merged into `feat/self-installer` before the next wave starts.

---

### Task 0: Scaffold shared files (controller)

**Files:**
- Modify: `crates/system/src/lib.rs` — add `pub mod cleanup; pub mod install; pub mod reg; pub mod shortcut;`
- Create: `crates/system/src/{cleanup,install,reg,shortcut}.rs` with only a `//!` doc line
- Modify: `crates/system/Cargo.toml` — windows features `Win32_System_Com`, `Win32_UI_Shell`
- Modify: `crates/app/src/main.rs` — add `mod args; mod picker;` and, under `#[cfg(windows)]`, `mod picker_window; mod readers; mod remote; mod setup;`
- Create: those six files in `crates/app/src/` with only a `//!` doc line

- [ ] **Step 1:** Create the files and declarations above.
- [ ] **Step 2:** Run `.\scripts\dev.ps1 test -Slot main` and `.\scripts\dev.ps1 checkwin -Slot main`. Expected: both pass (empty modules may warn as unused only if they declare items; they declare none).
- [ ] **Step 3:** Commit each crate separately: `chore: 🔧 scaffold install modules in dsw-system`, `chore: 🔧 scaffold self-installer modules in the app`.

---

### Task 1: UI texts

**Files:** Modify `crates/core/src/lib.rs` (the `i18n` module and its tests).

**Interfaces — Produces:** new `Text` variants and functions, used by Tasks 6–9:

| Variant | English | Spanish |
|---|---|---|
| `MenuChooseDevices` | Choose devices… | Elegir dispositivos… |
| `MenuUninstall` | Uninstall… | Desinstalar… |
| `PickerTitleSetup` | Devices Status Widget — Setup | Devices Status Widget — Instalación |
| `PickerTitleChoose` | Devices Status Widget — Devices | Devices Status Widget — Dispositivos |
| `PickerHeading` | Choose the devices to show in the taskbar | Elige los dispositivos que verás en la barra de tareas |
| `PickerHint` | Don't see a device? Connect it or turn it on: it appears here within a few seconds. | ¿No ves un dispositivo? Conéctalo o enciéndelo: aparecerá aquí en unos segundos. |
| `PickerEmpty` | No devices found yet. Connect or turn on the devices you want to see: they appear here within a few seconds. | Aún no hay dispositivos. Conecta o enciende los que quieras ver: aparecerán aquí en unos segundos. |
| `PickerColumnDevice` | Device | Dispositivo |
| `PickerColumnBattery` | Battery | Batería |
| `PickerOff` | off | apagado |
| `ButtonInstall` | Install | Instalar |
| `ButtonUpdate` | Update | Actualizar |
| `ButtonSave` | Save | Guardar |
| `ButtonCancel` | Cancel | Cancelar |
| `UninstallConfirm` | Remove Devices Status Widget and its settings? | ¿Quitar Devices Status Widget y su configuración? |
| `InstallError` | Could not install: | No se pudo instalar: |
| `InstallWarning` | Installed, but some steps failed: | Instalado, pero algunos pasos fallaron: |
| `UninstallError` | Could not remove everything: | No se pudo quitar todo: |
| `StopWidgetFailed` | The running widget could not be closed. | No se pudo cerrar el widget que está en marcha. |

and `pub fn newer_installed(lang: Lang, installed: &str) -> String`:
English `"A newer version, {installed}, is installed. Continuing replaces it with this one."`,
Spanish `"Hay instalada una versión más nueva, la {installed}. Si continúas, se sustituirá por esta."`

- [ ] **Step 1: Failing tests** in the `tests` module: `new_texts_exist_in_both_languages` (for every new variant, both strings non-empty and different from each other), and `newer_installed_formats_version` asserting the exact English and Spanish strings for `"0.4.0"`.
- [ ] **Step 2:** `.\scripts\dev.ps1 test -Package dsw-core -Slot t1` → FAIL (variants missing).
- [ ] **Step 3:** Add the variants and `tr` arms with the exact strings above; add `newer_installed`.
- [ ] **Step 4:** Same command → PASS.
- [ ] **Step 5:** Commit `feat: ✨ add setup and picker texts`.

---

### Task 2: Registry helpers and install logic (`dsw-system`)

**Files:**
- Modify/Create: `crates/system/src/reg.rs` (moved from the private `reg` module in `autostart.rs`), `crates/system/src/autostart.rs`, `crates/system/src/install.rs`

**Interfaces — Produces:**
- `dsw_system::reg` (Windows impl + non-Windows stubs, HKCU only): `read_string(key, name) -> Option<String>`, `read_binary(key, name) -> Option<Vec<u8>>`, `write_string(key, name, value) -> io::Result<()>`, `write_dword(key, name, value: u32) -> io::Result<()>`, `delete_value(key, name)`, `key_exists(key) -> bool`, `delete_key_tree(key) -> io::Result<()>` (missing key = `Ok`).
- `dsw_system::install`:
  - `pub const EXE_NAME: &str = "devices-status-widget.exe";`
  - `pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\DevicesStatusWidget";`
  - `pub fn install_dir_in(local_appdata: &Path) -> PathBuf` (`<local_appdata>\Programs\DevicesStatusWidget`), `pub fn install_dir() -> PathBuf` (`LOCALAPPDATA`, else `USERPROFILE\AppData\Local`), `pub fn installed_exe() -> PathBuf`.
  - `pub fn exe_from_command(cmd: &str) -> Option<String>` — the program part of a command line: the quoted text if it starts with `"`, else up to the first space; `None` for empty.
  - `pub fn is_installed_exe(exe: &Path, default_exe: &Path, uninstall_cmd: Option<&str>, run_cmd: Option<&str>) -> bool` — true if `exe` equals (via `autostart::same_path`) the default exe or the program of either command.
  - `pub fn is_installed_exe_now(exe: &Path) -> bool` — the same with the real values (`UninstallString` of `UNINSTALL_KEY`, the `Run` value `autostart::APP_NAME`).
  - `pub fn install_exists() -> bool` — `installed_exe()` exists or `UNINSTALL_KEY` exists.
  - `pub fn installed_version() -> Option<String>` — `DisplayVersion` of `UNINSTALL_KEY`.
  - `pub fn version_newer(a: &str, b: &str) -> bool` — `a` > `b` comparing dot-separated numbers; any non-numeric part → `false`.
  - `pub enum RegValue { Str(String), Dword(u32) }` and `pub fn uninstall_values(exe: &Path, version: &str, size_kb: u32) -> Vec<(&'static str, RegValue)>` with, in this order: `DisplayName` "Devices Status Widget", `DisplayVersion` version, `Publisher` "Devices Status Widget", `DisplayIcon` exe path, `InstallLocation` exe's folder, `UninstallString` `"<exe>" --uninstall`, `QuietUninstallString` `"<exe>" --uninstall --quiet`, `NoModify` 1, `NoRepair` 1, `EstimatedSize` size_kb. Paths without a `\\?\` prefix.
  - Windows only: `pub fn copy_exe(src: &Path, dst: &Path) -> io::Result<()>` (create the folder, copy to `<dst>.new`, then `std::fs::rename` over `dst`; on failure remove `<dst>.new`), `pub fn write_uninstall_key_at(key: &str, exe: &Path, version: &str) -> io::Result<()>` (size from the exe's metadata, rounded up to KB) and `write_uninstall_key(exe, version)`, `pub fn remove_uninstall_key_at(key: &str) -> io::Result<()>` and `remove_uninstall_key()`.

- [ ] **Step 1: Move `reg`** out of `autostart.rs` into `reg.rs` unchanged, `pub`, and make `autostart` use `crate::reg`. Run `.\scripts\dev.ps1 test -Package dsw-system -Slot t2` and `checkwin -Package dsw-system -Slot t2` → PASS. Commit `refactor: ♻️ move registry helpers to their own module`.
- [ ] **Step 2: Failing pure tests** in `install.rs`: `install_dir_is_under_programs`; `exe_from_command_cases` (`"\"C:\\a b\\x.exe\" --uninstall"` → `C:\a b\x.exe`; `C:\x.exe --y` → `C:\x.exe`; `""` → None); `is_installed_exe_cases` (default exe in another case → true; Run `"\"D:\\Tools\\dsw.exe\""` with exe `D:\tools\DSW.EXE` → true; unrelated exe → false); `version_newer_cases` (`0.10.0` > `0.9.9`; `0.2.3` not > `0.2.3`; `1.0` vs `0.9.9` → true; `x.1` → false); `uninstall_values_quote_paths` with exe `C:\Users\José O'Neil\AppData\Local\Programs\DevicesStatusWidget\devices-status-widget.exe` asserting exact `UninstallString`, `QuietUninstallString`, `InstallLocation` and the order/names of all ten values.
- [ ] **Step 3:** `.\scripts\dev.ps1 test -Package dsw-system -Slot t2` → FAIL.
- [ ] **Step 4:** Implement the pure functions; `reg` gains `write_dword`, `key_exists`, `delete_key_tree` (Windows: `RegSetKeyValueW` with `REG_DWORD`, `RegOpenKeyExW`, `RegDeleteTreeW`).
- [ ] **Step 5:** Same command → PASS. Commit `feat: ✨ add install paths and uninstall entry logic`.
- [ ] **Step 6: Windows tests** (`#[cfg(windows)]`): `copy_exe_creates_folder_and_replaces` (temp dir; copy a file twice with different content; no `.new` left); `uninstall_key_roundtrip` using key `Software\DevicesStatusWidgetTest\Uninstall` (write, read `DisplayVersion` back with `reg::read_string`, `remove_uninstall_key_at`, `key_exists` false; removing again is `Ok`).
- [ ] **Step 7:** Implement the Windows functions; run `.\scripts\dev.ps1 wintest -Package dsw-system -Slot t2` and `checkwin -Package dsw-system -Slot t2` → PASS, no warnings. Commit `feat: ✨ copy the exe and write the uninstall entry`.

---

### Task 3: Shortcut and cleanup (`dsw-system`)

**Files:** `crates/system/src/shortcut.rs`, `crates/system/src/cleanup.rs`

**Interfaces — Produces:**
- `shortcut::start_menu_shortcut_in(appdata: &Path) -> PathBuf` (`<appdata>\Microsoft\Windows\Start Menu\Programs\Devices Status Widget.lnk`), `shortcut::start_menu_shortcut() -> PathBuf` (`APPDATA`); Windows: `shortcut::create_shortcut(lnk: &Path, target: &Path) -> io::Result<()>` (COM `ShellLink` → `IShellLinkW::SetPath`, `SetWorkingDirectory` = target folder, `IPersistFile::Save`; initialize COM apartment-threaded on the calling thread and accept `S_FALSE`/`RPC_E_CHANGED_MODE`), `shortcut::remove_shortcut(lnk: &Path) -> io::Result<()>` (missing = `Ok`).
- `cleanup::data_dirs_in(appdata: &Path, local_appdata: &Path) -> Vec<PathBuf>` = `[<appdata>\DevicesStatusWidget, <local_appdata>\DevicesStatusWidget, <appdata>\BateriaBarra]`; `cleanup::data_dirs() -> Vec<PathBuf>`; `cleanup::remove_dirs(dirs: &[PathBuf]) -> Vec<String>` (one message per folder that exists and could not be removed; missing folders are not errors; keeps going after a failure).
- `cleanup::removal_command(dir: &Path, pid: u32) -> (String, Vec<String>)` = (`"powershell.exe"`, `["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", "Wait-Process -Id <pid> -Timeout 30 -ErrorAction SilentlyContinue; Remove-Item -LiteralPath '<dir>' -Recurse -Force -ErrorAction SilentlyContinue"]`) with every `'` in `<dir>` doubled. Windows: `cleanup::schedule_dir_removal(dir: &Path, pid: u32) -> io::Result<()>` spawns it with `CREATE_NO_WINDOW` and does not wait.

- [ ] **Step 1: Failing pure tests:** `shortcut_path_in_start_menu`; `data_dirs_are_the_three_folders`; `removal_command_escapes_quotes` with dir `C:\Users\José O'Neil\AppData\Local\Programs\DevicesStatusWidget` and pid 4242 asserting the exact `-Command` string (`O''Neil`); `remove_dirs_skips_missing_and_reports_failures` (temp dir: one existing folder with a file, one missing → no messages, existing removed).
- [ ] **Step 2:** `.\scripts\dev.ps1 test -Package dsw-system -Slot t3` → FAIL.
- [ ] **Step 3:** Implement. Same command → PASS. Commit `feat: ✨ add data folder cleanup and delayed folder removal`.
- [ ] **Step 4: Windows test** `shortcut_create_and_remove` in a temp folder (target = the test exe; `.lnk` exists after create; gone after remove; remove again `Ok`).
- [ ] **Step 5:** Implement the Windows functions; `wintest -Package dsw-system -Slot t3` and `checkwin -Package dsw-system -Slot t3` → PASS. Commit `feat: ✨ create and remove the start menu shortcut`.

---

### Task 4: Picker model (pure)

**Files:** `crates/app/src/picker.rs`

**Interfaces — Produces:**
```rust
pub enum PickerMode { Install, Update, Choose }          // labels only (Task 6)
pub struct PickerRow { pub id: String, pub name: String, pub percent: Option<u8>, pub checked: bool }
pub struct PickerModel { /* private */ }
impl PickerModel {
    /// `preticked` = Some((id, name) list): those rows first, ticked, in that order; rows that
    /// appear later start unticked. None: a row is ticked if it has a percent when it first appears.
    pub fn new(preticked: Option<Vec<(String, String)>>) -> PickerModel;
    /// Appends unseen ids in reading order, updates name/percent of known rows; never changes ticks or order.
    pub fn update(&mut self, readings: &[dsw_core::Reading]);
    pub fn rows(&self) -> &[PickerRow];
    pub fn set_checked(&mut self, index: usize, checked: bool);   // out of range: ignored
    /// Ticked ids in row order; None when nothing is ticked (automatic mode).
    pub fn result(&self) -> Option<Vec<String>>;
}
```
- Consumes: `dsw_core::Reading`.

- [ ] **Step 1: Failing tests** (`Reading` built like in `dsw-view` tests): `none_preticks_connected_on_first_sight` (rows a=Some(50) ticked, b=None unticked; later b gets Some(10): stays unticked); `preticked_rows_first_and_ticked` (preticked x (not detected) + reading y → rows [x ticked percent None, y unticked]); `refresh_never_changes_ticks_or_order` (untick a, update with a reordered reading list → order same, a still unticked); `duplicate_ids_in_one_update_make_one_row`; `result_is_none_when_nothing_ticked` and `result_keeps_row_order`.
- [ ] **Step 2:** `.\scripts\dev.ps1 test -Package devices-status-widget -Slot t4` → FAIL.
- [ ] **Step 3:** Implement. **Step 4:** Same command → PASS. **Step 5:** Commit `feat: ✨ add the device picker model`.

---

### Task 5: Talking to the running widget

**Files:** `crates/app/src/host.rs`, `crates/app/src/remote.rs`

**Interfaces — Produces:**
- `host.rs`: `pub const WM_REMOTE_QUIT: u32 = WM_APP + 6;`, `pub const WM_REMOTE_PICKER: u32 = WM_APP + 7;`, `pub const MSG_CLASS: &str = "DevicesStatusWidgetMsg";`; `wndproc` forwards both new messages to `Handler::on_message` like `WM_SLOW_DONE`.
- `remote.rs` (Windows):
  - `pub fn is_running_named(mutex: &str) -> bool` (`OpenMutexW(SYNCHRONIZE)` succeeds) and `pub fn is_running() -> bool` with `host::MUTEX_NAME`.
  - `pub fn find_window_in(class: &str) -> Option<HWND>` (`FindWindowExW(HWND_MESSAGE, None, class, null)`) and `find_window()` with `host::MSG_CLASS`.
  - `pub fn open_picker_in_running() -> bool` (posts `WM_REMOTE_PICKER`; false if no window).
  - `pub fn stop_running(grace: Duration, kill_wait: Duration) -> Result<(), String>`: no window and mutex free → Ok; window missing but mutex taken → wait up to `grace` for the window to appear; get the pid with `GetWindowThreadProcessId`, `OpenProcess(SYNCHRONIZE | PROCESS_TERMINATE)`, post `WM_REMOTE_QUIT`, wait `grace` on the process handle; if still alive `TerminateProcess` that handle and wait `kill_wait`; Err(text) if it never exits. Callers pass 3 s and 2 s.

- [ ] **Step 1: Windows test** `finds_and_posts_to_test_window`: create a message window of class `DevicesStatusWidgetMsgTest` on the test thread (via `host::create_message_window`), assert `find_window_in` returns it and a posted `WM_REMOTE_PICKER` arrives (`PeekMessageW`); `is_running_named("DevicesStatusWidget_TestMutex_none")` is false. Never call `stop_running` in tests (it would stop a real widget on the machine).
- [ ] **Step 2:** `.\scripts\dev.ps1 wintest -Package devices-status-widget -Slot t5` → FAIL.
- [ ] **Step 3:** Implement (add windows features only if missing, alphabetically). **Step 4:** wintest and `checkwin -Package devices-status-widget -Slot t5` → PASS. **Step 5:** Commit `feat: ✨ find and stop a running widget`.

---

### Task 6: Picker window (Windows)

**Files:** `crates/app/src/picker_window.rs`, `crates/app/build.rs`, `crates/app/app.rc`, `crates/app/app.manifest`, `crates/app/Cargo.toml`

**Interfaces:**
- Consumes: Task 1 texts, Task 4 `PickerModel`, `PickerMode`, `PickerRow`.
- Produces:
```rust
pub struct PickerOptions { pub lang: Lang, pub mode: PickerMode, pub autostart: Option<bool>, pub warning: Option<String> }
pub struct PickerOutcome { pub visible: Option<Vec<String>>, pub autostart: Option<bool> }
/// Modal: own message loop until closed; calls `poll` every 500 ms and applies Some(readings).
/// Returns None on Cancel or close.
pub fn run_picker(owner: Option<HWND>, opts: &PickerOptions, model: PickerModel,
                  poll: &mut dyn FnMut() -> Option<Vec<dsw_core::Reading>>) -> Option<PickerOutcome>;
```
- Layout as in the spec's sketch: title (`PickerTitleSetup` for Install/Update, `PickerTitleChoose` for Choose), heading, a report-style ListView with checkboxes and columns `PickerColumnDevice` / `PickerColumnBattery` (percent as `74 %`, or `PickerOff`), hint (`PickerEmpty` while there are no rows, `PickerHint` otherwise), optional `warning` line, the "Start with Windows" checkbox only when `opts.autostart` is Some, buttons `ButtonCancel` and `ButtonInstall`/`ButtonUpdate`/`ButtonSave`. Enter = main button, Esc = Cancel, Tab moves between controls. System message font scaled to the window's DPI; relayout on `WM_DPICHANGED`.
- Manifest: common controls v6 only (`Microsoft.Windows.Common-Controls` 6.0.0.0, `processorArchitecture="*"`, `publicKeyToken="6595b64144ccf1df"`); no DPI element (the app sets DPI awareness in code). `build.rs` embeds `app.rc` (`1 24 "app.manifest"`) with `embed-resource` only when `CARGO_CFG_TARGET_OS == "windows"`; check the crate's current API with Context7 first; it must work with MSVC (CI) and MinGW (`dsw-build`).

- [ ] **Step 1:** Manifest + `build.rs`; `.\scripts\dev.ps1 build -Slot t6` succeeds and `checkwin -Slot t6` is clean. Commit `chore: 🔧 embed a common controls manifest`.
- [ ] **Step 2:** Implement `run_picker` with a private pure helper `fn status_text(lang: Lang, percent: Option<u8>) -> String` and a test for it (`Some(74)` → `"74 %"`, None → `PickerOff`).
- [ ] **Step 3: Windows test** `picker_window_opens_and_cancels`: run `run_picker` with a `poll` that on its first call posts `WM_CLOSE` to the active picker (found by its title) → returns None without hanging.
- [ ] **Step 4:** `wintest -Package devices-status-widget -Slot t6` and `checkwin -Slot t6` → PASS. Commit `feat: ✨ add the device picker window`.

---

### Task 7: Menu entries

**Files:** `crates/app/src/menu.rs`

**Interfaces — Produces:** `pub const CMD_CHOOSE: u32 = 4; pub const CMD_UNINSTALL: u32 = 5;`, `MenuChoice::ChooseDevices`, `MenuChoice::Uninstall`. `build_menu` adds `MenuChooseDevices` right after the device entries' separator (before Refresh) and `MenuUninstall` just before Quit (after its separator). Consumes Task 1 texts.

- [ ] **Step 1: Failing tests:** `menu_has_choose_and_uninstall` (labels and positions in English), `decode_choose_and_uninstall`.
- [ ] **Step 2:** `.\scripts\dev.ps1 test -Package devices-status-widget -Slot t7` → FAIL. **Step 3:** Implement. **Step 4:** PASS. **Step 5:** Commit `feat: ✨ add choose devices and uninstall to the menu`.

---

### Task 8: Start decision, setup and uninstall flows

**Files:** `crates/app/src/args.rs`, `crates/app/src/readers.rs`, `crates/app/src/setup.rs`, `crates/app/src/main.rs`, `crates/app/src/app.rs` (only moving the readers out)

**Interfaces:**
- Consumes: Tasks 2, 3, 4, 5, 6.
- Produces:
  - `args.rs` (pure): `pub struct Args { pub uninstall: bool, pub quiet: bool, pub portable: bool }`, `pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Args` (ignores the program name and unknown options), `pub enum Start { Uninstall { quiet: bool }, Widget, Setup, OpenPickerInRunning }`, `pub fn decide(args: &Args, installed_exe: bool, running: bool) -> Start` — uninstall wins; portable → Widget; not installed → Setup; installed and running → OpenPickerInRunning; else Widget.
  - `readers.rs`: `merge_readings`, `read_slow`, `read_fast` moved from `app.rs` unchanged (`pub(crate)`), plus `pub fn spawn_poller(every: Duration) -> (std::sync::mpsc::Receiver<Vec<Reading>>, Arc<AtomicBool>)` — a thread that runs slow + fast reads every `every` and sends the merged list until the flag is set.
  - `setup.rs`: `pub fn run_setup() -> i32` and `pub fn run_uninstall(quiet: bool) -> i32`, following the spec's Install and Uninstall sections step by step (stop with `remote::stop_running(3 s, 2 s)`, `install::copy_exe`, config save keeping `language`, `autostart::set_autostart`, `install::write_uninstall_key`, `shortcut::create_shortcut`, spawn the installed exe; uninstall removes the Run value (`autostart::set_autostart(APP_NAME, false, …)`) and the `StartupApproved\Run` value (`reg::delete_value(autostart::APPROVED_KEY, APP_NAME)`), uninstall key, shortcut, `cleanup::data_dirs()`, then `cleanup::schedule_dir_removal(install_dir, own pid)`). Messages with `MessageBoxW` using Task 1 texts; update mode when `install::install_exists()`, warning via `newer_installed` when `install::installed_version()` is newer than `env!("CARGO_PKG_VERSION")`.
  - `main.rs`: `decide(&parse_args(std::env::args()), install::is_installed_exe_now(&current_exe), remote::is_running())` then the matching call; `Widget` calls `app::run(register)` with `register = !args.portable` (Task 9 adds the parameter; until then call `app::run()`).

- [ ] **Step 1: Failing tests** for `args.rs`: `parse_args_flags`, and `decide_table` covering every row of the spec's mode table plus `--portable` and `--uninstall --quiet`.
- [ ] **Step 2:** `.\scripts\dev.ps1 test -Package devices-status-widget -Slot t8` → FAIL. **Step 3:** Implement `args.rs`. **Step 4:** PASS. Commit `feat: ✨ decide how the exe starts`.
- [ ] **Step 5:** Move the readers to `readers.rs`; tests and `checkwin -Slot t8` PASS. Commit `refactor: ♻️ move device readers out of the app module`.
- [ ] **Step 6:** Implement `spawn_poller`, `setup.rs` and `main.rs`; `checkwin -Slot t8` clean; `wintest -Package devices-status-widget -Slot t8` PASS. Commit `feat: ✨ install, update and uninstall from the exe`.

---

### Task 9: Widget integration

**Files:** `crates/app/src/app.rs`

**Interfaces — Consumes:** Tasks 5, 6, 7, 8; `install`, `shortcut` from Task 2/3. **Produces:** `pub fn run(register: bool) -> i32` (main.rs updated to pass it).

- Menu `ChooseDevices` and `WM_REMOTE_PICKER` → `choose_devices()`: guarded by a `picker_open: Cell<bool>`; sets `TIMER_SLOW` to 5 000 ms and starts the slow reader now; `run_picker(None, &PickerOptions { mode: Choose, autostart: None, warning: None, .. }, PickerModel::new(Some(<current visible ids with names>)), poll)` where `poll` returns `Some(Self::all_readings)`; result `Some(ids)` → `set_visible(ids)`, `None` visible → new `set_visible_auto()` (config `visible = None`, `auto_visible = true`, saved); restores `TIMER_SLOW` to `SLOW_INTERVAL_MS`.
- Menu `Uninstall` → `MessageBoxW` yes/no with `UninstallConfirm`; on yes spawn `<current exe> --uninstall --quiet` (that process stops this widget).
- `WM_REMOTE_QUIT` → `host::quit()`.
- `run(register)`: when `register` and `!reg::key_exists(install::UNINSTALL_KEY)`, write the uninstall key and the shortcut for the current exe silently (errors only logged).
- `MSG_CLASS` comes from `host::MSG_CLASS`.

- [ ] **Step 1:** Implement; `checkwin -Slot t9` clean; `.\scripts\dev.ps1 test -Slot t9` and `wintest -Slot t9` PASS.
- [ ] **Step 2:** Commit `feat: ✨ choose devices and uninstall from the widget`.

---

### Task 10: Documentation

**Files:** `README.md`, `docs/architecture.md`, `CONTRIBUTING.md`

- README "Getting started": replace the PowerShell install and uninstall blocks with: download the exe (checksum note kept), open it, tick your devices, **Install**; SmartScreen note kept; update = open a newer exe; uninstall from *Settings → Apps* or the menu's **Uninstall…**; "Choose devices…" in the menu description. Keep the README under ~150 lines; remove the `readme-verified` line (the controller re-verifies it in Task 11).
- `docs/architecture.md`: a short "Install and start modes" section (mode table, where install pieces live, the two remote messages).
- `CONTRIBUTING.md`: run development builds with `--portable`.
- [ ] Commit `docs: 📝 document the built-in installer`.

---

### Task 11: Verification and review (controller)

- [ ] Whole-branch review by a fresh reviewer against the spec and the Review Focus list.
- [ ] `.\scripts\dev.ps1 test`, `checkwin`, `wintest`, `build` on the merged branch.
- [ ] Manual checks on Windows, with Víctor's permission before touching his real install: install from a copy in Downloads, update over a running 0.2.3 widget (fallback stop), Choose devices from the menu, uninstall from *Settings → Apps*; light and dark taskbar; 100 % and 150 % scale.
- [ ] Re-verify every README statement and write the `readme-verified` line.
