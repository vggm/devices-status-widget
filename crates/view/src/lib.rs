//! View of the capsule strip: palette, (pure) layout and drawing with Direct2D.
pub mod layout;
pub mod palette;
#[cfg(windows)]
pub mod render;

pub use palette::{palette_for, Palette, Rgba};
