//! Analytic envelopes of standard workshop tools.
//!
//! Every tool is a union of exact cylinders and boxes in the tool frame:
//! - origin: the engagement point (where the tool meets the fastener's head or drive);
//! - `+Z`: out of the fastener, along the tool's shaft;
//! - `+X`: the handle (clock angle 0).
//!
//! An envelope encloses the real tool: a hex bar is its circumscribed cylinder, a handle is its
//! largest section. Where a preset's number comes from a standard or a maker's table the
//! constructor says so; the few that are estimates are named as such there.

mod builder;
mod envelope;

pub(crate) use envelope::stacked_rounds;
pub use envelope::{FlipInfo, ToolEnvelope};

use crate::scene::FastenerDrive;
use serde::{Deserialize, Serialize};

/// Which arm of an L-key sits in the screw; the other one is the handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HexKeyArm {
    /// Short arm in the screw, long arm as the handle: most torque, widest swing.
    #[default]
    Short,
    /// Long arm in the screw, short arm as the handle: most reach (and where a ball end is).
    Long,
}

/// Hex L-key (ISO 2936). Arm lengths are overall, to the outside of the bend.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HexLKey {
    pub af_mm: f64,
    pub short_arm_mm: f64,
    pub long_arm_mm: f64,
    #[serde(default)]
    pub engaged_arm: HexKeyArm,
    /// A ball end (on the long arm) may enter the socket up to this many degrees off the
    /// screw's axis. 0 for a plain key.
    #[serde(default)]
    pub max_tilt_deg: f64,
    /// Swing needed for one stroke: 60 degrees re-indexes a hexagon.
    pub required_swing_deg: f64,
    /// How far the tip goes below the engagement point, into the socket.
    pub engagement_depth_mm: f64,
}

/// Straight screwdriver or hollow-shaft nut driver: a round blade and handle on one axis.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Screwdriver {
    /// Tip name, e.g. `PH2`, `PZ1`, `T25`, `3 mm hex driver`, or `7 mm nut driver`.
    pub tip: String,
    pub shaft_dia_mm: f64,
    pub shaft_len_mm: f64,
    pub handle_dia_mm: f64,
    pub handle_len_mm: f64,
    pub engagement_depth_mm: f64,
    /// Optional hollow bore diameter (mm) for a nut driver clearing a protruding bolt stud.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cavity_dia_mm: f64,
    /// Depth of the hollow bore from the driver face (mm).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cavity_depth_mm: f64,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// Square drive size of a ratchet and its sockets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SquareDrive {
    /// 1/4 inch (6.3 mm).
    #[serde(rename = "1/4")]
    Quarter,
    /// 3/8 inch (10 mm).
    #[serde(rename = "3/8")]
    ThreeEighths,
}

/// Hex socket on a ratchet. The socket is stepped (nose, then drive end) and hollow over the
/// fastener; the ratchet's head sits on top with the handle out along `+X`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SocketRatchet {
    pub drive: SquareDrive,
    pub socket_af_mm: f64,
    /// Outside diameter of the socket's nose (the hex end).
    pub socket_nose_dia_mm: f64,
    /// Outside diameter of the socket's drive end.
    pub socket_drive_dia_mm: f64,
    /// Length of the nose before the socket steps out to the drive end.
    pub socket_nose_len_mm: f64,
    pub socket_len_mm: f64,
    /// Depth of the hex pocket: anything standing higher above the socket's face is hit.
    pub cavity_depth_mm: f64,
    pub head_dia_mm: f64,
    pub head_height_mm: f64,
    /// From the drive axis to the end of the handle.
    pub handle_len_mm: f64,
    pub handle_width_mm: f64,
    pub handle_thickness_mm: f64,
    /// Swing needed for one stroke: 20 degrees is four clicks of a 72-tooth ratchet.
    pub required_swing_deg: f64,
    /// How far the socket's face goes below the engagement point, over the head or nut.
    pub engagement_depth_mm: f64,
}

/// Open-end wrench: slides onto the flats from the side, in the plane across the fastener's axis.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenEndWrench {
    pub af_mm: f64,
    pub head_width_mm: f64,
    pub head_thickness_mm: f64,
    /// From the fastener's axis to the end of the handle.
    pub handle_len_mm: f64,
    pub handle_width_mm: f64,
    /// Angle of the jaw to the handle; 15 degrees on standard wrenches.
    pub jaw_offset_deg: f64,
    /// Swing needed for one stroke: 60 degrees, or 30 when the wrench is turned over between
    /// strokes (`flip`), which the 15 degree jaw is for.
    pub required_swing_deg: f64,
    /// Prove the stroke for the wrench both ways up.
    #[serde(default)]
    pub flip: bool,
    /// How far the wrench's lower face sits below the engagement point.
    pub engagement_depth_mm: f64,
}

impl OpenEndWrench {
    // Depth beyond the fastener axis as a fraction of the opening width.
    const THROAT: f64 = 0.6;
}

/// Thumb and index finger pinching a part, with the hand behind them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FingerPinch {
    /// Width of what is gripped, between the two finger pads (along `X`).
    pub pinch_width_mm: f64,
    pub finger_dia_mm: f64,
    pub finger_len_mm: f64,
    /// Hand behind the fingers: across the pinch (`X`), across the hand (`Y`), along the approach.
    pub hand_width_mm: f64,
    pub hand_thickness_mm: f64,
    pub hand_len_mm: f64,
    /// Room kept around fingers and hand; the envelope is grown by it.
    pub clearance_mm: f64,
    /// How far the finger pads reach below the engagement point, down the part's sides.
    pub engagement_depth_mm: f64,
}

/// A tool whose reach onto a fastener can be proven.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolSpec {
    HexLKey(HexLKey),
    Screwdriver(Screwdriver),
    SocketRatchet(SocketRatchet),
    OpenEndWrench(OpenEndWrench),
    FingerPinch(FingerPinch),
}

/// ISO 2936 short series, Brighton-Best p. 2: nominal width and maximum arm lengths.
/// Fallback insertion is ISO 4762 t min (Fuller), except short ISO 4026 M1.4/M2/M2.5
/// for the three smallest keys, DIN 7984 M10 for 7 mm and DIN 912 M33 (VIPA) for 24 mm.
/// For a known socket the CLI seats the key on its own drive frame.
const HEX_KEYS: [(f64, f64, f64, f64); 22] = [
    (0.7, 33.0, 7.0, 0.6),
    (0.9, 33.0, 11.0, 0.8),
    (1.3, 41.0, 13.0, 1.2),
    (1.5, 46.5, 15.5, 1.0),
    (2.0, 52.0, 18.0, 1.1),
    (2.5, 58.5, 20.5, 1.3),
    (3.0, 66.0, 23.0, 2.0),
    (4.0, 74.0, 29.0, 2.5),
    (5.0, 85.0, 33.0, 3.0),
    (6.0, 96.0, 38.0, 4.0),
    (7.0, 102.0, 41.0, 4.35),
    (8.0, 108.0, 44.0, 5.0),
    (10.0, 122.0, 50.0, 6.0),
    (12.0, 137.0, 57.0, 7.0),
    (14.0, 154.0, 70.0, 8.0),
    (17.0, 177.0, 80.0, 10.0),
    (19.0, 199.0, 89.0, 12.0),
    (22.0, 222.0, 102.0, 15.5),
    (24.0, 248.0, 114.0, 18.0),
    (27.0, 277.0, 127.0, 19.0),
    (32.0, 347.0, 157.0, 24.0),
    (36.0, 391.0, 176.0, 28.0),
];

/// ISO 4762 socket head cap screws: `(thread, key)`.
pub const CAP_SCREW_KEYS: [(f64, f64); 18] = [
    (1.6, 1.5),
    (2.0, 1.5),
    (2.5, 2.0),
    (3.0, 2.5),
    (4.0, 3.0),
    (5.0, 4.0),
    (6.0, 5.0),
    (8.0, 6.0),
    (10.0, 8.0),
    (12.0, 10.0),
    (14.0, 12.0),
    (16.0, 14.0),
    (20.0, 17.0),
    (24.0, 19.0),
    (30.0, 22.0),
    (36.0, 27.0),
    (42.0, 32.0),
    (48.0, 36.0),
];

/// ISO 2725-1:2017 Table 1 (6.3 drive): `(s, t min, d1 max, d2 max)`; normal length 26.
const SOCKETS_QUARTER: [(f64, f64, f64, f64); 12] = [
    (4.0, 1.7, 6.9, 12.5),
    (5.0, 2.1, 8.2, 12.5),
    (5.5, 2.5, 8.8, 12.5),
    (6.0, 2.9, 9.4, 12.5),
    (7.0, 3.3, 11.0, 12.5),
    (8.0, 4.8, 12.2, 12.5),
    (9.0, 5.1, 13.5, 13.5),
    (10.0, 5.3, 14.7, 14.7),
    (11.0, 5.8, 16.0, 16.0),
    (12.0, 6.4, 17.2, 17.2),
    (13.0, 6.9, 18.5, 18.5),
    (14.0, 7.4, 19.7, 19.7),
];

/// ISO 2725-1:2017 Table 2 (10 drive): `(s, t min, d1 max, d2 max)`; normal length 32, 35 from 16.
const SOCKETS_THREE_EIGHTHS: [(f64, f64, f64, f64); 14] = [
    (6.0, 2.9, 10.1, 20.0),
    (7.0, 3.3, 11.0, 20.0),
    (8.0, 4.8, 12.2, 20.0),
    (9.0, 5.1, 13.5, 20.0),
    (10.0, 5.3, 14.7, 20.0),
    (11.0, 5.8, 16.0, 20.0),
    (12.0, 6.4, 17.2, 20.0),
    (13.0, 6.9, 18.5, 20.0),
    (14.0, 7.4, 19.7, 24.0),
    (15.0, 8.0, 21.0, 24.0),
    (16.0, 8.5, 22.2, 24.0),
    (17.0, 9.7, 23.5, 24.0),
    (18.0, 10.9, 24.7, 24.7),
    (19.0, 11.9, 26.0, 26.0),
];

/// Bondhus 2026 p. 15, hex end singles short (12200–12221).
/// Width across flats converted exactly from inches, both arms from the mm columns.
const INCH_KEYS: [(f64, f64, f64); 22] = [
    (0.7112, 31.0, 6.0),
    (0.889, 31.0, 9.0),
    (1.27, 42.0, 13.0),
    (1.5875, 45.0, 14.0),
    (1.984375, 48.0, 15.0),
    (2.38125, 51.0, 16.0),
    (2.778125, 54.0, 18.0),
    (3.175, 58.0, 19.0),
    (3.571875, 61.0, 20.0),
    (3.96875, 64.0, 21.0),
    (4.7625, 70.0, 24.0),
    (5.55625, 77.0, 26.0),
    (6.35, 83.0, 29.0),
    (7.9375, 96.0, 32.0),
    (9.525, 108.0, 35.0),
    (11.1125, 121.0, 38.0),
    (12.7, 133.0, 41.0),
    (14.2875, 146.0, 44.0),
    (15.875, 159.0, 48.0),
    (19.05, 184.0, 54.0),
    (22.225, 207.0, 60.0),
    (25.4, 232.0, 67.0),
];

/// GEDORE Spanish catalogue p. 54, 894 single open end (metric and AF).
/// Width across flats in mm, overall length L, thickness a and width b.
/// 4, 5 and 21 mm use 6 4x5 and 6 18x21 on p. 55, taking the wider head.
const GEDORE_WRENCHES: &[(f64, f64, f64, f64)] = &[
    (4.0, 100.0, 3.4, 14.0),
    (5.0, 100.0, 3.4, 14.0),
    (6.35, 73.0, 3.2, 15.5),
    (7.9375, 94.0, 3.5, 19.0),
    (9.525, 100.0, 4.0, 20.0),
    (11.1125, 112.0, 5.0, 24.5),
    (12.7, 132.0, 5.5, 26.5),
    (14.2875, 140.0, 5.5, 30.0),
    (15.875, 155.0, 5.5, 33.0),
    (17.4625, 165.0, 6.2, 38.0),
    (19.05, 170.0, 7.0, 40.0),
    (20.6375, 170.0, 7.0, 40.0),
    (21.0, 236.0, 7.0, 46.0),
    (22.0, 193.0, 8.0, 46.0),
    (22.225, 193.0, 8.0, 46.0),
    (23.8125, 217.0, 9.0, 50.0),
    (24.0, 217.0, 9.0, 50.0),
    (25.0, 217.0, 9.0, 52.0),
    (25.4, 217.0, 9.0, 52.0),
    (26.9875, 239.0, 10.0, 56.0),
    (27.0, 239.0, 9.8, 56.0),
    (28.575, 239.0, 10.0, 56.0),
    (30.0, 263.0, 10.8, 62.0),
    (32.0, 275.0, 11.8, 66.0),
    (34.0, 290.0, 12.3, 70.0),
    (36.0, 305.0, 12.8, 74.0),
    (38.0, 305.0, 12.8, 74.0),
    (41.0, 344.0, 13.8, 84.0),
    (46.0, 380.0, 14.8, 94.0),
    (50.0, 413.0, 15.8, 102.0),
    (55.0, 459.0, 16.8, 112.0),
    (60.0, 494.0, 17.7, 122.0),
    (65.0, 528.0, 18.7, 132.0),
    (70.0, 572.0, 19.7, 142.0),
    (75.0, 610.0, 20.7, 152.0),
    (80.0, 645.0, 21.7, 162.0),
    (85.0, 690.0, 23.0, 173.0),
    (90.0, 690.0, 23.0, 173.0),
    (95.0, 847.0, 25.0, 195.0),
];

/// Open-end wrench sizes offered as presets (mm across flats).
const WRENCH_SIZES: [f64; 15] = [5.5, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 17.0, 18.0, 19.0];

/// Phillips drivers `(size, blade dia, blade length, handle length)`: blade diameters are the
/// ISO 8764 shank sizes, lengths are Wera 350 PH.
const PHILLIPS: [(u8, f64, f64, f64); 3] = [(0, 3.0, 60.0, 81.0), (1, 4.5, 80.0, 98.0), (2, 6.0, 100.0, 105.0)];

/// Pozidriv drivers `(blade dia, blade length, handle length, handle dia)` by size, PZ0 to PZ4: the shortest
/// Wera 355 PZ of each (05009305001 to 05009325001). The handle's diameter is the width of the whole
/// tool on its data sheet.
const POZIDRIV: [(f64, f64, f64, f64); 5] = [(3.0, 60.0, 81.0, 26.0), (4.5, 80.0, 98.0, 33.0), (6.0, 100.0, 105.0, 37.0), (8.0, 150.0, 112.0, 40.0), (10.0, 200.0, 112.0, 40.0)];

/// Straight hex drivers `(af_mm, blade_len_mm, handle_len_mm)` matching Wera 354 / Bondhus
/// straight hex screwdrivers; shaft diameter is the exact circumscribed circle `2 * af / sqrt(3)`.
const HEX_DRIVERS: [(f64, f64, f64); 13] = [
    (0.9, 60.0, 70.0),
    (1.3, 60.0, 70.0),
    (1.5, 60.0, 70.0),
    (2.0, 60.0, 81.0),
    (2.5, 75.0, 81.0),
    (3.0, 75.0, 81.0),
    (4.0, 75.0, 98.0),
    (5.0, 80.0, 98.0),
    (6.0, 100.0, 105.0),
    (7.0, 100.0, 105.0),
    (8.0, 100.0, 112.0),
    (10.0, 115.0, 112.0),
    (12.0, 115.0, 112.0),
];

/// Torx drivers `(size, blade dia, blade length, handle length)`, Wera 367.
const TORX: [(u8, f64, f64, f64); 7] =
    [(6, 3.5, 60.0, 70.0), (8, 3.5, 60.0, 81.0), (10, 4.0, 80.0, 81.0), (15, 4.0, 80.0, 98.0), (20, 4.5, 100.0, 98.0), (25, 5.0, 100.0, 105.0), (30, 6.0, 115.0, 105.0)];

/// The recesses a driver's tip is named for, `PH`, `PZ` or `T`, each with its number: `PZ1`, `#2 Phillips`, `Torx T25`.
/// A form written with none has the number the tip gives another, or marks as one (`#2`, `No. 2`, `size 2`). Only
/// where it names none of them, `HEX` for a hex or nut driver, or `SLOT`.
fn tip_names(tip: &str) -> Vec<(&'static str, Option<u8>)> {
    let kind = |c: char| (c.is_ascii_alphabetic(), c.is_ascii_digit());
    let chars: Vec<char> = tip.to_ascii_uppercase().replace('#', " NO ").chars().collect();
    let words: Vec<String> =
        chars.chunk_by(|&a, &b| kind(a) == kind(b)).map(|w| w.iter().collect::<String>()).filter(|w| w.starts_with(|c: char| c.is_ascii_alphanumeric())).collect();
    let number = |k: usize| words.get(k).and_then(|n| n.parse::<u8>().ok());
    let marked = |k: usize| words.get(k).filter(|w| ["NO", "NUMBER", "SIZE"].contains(&w.as_str())).and_then(|_| number(k + 1));
    let named = |k: usize| {
        let own = number(k + 1).or_else(|| marked(k + 1));
        match words[k].as_str() {
            "PH" | "PHILLIPS" => Some(("PH", own)),
            "PZ" | "POZI" | "POZIDRIV" | "POZIDRIVE" => Some(("PZ", own)),
            "TX" | "TORX" => Some(("T", own)),
            "T" if own.is_some() => Some(("T", own)),
            _ => None,
        }
    };
    let mut names: Vec<_> = (0..words.len()).filter_map(named).collect();
    let shared = names.iter().find_map(|n| n.1).or_else(|| (0..words.len()).find_map(marked));
    for (_, own) in &mut names {
        *own = own.or(shared);
    }
    let says = |any: &[&str]| words.iter().any(|w| any.contains(&w.as_str()));
    if names.is_empty() && says(&["HEX", "ALLEN", "NUT"]) {
        names.push(("HEX", None));
    } else if names.is_empty() && says(&["SL", "SLOT", "SLOTTED", "FLATHEAD"]) {
        names.push(("SLOT", None));
    }
    names
}

/// A cross or Torx blade stays at the mouth. Only its narrower tip enters the recess.
pub(super) fn has_recess_tip(tip: &str) -> bool {
    tip_names(tip).iter().any(|&(form, _)| matches!(form, "PH" | "PZ" | "T"))
}

/// Estimated engagement when the recess depth is unknown, as a fraction of blade diameter.
pub(super) const DEFAULT_ENGAGEMENT: f64 = 0.35;

fn sizes<T>(rows: &[T], size: impl Fn(&T) -> String) -> String {
    rows.iter().map(size).collect::<Vec<_>>().join(", ")
}

impl FastenerDrive {
    /// External hex families share thread sizes, but M10 alone takes 13, 15, 16 or 17 mm.
    /// A recognized family with no known width must not fall through to a socket head.
    pub fn external_hex(name: &str, thread_mm: f64) -> Option<Self> {
        let has = |names: &[&str]| names.iter().any(|k| name.contains(k));
        let drive = |widths: &[(f64, f64)]| widths.iter().find(|(d, _)| (thread_mm - d).abs() < 0.05).map_or(Self::Unsupported, |&(_, mm)| Self::ExternalHex { mm, base: None });
        if has(&["iso4162"]) {
            return Some(drive(&[(5.0, 7.0), (6.0, 8.0), (8.0, 10.0), (10.0, 13.0), (12.0, 15.0), (14.0, 18.0)]));
        }
        let (m10, m12) = if has(&["din6921"]) {
            (15.0, 16.0)
        } else if has(&["iso4161", "din6923"]) {
            (15.0, 18.0)
        } else if has(&["iso4032", "iso4035", "iso7040", "iso4014", "iso4017", "din1587"]) {
            (16.0, 18.0)
        } else if has(&["din931", "din933", "din934", "din985", "din439b", "din6334"]) {
            (17.0, 19.0)
        } else if has(&["hex-nut", "hexnut", "hex-bolt"]) {
            return Some(Self::common_nut(thread_mm).unwrap_or(Self::Unsupported));
        } else {
            return None;
        };
        Some(Self::common_nut(thread_mm).unwrap_or_else(|| drive(&[(10.0, m10), (12.0, m12)])))
    }

    /// Why `tool` cannot turn this drive, by the names of both. A cross or Torx recess takes only the tip of its own
    /// form and number: a Phillips blade goes some way into a Pozidriv recess and cams out of it. A tip that names
    /// neither (`Wiha 261`) is not known to be wrong.
    pub(crate) fn refuses(&self, tool: &ToolSpec) -> Option<String> {
        let recess = match *self {
            Self::Phillips { size, .. } => Some(("PH", size)),
            Self::Pozidriv { size, .. } => Some(("PZ", size)),
            Self::Torx { size, .. } => Some(("T", size)),
            Self::HexSocket { .. } | Self::ExternalHex { .. } => None,
            Self::Unsupported => return None,
        };
        let fits = match (tool, recess) {
            (ToolSpec::FingerPinch(_), _) => true,
            (ToolSpec::Screwdriver(s), _) => {
                let named = tip_names(&s.tip);
                named.is_empty() || named.iter().any(|&(form, n)| recess.map_or(form == "HEX", |(own, size)| own == form && n.is_none_or(|n| n == size)))
            }
            (_, recess) => recess.is_none(),
        };
        (!fits).then(|| recess.map_or_else(|| "it has no cross or Torx recess".into(), |(form, size)| format!("its recess takes a {form}{size} tip")))
    }

    /// Without a named standard, only infer the sizes shared by the supported nuts.
    pub(crate) fn common_nut(thread_mm: f64) -> Option<Self> {
        let widths = [(3.0, 5.5), (4.0, 7.0), (5.0, 8.0), (6.0, 10.0), (8.0, 13.0)];
        let &(_, mm) = widths.iter().find(|(d, _)| (thread_mm - d).abs() < 0.05)?;
        Some(Self::ExternalHex { mm, base: None })
    }
}

impl ToolSpec {
    /// ISO 2936 L-key by width across flats (0.7 to 36 mm), short arm in the screw.
    pub fn hex_key_metric(af_mm: f64) -> Result<Self, String> {
        let &(af, long, short, depth) =
            HEX_KEYS.iter().find(|k| k.0 == af_mm).ok_or_else(|| format!("no ISO 2936 hex key {af_mm} mm; sizes: {}", sizes(&HEX_KEYS, |k| k.0.to_string())))?;
        Ok(Self::straight_key(af, long, short, depth))
    }

    /// Bondhus short series. The socket, not the key, determines insertion.
    pub fn hex_key_inch(af_mm: f64, depth_mm: f64) -> Option<Self> {
        let &(af, long, short) = INCH_KEYS.iter().find(|k| k.0 == af_mm)?;
        Some(Self::straight_key(af, long, short, depth_mm))
    }

    fn straight_key(af: f64, long: f64, short: f64, depth: f64) -> Self {
        Self::HexLKey(HexLKey {
            af_mm: af,
            short_arm_mm: short,
            long_arm_mm: long,
            engaged_arm: HexKeyArm::Short,
            max_tilt_deg: 0.0,
            required_swing_deg: 60.0,
            engagement_depth_mm: depth,
        })
    }

    /// The L-key for an ISO 4762 socket head cap screw, by thread size (M1.6 to M48).
    pub fn hex_key_for_cap_screw(thread_mm: f64) -> Result<Self, String> {
        let &(_, af) = CAP_SCREW_KEYS
            .iter()
            .find(|k| k.0 == thread_mm)
            .ok_or_else(|| format!("no ISO 4762 cap screw M{thread_mm}; threads: {}", sizes(&CAP_SCREW_KEYS, |k| format!("M{}", k.0))))?;
        Self::hex_key_metric(af)
    }

    /// ISO 2936 L-key used ball end first: long arm in the screw, up to 25 degrees off its axis.
    pub fn hex_key_ball_end_metric(af_mm: f64) -> Result<Self, String> {
        if !(1.5..=10.0).contains(&af_mm) {
            return Err(format!("no ball-end key preset for {af_mm} mm"));
        }
        let mut key = Self::hex_key_metric(af_mm)?;
        if let Self::HexLKey(k) = &mut key {
            k.engaged_arm = HexKeyArm::Long;
            k.max_tilt_deg = 25.0;
        }
        Ok(key)
    }

    /// Straight metric hex screwdriver / Allen driver (0.9 to 12 mm across flats), turning in place
    /// along the screw's axis with zero horizontal handle swing. Blade diameter is the exact
    /// circumscribed hex circle `2 * af / sqrt(3)`.
    pub fn hex_driver_metric(af_mm: f64) -> Result<Self, String> {
        let &(af, blade_len, handle_len) =
            HEX_DRIVERS.iter().find(|k| k.0 == af_mm).ok_or_else(|| format!("no hex driver {af_mm} mm; sizes: {}", sizes(&HEX_DRIVERS, |k| k.0.to_string())))?;
        let depth = HEX_KEYS.iter().find(|k| k.0 == af).map_or(0.5 * af, |k| k.3);
        let dia = 2.0 * af / 3.0_f64.sqrt();
        Ok(Self::Screwdriver(Screwdriver {
            tip: format!("{af} mm hex driver"),
            shaft_dia_mm: dia,
            shaft_len_mm: blade_len,
            handle_dia_mm: handle_len / 3.0,
            handle_len_mm: handle_len,
            engagement_depth_mm: depth,
            cavity_dia_mm: 0.0,
            cavity_depth_mm: 0.0,
        }))
    }

    /// Straight hex driver for an ISO 4762 socket head cap screw, by thread size.
    pub fn hex_driver_for_cap_screw(thread_mm: f64) -> Result<Self, String> {
        let &(_, af) = CAP_SCREW_KEYS
            .iter()
            .find(|k| k.0 == thread_mm)
            .ok_or_else(|| format!("no ISO 4762 cap screw M{thread_mm}; threads: {}", sizes(&CAP_SCREW_KEYS, |k| format!("M{}", k.0))))?;
        Self::hex_driver_metric(af)
    }

    /// Pure straight axial tool-insertion cylinder extending along `+Z` from `-engagement_depth_mm`
    /// to `length_mm - engagement_depth_mm` (0° swing), for checking overhanging obstructions
    /// straight along a fastener's drive axis.
    pub fn insertion_cylinder(tip: &str, dia_mm: f64, length_mm: f64, engagement_depth_mm: f64) -> Result<Self, String> {
        if !(dia_mm.is_finite() && dia_mm > 0.0) {
            return Err(format!("insertion_cylinder: dia_mm must be finite and > 0, got {dia_mm}"));
        }
        if !(length_mm.is_finite() && length_mm > 0.0) {
            return Err(format!("insertion_cylinder: length_mm must be finite and > 0, got {length_mm}"));
        }
        if !(engagement_depth_mm.is_finite() && engagement_depth_mm >= 0.0 && engagement_depth_mm < length_mm) {
            return Err(format!("insertion_cylinder: engagement_depth_mm must be in [0, length_mm), got {engagement_depth_mm}"));
        }
        let half = 0.5 * length_mm;
        Ok(Self::Screwdriver(Screwdriver {
            tip: tip.to_string(),
            shaft_dia_mm: dia_mm,
            shaft_len_mm: half,
            handle_dia_mm: dia_mm,
            handle_len_mm: half,
            engagement_depth_mm,
            cavity_dia_mm: 0.0,
            cavity_depth_mm: 0.0,
        }))
    }

    /// Hollow-shaft straight nut-driver cylinder extending along `+Z` with an inner bore
    /// (`cavity_dia_mm`, `cavity_depth_mm`) so a protruding bolt stud clears the socket core.
    pub fn hollow_nut_driver_cylinder(tip: &str, outer_dia_mm: f64, cavity_dia_mm: f64, length_mm: f64, engagement_depth_mm: f64) -> Result<Self, String> {
        let mut tool = Self::insertion_cylinder(tip, outer_dia_mm, length_mm, engagement_depth_mm)?;
        if !(cavity_dia_mm.is_finite() && cavity_dia_mm > 0.0 && cavity_dia_mm < outer_dia_mm) {
            return Err(format!("hollow_nut_driver_cylinder: cavity_dia_mm ({cavity_dia_mm}) must be in (0, outer_dia_mm={outer_dia_mm})"));
        }
        if let Self::Screwdriver(s) = &mut tool {
            s.cavity_dia_mm = cavity_dia_mm;
            s.cavity_depth_mm = (0.5 * length_mm).max(engagement_depth_mm + 12.0).min(length_mm - 1.0);
        }
        Ok(tool)
    }

    pub(crate) fn stock_socket_dia_mm(af_mm: f64) -> Option<f64> {
        SOCKETS_QUARTER.iter().chain(&SOCKETS_THREE_EIGHTHS).find(|s| (s.0 - af_mm).abs() < 1e-6).map(|s| s.2)
    }

    /// Thin-wall nut-driver / socket clearance diameter (mm) for an external hex width across flats.
    pub(crate) fn socket_clearance_dia_mm(af_mm: f64) -> f64 {
        Self::stock_socket_dia_mm(af_mm).unwrap_or_else(|| (1.42 * af_mm).max(2.0 * af_mm / 3.0_f64.sqrt() + 1.5))
    }

    /// Nominal blade diameter (mm) for a numbered Phillips driver.
    pub(crate) fn phillips_blade_dia_mm(size: u8) -> f64 {
        PHILLIPS.iter().find(|p| p.0 == size).map_or_else(
            || match size {
                3 => 8.0,
                4 => 10.0,
                _ => 6.0,
            },
            |p| p.1,
        )
    }

    /// Blade diameter (mm) of a Pozidriv driver. A record's drive is only read as one in the table's sizes.
    pub(crate) fn pozidriv_blade_dia_mm(size: u8) -> f64 {
        POZIDRIV[usize::from(size)].0
    }

    /// Nominal blade diameter (mm) for a numbered Torx driver.
    pub(crate) fn torx_blade_dia_mm(size: u8) -> f64 {
        TORX.iter().find(|t| t.0 == size).map_or_else(
            || match size {
                0..=9 => 3.5,
                10..=15 => 4.0,
                16..=20 => 4.5,
                21..=27 => 5.0,
                28..=30 => 6.0,
                31..=40 => 7.0,
                _ => 8.0,
            },
            |t| t.1,
        )
    }

    /// On cross and Torx drivers only the tip enters the screw. Other drivers enter at full diameter.
    pub fn screwdriver_custom(tip: &str, shaft_dia_mm: f64, shaft_len_mm: f64, handle_dia_mm: f64, handle_len_mm: f64) -> Self {
        Self::Screwdriver(Screwdriver {
            tip: tip.to_string(),
            shaft_dia_mm,
            shaft_len_mm,
            handle_dia_mm,
            handle_len_mm,
            engagement_depth_mm: if has_recess_tip(tip) { 0.0 } else { DEFAULT_ENGAGEMENT * shaft_dia_mm },
            cavity_dia_mm: 0.0,
            cavity_depth_mm: 0.0,
        })
    }

    /// Phillips screwdriver PH0, PH1 or PH2. The handle diameter is an estimate (a third of the
    /// handle's length): makers publish the length only.
    pub fn phillips(size: u8) -> Result<Self, String> {
        let &(_, dia, len, handle) = PHILLIPS.iter().find(|p| p.0 == size).ok_or_else(|| format!("no Phillips PH{size}; sizes: {}", sizes(&PHILLIPS, |p| format!("PH{}", p.0))))?;
        Ok(Self::screwdriver_custom(&format!("PH{size}"), dia, len, handle / 3.0, handle))
    }

    /// Pozidriv screwdriver PZ0 to PZ4.
    pub fn pozidriv(size: u8) -> Result<Self, String> {
        let &(dia, len, handle, handle_dia) = POZIDRIV.get(usize::from(size)).ok_or_else(|| format!("no Pozidriv PZ{size}; sizes: PZ0 to PZ4"))?;
        Ok(Self::screwdriver_custom(&format!("PZ{size}"), dia, len, handle_dia, handle))
    }

    /// Torx screwdriver T6 to T30. The handle diameter is an estimate, as for [`Self::phillips`].
    pub fn torx(size: u8) -> Result<Self, String> {
        let &(_, dia, len, handle) = TORX.iter().find(|p| p.0 == size).ok_or_else(|| format!("no Torx T{size}; sizes: {}", sizes(&TORX, |p| format!("T{}", p.0))))?;
        Ok(Self::screwdriver_custom(&format!("T{size}"), dia, len, handle / 3.0, handle))
    }

    /// ISO 2725-1 socket on a ratchet. The socket's outside is the standard's largest; the
    /// ratchets are Gedore 2093 U-10 (1/4) and 3093 U-10 (3/8) by head width and overall
    /// length. Estimates: the socket steps out to its drive end half way up, the ratchet's
    /// head stands 14 / 19 mm above the socket, and the handle is three quarters of the
    /// head's width. The socket goes 0.6 of its hex depth over the fastener, which keeps its
    /// face off the seat under a standard head or nut.
    pub fn socket_ratchet(drive: SquareDrive, socket_af_mm: f64) -> Result<Self, String> {
        let (rows, name, len, head_dia, head_height, overall): (&[(f64, f64, f64, f64)], _, _, _, _, _) = match drive {
            SquareDrive::Quarter => (&SOCKETS_QUARTER, "1/4", 26.0, 26.0, 14.0, 130.0),
            SquareDrive::ThreeEighths => (&SOCKETS_THREE_EIGHTHS, "3/8", if socket_af_mm >= 16.0 { 35.0 } else { 32.0 }, 35.0, 19.0, 200.0),
        };
        let &(af, hex_depth, nose, drive_end) =
            rows.iter().find(|s| s.0 == socket_af_mm).ok_or_else(|| format!("no ISO 2725-1 {name} drive socket {socket_af_mm} mm; sizes: {}", sizes(rows, |s| s.0.to_string())))?;
        Ok(Self::SocketRatchet(SocketRatchet {
            drive,
            socket_af_mm: af,
            socket_nose_dia_mm: nose,
            socket_drive_dia_mm: drive_end,
            socket_nose_len_mm: 0.5 * len,
            socket_len_mm: len,
            cavity_depth_mm: hex_depth,
            head_dia_mm: head_dia,
            head_height_mm: head_height,
            handle_len_mm: overall - 0.5 * head_dia,
            handle_width_mm: 0.75 * head_dia,
            handle_thickness_mm: head_height,
            required_swing_deg: 20.0,
            engagement_depth_mm: 0.6 * hex_depth,
        }))
    }

    /// Open-end wrench. Additional GEDORE sizes reserve the full overall length
    /// behind the axis and the widest head width throughout the handle, since
    /// the table does not dimension the jaw center or handle outline.
    /// For 5.5 to 19 mm across flats: the widest head ISO 3318 allows
    /// (`2.1 s + 7`), the shortest length ISO 10102 allows (`8 s + 55`), and a head thickness
    /// fitted to catalogue jaws (`0.21 s + 2.4`: 4 mm at 8, 6.5 mm at 19). Estimate: the
    /// handle is half the head's width. The upper face sits flush with the engagement point.
    pub fn open_end_wrench(af_mm: f64) -> Result<Self, String> {
        let (head, thickness, length, width) = if let Some(&(_, length, thickness, head)) = GEDORE_WRENCHES.iter().find(|r| r.0 == af_mm) {
            (head, thickness, length, head)
        } else if WRENCH_SIZES.contains(&af_mm) {
            let head = (2.1 * af_mm + 7.0).floor();
            (head, 0.21 * af_mm + 2.4, 8.0 * af_mm + 55.0 - 0.5 * head, 0.5 * head)
        } else {
            let mut widths = WRENCH_SIZES.to_vec();
            widths.extend(GEDORE_WRENCHES.iter().map(|w| w.0));
            widths.sort_by(f64::total_cmp);
            return Err(format!("no open-end wrench {af_mm} mm; sizes: {}", sizes(&widths, |s| s.to_string())));
        };
        Ok(Self::OpenEndWrench(OpenEndWrench {
            af_mm,
            head_width_mm: head,
            head_thickness_mm: thickness,
            handle_len_mm: length,
            handle_width_mm: width,
            jaw_offset_deg: 15.0,
            required_swing_deg: 60.0,
            flip: false,
            engagement_depth_mm: thickness,
        }))
    }

    /// [`Self::open_end_wrench`] turned over between strokes: 30 degrees of swing, proven for
    /// the wrench both ways up.
    pub fn open_end_wrench_flip(af_mm: f64) -> Result<Self, String> {
        let mut wrench = Self::open_end_wrench(af_mm)?;
        if let Self::OpenEndWrench(w) = &mut wrench {
            w.required_swing_deg = 30.0;
            w.flip = true;
        }
        Ok(wrench)
    }

    /// Thumb and index finger on a part `pinch_width_mm` wide, keeping `clearance_mm` around
    /// the hand. An adult hand, as estimates: 22 mm fingers reaching 50 mm, 5 mm of it down
    /// the part's sides, ahead of a 90 x 50 x 80 mm hand.
    pub fn finger_pinch(pinch_width_mm: f64, clearance_mm: f64) -> Self {
        Self::FingerPinch(FingerPinch {
            pinch_width_mm,
            finger_dia_mm: 22.0,
            finger_len_mm: 50.0,
            hand_width_mm: 90.0,
            hand_thickness_mm: 50.0,
            hand_len_mm: 80.0,
            clearance_mm,
            engagement_depth_mm: 5.0,
        })
    }

    /// Short name for reports.
    pub fn label(&self) -> String {
        match self {
            Self::HexLKey(k) if k.max_tilt_deg > 0.0 => format!("{} mm ball-end hex key", k.af_mm),
            Self::HexLKey(k) => format!("{} mm hex key", k.af_mm),
            Self::Screwdriver(s) if s.tip.ends_with("driver") => s.tip.clone(),
            Self::Screwdriver(s) => format!("{} screwdriver", s.tip),
            Self::SocketRatchet(s) => {
                let drive = if s.drive == SquareDrive::Quarter { "1/4" } else { "3/8" };
                format!("{} mm socket on {drive} ratchet", s.socket_af_mm)
            }
            Self::OpenEndWrench(w) => format!("{} mm open-end wrench", w.af_mm),
            Self::FingerPinch(f) => format!("finger pinch ({} mm)", f.pinch_width_mm),
        }
    }

    /// Swing one stroke needs, in degrees; 0 for tools that turn in place.
    pub fn required_swing_deg(&self) -> f64 {
        match self {
            Self::HexLKey(k) => k.required_swing_deg,
            Self::SocketRatchet(s) => s.required_swing_deg,
            Self::OpenEndWrench(w) => w.required_swing_deg,
            Self::Screwdriver(_) | Self::FingerPinch(_) => 0.0,
        }
    }

    /// Largest angle the shaft may lean off the fastener's axis.
    pub fn max_tilt_deg(&self) -> f64 {
        match self {
            Self::HexLKey(k) => k.max_tilt_deg,
            _ => 0.0,
        }
    }

    /// Valid `(handle_clock_deg, start_flipped)` candidates for free search, given the
    /// fastener's hex flat-normal orientation `phase_deg` (degrees in `[0, 360)`).
    ///
    /// Catalog hex nuts have flat normals along local `+X` (`phase_deg = 0`), so their flats
    /// run along `phase_deg + 30° + 60°·k`. An open-end wrench's jaw slides along a flat
    /// direction (`clock ± jaw_offset_deg ≡ phase_deg + 30° mod 60°`). Hex L-keys index every
    /// 60° from `phase_deg`; free-indexing tools step every 30°.
    pub(crate) fn free_clocks_deg(&self, phase_deg: f64) -> Vec<(f64, bool)> {
        let norm = |deg: f64| {
            let a = deg.rem_euclid(360.0);
            if a == 360.0 || a == 0.0 { 0.0 } else { a }
        };
        match self {
            Self::Screwdriver(_) => vec![(0.0, false)],
            Self::FingerPinch(_) => (0..6).map(|k| (k as f64 * 30.0, false)).collect(),
            Self::SocketRatchet(_) => (0..12).map(|k| (k as f64 * 30.0, false)).collect(),
            Self::HexLKey(_) => (0..6).map(|k| (norm(phase_deg + k as f64 * 60.0), false)).collect(),
            Self::OpenEndWrench(w) => {
                // Flat directions lie 30° off the flat normals (60° periodic).
                let flat_phase = phase_deg + 30.0;
                let mut clocks: Vec<(f64, bool)> = (0..6).map(|k| (norm(flat_phase - w.jaw_offset_deg + k as f64 * 60.0), false)).collect();
                if w.flip {
                    for k in 0..6 {
                        clocks.push((norm(flat_phase + w.jaw_offset_deg + k as f64 * 60.0), true));
                    }
                }
                clocks
            }
        }
    }

    /// Room the tool keeps by its own definition, on top of the request's.
    pub(crate) fn own_clearance_mm(&self) -> f64 {
        match self {
            Self::FingerPinch(f) => f.clearance_mm,
            _ => 0.0,
        }
    }

    /// Whether the proof must hold for the tool both ways up.
    pub(crate) fn flips(&self) -> bool {
        matches!(self, Self::OpenEndWrench(w) if w.flip)
    }

    pub fn validate(&self) -> Result<(), String> {
        let positive = |what: &str, v: f64| {
            if v.is_finite() && v > 0.0 { Ok(()) } else { Err(format!("{}: {what} must be finite and > 0, got {v}", self.label())) }
        };
        let at_least = |what: &str, v: f64, min: f64| {
            if v.is_finite() && v >= min { Ok(()) } else { Err(format!("{}: {what} must be finite and >= {min}, got {v}", self.label())) }
        };
        let swing = |v: f64| {
            if v.is_finite() && (0.0..=360.0).contains(&v) { Ok(()) } else { Err(format!("{}: required_swing_deg must be within 0..=360, got {v}", self.label())) }
        };
        match self {
            Self::HexLKey(k) => {
                positive("af_mm", k.af_mm)?;
                at_least("short_arm_mm", k.short_arm_mm, 2.0 * k.af_mm)?;
                at_least("long_arm_mm", k.long_arm_mm, k.short_arm_mm)?;
                at_least("engagement_depth_mm", k.engagement_depth_mm, 0.0)?;
                swing(k.required_swing_deg)?;
                if !(k.max_tilt_deg.is_finite() && (0.0..=45.0).contains(&k.max_tilt_deg)) {
                    return Err(format!("{}: max_tilt_deg must be within 0..=45, got {}", self.label(), k.max_tilt_deg));
                }
                if k.max_tilt_deg > 0.0 && k.engaged_arm != HexKeyArm::Long {
                    return Err(format!("{}: a ball end is on the long arm; set engaged_arm to long", self.label()));
                }
                Ok(())
            }
            Self::Screwdriver(s) => {
                positive("shaft_dia_mm", s.shaft_dia_mm)?;
                positive("shaft_len_mm", s.shaft_len_mm)?;
                positive("handle_dia_mm", s.handle_dia_mm)?;
                positive("handle_len_mm", s.handle_len_mm)?;
                at_least("engagement_depth_mm", s.engagement_depth_mm, 0.0)?;
                at_least("cavity_dia_mm", s.cavity_dia_mm, 0.0)?;
                at_least("cavity_depth_mm", s.cavity_depth_mm, 0.0)?;
                if s.cavity_dia_mm > 0.0 && s.cavity_dia_mm >= s.shaft_dia_mm {
                    return Err(format!("{}: cavity_dia_mm must be < shaft_dia_mm, got {}", self.label(), s.cavity_dia_mm));
                }
                Ok(())
            }
            Self::SocketRatchet(s) => {
                positive("socket_af_mm", s.socket_af_mm)?;
                at_least("socket_nose_dia_mm", s.socket_nose_dia_mm, s.socket_af_mm)?;
                at_least("socket_drive_dia_mm", s.socket_drive_dia_mm, s.socket_nose_dia_mm)?;
                positive("socket_len_mm", s.socket_len_mm)?;
                at_least("socket_nose_len_mm", s.socket_nose_len_mm, 0.0)?;
                at_least("socket_len_mm", s.socket_len_mm, s.socket_nose_len_mm)?;
                at_least("cavity_depth_mm", s.cavity_depth_mm, 0.0)?;
                positive("head_dia_mm", s.head_dia_mm)?;
                positive("head_height_mm", s.head_height_mm)?;
                at_least("handle_len_mm", s.handle_len_mm, 0.5 * s.head_dia_mm)?;
                positive("handle_width_mm", s.handle_width_mm)?;
                positive("handle_thickness_mm", s.handle_thickness_mm)?;
                at_least("engagement_depth_mm", s.engagement_depth_mm, 0.0)?;
                swing(s.required_swing_deg)
            }
            Self::OpenEndWrench(w) => {
                positive("af_mm", w.af_mm)?;
                // The circular head must contain both corners of the jaw throat.
                at_least("head_width_mm", w.head_width_mm, 2.0 * (OpenEndWrench::THROAT * w.af_mm).hypot(0.5 * w.af_mm))?;
                positive("head_thickness_mm", w.head_thickness_mm)?;
                at_least("handle_len_mm", w.handle_len_mm, 0.5 * w.head_width_mm)?;
                positive("handle_width_mm", w.handle_width_mm)?;
                at_least("engagement_depth_mm", w.engagement_depth_mm, 0.0)?;
                swing(w.required_swing_deg)?;
                if !(w.jaw_offset_deg.is_finite() && (0.0..=75.0).contains(&w.jaw_offset_deg)) {
                    return Err(format!("{}: jaw_offset_deg must be within 0..=75, got {}", self.label(), w.jaw_offset_deg));
                }
                if w.flip {
                    let two_stroke = 2.0 * w.required_swing_deg;
                    let rem = two_stroke.rem_euclid(60.0);
                    let closes_hex = w.required_swing_deg >= 30.0 && rem.min(60.0 - rem) < 1e-6;
                    if !closes_hex {
                        return Err(format!(
                            "{}: flip requires 2 * required_swing_deg to be a positive multiple of 60 deg so two strokes close one hex flat, got {}",
                            self.label(),
                            w.required_swing_deg
                        ));
                    }
                }
                Ok(())
            }
            Self::FingerPinch(f) => {
                positive("pinch_width_mm", f.pinch_width_mm)?;
                positive("finger_dia_mm", f.finger_dia_mm)?;
                positive("finger_len_mm", f.finger_len_mm)?;
                positive("hand_width_mm", f.hand_width_mm)?;
                positive("hand_thickness_mm", f.hand_thickness_mm)?;
                positive("hand_len_mm", f.hand_len_mm)?;
                at_least("clearance_mm", f.clearance_mm, 0.0)?;
                at_least("engagement_depth_mm", f.engagement_depth_mm, 0.0)
            }
        }
    }
}
