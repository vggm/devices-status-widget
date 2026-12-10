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

#[cfg(windows)]
fn main() {
    std::process::exit(app::run());
}

#[cfg(not(windows))]
fn main() {}
