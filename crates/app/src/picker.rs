//! The device picker's rows: which devices are listed and which are ticked (pure logic).
// Only the Windows picker window uses these types; the logic is tested on every platform.
#![cfg_attr(not(windows), allow(dead_code))]
use dsw_core::Reading;

/// Which texts the picker window shows (the window itself is drawn elsewhere).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerMode {
    Install,
    Update,
    Choose,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerRow {
    pub id: String,
    pub name: String,
    pub percent: Option<u8>,
    /// Charging (with no `percent`: the device does not report its level while charging).
    pub charging: bool,
    pub checked: bool,
}

pub struct PickerModel {
    rows: Vec<PickerRow>,
    /// With a preticked list, rows appearing later start unticked.
    auto_tick: bool,
    /// The user ticked or unticked a row (a value that really changed).
    changed: bool,
}

impl PickerModel {
    /// `preticked` = Some((id, name) list): those rows first, ticked, in that order; rows that
    /// appear later start unticked. None: a row is ticked if it is connected when it first appears.
    pub fn new(preticked: Option<Vec<(String, String)>>) -> PickerModel {
        let auto_tick = preticked.is_none();
        let mut rows: Vec<PickerRow> = Vec::new();
        for (id, name) in preticked.unwrap_or_default() {
            if rows.iter().any(|r| r.id == id) {
                continue;
            }
            rows.push(PickerRow { id, name, percent: None, charging: false, checked: true });
        }
        PickerModel { rows, auto_tick, changed: false }
    }

    /// Appends unseen ids in reading order, updates name/percent/charging of known rows; never changes ticks or order.
    pub fn update(&mut self, readings: &[Reading]) {
        for r in readings {
            if let Some(row) = self.rows.iter_mut().find(|row| row.id == r.id) {
                row.name = r.name.clone();
                row.percent = r.percent;
                row.charging = r.charging;
            } else {
                self.rows.push(PickerRow {
                    id: r.id.clone(),
                    name: r.name.clone(),
                    percent: r.percent,
                    charging: r.charging,
                    checked: self.auto_tick && r.connected,
                });
            }
        }
    }

    pub fn rows(&self) -> &[PickerRow] {
        &self.rows
    }

    /// Out of range: ignored.
    pub fn set_checked(&mut self, index: usize, checked: bool) {
        if let Some(row) = self.rows.get_mut(index) {
            if row.checked != checked {
                row.checked = checked;
                self.changed = true;
            }
        }
    }

    /// True once the user has changed any tick (refreshes never do).
    pub fn changed(&self) -> bool {
        self.changed
    }

    /// Ticked ids in row order; None when nothing is ticked (automatic mode).
    pub fn result(&self) -> Option<Vec<String>> {
        let ids: Vec<String> = self.rows.iter().filter(|r| r.checked).map(|r| r.id.clone()).collect();
        if ids.is_empty() {
            None
        } else {
            Some(ids)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsw_core::Kind;
    use std::time::SystemTime;

    fn reading(id: &str, name: &str, percent: Option<u8>) -> Reading {
        Reading {
            id: id.into(),
            name: name.into(),
            kind: Kind::Mouse,
            percent,
            charging: false,
            connected: percent.is_some(),
            read_at: SystemTime::now(),
        }
    }

    fn ids(m: &PickerModel) -> Vec<&str> {
        m.rows().iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn none_preticks_connected_on_first_sight() {
        let mut m = PickerModel::new(None);
        m.update(&[reading("a", "A", Some(50)), reading("b", "B", None)]);
        assert!(m.rows()[0].checked);
        assert!(!m.rows()[1].checked);
        m.update(&[reading("a", "A", Some(50)), reading("b", "B", Some(10))]);
        assert!(!m.rows()[1].checked);
        assert_eq!(m.rows()[1].percent, Some(10));
    }

    #[test]
    fn charging_without_level_is_ticked_and_marked_charging() {
        let mut m = PickerModel::new(None);
        let mut c = reading("hs", "HS", None);
        c.charging = true;
        c.connected = true;
        m.update(&[c, reading("off", "Off", None)]);
        assert!(m.rows()[0].checked && m.rows()[0].charging && m.rows()[0].percent.is_none());
        assert!(!m.rows()[1].checked && !m.rows()[1].charging);
        // Unplugged: the level is back and the row is no longer charging.
        m.update(&[reading("hs", "HS", Some(90))]);
        assert!(!m.rows()[0].charging && m.rows()[0].percent == Some(90));
    }

    #[test]
    fn preticked_rows_first_and_ticked() {
        let mut m = PickerModel::new(Some(vec![("x".into(), "X".into())]));
        m.update(&[reading("y", "Y", Some(80))]);
        assert_eq!(
            m.rows(),
            &[
                PickerRow { id: "x".into(), name: "X".into(), percent: None, charging: false, checked: true },
                PickerRow { id: "y".into(), name: "Y".into(), percent: Some(80), charging: false, checked: false },
            ]
        );
    }

    #[test]
    fn refresh_never_changes_ticks_or_order() {
        let mut m = PickerModel::new(None);
        m.update(&[reading("a", "A", Some(50)), reading("b", "B", Some(60))]);
        m.set_checked(0, false);
        m.update(&[reading("b", "B", Some(61)), reading("a", "A2", Some(49))]);
        assert_eq!(ids(&m), ["a", "b"]);
        assert!(!m.rows()[0].checked);
        assert!(m.rows()[1].checked);
        assert_eq!(m.rows()[0].name, "A2");
        assert_eq!(m.rows()[0].percent, Some(49));
    }

    #[test]
    fn changed_only_when_a_tick_really_changes() {
        let mut m = PickerModel::new(None);
        m.update(&[reading("a", "A", Some(50)), reading("b", "B", None)]);
        assert!(!m.changed());
        m.set_checked(0, true); // already ticked
        m.set_checked(9, true); // out of range
        m.update(&[reading("a", "A", Some(40))]);
        assert!(!m.changed());
        m.set_checked(1, true);
        assert!(m.changed());
    }

    #[test]
    fn duplicate_ids_in_one_update_make_one_row() {
        let mut m = PickerModel::new(None);
        m.update(&[reading("a", "A", Some(50)), reading("a", "A", Some(50))]);
        assert_eq!(m.rows().len(), 1);
    }

    #[test]
    fn result_is_none_when_nothing_ticked() {
        let mut m = PickerModel::new(None);
        m.update(&[reading("a", "A", None)]);
        assert_eq!(m.result(), None);
        m.set_checked(0, true);
        assert_eq!(m.result(), Some(vec!["a".to_string()]));
        m.set_checked(9, true); // out of range: ignored
    }

    #[test]
    fn result_keeps_row_order() {
        let mut m = PickerModel::new(None);
        m.update(&[reading("c", "C", Some(1)), reading("a", "A", Some(2)), reading("b", "B", None)]);
        m.set_checked(2, true);
        assert_eq!(m.result(), Some(vec!["c".into(), "a".into(), "b".into()]));
    }
}
