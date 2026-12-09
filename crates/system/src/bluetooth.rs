//! Battery reader for Bluetooth devices via SetupAPI (read-only).
//!
//! Windows publishes the battery of paired Bluetooth devices in the property
//! `{104EA319-6EE2-4701-BD47-8DDBF425BBE5}, 2` (byte) of the device node, and keeps the last
//! value even when the device is switched off. The current connection state is reflected by
//! `{83DA6326-97A6-4088-9453-A1923F573B29}, 15`; the node holding the battery does not always
//! carry that flag, so a device counts as connected if any node with the same ContainerId has it.
//! A battery value of a disconnected device is NEVER returned (percent = None).
use dsw_core::{Kind, Reading};
use std::collections::{HashMap, HashSet};
use std::time::SystemTime;

const SUFFIXES: [&str; 3] = ["hands-free ag", "avrcp transport", "m"];

/// Repeatedly strips the known suffixes (case-insensitive comparison).
fn strip_suffixes(s: &str) -> String {
    let mut s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    loop {
        let lower = s.to_lowercase();
        let mut changed = false;
        for suf in SUFFIXES {
            let tail = format!(" {suf}");
            if lower.ends_with(&tail) {
                // The suffixes are ASCII: the byte length matches in the original.
                let keep = s.len() - tail.len();
                s = s[..keep].trim_end().to_string();
                changed = true;
                break;
            }
        }
        if !changed {
            return s;
        }
    }
}

/// Lowercase, without the 'Hands-Free AG', 'Avrcp Transport' or trailing ' M' suffixes.
pub fn normalize_name(name: &str) -> String {
    strip_suffixes(name).to_lowercase()
}

/// Display name: strips the same suffixes as `normalize_name` (keeps the original case).
pub fn display_name(name: &str) -> String {
    strip_suffixes(name)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Equivalent to `\bg(502|305|703|903)\b`.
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

pub fn kind_for(name: &str) -> Kind {
    let n = name.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| n.contains(w));
    // Spanish keywords (ratón, cascos, mando) are intentional: Windows names can be localized.
    if any(&["mx master", "mx anywhere", "mx vertical", "mouse", "ratón", "raton", "superlight"])
        || has_g_model(&n)
    {
        return Kind::Mouse;
    }
    if any(&["buds", "headset", "cascos", "enco", "hyperx", "cloud"]) {
        return Kind::Headset;
    }
    if any(&["controller", "mando"]) {
        return Kind::Gamepad;
    }
    Kind::Other
}

fn rank(r: &Reading) -> (bool, i32) {
    (r.connected, r.percent.map_or(-1, i32::from))
}

/// One reading per `id`: prefers connected; among equals, the highest percent.
/// Keeps the order in which each id first appeared.
pub fn dedupe(readings: Vec<Reading>) -> Vec<Reading> {
    let mut order: Vec<String> = Vec::new();
    let mut best: HashMap<String, Reading> = HashMap::new();
    for r in readings {
        match best.get(&r.id) {
            None => {
                order.push(r.id.clone());
                best.insert(r.id.clone(), r);
            }
            Some(cur) if rank(&r) > rank(cur) => {
                best.insert(r.id.clone(), r);
            }
            _ => {}
        }
    }
    order.into_iter().filter_map(|id| best.remove(&id)).collect()
}

/// A node with a battery: (name, battery 0-100, ContainerId, its own connection flag).
pub type BatteryNode = (String, u8, Option<String>, bool);

/// Applies the connection rule by ContainerId: (name, battery, connected).
pub fn resolve_connected(
    nodes: Vec<BatteryNode>,
    connected_containers: &HashSet<String>,
) -> Vec<(String, u8, bool)> {
    nodes
        .into_iter()
        .map(|(name, battery, container, flag)| {
            let by_container = container.is_some_and(|c| connected_containers.contains(&c));
            (name, battery, flag || by_container)
        })
        .collect()
}

/// Converts the (name, battery, connected) tuples into deduplicated readings.
pub fn readings_from_raw(raw: Vec<(String, u8, bool)>, now: SystemTime) -> Vec<Reading> {
    let out = raw
        .into_iter()
        .map(|(name, battery, connected)| {
            let clean = display_name(&name);
            let shown = if clean.trim().is_empty() { name.clone() } else { clean.trim().to_string() };
            Reading {
                id: normalize_name(&name),
                name: shown,
                kind: kind_for(&name),
                percent: if connected { Some(battery.min(100)) } else { None }, // never a stale value
                charging: false,
                connected,
                read_at: now,
            }
        })
        .collect();
    dedupe(out)
}

/// Reads the Bluetooth devices that report a battery. If Windows fails, returns an empty list.
#[cfg(windows)]
pub fn read_bt_devices() -> Vec<Reading> {
    readings_from_raw(win::enumerate_raw(), SystemTime::now())
}

#[cfg(windows)]
mod win {
    use super::{resolve_connected, BatteryNode};
    use std::collections::HashSet;
    use windows::core::GUID;
    use windows::Win32::Foundation::DEVPROPKEY;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
        SetupDiGetDevicePropertyW, DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA,
    };
    use windows::Win32::Devices::Properties::{DEVPROPTYPE,
        DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID,
        DEVPROP_TYPE_STRING, DEVPROP_TYPE_UINT32,
    };

    const fn key(fmtid: u128, pid: u32) -> DEVPROPKEY {
        DEVPROPKEY { fmtid: GUID::from_u128(fmtid), pid }
    }
    const BATTERY: DEVPROPKEY = key(0x104EA319_6EE2_4701_BD47_8DDBF425BBE5, 2);
    const FRIENDLY_NAME: DEVPROPKEY = key(0xA45C254E_DF1C_4EFD_8020_67D146A850E0, 14);
    const DEVICE_NAME: DEVPROPKEY = key(0xB725F130_47EF_101A_A5F1_02608C9EEBAC, 10);
    const CONTAINER_ID: DEVPROPKEY = key(0x8C7ED206_3F8A_4827_B3AB_AE9E1FAEFC6C, 2);
    const IS_CONNECTED: DEVPROPKEY = key(0x83DA6326_97A6_4088_9453_A1923F573B29, 15);

    enum Prop {
        Int(u64),
        Text(String),
    }

    /// Value of a property (integer or text); None if missing or of another type.
    fn get_prop(set: HDEVINFO, info: &SP_DEVINFO_DATA, prop: &DEVPROPKEY) -> Option<Prop> {
        let mut ptype = DEVPROPTYPE(0);
        let mut size = 0u32;
        // First call: only finds out the size (fails with "insufficient buffer").
        let _ = unsafe {
            SetupDiGetDevicePropertyW(set, info, prop, &mut ptype, None, Some(&mut size), 0)
        };
        if size == 0 || size > 4096 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        unsafe {
            SetupDiGetDevicePropertyW(set, info, prop, &mut ptype, Some(&mut buf), Some(&mut size), 0)
        }
        .ok()?;
        buf.truncate(size as usize);
        match ptype {
            DEVPROP_TYPE_BYTE | DEVPROP_TYPE_BOOLEAN | DEVPROP_TYPE_UINT32 => {
                let mut v = 0u64;
                for (i, b) in buf.iter().take(8).enumerate() {
                    v |= u64::from(*b) << (8 * i);
                }
                Some(Prop::Int(v))
            }
            DEVPROP_TYPE_STRING => {
                let units: Vec<u16> = buf
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c))
                    .collect();
                let s = String::from_utf16_lossy(&units);
                Some(Prop::Text(s.trim_end_matches('\0').to_string()))
            }
            DEVPROP_TYPE_GUID if buf.len() == 16 => {
                Some(Prop::Text(buf.iter().map(|b| format!("{b:02x}")).collect()))
            }
            _ => None,
        }
    }

    fn text(p: Option<Prop>) -> Option<String> {
        match p {
            Some(Prop::Text(s)) if !s.is_empty() => Some(s),
            _ => None,
        }
    }

    /// (name, battery 0-100, connected) of every present node that has a battery.
    pub fn enumerate_raw() -> Vec<(String, u8, bool)> {
        let set = match unsafe {
            SetupDiGetClassDevsW(None, None, None, DIGCF_PRESENT | DIGCF_ALLCLASSES)
        } {
            Ok(h) => h,
            Err(_) => return Vec::new(),
        };
        let mut nodes: Vec<BatteryNode> = Vec::new();
        let mut connected: HashSet<String> = HashSet::new();
        let mut index = 0u32;
        loop {
            let mut info = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if unsafe { SetupDiEnumDeviceInfo(set, index, &mut info) }.is_err() {
                break;
            }
            index += 1;
            let container = text(get_prop(set, &info, &CONTAINER_ID));
            let flag = matches!(get_prop(set, &info, &IS_CONNECTED), Some(Prop::Int(v)) if v != 0);
            if flag {
                if let Some(c) = &container {
                    connected.insert(c.clone());
                }
            }
            let battery = match get_prop(set, &info, &BATTERY) {
                Some(Prop::Int(b)) => b.min(255) as u8,
                _ => continue,
            };
            let name = text(get_prop(set, &info, &FRIENDLY_NAME))
                .or_else(|| text(get_prop(set, &info, &DEVICE_NAME)))
                .unwrap_or_default();
            nodes.push((name, battery, container, flag));
        }
        let _ = unsafe { SetupDiDestroyDeviceInfoList(set) };
        resolve_connected(nodes, &connected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH
    }

    fn r(percent: u8, connected: bool, id: &str) -> Reading {
        Reading {
            id: id.into(),
            name: id.into(),
            kind: Kind::Mouse,
            percent: Some(percent),
            charging: false,
            connected,
            read_at: now(),
        }
    }

    #[test]
    fn dedupe_prefers_connected() {
        let out = dedupe(vec![r(95, false, "mx master 3s"), r(75, true, "mx master 3s")]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].percent, Some(75));
        assert!(out[0].connected);
    }

    #[test]
    fn dedupe_both_connected_takes_max() {
        let out = dedupe(vec![r(75, true, "mx master 3s"), r(95, true, "mx master 3s")]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].percent, Some(95));
    }

    #[test]
    fn dedupe_keeps_distinct_ids() {
        assert_eq!(dedupe(vec![r(1, true, "a"), r(2, true, "b")]).len(), 2);
    }

    #[test]
    fn disconnected_has_no_percent() {
        let raw = vec![("OPPO Enco Buds2 Pro Hands-Free AG".to_string(), 80, false)];
        let out = readings_from_raw(raw, now());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].percent, None);
        assert!(!out[0].connected);
    }

    #[test]
    fn mouse_listed_twice_gives_one_connected_reading() {
        let raw = vec![
            ("MX Master 3S M".to_string(), 95, false),
            ("MX Master 3S M".to_string(), 75, true),
        ];
        let out = readings_from_raw(raw, now());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].percent, Some(75));
        assert_eq!(out[0].id, "mx master 3s");
        assert_eq!(out[0].kind, Kind::Mouse);
        assert_eq!(out[0].name, "MX Master 3S");
    }

    #[test]
    fn normalize_names() {
        assert_eq!(
            normalize_name("OPPO Enco Buds2 Pro Hands-Free AG"),
            normalize_name("OPPO Enco Buds2 Pro")
        );
        assert_eq!(normalize_name("MX Master 3S M"), "mx master 3s");
        assert_eq!(normalize_name("Buds Pro 2 Avrcp Transport"), "buds pro 2");
    }

    #[test]
    fn kind_for_names() {
        assert_eq!(kind_for("MX Master 3S M"), Kind::Mouse);
        assert_eq!(kind_for("OPPO Enco Buds2 Pro"), Kind::Headset);
        assert_eq!(kind_for("Xbox Wireless Controller"), Kind::Gamepad);
        assert_eq!(kind_for("Something odd"), Kind::Other);
    }

    #[test]
    fn display_name_strips_same_suffixes_as_id() {
        assert_eq!(display_name("MX Master 3S M"), "MX Master 3S");
        assert_eq!(display_name("OPPO Enco Buds2 Pro Hands-Free AG"), "OPPO Enco Buds2 Pro");
        assert_eq!(display_name("Buds Pro 2 Avrcp Transport"), "Buds Pro 2");
    }

    #[test]
    fn kind_for_known_ids() {
        assert_eq!(kind_for("g502 x plus"), Kind::Mouse);
        assert_eq!(kind_for("hyperx-cloud-flight"), Kind::Headset);
    }

    #[test]
    fn g_models_need_word_boundaries() {
        assert_eq!(kind_for("G305"), Kind::Mouse);
        assert_eq!(kind_for("xg502y"), Kind::Other);
        assert_eq!(kind_for("Ratón inalámbrico"), Kind::Mouse);
    }

    #[test]
    fn container_rule_marks_sibling_nodes_connected() {
        let mut live = HashSet::new();
        live.insert("c1".to_string());
        let nodes = vec![
            ("Pad Hands-Free AG".to_string(), 60, Some("c1".to_string()), false),
            ("Old".to_string(), 50, Some("c2".to_string()), false),
            ("NoContainer".to_string(), 40, None, false),
            ("Own".to_string(), 30, None, true),
        ];
        let out: Vec<bool> = resolve_connected(nodes, &live).into_iter().map(|x| x.2).collect();
        assert_eq!(out, vec![true, false, false, true]);
    }

    #[test]
    fn empty_name_falls_back() {
        let out = readings_from_raw(vec![(" M".to_string(), 10, true)], now());
        assert_eq!(out.len(), 1);
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn real_bluetooth_read() {
        let v = read_bt_devices();
        for d in &v {
            println!(
                "{:?} {} pct={:?} connected={} kind={:?}",
                d.id, d.name, d.percent, d.connected, d.kind
            );
        }
        println!("{} device(s)", v.len());
    }
}
