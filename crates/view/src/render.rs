//! Drawing of the strip with Direct2D (DC render target over a premultiplied 32-bit DIB)
//! and DirectWrite.
use crate::layout::{
    battery_icon_def, charging_without_level, icon_def, text_of, IconDef, Layout, Prim, TextMeasure,
    BOLT_POINTS, CAP_H, ICON, INNER_GAP, PAD_L, PAD_V, PLACEHOLDER_W, STRIPE_BAND,
};
use crate::palette::{Palette, Rgba};
use dsw_core::{tier, Kind, Tier};
use std::ffi::c_void;
use windows::core::{Interface, BOOL, PCWSTR};
use windows::Foundation::Numerics::{Matrix3x2, Vector2};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

/// Premultiplied BGRA image, top-down.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub bgra_premul: Vec<u8>,
}

/// SPI_GETCLIENTAREAANIMATION; if the query fails, it is assumed enabled.
pub fn animations_enabled() -> bool {
    let mut flag = BOOL(1);
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut flag as *mut BOOL as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() {
        flag.as_bool()
    } else {
        true
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn color(c: Rgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: c.a as f32 / 255.0,
    }
}

fn mat(m11: f32, m12: f32, m21: f32, m22: f32, m31: f32, m32: f32) -> Matrix3x2 {
    Matrix3x2 { m11, m12, m21, m22, m31, m32 }
}

fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}

fn pt(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

struct TextStyle {
    format: IDWriteTextFormat,
    typography: Option<IDWriteTypography>,
    ascent: f32,
    descent: f32,
}

pub struct Renderer {
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    num: TextStyle,
    pct: TextStyle,
    stroke: ID2D1StrokeStyle,
    icons: [(Kind, Vec<ID2D1Geometry>); 3],
    battery: Vec<ID2D1Geometry>,
    cache: std::cell::RefCell<Option<Cache>>,
}

/// Font family to use: "Segoe UI Variable Text" if installed, otherwise "Segoe UI".
fn pick_family(dw: &IDWriteFactory) -> &'static str {
    const VARIABLE: &str = "Segoe UI Variable Text";
    unsafe {
        let mut coll: Option<IDWriteFontCollection> = None;
        if dw.GetSystemFontCollection(&mut coll, false).is_ok() {
            if let Some(coll) = coll {
                let name: Vec<u16> = VARIABLE.encode_utf16().chain(Some(0)).collect();
                let (mut idx, mut exists) = (0u32, BOOL(0));
                if coll.FindFamilyName(PCWSTR(name.as_ptr()), &mut idx, &mut exists).is_ok()
                    && exists.as_bool()
                {
                    return VARIABLE;
                }
            }
        }
    }
    "Segoe UI"
}

fn make_style(
    dw: &IDWriteFactory,
    family: &str,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
    tabular: bool,
) -> windows::core::Result<TextStyle> {
    unsafe {
        let fam: Vec<u16> = family.encode_utf16().chain(Some(0)).collect();
        let loc: Vec<u16> = "en-US".encode_utf16().chain(Some(0)).collect();
        let format = dw.CreateTextFormat(
            PCWSTR(fam.as_ptr()),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR(loc.as_ptr()),
        )?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        let typography = if tabular {
            let t = dw.CreateTypography()?;
            t.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            Some(t)
        } else {
            None
        };
        // Font ascent/descent (like QFontMetricsF) to center vertically.
        let (mut ascent, mut descent) = (size * 0.9, size * 0.2);
        let mut coll: Option<IDWriteFontCollection> = None;
        if dw.GetSystemFontCollection(&mut coll, false).is_ok() {
            if let Some(coll) = coll {
                let (mut idx, mut exists) = (0u32, BOOL(0));
                if coll.FindFamilyName(PCWSTR(fam.as_ptr()), &mut idx, &mut exists).is_ok()
                    && exists.as_bool()
                {
                    if let Ok(font) = coll.GetFontFamily(idx).and_then(|f| {
                        f.GetFirstMatchingFont(
                            weight,
                            DWRITE_FONT_STRETCH_NORMAL,
                            DWRITE_FONT_STYLE_NORMAL,
                        )
                    }) {
                        if let Ok(face) = font.CreateFontFace() {
                            let mut m = DWRITE_FONT_METRICS::default();
                            face.GetMetrics(&mut m);
                            if m.designUnitsPerEm > 0 {
                                let k = size / m.designUnitsPerEm as f32;
                                ascent = m.ascent as f32 * k;
                                descent = m.descent as f32 * k;
                            }
                        }
                    }
                }
            }
        }
        Ok(TextStyle { format, typography, ascent, descent })
    }
}

impl Renderer {
    pub fn new() -> windows::core::Result<Renderer> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let family = pick_family(&dw);
            let num = make_style(&dw, family, DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0, true)?;
            let pct = make_style(&dw, family, DWRITE_FONT_WEIGHT_REGULAR, 10.0, false)?;
            let props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                dashStyle: D2D1_DASH_STYLE_SOLID,
                dashOffset: 0.0,
            };
            let stroke = d2d.CreateStrokeStyle(&props, None)?;
            let icons = [
                (Kind::Headset, build_icon(&d2d, &icon_def(Kind::Headset))?),
                (Kind::Gamepad, build_icon(&d2d, &icon_def(Kind::Gamepad))?),
                (Kind::Mouse, build_icon(&d2d, &icon_def(Kind::Mouse))?),
            ];
            let battery = build_icon(&d2d, &battery_icon_def())?;
            Ok(Renderer { d2d, dw, num, pct, stroke, icons, battery, cache: std::cell::RefCell::new(None) })
        }
    }

    fn text_layout(
        &self,
        text: &str,
        style: &TextStyle,
    ) -> windows::core::Result<IDWriteTextLayout> {
        unsafe {
            let w = wide(text);
            let layout = self.dw.CreateTextLayout(&w, &style.format, 1000.0, 100.0)?;
            if let Some(t) = &style.typography {
                layout.SetTypography(
                    t,
                    DWRITE_TEXT_RANGE { startPosition: 0, length: w.len() as u32 },
                )?;
            }
            Ok(layout)
        }
    }

    fn text_width(&self, text: &str, style: &TextStyle) -> f32 {
        let go = || -> windows::core::Result<f32> {
            let l = self.text_layout(text, style)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            unsafe { l.GetMetrics(&mut m)? };
            Ok(m.widthIncludingTrailingWhitespace)
        };
        // Without DirectWrite to measure, a reasonable estimate avoids collapsing the capsule.
        go().unwrap_or(text.chars().count() as f32 * style.format_size_fallback())
    }

    fn icon_for(&self, kind: Kind) -> &[ID2D1Geometry] {
        let k = match kind {
            Kind::Other => Kind::Mouse,
            k => k,
        };
        self.icons.iter().find(|(kk, _)| *kk == k).map(|(_, g)| g.as_slice()).unwrap_or(&[])
    }

    /// Draws `layout` at `scale` (dpi/96).
    ///
    /// The image is exactly `ceil(layout.width × scale)` × `ceil(layout.height × scale)`
    /// (minimum 1): the app must size the window with `Image::width/height`, not recompute it.
    /// Capsules and 1 px borders snap to device pixels (sharp at 125 %, 150 %...). On failure
    /// (e.g. D2DERR_RECREATE_TARGET) it returns `Err`: the caller keeps the previous image;
    /// the next `render` recreates the target.
    pub fn render(
        &self,
        layout: &Layout,
        pal: &Palette,
        phase: f32,
        scale: f32,
    ) -> windows::core::Result<Image> {
        let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        let phase = if phase.is_finite() { phase.rem_euclid(1.0) } else { 0.0 };
        let pw = ((layout.width as f32 * scale).ceil() as u32).max(1);
        let ph = ((layout.height as f32 * scale).ceil() as u32).max(1);
        if pw > 16384 || ph > 16384 {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(0x80070057u32 as i32)));
        }
        let mut slot = self.cache.borrow_mut();
        if slot.as_ref().map(|c| (c.w, c.h)) != Some((pw, ph)) {
            *slot = None;
            *slot = Some(self.make_cache(pw, ph)?);
        }
        let result = match slot.as_ref() {
            Some(c) => unsafe { self.draw(c, layout, pal, phase, scale) },
            None => Err(windows::core::Error::from_hresult(windows::core::HRESULT(0x80004005u32 as i32))),
        };
        match result {
            Ok(()) => {
                let c = slot.as_ref().ok_or_else(windows::core::Error::empty)?;
                let len = pw as usize * ph as usize * 4;
                let data = unsafe { std::slice::from_raw_parts(c.bits as *const u8, len).to_vec() };
                Ok(Image { width: pw, height: ph, bgra_premul: data })
            }
            Err(e) => {
                *slot = None; // recreated on the next frame
                Err(e)
            }
        }
    }

    fn make_cache(&self, pw: u32, ph: u32) -> windows::core::Result<Cache> {
        unsafe {
            let hdc = CreateCompatibleDC(None);
            if hdc.is_invalid() {
                return Err(windows::core::Error::from_thread());
            }
            let dc = DcGuard(hdc);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: pw as i32,
                    biHeight: -(ph as i32), // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let dib = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let bmp = ObjGuard(dib.into());
            if bits.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            SelectObject(hdc, dib.into());
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = self.d2d.CreateDCRenderTarget(&props)?;
            rt.BindDC(hdc, &RECT { left: 0, top: 0, right: pw as i32, bottom: ph as i32 })?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let brush = rt.CreateSolidColorBrush(&color(Rgba { r: 0, g: 0, b: 0, a: 255 }), None)?;
            let layer = rt.CreateLayer(None)?;
            Ok(Cache { w: pw, h: ph, bits, brush, layer, rt, _dc: dc, _bmp: bmp })
        }
    }

    unsafe fn draw(
        &self,
        c: &Cache,
        layout: &Layout,
        pal: &Palette,
        phase: f32,
        scale: f32,
    ) -> windows::core::Result<()> {
        let rt = &c.rt;
        let base = mat(scale, 0.0, 0.0, scale, 0.0, 0.0);
        let ident = mat(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
        rt.BeginDraw();
        rt.SetTransform(&ident);
        // Almost invisible background (alpha 1/255): without it, Windows lets clicks pass through
        // fully transparent pixels.
        rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 / 255.0 }));
        let ctx = Ctx { rt, brush: &c.brush, layer: &c.layer, pal, scale, base, ident };
        let drawn = if layout.placeholder {
            self.paint_placeholder(&ctx)
        } else {
            layout
                .capsules
                .iter()
                .try_for_each(|cap| self.paint_capsule(&ctx, cap.x, cap.y, cap.w, &cap.reading, phase))
        };
        let end = rt.EndDraw(None, None);
        drawn?;
        end
    }

    fn stroke_geoms(&self, ctx: &Ctx, geoms: &[ID2D1Geometry], c: Rgba, width: f32) {
        unsafe {
            ctx.brush.SetColor(&color(c));
            for g in geoms {
                ctx.rt.DrawGeometry(g, ctx.brush, width, &self.stroke);
            }
        }
    }

    /// Logical rectangle -> whole device pixels (left, top, right, bottom).
    fn snap(ctx: &Ctx, x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
        let s = ctx.scale;
        let x0 = (x * s).round();
        let y0 = (y * s).round();
        let x1 = ((x + w) * s).round().max(x0 + 1.0);
        let y1 = ((y + h) * s).round().max(y0 + 1.0);
        (x0, y0, x1, y1)
    }

    /// Inner border of 1 device pixel, centered on half pixels.
    unsafe fn device_border(&self, ctx: &Ctx, d: (f32, f32, f32, f32), c: Rgba) {
        let r = ((d.3 - d.1) / 2.0 - 0.5).max(0.0);
        let inner = D2D1_ROUNDED_RECT {
            rect: rect(d.0 + 0.5, d.1 + 0.5, d.2 - 0.5, d.3 - 0.5),
            radiusX: r,
            radiusY: r,
        };
        ctx.brush.SetColor(&color(c));
        ctx.rt.DrawRoundedRectangle(&inner, ctx.brush, 1.0, None);
    }

    fn paint_placeholder(&self, ctx: &Ctx) -> windows::core::Result<()> {
        unsafe {
            let d = Self::snap(ctx, 0.0, PAD_V, PLACEHOLDER_W, CAP_H);
            self.device_border(ctx, d, ctx.pal.ink(0.14));
            let s = ctx.scale;
            let tx = (d.0 + d.2) / 2.0 / s - ICON / 2.0;
            let ty = (d.1 + d.3) / 2.0 / s - ICON / 2.0;
            ctx.rt.SetTransform(&ctx.translated(tx, ty));
            self.stroke_geoms(ctx, &self.battery, ctx.pal.off, 1.5);
            ctx.rt.SetTransform(&ctx.ident);
        }
        Ok(())
    }

    fn paint_capsule(
        &self,
        ctx: &Ctx,
        lx: f32,
        ly: f32,
        lw: f32,
        r: &dsw_core::Reading,
        phase: f32,
    ) -> windows::core::Result<()> {
        let pal = ctx.pal;
        let t = tier(r.percent);
        let s = ctx.scale;
        // Charging with no level is "on": the on frame (pill, normal border and icon colour) with
        // no level bar, and the bolt where the number goes.
        let no_level = charging_without_level(r);
        unsafe {
            let rt = ctx.rt;
            rt.SetTransform(&ctx.ident);
            let d = Self::snap(ctx, lx, ly, lw, CAP_H);
            let rad = (d.3 - d.1) / 2.0;
            let pill_rr = D2D1_ROUNDED_RECT { rect: rect(d.0, d.1, d.2, d.3), radiusX: rad, radiusY: rad };
            if t != Tier::Off || no_level {
                let pct = r.percent.unwrap_or(0).min(100) as f32;
                let pill = self.d2d.CreateRoundedRectangleGeometry(&pill_rr)?;
                ctx.brush.SetColor(&color(pal.ink(0.055)));
                rt.FillGeometry(&pill, ctx.brush, None);
                let fill_x1 = (d.0 + (d.2 - d.0) * pct / 100.0).round();
                if !no_level && fill_x1 > d.0 {
                    let fill_col = match t {
                        Tier::Mid => pal.fill_mid,
                        Tier::Low => pal.fill_low,
                        _ => pal.ink(0.13),
                    };
                    // fill = pill ∩ level rectangle
                    let fill_rect = self.d2d.CreateRectangleGeometry(&rect(d.0, d.1, fill_x1, d.3))?;
                    let fill_geom = self.combine(&pill, &fill_rect, D2D1_COMBINE_MODE_INTERSECT)?;
                    ctx.brush.SetColor(&color(fill_col));
                    rt.FillGeometry(&fill_geom, ctx.brush, None);
                    if r.charging {
                        self.paint_stripes(ctx, &fill_geom, (d.0 + d.2) / 2.0, (d.1 + d.3) / 2.0, lw, phase)?;
                    }
                }
            }

            let border = match t {
                Tier::Off if !no_level => pal.ink(0.14),
                Tier::Low => pal.border_low,
                _ => pal.ink(0.07),
            };
            self.device_border(ctx, d, border);

            // content in logical coordinates, anchored to the already snapped left edge
            let x = d.0 / s;
            let cy = (d.1 + d.3) / 2.0 / s;
            // icon (1.5 logical px stroke: proportional to the scale)
            rt.SetTransform(&ctx.translated(x + PAD_L, cy - ICON / 2.0));
            let icol = if t == Tier::Off && !no_level { pal.off } else { pal.icon };
            self.stroke_geoms(ctx, self.icon_for(r.kind), icol, 1.5);
            rt.SetTransform(&ctx.base);

            let tx = x + PAD_L + ICON + INNER_GAP;
            if no_level {
                self.paint_bolt(ctx, tx, cy)?;
                return Ok(());
            }

            // number
            let text = text_of(r);
            let num_col = match t {
                Tier::Off => pal.off,
                Tier::Low => pal.number_low,
                _ => pal.number,
            };
            let base_y = cy + (self.num.ascent - self.num.descent) / 2.0;
            let nl = self.text_layout(&text, &self.num)?;
            let nbase = line_baseline(&nl)?;
            ctx.brush.SetColor(&color(num_col));
            let oy = ((base_y - nbase) * s).round() / s;
            rt.DrawTextLayout(pt(tx, oy), &nl, ctx.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            let mut m = DWRITE_TEXT_METRICS::default();
            nl.GetMetrics(&mut m)?;
            let mut px = tx + m.widthIncludingTrailingWhitespace;

            if t != Tier::Off {
                px += 1.0;
                let pl = self.text_layout("%", &self.pct)?;
                let pbase = line_baseline(&pl)?;
                ctx.brush.SetColor(&color(pal.pct));
                let py = ((base_y - pbase) * s).round() / s;
                rt.DrawTextLayout(pt(px, py), &pl, ctx.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                let mut pm = DWRITE_TEXT_METRICS::default();
                pl.GetMetrics(&mut pm)?;
                px += pm.widthIncludingTrailingWhitespace;
                if r.charging {
                    self.paint_bolt(ctx, px + 4.0, cy)?;
                }
            }
        }
        Ok(())
    }

    fn combine(
        &self,
        a: &ID2D1Geometry,
        b: &ID2D1Geometry,
        mode: D2D1_COMBINE_MODE,
    ) -> windows::core::Result<ID2D1PathGeometry> {
        unsafe {
            let out = self.d2d.CreatePathGeometry()?;
            let sink = out.Open()?;
            a.CombineWithGeometry(b, mode, None, D2D1_DEFAULT_FLATTENING_TOLERANCE, &sink)?;
            sink.Close()?;
            Ok(out)
        }
    }

    /// 8 px bands tilted 25 degrees, shifting by one period. `cx`/`cy` in device pixels.
    fn paint_stripes(
        &self,
        ctx: &Ctx,
        mask: &ID2D1PathGeometry,
        cx: f32,
        cy: f32,
        width: f32,
        phase: f32,
    ) -> windows::core::Result<()> {
        unsafe {
            let rt = ctx.rt;
            let period = STRIPE_BAND * 2.0;
            let span = width + CAP_H + period * 2.0;
            let off = phase * period;
            let n = (span / period).floor() as i32 + 2;
            let mut params = D2D1_LAYER_PARAMETERS {
                contentBounds: rect(f32::MIN, f32::MIN, f32::MAX, f32::MAX),
                geometricMask: std::mem::ManuallyDrop::new(Some(mask.cast::<ID2D1Geometry>()?)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: mat(1.0, 0.0, 0.0, 1.0, 0.0, 0.0),
                opacity: 1.0,
                opacityBrush: std::mem::ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS_NONE,
            };
            rt.SetTransform(&ctx.ident);
            rt.PushLayer(&params, ctx.layer);
            std::mem::ManuallyDrop::drop(&mut params.geometricMask);
            // the mask is already in the strip's space; the rest uses the 25° rotation
            let (s, c) = 25.0f32.to_radians().sin_cos();
            let k = ctx.scale;
            rt.SetTransform(&mat(c * k, s * k, -s * k, c * k, cx, cy));
            for i in -n..n {
                let x0 = i as f32 * period + off;
                ctx.brush.SetColor(&color(ctx.pal.ink(0.16)));
                rt.FillRectangle(&rect(x0, -span, x0 + STRIPE_BAND, span), ctx.brush);
                ctx.brush.SetColor(&color(ctx.pal.ink(0.10)));
                rt.FillRectangle(
                    &rect(x0 + STRIPE_BAND, -span, x0 + 2.0 * STRIPE_BAND, span),
                    ctx.brush,
                );
            }
            rt.SetTransform(&ctx.ident);
            rt.PopLayer();
        }
        Ok(())
    }

    fn paint_bolt(&self, ctx: &Ctx, x: f32, cy: f32) -> windows::core::Result<()> {
        unsafe {
            let g = self.d2d.CreatePathGeometry()?;
            let sink = g.Open()?;
            let p = |i: usize| pt(x + BOLT_POINTS[i].0 * 0.95, cy - 5.5 + BOLT_POINTS[i].1);
            sink.BeginFigure(p(0), D2D1_FIGURE_BEGIN_FILLED);
            for i in 1..BOLT_POINTS.len() {
                sink.AddLine(p(i));
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            ctx.brush.SetColor(&color(ctx.pal.bolt));
            ctx.rt.FillGeometry(&g, ctx.brush, None);
        }
        Ok(())
    }
}

impl TextMeasure for Renderer {
    fn number_width(&self, text: &str) -> f32 {
        self.text_width(text, &self.num)
    }

    fn pct_width(&self) -> f32 {
        self.text_width("%", &self.pct)
    }
}

impl TextStyle {
    fn format_size_fallback(&self) -> f32 {
        unsafe { self.format.GetFontSize() * 0.6 }
    }
}

fn line_baseline(l: &IDWriteTextLayout) -> windows::core::Result<f32> {
    unsafe {
        let mut lm = [DWRITE_LINE_METRICS::default(); 1];
        let mut n = 0u32;
        l.GetLineMetrics(Some(&mut lm), &mut n)?;
        if n >= 1 {
            Ok(lm[0].baseline)
        } else {
            Err(windows::core::Error::from_hresult(windows::core::HRESULT(0x80004005u32 as i32)))
        }
    }
}

struct Ctx<'a> {
    rt: &'a ID2D1DCRenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    layer: &'a ID2D1Layer,
    pal: &'a Palette,
    scale: f32,
    base: Matrix3x2,
    ident: Matrix3x2,
}

impl Ctx<'_> {
    fn translated(&self, tx: f32, ty: f32) -> Matrix3x2 {
        mat(self.scale, 0.0, 0.0, self.scale, tx * self.scale, ty * self.scale)
    }
}

/// Drawing target reused while the size does not change. Field order = release order:
/// D2D objects first, then the DC and finally the DIB.
struct Cache {
    w: u32,
    h: u32,
    bits: *mut c_void,
    brush: ID2D1SolidColorBrush,
    layer: ID2D1Layer,
    rt: ID2D1DCRenderTarget,
    _dc: DcGuard,
    _bmp: ObjGuard,
}

struct DcGuard(HDC);
impl Drop for DcGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

struct ObjGuard(HGDIOBJ);
impl Drop for ObjGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0);
        }
    }
}

/// Converts the pure definition of an icon into Direct2D geometries (to stroke at 1.5 px).
fn build_icon(d2d: &ID2D1Factory, def: &IconDef) -> windows::core::Result<Vec<ID2D1Geometry>> {
    unsafe {
        let mut out: Vec<ID2D1Geometry> = Vec::new();
        let rrect = |x: f32, y: f32, w: f32, h: f32, r: f32| -> windows::core::Result<ID2D1RoundedRectangleGeometry> {
            d2d.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT {
                rect: rect(x, y, x + w, y + h),
                radiusX: r,
                radiusY: r,
            })
        };
        // merged body (gamepad)
        let mut body: Option<ID2D1Geometry> = None;
        for p in &def.union_group {
            if let Prim::RoundRect { x, y, w, h, r } = *p {
                let g: ID2D1Geometry = rrect(x, y, w, h, r)?.cast()?;
                body = Some(match body {
                    None => g,
                    Some(prev) => {
                        let path = d2d.CreatePathGeometry()?;
                        let sink = path.Open()?;
                        prev.CombineWithGeometry(
                            &g,
                            D2D1_COMBINE_MODE_UNION,
                            None,
                            D2D1_DEFAULT_FLATTENING_TOLERANCE,
                            &sink,
                        )?;
                        sink.Close()?;
                        path.cast()?
                    }
                });
            }
        }
        out.extend(body);

        // open strokes (consecutive MoveTo/LineTo/ArcTo) in a single path
        let path = d2d.CreatePathGeometry()?;
        let sink = path.Open()?;
        let mut open = false;
        let mut any = false;
        for p in &def.prims {
            match *p {
                Prim::MoveTo(x, y) => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                    sink.BeginFigure(pt(x, y), D2D1_FIGURE_BEGIN_HOLLOW);
                    open = true;
                    any = true;
                }
                Prim::LineTo(x, y) if open => sink.AddLine(pt(x, y)),
                Prim::ArcTo { x, y, w, h, start, sweep } if open => {
                    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
                    let a = (start + sweep).to_radians();
                    let end = (cx + w / 2.0 * a.cos(), cy - h / 2.0 * a.sin());
                    // Qt: counter-clockwise angles with y up; negative sweep = clockwise on screen
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: pt(end.0, end.1),
                        size: D2D_SIZE_F { width: w / 2.0, height: h / 2.0 },
                        rotationAngle: 0.0,
                        sweepDirection: if sweep < 0.0 {
                            D2D1_SWEEP_DIRECTION_CLOCKWISE
                        } else {
                            D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                        },
                        arcSize: if sweep.abs() > 180.0 {
                            D2D1_ARC_SIZE_LARGE
                        } else {
                            D2D1_ARC_SIZE_SMALL
                        },
                    });
                }
                _ => {}
            }
        }
        if open {
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        sink.Close()?;
        if any {
            out.push(path.cast()?);
        }

        // loose closed shapes
        for p in &def.prims {
            match *p {
                Prim::RoundRect { x, y, w, h, r } => out.push(rrect(x, y, w, h, r)?.cast()?),
                Prim::Ellipse { cx, cy, r } => {
                    let e = d2d.CreateEllipseGeometry(&D2D1_ELLIPSE {
                        point: pt(cx, cy),
                        radiusX: r,
                        radiusY: r,
                    })?;
                    out.push(e.cast()?);
                }
                _ => {}
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{layout, BOLT_W, PAD_R};
    use crate::palette::palette_for;
    use dsw_core::Reading;
    use std::time::SystemTime;

    fn rd(id: &str, kind: Kind, pc: Option<u8>, charging: bool) -> Reading {
        Reading {
            id: id.into(),
            name: id.into(),
            kind,
            percent: pc,
            charging,
            connected: pc.is_some(),
            read_at: SystemTime::now(),
        }
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    // ---- Minimal dependency-free PNG (deflate "stored" blocks) ----
    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }

    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend(data);
        out.extend(&body);
        out.extend(crc32(&body).to_be_bytes());
    }

    fn write_png(path: &std::path::Path, w: u32, h: u32, rgb: &[u8]) {
        let mut raw = Vec::new();
        for y in 0..h as usize {
            raw.push(0u8);
            raw.extend(&rgb[y * w as usize * 3..(y + 1) * w as usize * 3]);
        }
        let mut z = vec![0x78, 0x01];
        let mut chunks = raw.chunks(65535).peekable();
        while let Some(c) = chunks.next() {
            z.push(if chunks.peek().is_none() { 1 } else { 0 });
            z.extend((c.len() as u16).to_le_bytes());
            z.extend((!(c.len() as u16)).to_le_bytes());
            z.extend(c);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &x in &raw {
            a = (a + x as u32) % 65521;
            b = (b + a) % 65521;
        }
        z.extend(((b << 16) | a).to_be_bytes());
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut ihdr = Vec::new();
        ihdr.extend(w.to_be_bytes());
        ihdr.extend(h.to_be_bytes());
        ihdr.extend([8, 2, 0, 0, 0]);
        chunk(&mut png, b"IHDR", &ihdr);
        chunk(&mut png, b"IDAT", &z);
        chunk(&mut png, b"IEND", &[]);
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        std::fs::write(path, png).unwrap();
    }

    /// Composites over an opaque background (simulated taskbar).
    fn composite(img: &Image, bg: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::with_capacity(img.width as usize * img.height as usize * 3);
        for px in img.bgra_premul.chunks(4) {
            let inv = 255 - px[3] as u32;
            out.push((px[2] as u32 + bg[0] as u32 * inv / 255).min(255) as u8);
            out.push((px[1] as u32 + bg[1] as u32 * inv / 255).min(255) as u8);
            out.push((px[0] as u32 + bg[2] as u32 * inv / 255).min(255) as u8);
        }
        out
    }

    fn preview_dir() -> std::path::PathBuf {
        let mut p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        // rust/crates/view -> rust/dist/preview (on Windows the exe runs with the container path
        // missing: use the folder given by DSW_PREVIEW_DIR or, failing that, the one relative to the exe)
        if let Ok(d) = std::env::var("DSW_PREVIEW_DIR") {
            return d.into();
        }
        if let Ok(exe) = std::env::current_exe() {
            // rust/dist/wintest/t5/xxx.exe -> rust/dist/preview
            if let Some(dist) = exe.parent().and_then(|p| p.parent()).and_then(|p| p.parent()) {
                return dist.join("preview");
            }
        }
        p.push("preview");
        p
    }

    fn save(name: &str, img: &Image, light: bool) {
        let bg = if light { [0xf3, 0xf3, 0xf3] } else { [0x20, 0x20, 0x20] };
        write_png(
            &preview_dir().join(name),
            img.width,
            img.height,
            &composite(img, bg),
        );
    }

    fn check_basic(img: &Image, l: &Layout, scale: f32) {
        assert_eq!(img.width, (l.width as f32 * scale).ceil() as u32);
        assert_eq!(img.height, (l.height as f32 * scale).ceil() as u32);
        assert_eq!(img.bgra_premul.len(), (img.width * img.height * 4) as usize);
        // corner (outside the pill): alpha 1, not 0
        assert_eq!(img.bgra_premul[3], 1, "background alpha");
        assert!(img.bgra_premul.chunks(4).any(|p| p[3] > 100), "there are opaque pixels");
    }

    fn capsule_shapes(r: &Renderer) -> Vec<Reading> {
        let _ = r;
        vec![
            rd("m", Kind::Mouse, Some(100), false),
            rd("h", Kind::Headset, Some(37), false),
        ]
    }

    #[test]
    fn two_capsules_100_and_37() {
        let r = Renderer::new().expect("renderer");
        let readings = capsule_shapes(&r);
        let l = layout(&readings, &ids(&["m", "h"]), &r);
        assert_eq!(l.capsules.len(), 2);
        for (scale, tag) in [(1.0, "1x"), (1.25, "1_25x"), (1.5, "1_5x"), (3.0, "3x")] {
            for light in [false, true] {
                let img = r.render(&l, palette_for(light), 0.0, scale).unwrap();
                check_basic(&img, &l, scale);
                save(&format!("a_two_{}_{}.png", tag, if light { "light" } else { "dark" }), &img, light);
            }
        }
    }

    #[test]
    fn charging_capsule() {
        let r = Renderer::new().expect("renderer");
        let mut no_level = rd("h", Kind::Headset, None, true);
        no_level.connected = true;
        let readings = vec![rd("p", Kind::Gamepad, Some(60), true), rd("c", Kind::Headset, Some(12), true), no_level];
        let l = layout(&readings, &ids(&["p", "c", "h"]), &r);
        // the charging-without-level capsule is as wide as icon + bolt, with no number or "%"
        assert_eq!(l.capsules[2].w, PAD_L + ICON + INNER_GAP + BOLT_W + PAD_R);
        assert!(l.animate);
        for (scale, tag) in [(1.0, "1x"), (3.0, "3x")] {
            for light in [false, true] {
                let img = r.render(&l, palette_for(light), 0.3, scale).unwrap();
                check_basic(&img, &l, scale);
                save(&format!("b_charging_{}_{}.png", tag, if light { "light" } else { "dark" }), &img, light);
            }
        }
        // the animation changes pixels between phases
        let a = r.render(&l, palette_for(false), 0.0, 1.0).unwrap();
        let b = r.render(&l, palette_for(false), 0.5, 1.0).unwrap();
        assert_ne!(a.bgra_premul, b.bgra_premul);
    }

    #[test]
    fn placeholder_marker() {
        let r = Renderer::new().expect("renderer");
        let l = layout(&[], &[], &r);
        assert!(l.placeholder);
        for (scale, tag) in [(1.0, "1x"), (3.0, "3x")] {
            let img = r.render(&l, palette_for(false), 0.0, scale).unwrap();
            assert_eq!(img.width, (28.0 * scale) as u32);
            check_basic_placeholder(&img);
            save(&format!("c_empty_{}_dark.png", tag), &img, false);
        }
        let img = r.render(&l, palette_for(true), 0.0, 1.0).unwrap();
        save("c_empty_1x_light.png", &img, true);
    }

    fn check_basic_placeholder(img: &Image) {
        assert_eq!(img.bgra_premul[3], 1);
        assert!(img.bgra_premul.chunks(4).any(|p| p[3] > 20));
    }

    #[test]
    fn mixed_states_preview() {
        let r = Renderer::new().expect("renderer");
        let readings = vec![
            rd("mouse", Kind::Mouse, Some(25), false),
            rd("pad", Kind::Gamepad, Some(9), false),
            rd("hs", Kind::Headset, None, false),
            rd("x", Kind::Other, Some(80), true),
        ];
        let l = layout(&readings, &ids(&["mouse", "pad", "hs", "x"]), &r);
        for light in [false, true] {
            for (scale, tag) in [(1.0, "1x"), (3.0, "3x"), (1.5, "1_5x")] {
                let img = r.render(&l, palette_for(light), 0.5, scale).unwrap();
                check_basic(&img, &l, scale);
                save(&format!("d_states_{}_{}.png", tag, if light { "light" } else { "dark" }), &img, light);
            }
        }
    }

    #[test]
    fn capsule_is_visible_on_white_taskbar() {
        let r = Renderer::new().expect("renderer");
        let l = layout(&[rd("m", Kind::Mouse, Some(39), false)], &ids(&["m"]), &r);
        let img = r.render(&l, palette_for(true), 0.0, 1.0).unwrap();
        let rgb = composite(&img, [0xf3, 0xf3, 0xf3]);
        let darkest = rgb
            .chunks(3)
            .map(|p| (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0)
            .fold(f32::MAX, f32::min);
        assert!(darkest < 0.35, "darkest stroke {darkest}");
    }

    #[test]
    fn measure_is_plausible_and_tabular() {
        let r = Renderer::new().expect("renderer");
        let w1 = r.number_width("1");
        let w8 = r.number_width("8");
        assert!(w1 > 4.0 && w1 < 12.0, "w1 = {w1}");
        assert!((w1 - w8).abs() < 0.01, "tabular figures: {w1} vs {w8}");
        assert!(r.number_width("100") > r.number_width("10"));
        let p = r.pct_width();
        assert!(p > 4.0 && p < 12.0, "% = {p}");
    }

    #[test]
    fn size_is_ceil_and_phase_is_sanitised() {
        let r = Renderer::new().expect("renderer");
        let l = layout(&[rd("m", Kind::Mouse, Some(50), true)], &ids(&["m"]), &r);
        for scale in [1.0f32, 1.25, 1.5, 1.75, 2.0, 2.5] {
            let img = r.render(&l, palette_for(false), f32::NAN, scale).unwrap();
            assert_eq!(img.width, (l.width as f32 * scale).ceil() as u32);
            assert_eq!(img.height, (l.height as f32 * scale).ceil() as u32);
        }
        let a = r.render(&l, palette_for(false), 0.25, 1.0).unwrap();
        let b = r.render(&l, palette_for(false), 2.25, 1.0).unwrap();
        let n = r.render(&l, palette_for(false), f32::NAN, 1.0).unwrap();
        let z = r.render(&l, palette_for(false), 0.0, 1.0).unwrap();
        assert_eq!(a.bgra_premul, b.bgra_premul);
        assert_eq!(n.bgra_premul, z.bgra_premul);
    }

    /// At 125 %, 150 % and 175 % the 1 px border falls on a single device row
    /// (row y = round(2*scale)) and is not split across two.
    #[test]
    fn fractional_scale_border_is_sharp() {
        let r = Renderer::new().expect("renderer");
        let l = layout(&[rd("m", Kind::Mouse, Some(100), false)], &ids(&["m"]), &r);
        for scale in [1.25f32, 1.5, 1.75] {
            let img = r.render(&l, palette_for(false), 0.0, scale).unwrap();
            let w = img.width as usize;
            let top = (2.0 * scale).round() as usize;
            let mid = w / 2;
            let a = |y: usize| img.bgra_premul[(y * w + mid) * 4 + 3];
            assert_eq!(a(top - 1), 1, "scale {scale}: row above the border");
            assert!(a(top) > 1, "scale {scale}: border row");
            assert_ne!(a(top), a(top + 1), "scale {scale}: border on a single row");
            assert_eq!(a(top + 1), a(top + 2), "scale {scale}: uniform interior");
        }
    }

    /// Every capsule (also after the previous one's stripes/text) has the same border.
    #[test]
    fn border_row_is_same_for_every_capsule() {
        let r = Renderer::new().expect("renderer");
        let rds = vec![
            rd("a", Kind::Mouse, Some(60), true),
            rd("b", Kind::Mouse, Some(60), false),
            rd("c", Kind::Mouse, None, false),
        ];
        let l = layout(&rds, &ids(&["a", "b", "c"]), &r);
        let img = r.render(&l, palette_for(false), 0.2, 2.0).unwrap();
        let w = img.width as usize;
        let row = 2 * 2; // y = 2 logical * scale
        for c in &l.capsules {
            let x = ((c.x + c.w - 14.0) * 2.0) as usize;
            let above = img.bgra_premul[((row - 1) * w + x) * 4 + 3];
            let on = img.bgra_premul[(row * w + x) * 4 + 3];
            assert_eq!(above, 1);
            assert!(on > 1);
        }
    }

    #[test]
    fn animations_flag_does_not_panic() {
        let _ = animations_enabled();
    }

    #[test]
    fn zero_percent_and_hundred_do_not_fail() {
        let r = Renderer::new().expect("renderer");
        let readings = vec![rd("a", Kind::Mouse, Some(0), true), rd("b", Kind::Mouse, Some(100), true)];
        let l = layout(&readings, &ids(&["a", "b"]), &r);
        let img = r.render(&l, palette_for(false), 0.9, 2.0).unwrap();
        check_basic(&img, &l, 2.0);
    }
}
