//! Taskbar, embedding of the strip and image delivery (port of
//! `placement.py` and `embed.py`).

pub mod placement;
#[cfg(windows)]
pub mod window;
