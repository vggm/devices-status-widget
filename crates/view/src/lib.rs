//! Vista de la tira de cápsulas: paleta, maquetación (pura) y dibujo con Direct2D.
pub mod layout;
pub mod palette;
#[cfg(windows)]
pub mod render;

pub use palette::{palette_for, Palette, Rgba};
