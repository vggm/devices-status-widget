//! Colors according to the taskbar theme: light ink on a dark taskbar and vice versa.

/// 8-bit RGBA color, not premultiplied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
    Rgba { r, g, b, a: 255 }
}

const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Rgba {
    Rgba { r, g, b, a }
}

impl Rgba {
    /// Simple relative luminance (0..1), like `_lum` in the Python tests.
    pub fn luminance(&self) -> f32 {
        (0.2126 * self.r as f32 + 0.7152 * self.g as f32 + 0.0722 * self.b as f32) / 255.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Base of fills, borders and stripes (used with transparency).
    pub ink_rgb: (u8, u8, u8),
    pub icon: Rgba,
    pub off: Rgba,
    pub pct: Rgba,
    pub bolt: Rgba,
    pub number: Rgba,
    pub number_low: Rgba,
    pub fill_mid: Rgba,
    pub fill_low: Rgba,
    pub border_low: Rgba,
}

impl Palette {
    /// Ink with alpha `a` (0..1), rounded like `round(a * 255)`.
    pub fn ink(&self, a: f32) -> Rgba {
        let (r, g, b) = self.ink_rgb;
        rgba(r, g, b, (a * 255.0).round().clamp(0.0, 255.0) as u8)
    }
}

static DARK: Palette = Palette {
    ink_rgb: (255, 255, 255),
    icon: rgb(0xe9, 0xe9, 0xe9),
    off: rgb(0x7a, 0x7a, 0x7a),
    pct: rgb(0xa8, 0xa8, 0xa8),
    bolt: rgb(0xFA, 0xC7, 0x75),
    number: rgb(0xf2, 0xf2, 0xf2),
    number_low: rgb(0xFC, 0xEB, 0xEB),
    fill_mid: rgba(239, 159, 39, 66),   // round(.26 * 255)
    fill_low: rgba(226, 75, 74, 97),    // round(.38 * 255)
    border_low: rgba(240, 149, 149, 115), // round(.45 * 255)
};

// Light taskbar (about #f3f3f3): same composition with black ink; amber and red are more
// saturated because a pale tint is indistinguishable on white.
static LIGHT: Palette = Palette {
    ink_rgb: (0, 0, 0),
    icon: rgb(0x1f, 0x1f, 0x1f),
    off: rgb(0x9a, 0x9a, 0x9a),
    pct: rgb(0x5f, 0x5f, 0x5f),
    bolt: rgb(0xC2, 0x7C, 0x0E),
    number: rgb(0x1a, 0x1a, 0x1a),
    number_low: rgb(0x8E, 0x1F, 0x1F),
    fill_mid: rgba(239, 159, 39, 97),  // round(.38 * 255)
    fill_low: rgba(226, 75, 74, 76),   // round(.30 * 255), Python rounds 76.5 to 76
    border_low: rgba(200, 60, 60, 140), // round(.55 * 255)
};

pub fn palette_for(light: bool) -> &'static Palette {
    if light {
        &LIGHT
    } else {
        &DARK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_taskbar_uses_dark_ink() {
        let light = palette_for(true);
        let dark = palette_for(false);
        assert!(light.number.luminance() < 0.3 && dark.number.luminance() > 0.8);
        assert!(light.ink(1.0).luminance() < 0.1 && dark.ink(1.0).luminance() > 0.9);
    }

    #[test]
    fn exact_colors_and_alphas() {
        let d = palette_for(false);
        assert_eq!(d.bolt, rgb(0xFA, 0xC7, 0x75));
        assert_eq!(d.fill_mid.a, 66);
        assert_eq!(d.fill_low.a, 97);
        assert_eq!(d.border_low.a, 115);
        assert_eq!(d.ink(0.055).a, 14);
        assert_eq!(d.ink(0.13).a, 33);
        assert_eq!(d.ink(0.07).a, 18);
        assert_eq!(d.ink(0.14).a, 36);
        assert_eq!(d.ink(0.16).a, 41);
        assert_eq!(d.ink(0.10).a, 26);
        let l = palette_for(true);
        assert_eq!(l.fill_mid.a, 97);
        assert_eq!(l.fill_low.a, 76);
        assert_eq!(l.border_low.a, 140);
        assert_eq!(l.icon, rgb(0x1f, 0x1f, 0x1f));
        assert!(std::ptr::eq(palette_for(true), palette_for(true)));
        assert!(!std::ptr::eq(palette_for(true), palette_for(false)));
    }
}
