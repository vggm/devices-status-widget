//! Pure layout of the strip (logical units, 96 dpi), texts, menu and tooltip.
use dsw_core::i18n::{percent_line, read_ago, tr, Lang, Text};
use dsw_core::{tier, Kind, Reading, Tier};
use std::collections::HashMap;
use std::time::SystemTime;

pub const CAP_H: f32 = 28.0;
pub const PLACEHOLDER_W: f32 = 28.0;
pub const PAD_V: f32 = 2.0;
pub const GAP: f32 = 6.0;
pub const PAD_L: f32 = 9.0;
pub const PAD_R: f32 = 11.0;
pub const INNER_GAP: f32 = 7.0;
pub const ICON: f32 = 16.0;
pub const STRIPE_PERIOD_S: f32 = 2.4;
pub const STRIPE_BAND: f32 = 8.0;

/// Text measurements (provided by DirectWrite on Windows; by a fake in the tests).
pub trait TextMeasure {
    /// Width of the number (13 px semibold, tabular figures) or of "—".
    fn number_width(&self, text: &str) -> f32;
    /// Width of the "%" (10 px regular).
    fn pct_width(&self) -> f32;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Capsule {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub reading: Reading,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    pub capsules: Vec<Capsule>,
    /// Nothing visible: a small marker so the menu is always reachable.
    pub placeholder: bool,
    /// Some capsule is charging (the app combines this with the Windows animation setting).
    pub animate: bool,
}

/// Number text of a reading: "—" if it is off.
pub fn text_of(r: &Reading) -> String {
    match r.percent {
        None => "—".to_string(),
        Some(p) => p.to_string(),
    }
}

/// Connected and charging but the device does not report its level: the capsule shows only the
/// icon and the bolt.
pub fn charging_without_level(r: &Reading) -> bool {
    r.connected && r.percent.is_none() && r.charging
}

/// Width of the bolt, drawn where the number would be.
pub const BOLT_W: f32 = 7.0;

pub fn capsule_width(r: &Reading, m: &dyn TextMeasure) -> f32 {
    if charging_without_level(r) {
        return PAD_L + ICON + INNER_GAP + BOLT_W + PAD_R;
    }
    let mut w = PAD_L + ICON + INNER_GAP + m.number_width(&text_of(r));
    if tier(r.percent) != Tier::Off {
        w += 1.0 + m.pct_width();
        if r.charging {
            w += 4.0 + BOLT_W;
        }
    }
    w + PAD_R
}

/// Like Python's `str.title()`: uppercase after any character that is not a letter.
fn title(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_letter = false;
    for c in s.chars() {
        if c.is_alphabetic() {
            if prev_letter {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
            prev_letter = true;
        } else {
            out.push(c);
            prev_letter = false;
        }
    }
    out
}

pub fn name_from_id(rid: &str) -> String {
    let replaced = rid.replace(['-', '_'], " ");
    let joined = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let t = title(&joined);
    if t.is_empty() {
        rid.to_string()
    } else {
        t
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `\bg(502|305|703|903)\b`
fn has_g_model(n: &str) -> bool {
    for model in ["g502", "g305", "g703", "g903"] {
        for (i, _) in n.match_indices(model) {
            let before = n[..i].chars().next_back();
            let after = n[i + model.len()..].chars().next();
            if !before.is_some_and(is_word) && !after.is_some_and(is_word) {
                return true;
            }
        }
    }
    false
}

/// Local copy of `dsw_system::bluetooth::kind_for` (that one is the official one; keep both in
/// sync).
pub fn kind_for(name: &str) -> Kind {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["mx master", "mx anywhere", "mx vertical", "mouse", "ratón", "raton", "superlight"])
        || has_g_model(&n)
    {
        return Kind::Mouse;
    }
    if has(&["buds", "headset", "cascos", "enco", "hyperx", "cloud"]) {
        return Kind::Headset;
    }
    if has(&["controller", "mando"]) {
        return Kind::Gamepad;
    }
    Kind::Other
}

/// "Off" reading for a visible id without a reading: the device never disappears.
pub fn off_reading_for_id(rid: &str) -> Reading {
    Reading::off(rid, name_from_id(rid), kind_for(rid))
}

/// Readings to draw: one per visible id (an "off" reading if there is no data).
pub fn shown(readings: &[Reading], visible_ids: &[String]) -> Vec<Reading> {
    let by_id: HashMap<&str, &Reading> = readings.iter().map(|r| (r.id.as_str(), r)).collect();
    visible_ids
        .iter()
        .map(|i| match by_id.get(i.as_str()) {
            Some(r) => (*r).clone(),
            None => off_reading_for_id(i),
        })
        .collect()
}

/// (id, name) of the readings and of the visible ids that have no reading.
pub fn menu_entries(readings: &[Reading], visible_ids: &[String]) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> =
        readings.iter().map(|r| (r.id.clone(), r.name.clone())).collect();
    let known: Vec<String> = entries.iter().map(|(i, _)| i.clone()).collect();
    for i in visible_ids {
        if !known.contains(i) {
            entries.push((i.clone(), name_from_id(i)));
        }
    }
    entries
}

/// The rows the device window starts ticked: the visible ids in the strip's order, with the
/// name from `entries` (or derived from the id when there is none).
pub fn preticked(visible: &[String], entries: &[(String, String)]) -> Vec<(String, String)> {
    visible
        .iter()
        .map(|id| {
            let name = entries.iter().find(|(i, _)| i == id).map_or_else(|| name_from_id(id), |(_, n)| n.clone());
            (id.clone(), name)
        })
        .collect()
}

pub fn layout(readings: &[Reading], visible_ids: &[String], m: &dyn TextMeasure) -> Layout {
    let shown = shown(readings, visible_ids);
    let mut capsules = Vec::with_capacity(shown.len());
    let mut x = 0.0f32;
    for r in shown.iter() {
        let w = capsule_width(r, m);
        capsules.push(Capsule { x, y: PAD_V, w, h: CAP_H, reading: r.clone() });
        x += w + GAP;
    }
    let placeholder = shown.is_empty();
    let total = if placeholder { PLACEHOLDER_W } else { (x - GAP).max(0.0) };
    let animate = shown.iter().any(|r| r.charging && tier(r.percent) != Tier::Off);
    Layout {
        width: total.ceil() as u32,
        height: (CAP_H + 2.0 * PAD_V) as u32,
        capsules,
        placeholder,
        animate,
    }
}

/// New list of visible ids after checking/unchecking `id` in the menu, keeping the
/// order of the known devices.
pub fn toggle_visible(
    visible_ids: &[String],
    entries: &[(String, String)],
    id: &str,
    on: bool,
) -> Vec<String> {
    let mut ids: Vec<String> = visible_ids.iter().filter(|i| *i != id).cloned().collect();
    if on {
        let mut order: Vec<String> = entries.iter().map(|(i, _)| i.clone()).collect();
        if !order.iter().any(|i| i == id) {
            order.push(id.to_string());
        }
        let keep = |i: &String| i == id || ids.contains(i);
        let mut out: Vec<String> = order.iter().filter(|i| keep(i)).cloned().collect();
        out.extend(ids.iter().filter(|i| !order.contains(i)).cloned());
        ids = out;
    }
    ids
}

/// Automatic mode (no list chosen yet): `visible` plus every device that is connected
/// (it reports a level, or is charging without one) and is not listed yet, in reading order. A
/// device that was adopted stays listed when it goes off, like a chosen one.
pub fn adopt_detected(visible: &[String], readings: &[Reading]) -> Vec<String> {
    let mut out = visible.to_vec();
    for r in readings {
        if r.connected && !out.contains(&r.id) {
            out.push(r.id.clone());
        }
    }
    out
}

/// Tooltip text of a capsule, in `lang`: name, then either the off message or the
/// percentage/charging line and how long ago the reading was taken.
pub fn tooltip_text(r: &Reading, now: SystemTime, lang: Lang) -> String {
    let ago = |r: &Reading| {
        let secs = now.duration_since(r.read_at).map(|d| d.as_secs()).unwrap_or(0);
        read_ago(lang, secs)
    };
    match r.percent {
        None if charging_without_level(r) => {
            format!("{}\n{}\n{}", r.name, tr(lang, Text::ChargingNoLevel), ago(r))
        }
        None => format!("{}\n{}", r.name, tr(lang, Text::OffOrDisconnected)),
        Some(p) => {
            format!("{}\n{}\n{}", r.name, percent_line(lang, p, r.charging), ago(r))
        }
    }
}

pub fn capsule_at(layout: &Layout, x: f32, y: f32) -> Option<&Capsule> {
    layout
        .capsules
        .iter()
        .find(|c| x >= c.x && x <= c.x + c.w && y >= c.y && y <= c.y + c.h)
}

// ---- icons (pure geometry; the renderer converts it to Direct2D) ---------------------

/// Path primitive of an icon, in a 16x16 box with origin (0, 0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Prim {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    /// Like Qt's `arcTo`: ellipse rectangle, start angle and sweep in degrees
    /// (counter-clockwise positive, 0 = 3 o'clock), continuing from the current point.
    ArcTo { x: f32, y: f32, w: f32, h: f32, start: f32, sweep: f32 },
    RoundRect { x: f32, y: f32, w: f32, h: f32, r: f32 },
    Ellipse { cx: f32, cy: f32, r: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct IconDef {
    /// Rounded rectangles merged into a single outline (gamepad body).
    pub union_group: Vec<Prim>,
    pub prims: Vec<Prim>,
}

fn rr(x: f32, y: f32, w: f32, h: f32, r: f32) -> Prim {
    Prim::RoundRect { x, y, w, h, r }
}

pub fn icon_def(kind: Kind) -> IconDef {
    match kind {
        Kind::Headset => IconDef {
            union_group: vec![],
            prims: vec![
                Prim::MoveTo(2.5, 11.0),
                Prim::LineTo(2.5, 8.0),
                Prim::ArcTo { x: 2.5, y: 1.5, w: 11.0, h: 13.0, start: 180.0, sweep: -180.0 },
                Prim::LineTo(13.5, 11.0),
                rr(2.0, 9.0, 3.0, 5.0, 1.2),
                rr(11.0, 9.0, 3.0, 5.0, 1.2),
            ],
        },
        Kind::Gamepad => IconDef {
            union_group: vec![
                rr(1.0, 4.0, 14.0, 7.0, 3.5),
                rr(1.5, 7.0, 4.5, 6.0, 2.2),
                rr(10.0, 7.0, 4.5, 6.0, 2.2),
            ],
            prims: vec![
                Prim::MoveTo(3.6, 7.5), // d-pad
                Prim::LineTo(6.4, 7.5),
                Prim::MoveTo(5.0, 6.1),
                Prim::LineTo(5.0, 8.9),
                Prim::Ellipse { cx: 10.6, cy: 6.9, r: 0.7 }, // buttons
                Prim::Ellipse { cx: 12.0, cy: 8.2, r: 0.7 },
            ],
        },
        // mouse (and generic)
        Kind::Mouse | Kind::Other => IconDef {
            union_group: vec![],
            prims: vec![
                rr(3.5, 1.0, 9.0, 14.0, 4.5),
                Prim::MoveTo(8.0, 1.0),
                Prim::LineTo(8.0, 6.0),
                Prim::MoveTo(3.5, 6.0),
                Prim::LineTo(12.5, 6.0),
            ],
        },
    }
}

/// Battery icon (outline + terminal) in a 16x16 box, for the empty marker.
pub fn battery_icon_def() -> IconDef {
    IconDef {
        union_group: vec![],
        prims: vec![rr(1.5, 4.5, 11.0, 7.0, 1.8), Prim::MoveTo(14.0, 7.0), Prim::LineTo(14.0, 9.0)],
    }
}

/// Bolt polygon, relative to the origin (x, cy - 5.5); x carries the 0.95 factor.
pub const BOLT_POINTS: [(f32, f32); 7] =
    [(4.5, 0.0), (0.0, 6.2), (3.0, 6.2), (2.2, 11.0), (7.0, 4.4), (3.9, 4.4), (5.5, 0.0)];

impl IconDef {
    /// Bounding box (x, y, width, height) of the primitives, ignoring stroke width.
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        let mut add = |x: f32, y: f32| {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        };
        for p in self.union_group.iter().chain(self.prims.iter()) {
            match *p {
                Prim::MoveTo(x, y) | Prim::LineTo(x, y) => add(x, y),
                Prim::RoundRect { x, y, w, h, .. } => {
                    add(x, y);
                    add(x + w, y + h);
                }
                Prim::Ellipse { cx, cy, r } => {
                    add(cx - r, cy - r);
                    add(cx + r, cy + r);
                }
                Prim::ArcTo { x, y, w, h, start, sweep } => {
                    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
                    let steps = 180;
                    for i in 0..=steps {
                        let a = (start + sweep * i as f32 / steps as f32).to_radians();
                        add(cx + w / 2.0 * a.cos(), cy - h / 2.0 * a.sin());
                    }
                }
            }
        }
        (x0, y0, x1 - x0, y1 - y0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preticked_follows_visible_order_with_entry_names() {
        let entries = vec![("a".to_string(), "Alpha".to_string()), ("b".to_string(), "Beta".to_string())];
        let visible = vec!["b".to_string(), "zz".to_string(), "a".to_string()];
        let got = preticked(&visible, &entries);
        let ids: Vec<&str> = got.iter().map(|(i, _)| i.as_str()).collect();
        assert_eq!(ids, ["b", "zz", "a"]);
        assert_eq!(got[0].1, "Beta");
        assert_eq!(got[1].1, name_from_id("zz"));
        assert_eq!(got[2].1, "Alpha");
    }

    struct Fake;
    impl TextMeasure for Fake {
        fn number_width(&self, text: &str) -> f32 {
            8.0 * text.chars().count() as f32
        }
        fn pct_width(&self) -> f32 {
            7.0
        }
    }

    fn r(i: &str, name: &str, pc: Option<u8>) -> Reading {
        Reading {
            id: i.into(),
            name: name.into(),
            kind: Kind::Mouse,
            percent: pc,
            charging: false,
            connected: pc.is_some(),
            read_at: SystemTime::now(),
        }
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn name_and_kind_from_id() {
        assert_eq!(name_from_id("hyperx-cloud-flight"), "Hyperx Cloud Flight");
        let r = off_reading_for_id("g502 x plus");
        assert_eq!(
            (r.name.as_str(), r.kind, r.percent, r.connected),
            ("G502 X Plus", Kind::Mouse, None, false)
        );
        assert_eq!(off_reading_for_id("hyperx-cloud-flight").kind, Kind::Headset);
    }

    #[test]
    fn kind_for_rules() {
        assert_eq!(kind_for("xbox wireless controller"), Kind::Gamepad);
        assert_eq!(kind_for("MX Master 3S"), Kind::Mouse);
        assert_eq!(kind_for("g502 x plus"), Kind::Mouse);
        assert_eq!(kind_for("g5020"), Kind::Other);
        assert_eq!(kind_for("Ratón Bluetooth"), Kind::Mouse);
        assert_eq!(kind_for("Galaxy Buds"), Kind::Headset);
        assert_eq!(kind_for("teclado"), Kind::Other);
    }

    #[test]
    fn visible_id_without_reading_is_drawn_off_and_in_menu() {
        let vis = s(&["g502 x plus", "hyperx-cloud-flight"]);
        let rd = [r("hyperx-cloud-flight", "HyperX Cloud Flight", Some(80))];
        let sh = shown(&rd, &vis);
        assert_eq!(
            sh.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            ["g502 x plus", "hyperx-cloud-flight"]
        );
        assert_eq!(sh[0].percent, None);
        assert!(menu_entries(&rd, &vis)
            .contains(&("g502 x plus".to_string(), "G502 X Plus".to_string())));
        assert_eq!(layout(&rd, &vis, &Fake).capsules.len(), 2);
    }

    #[test]
    fn adopt_detected_adds_only_connected_devices() {
        let rd = [r("mouse", "Mouse", Some(40)), r("old buds", "Old Buds", None), r("pad", "Pad", Some(90))];
        assert_eq!(adopt_detected(&[], &rd), s(&["mouse", "pad"]));
        // Already listed ids keep their place, including one that is now off.
        let rd2 = [r("mouse", "Mouse", None), r("pad", "Pad", Some(90)), r("headset", "Headset", Some(10))];
        assert_eq!(adopt_detected(&s(&["pad", "mouse"]), &rd2), s(&["pad", "mouse", "headset"]));
        assert_eq!(adopt_detected(&s(&["a"]), &[]), s(&["a"]));
    }

    #[test]
    fn empty_strip_is_placeholder() {
        let l = layout(&[], &[], &Fake);
        assert!(l.placeholder && l.width == 28 && l.height == 32 && !l.animate);
        let l2 = layout(&[r("a", "A", Some(50))], &s(&["a"]), &Fake);
        assert!(!l2.placeholder);
        // 9 + 16 + 7 + 16 + 1 + 7 + 11 = 67
        assert_eq!(l2.width, 67);
        assert_eq!(l2.capsules[0].y, 2.0);
    }

    #[test]
    fn widths_charging_and_off() {
        let mut c = r("a", "A", Some(5));
        c.charging = true;
        let l = layout(&[c, r("b", "B", None)], &s(&["a", "b"]), &Fake);
        assert!(l.animate);
        // a: 9+16+7+8+1+7+11+11 = 70; b: 9+16+7+8+11 = 51; total 70+6+51
        assert_eq!(l.capsules[0].w, 70.0);
        assert_eq!(l.capsules[1].w, 51.0);
        assert_eq!(l.capsules[1].x, 76.0);
        assert_eq!(l.width, 127);
        assert_eq!(text_of(&l.capsules[1].reading), "—");
    }

    fn charging_no_level() -> Reading {
        let mut c = r("a", "A", None);
        c.charging = true;
        c.connected = true;
        c
    }

    #[test]
    fn charging_without_level_has_icon_and_bolt_only() {
        let c = charging_no_level();
        assert!(charging_without_level(&c));
        assert!(!charging_without_level(&r("a", "A", None)));
        // charging but not connected is just off
        let mut off = r("a", "A", None);
        off.charging = true;
        assert!(!charging_without_level(&off));
        assert!(!charging_without_level(&r("a", "A", Some(5))));
        let l = layout(&[c], &s(&["a"]), &Fake);
        // 9 + 16 + 7 + 7 (bolt) + 11 = 50: no number, no "%"
        assert_eq!(l.capsules[0].w, 50.0);
        assert!(!l.animate);
    }

    #[test]
    fn tooltip_charging_without_level() {
        let now = SystemTime::now();
        let mut c = charging_no_level();
        c.read_at = now - std::time::Duration::from_secs(3);
        assert_eq!(tooltip_text(&c, now, Lang::En), "A\nCharging (level shown when unplugged)\nRead 3 s ago");
        assert_eq!(tooltip_text(&c, now, Lang::Es), "A\nCargando (el nivel se ve al desenchufar)\nLeído hace 3 s");
    }

    #[test]
    fn adopt_detected_adopts_a_device_first_seen_charging() {
        assert_eq!(adopt_detected(&[], &[charging_no_level()]), s(&["a"]));
    }

    #[test]
    fn off_charging_does_not_animate() {
        let mut c = r("a", "A", None);
        c.charging = true;
        assert!(!layout(&[c], &s(&["a"]), &Fake).animate);
    }

    #[test]
    fn toggle_on_unread_id_keeps_it() {
        let got = toggle_visible(&[], &menu_entries(&[], &[]), "g502 x plus", true);
        assert_eq!(got, s(&["g502 x plus"]));
    }

    #[test]
    fn toggle_keeps_known_order_and_off_removes() {
        let rd = [r("a", "A", Some(1)), r("b", "B", Some(2)), r("c", "C", Some(3))];
        let entries = menu_entries(&rd, &s(&["a", "c"]));
        assert_eq!(toggle_visible(&s(&["a", "c"]), &entries, "b", true), s(&["a", "b", "c"]));
        assert_eq!(toggle_visible(&s(&["a", "b", "c"]), &entries, "b", false), s(&["a", "c"]));
        // a previously unknown id stays at the end
        assert_eq!(toggle_visible(&s(&["zz", "c"]), &entries, "a", true), s(&["a", "c", "zz"]));
    }

    #[test]
    fn tooltip_texts() {
        let now = SystemTime::now();
        let off = r("a", "A", None);
        assert_eq!(tooltip_text(&off, now, Lang::En), "A\nOff or disconnected");
        assert_eq!(tooltip_text(&off, now, Lang::Es), "A\nApagado o desconectado");
        let mut on = r("a", "A", Some(42));
        on.read_at = now - std::time::Duration::from_secs(7);
        assert_eq!(tooltip_text(&on, now, Lang::En), "A\n42 % · not charging\nRead 7 s ago");
        assert_eq!(tooltip_text(&on, now, Lang::Es), "A\n42 % · sin cargar\nLeído hace 7 s");
        on.charging = true;
        on.read_at = now + std::time::Duration::from_secs(5); // future time: 0 s
        assert_eq!(tooltip_text(&on, now, Lang::En), "A\n42 % · charging\nRead 0 s ago");
        assert_eq!(tooltip_text(&on, now, Lang::Es), "A\n42 % · cargando\nLeído hace 0 s");
    }

    #[test]
    fn hit_testing() {
        let l = layout(&[r("a", "A", Some(50))], &s(&["a"]), &Fake);
        assert!(capsule_at(&l, 10.0, 10.0).is_some());
        assert!(capsule_at(&l, 10.0, 0.5).is_none());
        assert!(capsule_at(&l, 200.0, 10.0).is_none());
    }

    #[test]
    fn gamepad_has_its_own_icon() {
        // The gamepad is wider than tall; the mouse is taller than wide.
        let (_, _, pw, ph) = icon_def(Kind::Gamepad).bounds();
        let (_, _, mw, mh) = icon_def(Kind::Mouse).bounds();
        assert!(pw > ph);
        assert!(mh > mw);
        let (x, y, w, h) = icon_def(Kind::Headset).bounds();
        assert!(x >= 2.0 - 1e-3 && y >= 1.5 - 1e-3 && x + w <= 14.0 + 1e-3 && y + h <= 14.0 + 1e-3);
    }
}
