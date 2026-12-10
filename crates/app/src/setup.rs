//! Install, update and uninstall flows.
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use dsw_core::i18n::{newer_installed, tr, Lang, Text};
use dsw_core::Reading;
use dsw_system::autostart::{self, same_path, APP_NAME};
use dsw_system::config::{default_path, load_config, migrate_legacy_default, save_config, Config};
use dsw_system::{cleanup, install, os_lang, reg, shortcut};
use windows::core::HSTRING;
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_ICONERROR, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_YESNO,
};

use crate::picker::{PickerMode, PickerModel};
use crate::picker_window::{run_picker, PickerOptions};
use crate::{host, logfile, readers, remote};

const TITLE: &str = "Devices Status Widget";
/// The device window refreshes its rows this often while it is open.
const POLL_EVERY: Duration = Duration::from_secs(5);
/// How long `stop_running` waits for a polite quit, then for the terminated process.
const STOP_GRACE: Duration = Duration::from_secs(3);
const STOP_KILL_WAIT: Duration = Duration::from_secs(2);
/// After the process is gone, how long the single-instance mutex may take to disappear.
const MUTEX_WAIT: Duration = Duration::from_secs(3);
/// Copy attempts while a just-stopped process may still hold the exe.
const COPY_ATTEMPTS: u32 = 5;
const COPY_RETRY_WAIT: Duration = Duration::from_millis(500);
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

fn message(text: &str, style: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE) -> bool {
    // SAFETY: both strings outlive the call; no owner window.
    let answer = unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(TITLE), style | MB_SETFOREGROUND) };
    answer == IDYES
}

fn show_error(text: &str) {
    message(text, MB_OK | MB_ICONERROR);
}

fn show_warning(text: &str) {
    message(text, MB_OK | MB_ICONWARNING);
}

/// `heading` followed by one line per item.
fn list_message(heading: &str, items: &[String]) -> String {
    let mut s = heading.to_string();
    for i in items {
        s.push_str("\n- ");
        s.push_str(i);
    }
    s
}

/// Waits until no widget holds the single-instance mutex, up to `limit`.
fn wait_not_running(limit: Duration) -> bool {
    let t0 = Instant::now();
    while remote::is_running() {
        if t0.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// Stops the running widget (politely, then by terminating exactly that process) and waits for it
/// to be gone. Err = the sentence for the user (the technical detail goes to the log only).
fn stop_widget(lang: Lang) -> Result<(), String> {
    let result = remote::stop_running(STOP_GRACE, STOP_KILL_WAIT).and_then(|()| {
        if wait_not_running(MUTEX_WAIT) {
            Ok(())
        } else {
            Err("the widget is still running".to_string())
        }
    });
    result.map_err(|detail| {
        logfile::write(&format!("could not stop the widget: {detail}"));
        tr(lang, Text::StopWidgetFailed).to_string()
    })
}

/// The language the setup messages use: the saved setting, else the system's.
fn current_lang(cfg: &Config) -> Lang {
    cfg.language.resolve(os_lang())
}

fn copy_with_retries(src: &Path, dst: &Path) -> std::io::Result<()> {
    let mut last = Ok(());
    for attempt in 0..COPY_ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(COPY_RETRY_WAIT);
        }
        last = install::copy_exe(src, dst);
        if last.is_ok() {
            break;
        }
    }
    last
}

/// Starts the installed exe on its own, without arguments, detached from this process.
fn start_installed(exe: &Path) -> std::io::Result<()> {
    std::process::Command::new(exe)
        .current_dir(install::install_dir())
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map(|_| ())
}

/// Shows the device window (install or update mode) and installs. Returns the exit code.
pub fn run_setup() -> i32 {
    host::set_dpi_aware();
    let _ = logfile::init(&logfile::default_path());
    logfile::write("setup: start");
    if let Err(e) = migrate_legacy_default() {
        logfile::write(&format!("setup: legacy config migration failed: {e}"));
    }
    let cfg_path = default_path();
    let cfg = load_config(&cfg_path);
        let lang = current_lang(&cfg);
    let target = install::installed_exe();

    let update = install::install_exists();
    // Update mode without a saved list stays automatic unless the user changes a tick.
    let keep_automatic = update && cfg.visible.is_none();
    let mode = if update { PickerMode::Update } else { PickerMode::Install };
    let warning = install::installed_version()
        .filter(|v| install::version_newer(v, env!("CARGO_PKG_VERSION")))
        .map(|v| newer_installed(lang, &v));
    // A saved list is always shown ticked; without one (automatic mode) the connected devices are.
    let preticked = cfg
        .visible
        .as_ref()
        .map(|ids| ids.iter().map(|id| (id.clone(), dsw_view::layout::name_from_id(id))).collect());
    let opts = PickerOptions {
        lang,
        mode,
        autostart: Some(if update { autostart::is_autostart(APP_NAME, &target) } else { true }),
        warning,
    };

    let (rx, stop_poller) = readers::spawn_poller(POLL_EVERY);
    let mut poll = || -> Option<Vec<Reading>> { rx.try_iter().last() };
    let outcome = run_picker(None, &opts, PickerModel::new(preticked), &mut poll);
    stop_poller.store(true, Ordering::Relaxed);
    let Some(outcome) = outcome else {
        logfile::write("setup: cancelled");
        return 0;
    };
    let want_autostart = outcome.autostart.unwrap_or(opts.autostart.unwrap_or(true));

    // 1. Stop the running widget (it holds the exe).
    let was_running = remote::is_running();
    if let Err(text) = stop_widget(lang) {
        show_error(&format!("{}\n{text}", tr(lang, Text::InstallError)));
        return 1;
    }
    // From here a failure leaves the previous install, which must not stay stopped.
    let restart_previous = || {
        if was_running && target.exists() {
            if let Err(e) = start_installed(&target) {
                logfile::write(&format!("setup: restarting the previous widget failed: {e}"));
            }
        }
    };

    // 2. Copy the exe (skipped if this already is the installed file).
    let src = std::env::current_exe().unwrap_or_default();
    if !same_path(&src.to_string_lossy(), &target.to_string_lossy()) {
        if let Err(e) = copy_with_retries(&src, &target) {
            logfile::write(&format!("setup: copying the exe failed: {e}"));
            restart_previous();
            show_error(&format!("{}\n{e}", tr(lang, Text::InstallError)));
            return 1;
        }
    }

    // 3. Save the config, keeping the language (reloaded: the file may have changed meanwhile).
    let mut cfg = load_config(&cfg_path);
    // Devices that happened to be off during an automatic-mode update must not be dropped for good.
    cfg.visible = if keep_automatic && !outcome.changed { None } else { outcome.visible };
    if let Err(e) = save_config(&cfg, &cfg_path) {
        logfile::write(&format!("setup: saving the config failed: {e}"));
        restart_previous();
        show_error(&format!("{}\n{e}", tr(lang, Text::InstallError)));
        return 1;
    }

    // 4-6. Steps that only warn when they fail.
    let mut failed: Vec<String> = Vec::new();
    let mut note = |what: &str, r: std::io::Result<()>| {
        if let Err(e) = r {
            logfile::write(&format!("setup: {what} failed: {e}"));
            failed.push(format!("{what}: {e}"));
        }
    };
    note(tr(lang, Text::MenuStartWithWindows), autostart::set_autostart(APP_NAME, want_autostart, &target));
    note(tr(lang, Text::AppsEntry), install::write_uninstall_key(&target, env!("CARGO_PKG_VERSION")));
    note(tr(lang, Text::StartMenuShortcut), shortcut::create_shortcut(&shortcut::start_menu_shortcut(), &target));

    // 7. Start the installed widget.
    if let Err(e) = start_installed(&target) {
        logfile::write(&format!("setup: starting the widget failed: {e}"));
        failed.push(format!("{}: {e}", tr(lang, Text::StartWidgetStep)));
    }
    logfile::write("setup: done");

    if !failed.is_empty() {
        show_warning(&list_message(tr(lang, Text::InstallWarning), &failed));
    }
    0
}

/// Removes the install, the settings and the shortcut. Returns the exit code.
pub fn run_uninstall(quiet: bool) -> i32 {
    // The shortcut and Explorer start the exe with the install folder as working folder, and a
    // folder in use cannot be removed.
    let _ = std::env::set_current_dir(std::env::temp_dir());
    host::set_dpi_aware();
    // No log file here: it lives in a folder this very function deletes.
    let lang = current_lang(&load_config(&default_path()));
    if !quiet && !message(tr(lang, Text::UninstallConfirm), MB_YESNO | MB_ICONQUESTION) {
        return 0;
    }
    if let Err(text) = stop_widget(lang) {
        if !quiet {
            show_error(&format!("{}\n{text}", tr(lang, Text::UninstallError)));
        }
        return 1;
    }

    let mut failed: Vec<String> = Vec::new();
    let target = install::installed_exe();
    if let Err(e) = autostart::set_autostart(APP_NAME, false, &target) {
        failed.push(format!("{}: {e}", tr(lang, Text::MenuStartWithWindows)));
    }
    reg::delete_value(autostart::APPROVED_KEY, APP_NAME);
    // The old identity's Run value, Task Manager mark and Startup shortcut.
    for legacy in autostart::LEGACY_APP_NAMES {
        if let Err(e) = autostart::set_autostart(legacy, false, &target) {
            failed.push(format!("{}: {e}", tr(lang, Text::MenuStartWithWindows)));
        }
        reg::delete_value(autostart::APPROVED_KEY, legacy);
    }
    if let Err(e) = install::remove_uninstall_key() {
        failed.push(format!("{}: {e}", tr(lang, Text::AppsEntry)));
    }
    if let Err(e) = shortcut::remove_shortcut(&shortcut::start_menu_shortcut()) {
        failed.push(format!("{}: {e}", tr(lang, Text::StartMenuShortcut)));
    }
    failed.extend(cleanup::remove_dirs(&cleanup::data_dirs()));
    // The error box (if any) is closed before the folder removal is scheduled: the helper only
    // waits a limited time for this process to exit.
    if !failed.is_empty() && !quiet {
        show_error(&list_message(tr(lang, Text::UninstallError), &failed));
    }
    // The exe cannot delete itself while it runs: a helper removes the folder once we are gone.
    if let Err(e) = cleanup::schedule_dir_removal(&install::install_dir(), std::process::id()) {
        failed.push(format!("{}: {e}", install::install_dir().display()));
        if !quiet {
            show_error(&list_message(tr(lang, Text::UninstallError), &failed[failed.len() - 1..]));
        }
    }
    i32::from(!failed.is_empty())
}
