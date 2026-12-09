// Subsistema GUI (sin consola) salvo en los tests, para que `cargo test` imprima.
#![cfg_attr(not(test), windows_subsystem = "windows")]

// `logfile::init`/`default_path` y `host`/`app` solo se usan en Windows.
#[cfg_attr(not(windows), allow(dead_code))]
mod logfile;
mod menu;
mod reader;
mod summary;
#[cfg_attr(not(windows), allow(dead_code))]
mod tooltip;

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod host;
#[cfg(windows)]
mod view;

#[cfg(windows)]
fn main() {
    std::process::exit(app::run());
}

#[cfg(not(windows))]
fn main() {}
