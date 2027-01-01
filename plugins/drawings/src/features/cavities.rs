//! Non-circular cavities read back from the exact field: obround/stadium slots (axis-aligned or
//! angled, through or blind), interior prismatic pockets (rectangular or rounded-rectangular,
//! through or blind), and closed face grooves (a blind channel round an island left standing to
//! the face: an O-ring or face-seal gland, rectangular or round). Every candidate found in a
//! view's fitted curves is certified by probing the 3D field just inside and just outside its
//! walls and across its interior floor.

mod detect;
mod walls;

use super::{Precision, RoundKind, same_opt, same_size};
use crate::geom::*;
use crate::text::number;

pub use detect::{detect_pockets, detect_slots};

/// One obround/stadium slot (two semicircular ends joined by parallel straight walls)
/// detected in a view and certified against the 3D field.
#[derive(Clone, Copy, Debug)]
pub struct SlotItem {
    /// Centres of the two semicircular ends, in view millimetres.
    pub c1: P,
    pub c2: P,
    /// End-arc radius (half of slot width).
    pub r: f64,
    pub through: bool,
    pub depth: Option<f64>,
    pub far_side: bool,
    pub span: (f64, f64),
    pub visible: bool,
    pub part: u16,
}

impl SlotItem {
    pub fn width(&self) -> f64 {
        2.0 * self.r
    }

    pub fn length(&self) -> f64 {
        dist(self.c1, self.c2) + 2.0 * self.r
    }

    pub fn centre(&self) -> P {
        lerp(self.c1, self.c2, 0.5)
    }

    pub fn axis(&self) -> P {
        unit(sub(self.c2, self.c1))
    }

    /// Orientation angle in `[0, 180)` degrees in view coordinates.
    pub fn angle_deg(&self) -> f64 {
        angle_deg(self.axis())
    }

    /// Acute orientation angle from horizontal when not aligned with x or y (`None` if H or V).
    pub fn non_cardinal_angle_deg(&self) -> Option<f64> {
        non_cardinal(self.angle_deg())
    }
}

/// The angle of the line along `u` in `[0, 180)` degrees in view coordinates.
fn angle_deg(u: P) -> f64 {
    let mut deg = u[1].atan2(u[0]).to_degrees().rem_euclid(180.0);
    if (deg - 180.0).abs() < 1e-6 {
        deg = 0.0;
    }
    deg
}

/// An angle `deg` in `[0, 180)` where it is aligned with neither x nor y.
fn non_cardinal(deg: f64) -> Option<f64> {
    if deg <= 0.5 || (deg - 90.0).abs() <= 0.5 || (180.0 - deg) <= 0.5 { None } else { Some(deg) }
}

/// The lines a slot's or pocket's callout ends with: the side it opens on, its angle.
fn closing(lines: &mut Vec<String>, far_side: bool, angle_deg: Option<f64>) {
    if far_side {
        lines.push("FAR SIDE".into());
    }
    lines.extend(angle_deg.map(|ang| format!("AT {}\u{b0}", number(ang, 1))));
}

/// One or more identical obround/stadium slots as a drawing calls them out.
#[derive(Clone, Debug)]
pub struct Slot {
    pub precision: Precision,
    pub items: Vec<SlotItem>,
    pub width: f64,
    pub length: f64,
    pub through: bool,
    pub depth: Option<f64>,
    pub far_side: bool,
    /// Orientation angle in degrees when not aligned with horizontal or vertical.
    pub angle_deg: Option<f64>,
    pub span: (f64, f64),
    pub part: u16,
}

impl Slot {
    pub fn spec(&self) -> Vec<String> {
        let n = |v| self.precision.size(v);
        let reach = match (self.through, self.depth) {
            (true, _) => " THRU".to_string(),
            (false, Some(d)) => format!(" \u{21a7}{}", n(d)),
            (false, None) => String::new(),
        };
        let mut lines = vec![format!("{} \u{d7} {} SLOT{reach}", n(self.width), n(self.length))];
        closing(&mut lines, self.far_side, self.angle_deg);
        lines
    }

    pub fn callout(&self) -> Vec<String> {
        let walls = if self.through { super::aligned(self.items.iter().map(|s| (s.c1, s.c2))).map_or(1, |(_, walls)| walls) } else { 1 };
        super::counted(self.spec(), self.items.len() / walls, walls)
    }
}

/// Non-rectangular circular-derived panel cutout profile: D-flat, double-D, or keyed bore.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CutoutProfile {
    /// Circular bore clipped by one flat chord (`dia`, `across_flat = r + d_flat`).
    DFlat { dia: f64, across_flat: f64 },
    /// Circular bore clipped by two parallel opposite flat chords (`dia`, `across_flats = 2 * d_flat`).
    DoubleD { dia: f64, across_flats: f64 },
    /// Circular bore with radial anti-rotation keyway notch (`dia`, `key_width`, `overall_height = r + d_key`).
    Keyed { dia: f64, key_width: f64, overall_height: f64 },
}

impl CutoutProfile {
    pub fn dia(self) -> f64 {
        match self {
            CutoutProfile::DFlat { dia, .. } | CutoutProfile::DoubleD { dia, .. } | CutoutProfile::Keyed { dia, .. } => dia,
        }
    }

    fn alike(self, other: Self, precision: &Precision) -> bool {
        match (self, other) {
            (CutoutProfile::DFlat { dia: d1, across_flat: a1 }, CutoutProfile::DFlat { dia: d2, across_flat: a2 }) => precision.same_diameter(d1, d2) && precision.same(a1, a2),
            (CutoutProfile::DoubleD { dia: d1, across_flats: a1 }, CutoutProfile::DoubleD { dia: d2, across_flats: a2 }) => {
                precision.same_diameter(d1, d2) && precision.same(a1, a2)
            }
            (CutoutProfile::Keyed { dia: d1, key_width: w1, overall_height: h1 }, CutoutProfile::Keyed { dia: d2, key_width: w2, overall_height: h2 }) => {
                precision.same_diameter(d1, d2) && precision.same(w1, w2) && precision.same(h1, h2)
            }
            _ => false,
        }
    }
}

/// One interior prismatic pocket (rectangular or rounded-rectangular cavity) detected in a view
/// and certified against the 3D field; or, with a `ring`, a closed groove of that outline; or,
/// with a `profile`, a D-flat, double-D, or keyed circular panel cutout.
#[derive(Clone, Copy, Debug)]
pub struct PocketItem {
    pub centre: P,
    /// Unit major axis (along `length`), normalized into `[0, 180)` degrees; for a `DFlat` or
    /// `Keyed` cutout, points from `centre` toward the flat or keyway notch.
    pub u: P,
    pub length: f64,
    pub width: f64,
    /// Corner fillet radius (`0.0` for sharp corners).
    pub corner_r: f64,
    pub through: bool,
    pub depth: Option<f64>,
    pub far_side: bool,
    pub span: (f64, f64),
    pub visible: bool,
    pub part: u16,
    /// A groove's width, where this is a closed groove round an island standing to its face
    /// (`length`, `width` and `corner_r` its outside): a round one is a circle of `length`.
    pub ring: Option<f64>,
    /// Circular-derived panel cutout profile (D-flat, double-D, or keyed bore).
    pub profile: Option<CutoutProfile>,
    /// An opening through a wall takes the middle of it, and it was read beside that.
    pub broken: bool,
}

impl PocketItem {
    /// Its walls' half sizes along `u` and across: the outside's, and a groove's island's.
    pub fn walls(&self) -> Vec<(f64, f64)> {
        let outside = (0.5 * self.length, 0.5 * self.width);
        std::iter::once(outside).chain(self.ring.map(|g| (outside.0 - g, outside.1 - g))).collect()
    }

    pub fn angle_deg(&self) -> f64 {
        angle_deg(self.u)
    }

    pub fn non_cardinal_angle_deg(&self) -> Option<f64> {
        non_cardinal(self.angle_deg())
    }
}

/// One or more identical interior prismatic pockets as a drawing calls them out.
#[derive(Clone, Debug)]
pub struct Pocket {
    pub precision: Precision,
    pub items: Vec<PocketItem>,
    pub length: f64,
    pub width: f64,
    pub corner_r: Option<f64>,
    pub through: bool,
    pub depth: Option<f64>,
    pub far_side: bool,
    pub angle_deg: Option<f64>,
    pub span: (f64, f64),
    pub part: u16,
    /// A closed groove's width (`PocketItem::ring`).
    pub ring: Option<f64>,
    /// Circular-derived panel cutout profile (D-flat, double-D, or keyed bore).
    pub profile: Option<CutoutProfile>,
}

fn round_outside(length: f64, width: f64, corner: Option<f64>) -> bool {
    same_size(length, width) && corner.is_some_and(|r| same_size(2.0 * r, length))
}

impl Pocket {
    /// Whether it is a closed groove round an island rather than a pocket.
    pub fn is_groove(&self) -> bool {
        self.ring.is_some()
    }

    pub fn spec(&self) -> Vec<String> {
        let n = |v| self.precision.size(v);
        if let Some(profile) = self.profile {
            let reach = match (self.through, self.depth) {
                (true, _) => " THRU".to_string(),
                (false, Some(d)) => format!(" \u{21a7}{}", n(d)),
                (false, None) => String::new(),
            };
            let mut lines = match profile {
                CutoutProfile::DFlat { dia, across_flat } => vec![format!("\u{d8}{} \u{d7} {} D-CUTOUT{reach}", self.precision.diameter(dia), n(across_flat))],
                CutoutProfile::DoubleD { dia, across_flats } => vec![format!("\u{d8}{} \u{d7} {} DOUBLE-D{reach}", self.precision.diameter(dia), n(across_flats))],
                CutoutProfile::Keyed { dia, key_width, overall_height } => {
                    vec![format!("\u{d8}{} KEYED CUTOUT{reach}", self.precision.diameter(dia)), format!("KEY {} \u{d7} {}", n(key_width), n(overall_height))]
                }
            };
            closing(&mut lines, self.far_side, self.angle_deg);
            return lines;
        }
        if let Some(g) = self.ring {
            // A groove: its width and depth, then its outside (a round one by its diameter).
            let round = round_outside(self.length, self.width, self.corner_r);
            let mut lines = vec![format!("{} WIDE GROOVE{}", n(g), self.depth.map_or(String::new(), |d| format!(" \u{21a7}{}", n(d))))];
            if round {
                lines.push(format!("\u{d8}{} OUTSIDE", self.precision.diameter(self.length)));
            } else {
                lines.push(format!("{} \u{d7} {} OUTSIDE", n(self.length), n(self.width)));
                lines.extend(self.corner_r.map(|rc| format!("R{} CORNERS", number(rc, 2))));
            }
            closing(&mut lines, self.far_side, self.angle_deg);
            return lines;
        }
        let head = match (self.through, self.depth) {
            (true, _) => format!("{} \u{d7} {} CUTOUT THRU", n(self.length), n(self.width)),
            (false, Some(d)) => format!("{} \u{d7} {} POCKET \u{21a7}{}", n(self.length), n(self.width), n(d)),
            (false, None) => format!("{} \u{d7} {} POCKET", n(self.length), n(self.width)),
        };
        let mut lines = vec![head];
        lines.extend(self.corner_r.map(|rc| format!("R{} CORNERS", number(rc, 2))));
        closing(&mut lines, self.far_side, self.angle_deg);
        lines
    }

    pub fn callout(&self) -> Vec<String> {
        let walls = if self.through { super::aligned(self.items.iter().map(|s| (s.centre, s.u))).map_or(1, |(_, walls)| walls) } else { 1 };
        super::counted(self.spec(), self.items.len() / walls, walls)
    }
}

fn same_angle(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => (x - y).abs() <= 0.5 || number(x, 1) == number(y, 1),
        (None, None) => true,
        _ => false,
    }
}

/// Group identical detected slots into callouts.
pub fn group_slots(items: &[SlotItem]) -> Vec<Slot> {
    group_slots_at(items, &Precision::default())
}

pub(crate) fn group_slots_at(items: &[SlotItem], precision: &Precision) -> Vec<Slot> {
    let alike = |o: &SlotItem, item: &SlotItem| {
        o.part == item.part
            && o.through == item.through
            && o.far_side == item.far_side
            && precision.same(o.width(), item.width())
            && precision.same(o.length(), item.length())
            && precision.same_opt(o.depth, item.depth)
            && same_angle(o.non_cardinal_angle_deg(), item.non_cardinal_angle_deg())
    };
    super::grouped(items.iter().copied(), alike)
        .into_iter()
        .map(|g| {
            let k = g.len() as f64;
            let width = g.iter().map(SlotItem::width).sum::<f64>() / k;
            let length = g.iter().map(SlotItem::length).sum::<f64>() / k;
            let depth = g[0].depth.map(|_| g.iter().filter_map(|s| s.depth).sum::<f64>() / k);
            let angle_deg = g[0].non_cardinal_angle_deg().map(|_| g.iter().filter_map(SlotItem::non_cardinal_angle_deg).sum::<f64>() / k);
            let span = g.iter().fold(g[0].span, |s, x| (s.0.min(x.span.0), s.1.max(x.span.1)));
            Slot { precision: precision.clone(), part: g[0].part, through: g[0].through, far_side: g[0].far_side, width, length, depth, angle_deg, span, items: g }
        })
        .collect()
}

/// Group identical detected pockets into callouts.
pub fn group_pockets(items: &[PocketItem]) -> Vec<Pocket> {
    group_pockets_at(items, &Precision::default())
}

pub(crate) fn group_pockets_at(items: &[PocketItem], precision: &Precision) -> Vec<Pocket> {
    let corner = |p: &PocketItem| (p.corner_r > 0.05).then_some(p.corner_r);
    let alike = |o: &PocketItem, item: &PocketItem| {
        let same_profile = match (o.profile, item.profile) {
            (Some(a), Some(b)) => a.alike(b, precision),
            (None, None) => true,
            _ => false,
        };
        o.part == item.part
            && o.through == item.through
            && o.far_side == item.far_side
            && same_profile
            && (if o.ring.is_some() && round_outside(o.length, o.width, corner(o)) {
                precision.same_diameter(o.length, item.length) && same_size(o.width, item.width)
            } else {
                precision.same(o.length, item.length) && precision.same(o.width, item.width)
            })
            && same_opt(corner(o), corner(item))
            && precision.same_opt(o.depth, item.depth)
            && precision.same_opt(o.ring, item.ring)
            && same_angle(o.non_cardinal_angle_deg(), item.non_cardinal_angle_deg())
    };
    super::grouped(items.iter().copied(), alike)
        .into_iter()
        .map(|g| {
            let k = g.len() as f64;
            let ring = g[0].ring.map(|_| g.iter().filter_map(|p| p.ring).sum::<f64>() / k);
            let length = g.iter().map(|p| p.length).sum::<f64>() / k;
            let width = g.iter().map(|p| p.width).sum::<f64>() / k;
            let corner_r = (g[0].corner_r > 0.05).then(|| g.iter().map(|p| p.corner_r).sum::<f64>() / k);
            let depth = g[0].depth.map(|_| g.iter().filter_map(|p| p.depth).sum::<f64>() / k);
            let angle_deg = g[0].non_cardinal_angle_deg().map(|_| g.iter().filter_map(PocketItem::non_cardinal_angle_deg).sum::<f64>() / k);
            let span = g.iter().fold(g[0].span, |s, x| (s.0.min(x.span.0), s.1.max(x.span.1)));
            let profile = g[0].profile.map(|p0| match p0 {
                CutoutProfile::DFlat { .. } => CutoutProfile::DFlat {
                    dia: g
                        .iter()
                        .filter_map(|p| match p.profile {
                            Some(CutoutProfile::DFlat { dia, .. }) => Some(dia),
                            _ => None,
                        })
                        .sum::<f64>()
                        / k,
                    across_flat: g
                        .iter()
                        .filter_map(|p| match p.profile {
                            Some(CutoutProfile::DFlat { across_flat, .. }) => Some(across_flat),
                            _ => None,
                        })
                        .sum::<f64>()
                        / k,
                },
                CutoutProfile::DoubleD { .. } => CutoutProfile::DoubleD {
                    dia: g
                        .iter()
                        .filter_map(|p| match p.profile {
                            Some(CutoutProfile::DoubleD { dia, .. }) => Some(dia),
                            _ => None,
                        })
                        .sum::<f64>()
                        / k,
                    across_flats: g
                        .iter()
                        .filter_map(|p| match p.profile {
                            Some(CutoutProfile::DoubleD { across_flats, .. }) => Some(across_flats),
                            _ => None,
                        })
                        .sum::<f64>()
                        / k,
                },
                CutoutProfile::Keyed { .. } => CutoutProfile::Keyed {
                    dia: g
                        .iter()
                        .filter_map(|p| match p.profile {
                            Some(CutoutProfile::Keyed { dia, .. }) => Some(dia),
                            _ => None,
                        })
                        .sum::<f64>()
                        / k,
                    key_width: g
                        .iter()
                        .filter_map(|p| match p.profile {
                            Some(CutoutProfile::Keyed { key_width, .. }) => Some(key_width),
                            _ => None,
                        })
                        .sum::<f64>()
                        / k,
                    overall_height: g
                        .iter()
                        .filter_map(|p| match p.profile {
                            Some(CutoutProfile::Keyed { overall_height, .. }) => Some(overall_height),
                            _ => None,
                        })
                        .sum::<f64>()
                        / k,
                },
            });
            Pocket {
                precision: precision.clone(),
                part: g[0].part,
                through: g[0].through,
                far_side: g[0].far_side,
                length,
                width,
                corner_r,
                depth,
                angle_deg,
                span,
                ring,
                profile,
                items: g,
            }
        })
        .collect()
}

/// The closed round grooves among a view's rounds: a blind hole's wall about a boss standing
/// from its floor to the face it opens on (an O-ring gland round a spigot), with no wall of a
/// step down between them (a recess stepped deeper round a spigot is no groove), by the indices
/// of the two in `rounds`.
pub(super) fn round_grooves(rounds: &[super::Round], ext: f64) -> Vec<(usize, usize)> {
    let (tol, centred) = (1e-5 * ext, 1e-4 * ext);
    let mut out = Vec::new();
    for (oi, o) in rounds.iter().enumerate() {
        let RoundKind::Hole { from, to, near, far } = o.kind else { continue };
        if near == far {
            continue;
        }
        let (face, foot) = if near { (from, to) } else { (to, from) };
        let island = rounds.iter().enumerate().filter(|(_, i)| i.part == o.part && i.r < o.r - centred && dist(i.c, o.c) <= centred).find(|(_, i)| match i.kind {
            RoundKind::Boss { from: bf, to: bt } => {
                let (bface, bfoot) = if near { (bf, bt) } else { (bt, bf) };
                (bface - face).abs() <= tol && (bfoot - foot).abs() <= 0.5 * (o.r - i.r)
            }
            _ => false,
        });
        let Some((ii, i)) = island else { continue };
        let stepped =
            rounds.iter().any(|w| w.part == o.part && dist(w.c, o.c) <= centred && w.r > i.r + centred && w.r < o.r - centred && matches!(w.kind, RoundKind::Hole { .. }));
        if !stepped {
            out.push((oi, ii));
        }
    }
    out
}

/// The closed round grooves of `round_grooves` as pockets with a `ring`.
pub fn round_groove_items(rounds: &[super::Round], ext: f64) -> Vec<PocketItem> {
    round_grooves(rounds, ext)
        .into_iter()
        .filter_map(|(oi, ii)| {
            let (o, i) = (&rounds[oi], &rounds[ii]);
            let RoundKind::Hole { from, to, near, .. } = o.kind else { return None };
            let d = 2.0 * o.r;
            Some(PocketItem {
                centre: o.c,
                u: [1.0, 0.0],
                length: d,
                width: d,
                corner_r: o.r,
                through: false,
                depth: Some(to - from),
                far_side: !near,
                span: (from, to),
                visible: o.visible,
                part: o.part,
                ring: Some(o.r - i.r),
                profile: None,
                broken: false,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_and_pocket_callouts_format_and_group_cleanly() {
        let s1 = SlotItem { c1: [-6.0, 0.0], c2: [6.0, 0.0], r: 3.0, through: true, depth: None, far_side: false, span: (0.0, 10.0), visible: true, part: 0 };
        let s2 = SlotItem { c1: [0.0, -6.0], c2: [0.0, 6.0], r: 3.0005, through: true, depth: None, far_side: false, span: (0.0, 10.0), visible: true, part: 0 };
        let s3 = SlotItem { c1: [0.0, 0.0], c2: polar([0.0, 0.0], 8.0, 30f64.to_radians()), r: 2.5, through: false, depth: Some(4.0), span: (0.0, 4.0), ..s1 };
        let grouped = group_slots(&[s1, s2, s3]);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].callout(), ["2\u{d7} 6 \u{d7} 18 SLOT THRU"]);
        assert_eq!(grouped[1].callout(), ["5 \u{d7} 13 SLOT \u{21a7}4", "AT 30\u{b0}"]);

        // In particular the ordinary jitter allowance must never merge a
        // fitted inch-sized slot with the next nominal or average its depth.
        let slot = SlotItem { r: 7.9375 / 2.0, through: false, depth: Some(4.001), ..s1 };
        let precise = group_slots_at(
            &[slot, SlotItem { r: 7.9376 / 2.0, ..slot }, SlotItem { depth: Some(4.002), ..slot }],
            &Precision::new(&["7.9375=H7", "19.9375=L", "4.001=X"].map(|s| s.parse().unwrap()), 80.0).unwrap(),
        );
        assert_eq!(precise.len(), 3);
        assert_eq!(precise[0].callout(), ["7.9375 × 19.9375 SLOT ↧4.001"]);

        let p1 = PocketItem {
            centre: [28.0, 0.0],
            u: [1.0, 0.0],
            length: 12.0,
            width: 8.0,
            corner_r: 0.0,
            through: false,
            depth: Some(4.0),
            far_side: false,
            span: (0.0, 4.0),
            visible: true,
            part: 0,
            ring: None,
            profile: None,
            broken: false,
        };
        let p2 = PocketItem { centre: [-20.0, 0.0], length: 20.0, width: 12.0, corner_r: 2.0, depth: Some(5.0), span: (0.0, 5.0), ..p1 };
        let pgrouped = group_pockets(&[p1, p2]);
        assert_eq!(pgrouped[0].callout(), ["12 \u{d7} 8 POCKET \u{21a7}4"]);
        assert_eq!(pgrouped[1].callout(), ["20 \u{d7} 12 POCKET \u{21a7}5", "R2 CORNERS"]);
    }
}
