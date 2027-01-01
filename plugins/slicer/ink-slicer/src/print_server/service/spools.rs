//! What a Bambu report says is loaded: AMS slots, the external holder, and two nozzles.
//!
//! Built field by field: a spool's RFID tag and UUID never leave this file.

use super::printers::celsius;
use serde_json::{Map, Value, json};

/// Where a unit's number stops meaning an AMS and starts meaning an AMS HT, with one slot.
const HT: i64 = 128;
/// The external holder, and on a machine with two nozzles the right one's.
const HOLDERS: [i64; 2] = [254, 255];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded {
    /// AMS slots first. Empty slots are left out. None: the report lists no units or holders.
    pub spools: Option<Vec<Spool>>,
    /// The spool feeding now: an AMS slot counted from 0, or the unit of any other. 255 when none.
    pub tray_now: Option<i64>,
    /// The left nozzle and the right one, on a machine that has both.
    pub nozzles: Option<[Nozzle; 2]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spool {
    /// As the printer's screen names it: A1 to D4, HT-A, or Ext.
    pub slot: String,
    pub unit: i64,
    pub tray: i64,
    pub material: String,
    /// Bambu's product line, where the spool has a tag.
    pub name: Option<String>,
    /// `#rrggbbaa`, more than one for a multicolor spool.
    pub colors: Vec<String>,
    /// Percent left, where the printer can tell.
    pub remain: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Nozzle {
    /// Bambu numbers the right nozzle 0 and the left 1.
    pub id: i64,
    pub now_c: f64,
    pub target_c: f64,
}

impl Spool {
    pub fn is_external(&self) -> bool {
        HOLDERS.contains(&self.unit)
    }

    /// Bambu's flat index for an AMS slot.
    pub fn index(&self) -> i64 {
        if self.unit < HT { self.unit * 4 + self.tray } else { self.unit }
    }

    pub fn json(&self) -> Value {
        json!({"slot": self.slot, "ams": self.unit, "tray": self.tray, "material": self.material, "name": self.name, "colors": self.colors, "remain": self.remain})
    }

    /// Its texts, all of which the printer made up.
    pub fn texts(&mut self) -> impl Iterator<Item = &mut String> {
        [&mut self.material].into_iter().chain(&mut self.name).chain(&mut self.colors)
    }

    fn read(tray: &Value, unit: i64, index: i64, slot: String) -> Option<Self> {
        let material = tray["tray_type"].as_str()?.trim();
        let plain = |c: char| c.is_ascii_alphanumeric() || "+-. ".contains(c);
        if !(1..=16).contains(&material.len()) || !material.chars().all(plain) {
            return None;
        }
        let several = tray["cols"].as_array().filter(|colors| !colors.is_empty());
        let mut colors: Vec<String> = several
            .map_or_else(|| std::slice::from_ref(&tray["tray_color"]), Vec::as_slice)
            .iter()
            .filter_map(Value::as_str)
            .filter(|color| color.len() == 8 && color.bytes().all(|b| b.is_ascii_hexdigit()))
            .take(4)
            .map(|color| format!("#{}", color.to_ascii_lowercase()))
            .collect();
        if colors.is_empty() {
            colors.push("#00000000".into());
        }
        let named = |name: &&str| (1..=40).contains(&name.chars().count()) && name.chars().all(|c| c.is_alphanumeric() || " +-.()".contains(c));
        Some(Self {
            slot,
            unit,
            tray: index,
            material: material.into(),
            name: tray["tray_sub_brands"].as_str().map(str::trim).filter(named).map(str::to_owned),
            colors,
            remain: int(&tray["remain"]).filter(|percent| (0..=100).contains(percent)),
        })
    }
}

impl Loaded {
    pub fn read(report: &Value) -> Self {
        let (ams, extruder) = (&report["ams"], &report["device"]["extruder"]);
        let units = ams["ams"].as_array();
        let holders = report["vir_slot"].as_array().map(Vec::as_slice).or_else(|| report["vt_tray"].is_object().then(|| std::slice::from_ref(&report["vt_tray"])));
        let spools = (units.is_some() || holders.is_some()).then(|| {
            // The units the printer says are attached. Without the bits, all it lists.
            let attached = ams["ams_exist_bits"].as_str().and_then(|bits| i64::from_str_radix(bits, 16).ok());
            let mut spools = Vec::new();
            for unit in units.into_iter().flatten().take(16) {
                let Some(id) = int(&unit["id"]) else { continue };
                let (name, slots) = match id {
                    0..4 if attached.is_none_or(|bits| bits >> id & 1 == 1) => (letter(id), 4),
                    HT..136 => (format!("HT-{}", letter(id - HT)), 1),
                    _ => continue,
                };
                for tray in unit["tray"].as_array().into_iter().flatten().take(4) {
                    if let Some(index) = int(&tray["id"]).filter(|index| (0..slots).contains(index)) {
                        let slot = if slots == 1 { name.clone() } else { format!("{name}{}", index + 1) };
                        spools.extend(Spool::read(tray, id, index, slot));
                    }
                }
            }
            spools.sort_by_key(|spool| (spool.unit, spool.tray));
            let holders = holders.unwrap_or_default().iter().take(2).filter_map(|holder| Some((int(&holder["id"])?, holder)));
            let mut external: Vec<Spool> = holders.filter(|(id, _)| HOLDERS.contains(id)).filter_map(|(id, holder)| Spool::read(holder, id, 0, "Ext".into())).collect();
            external.sort_by_key(|spool| spool.unit);
            // Only a machine with two nozzles has the second holder. 254 feeds its left nozzle.
            if external.iter().any(|spool| spool.unit == HOLDERS[1]) {
                for spool in &mut external {
                    spool.slot = if spool.unit == HOLDERS[0] { "Ext L" } else { "Ext R" }.into();
                }
            }
            spools.extend(external);
            spools
        });
        let nozzle = |id: i64| {
            let info = extruder["info"].as_array()?.iter().find(|info| int(&info["id"]) == Some(id))?;
            let (target_c, now_c) = packed(&info["temp"])?;
            Some(Nozzle { id, now_c, target_c })
        };
        Self { spools, tray_now: int(&ams["tray_now"]).filter(|tray| (0..=255).contains(tray)), nozzles: nozzle(1).zip(nozzle(0)).map(|(left, right)| [left, right]) }
    }
}

/// The chamber's temperature. A machine that heats it packs the target into the same number.
pub fn chamber(report: &Value) -> Option<f64> {
    packed(&report["device"]["ctc"]["info"]["temp"]).map(|(_, now)| now).or_else(|| celsius(&report["chamber_temper"]))
}

/// A target and a temperature in one number, 16 bits each.
fn packed(value: &Value) -> Option<(f64, f64)> {
    let packed = int(value).filter(|packed| (0..=0xffff_ffff).contains(packed))?;
    Some((celsius(&json!(packed >> 16))?, celsius(&json!(packed & 0xffff))?))
}

/// A whole number, which Bambu sends as text about as often.
pub fn int(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.trim().parse().ok())
}

fn letter(index: i64) -> String {
    char::from(b'A' + index as u8).to_string()
}

/// Takes a later report into an earlier one. It may hold only what changed, at any depth: lists of
/// numbered things are matched up by number.
pub fn merge(report: &mut Map<String, Value>, later: Map<String, Value>) {
    for (key, value) in later {
        match report.get_mut(&key) {
            Some(known) => merge_value(known, value),
            None => _ = report.insert(key, value),
        }
    }
}

fn merge_value(known: &mut Value, later: Value) {
    match (known, later) {
        (Value::Object(known), Value::Object(later)) => {
            // A whole slot names its filament, and an empty one says nothing but its number.
            let whole = later.contains_key("tray_type") || later.contains_key("id") && later.keys().all(|key| key == "id" || key == "state");
            if whole { *known = later } else { merge(known, later) }
        }
        (Value::Array(known), Value::Array(later)) if !later.is_empty() && later.iter().all(|item| int(&item["id"]).is_some()) => {
            for item in later {
                match known.iter_mut().find(|one| int(&one["id"]) == int(&item["id"])) {
                    Some(one) => merge_value(one, item),
                    None => known.push(item),
                }
            }
        }
        (known, later) => *known = later,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slots(report: &Value) -> Vec<String> {
        let spools = Loaded::read(report).spools.unwrap();
        spools.iter().map(|spool| format!("{} {}:{} {} {} {:?}", spool.slot, spool.unit, spool.tray, spool.material, spool.colors.join(","), spool.remain)).collect()
    }

    #[test]
    fn every_slot_is_named_as_on_the_screen() {
        let tray = |id: i64, material: &str| json!({"id": id.to_string(), "tray_type": material, "tray_color": "FF0000FF", "remain": 40, "tag_uid": "SECRETTAG"});
        let report = json!({
            "ams": {"ams_exist_bits": "3", "tray_now": "4", "ams": [
                {"id": "1", "tray": [tray(0, "PETG-CF"), {"id": "1"}]},
                {"id": "0", "tray": [tray(3, "PLA"), tray(4, "PLA"), tray(0, "bad\u{1b}")]},
                {"id": "2", "tray": [tray(0, "PLA")]}, // Not attached any more.
                {"id": 128, "tray": [tray(0, "PA"), tray(1, "PA")]},
            ]},
            "vt_tray": {"id": "254", "tray_type": "TPU", "cols": ["00ff00ff", "0000FFFF", "x"], "remain": -1},
        });
        assert_eq!(
            slots(&report),
            ["A4 0:3 PLA #ff0000ff Some(40)", "B1 1:0 PETG-CF #ff0000ff Some(40)", "HT-A 128:0 PA #ff0000ff Some(40)", "Ext 254:0 TPU #00ff00ff,#0000ffff None"]
        );
        let loaded = Loaded::read(&report);
        assert_eq!((loaded.tray_now, loaded.nozzles), (Some(4), None));
        let spools = loaded.spools.unwrap();
        assert_eq!(spools.iter().map(Spool::index).collect::<Vec<_>>(), [3, 4, 128, 254]);
        assert!(!spools.iter().any(|spool| spool.json().to_string().contains("SECRET")));
        assert_eq!(Loaded::read(&json!({"gcode_state": "IDLE"})), Loaded::default());
    }

    #[test]
    fn a_machine_with_two_nozzles_says_which_is_which() {
        let report = json!({
            "vir_slot": [{"id": "255", "tray_type": "PLA"}, {"id": "254", "tray_type": "ABS"}],
            "device": {"extruder": {"info": [{"id": 0, "temp": 220 << 16 | 215}, {"id": 1, "temp": 30}]}, "ctc": {"info": {"temp": 60 << 16 | 45}}},
        });
        assert_eq!(slots(&report), ["Ext L 254:0 ABS #00000000 None", "Ext R 255:0 PLA #00000000 None"]);
        assert_eq!(Loaded::read(&report).nozzles, Some([Nozzle { id: 1, now_c: 30.0, target_c: 0.0 }, Nozzle { id: 0, now_c: 215.0, target_c: 220.0 }]));
        assert_eq!(chamber(&report), Some(45.0));
        assert_eq!((chamber(&json!({"chamber_temper": 31.5})), chamber(&json!({"chamber_temper": 6000}))), (Some(31.5), None));
    }

    #[test]
    fn a_report_of_changes_keeps_what_it_leaves_out() {
        let mut report = json!({"ams": {"tray_now": "0", "ams": [{"id": "0", "tray": [{"id": "0", "tray_type": "PLA", "remain": 40}, {"id": "1", "tray_type": "PETG"}]}]}});
        let later =
            json!({"ams": {"tray_now": "1", "ams": [{"id": "0", "tray": [{"id": "0", "remain": 39}, {"id": "1", "state": 1}, {"id": "2", "tray_type": "ABS"}]}]}, "mc_percent": 3});
        let (Value::Object(report), Value::Object(later)) = (&mut report, later) else { unreachable!() };
        merge(report, later);
        let report = Value::Object(report.clone());
        assert_eq!(slots(&report), ["A1 0:0 PLA #00000000 Some(39)", "A3 0:2 ABS #00000000 None"]);
        assert_eq!((Loaded::read(&report).tray_now, &report["mc_percent"]), (Some(1), &json!(3)));
    }
}
