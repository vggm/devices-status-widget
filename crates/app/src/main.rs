// GUI subsystem (no console) except in tests, so that `cargo test` prints.
#![cfg_attr(not(test), windows_subsystem = "windows")]

// `logfile::init`/`default_path` and `host`/`app` are only used on Windows.
#[cfg_attr(not(windows), allow(dead_code))]
mod logfile;
mod args;
mod menu;
mod picker;
mod reader;
mod summary;
#[cfg_attr(not(windows), allow(dead_code))]
mod tooltip;

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod host;
#[cfg(windows)]
mod picker_window;
#[cfg(windows)]
mod readers;
#[cfg(windows)]
mod remote;
#[cfg(windows)]
mod setup;
#[cfg(windows)]
mod view;

/// Asks the running widget to open its device window; it may still be creating its window.
#[cfg(windows)]
fn open_picker_in_running() -> i32 {
    for _ in 0..20 {
        if remote::open_picker_in_running() {
            return 0;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // Nothing to talk to: the widget went away meanwhile; start it ourselves.
    app::run()
}

#[cfg(windows)]
fn main() {
    use args::{decide, parse_args, Start};
    let args = parse_args(std::env::args());
    let exe = std::env::current_exe().unwrap_or_default();
    let code = match decide(&args, dsw_system::install::is_installed_exe_now(&exe), remote::is_running()) {
        Start::Uninstall { quiet } => setup::run_uninstall(quiet),
        // Task 9 passes `register = !args.portable` here.
        Start::Widget => app::run(),
        Start::Setup => setup::run_setup(),
        Start::OpenPickerInRunning => open_picker_in_running(),
    };
    std::process::exit(code);
}

#[cfg(not(windows))]
fn main() {}
