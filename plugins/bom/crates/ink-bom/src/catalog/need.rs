//! What a part needs bought beside it that is no part of it: the crimp contacts of a housing, the fuse of a holder.

use super::{number, text};
use ink::lang::ports::TakesWire;
use serde_json::Value;
use std::collections::BTreeMap;

/// A row of a record's `needs`: `{"what": "crimp contact", "per": "wire", "parts": [...]}` is one for each way a wire goes
/// to, `{"what": "5 x 20 mm fuse", "count": 2}` so many for each piece, one where it does not say. A record that `serves` such
/// a thing is one.
#[derive(Clone, Debug, PartialEq)]
pub struct Need {
    pub what: String,
    /// So many a piece. `None`: one for each wired way.
    pub each: Option<usize>,
    /// Those that go in it, the maker's usual one first.
    pub parts: Vec<NeedPart>,
    /// Which way a drawn one is in by the frame it is placed on: `{"terminal-1": "wires/1"}`.
    pub at: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NeedPart {
    pub manufacturer: String,
    pub mpn: String,
    /// The housing is anybody's, and so is this: one that fits.
    pub or_equal: bool,
    /// The wire it takes: `{"mm2": [0.08, 0.33], "awg": [28, 22], "over": [0.9, 1.9]}`, as the maker prints it.
    pub takes: Option<TakesWire>,
    /// What closes it, where its maker ties that to how thick the wire is: the handiest first.
    pub tools: Vec<Tool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: String,
    /// The wire it closes on, mm over the insulation.
    pub over: [f64; 2],
    /// It takes none that is loose.
    pub feeds_from: Option<String>,
}

fn listed(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

impl Need {
    pub(super) fn parse_all(record: &Value) -> Vec<Need> {
        listed(&record["needs"]).iter().filter_map(Need::parse).collect()
    }

    fn parse(row: &Value) -> Option<Need> {
        let pair = |v: &Value| Some([number(v.get(0)?)?, number(v.get(1)?)?]);
        let tool = |v: &Value| Some(Tool { name: text(v.as_object()?, "name")?, over: pair(&v["over"])?, feeds_from: text(v.as_object()?, "feeds-from") });
        let part = |v: &Value| {
            let o = v.as_object()?;
            let wire = &v["takes-wire"];
            // The thickest alone, [6], where the maker gives no thinnest.
            let range = |unit: &str, none: f64| pair(&wire[unit]).or_else(|| Some([none, number(wire[unit].get(0)?)?])).into_iter().collect::<Vec<_>>();
            let (mm2, awg) = (range("mm2", 0.0), range("awg", f64::INFINITY));
            let takes = (!mm2.is_empty() || !awg.is_empty()).then(|| TakesWire { mm2, awg, over: pair(&wire["over"]) });
            Some(NeedPart {
                manufacturer: text(o, "manufacturer")?,
                mpn: text(o, "mpn")?,
                or_equal: v["or-equal"] == true,
                takes,
                tools: listed(&v["tools"]).iter().filter_map(tool).collect(),
            })
        };
        Some(Need {
            what: text(row.as_object()?, "what")?,
            each: (row["per"] != "wire").then(|| number(&row["count"]).map_or(1, |n| n as usize)),
            parts: row["parts"].as_array().into_iter().flatten().filter_map(part).collect(),
            at: row["at"].as_object().into_iter().flatten().filter_map(|(frame, pin)| Some((frame.clone(), pin.as_str()?.to_owned()))).collect(),
        })
    }
}
