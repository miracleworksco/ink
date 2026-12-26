//! What a conductor carries and what it drops.
//!
//! Gauges: NFPA 79 Table 12.5.1 (copper, 30 degC ambient, by insulation temperature), its ambient correction by bands
//! (12.5.5(a)) and its adjustment for more than three loaded conductors (12.5.5(b)), as reprinted by Lutze:
//! <https://airlinemedia.airlinehyd.com/Literature/Manufacturer_Catalogs/Lutze/datasheets/LUTZE_M120418%2099%20Ampacity%20per%20NFPA%2079.pdf>
//! Square millimetres: IEC 60204-1:2016 Table 6 (PVC, 40 degC, methods B1 and B2, and control circuit pairs), Table D.1
//! for the ambient, D.3 for the loaded conductors of one cable and D.2 for cables and circuits together. A value between
//! two columns of a table is the worse one's. Lying together for less than 600 mm is no bundle (NEC 310.15(C)(1)).

use crate::{Core, Size, Wiring};
use std::collections::BTreeMap;

/// Copper's change of resistance per degree.
const ALPHA: f64 = 0.00393;
/// Annealed copper at 20 degC, ohm mm2 / m.
const RHO: f64 = 0.017241;

/// AWG; amps at 60, 75 and 90 degC insulation (0: the table has none).
const NFPA_79: [(u8, [f64; 3]); 12] = [
    (30, [0.0, 0.5, 0.5]),
    (28, [0.0, 0.8, 0.8]),
    (26, [0.0, 1.0, 1.0]),
    (24, [2.0, 2.0, 2.0]),
    (22, [3.0, 3.0, 3.0]),
    (20, [5.0, 5.0, 5.0]),
    (18, [7.0, 7.0, 14.0]),
    (16, [10.0, 10.0, 18.0]),
    (14, [20.0, 20.0, 25.0]),
    (12, [25.0, 25.0, 30.0]),
    (10, [30.0, 35.0, 40.0]),
    (8, [40.0, 50.0, 55.0]),
];

/// mm2; amps alone in conduit (B1), as a multicore cable (B2); ohm per km of IEC 60228 class 5 copper at 20 degC.
const IEC_60204: [(f64, f64, f64, Option<f64>); 10] = [
    (0.2, 4.5, 4.3, None),
    (0.5, 7.9, 7.5, Some(39.0)),
    (0.75, 8.6, 8.5, Some(26.0)),
    (1.0, 10.3, 10.1, Some(19.5)),
    (1.5, 13.5, 13.1, Some(13.3)),
    (2.5, 18.3, 17.4, Some(7.98)),
    (4.0, 24.0, 23.0, Some(4.95)),
    (6.0, 31.0, 30.0, Some(3.3)),
    (10.0, 44.0, 40.0, Some(1.91)),
    (16.0, 59.0, 54.0, Some(1.21)),
];

/// NFPA 79 Table 12.5.5(a): up to this ambient, by insulation. 0: not at all.
const NFPA_WARM: [(f64, [f64; 3]); 9] = [
    (30.0, [1.0, 1.0, 1.0]),
    (35.0, [0.91, 0.94, 0.96]),
    (40.0, [0.82, 0.88, 0.91]),
    (45.0, [0.71, 0.82, 0.87]),
    (50.0, [0.58, 0.75, 0.82]),
    (55.0, [0.41, 0.67, 0.76]),
    (60.0, [0.0, 0.58, 0.71]),
    (70.0, [0.0, 0.33, 0.58]),
    (80.0, [0.0, 0.0, 0.41]),
];
/// Table 12.5.5(b), by loaded conductors.
const NFPA_TOGETHER: [(usize, f64); 7] = [(3, 1.0), (6, 0.8), (9, 0.7), (20, 0.5), (30, 0.45), (40, 0.4), (usize::MAX, 0.35)];
/// IEC 60204-1 Table D.1.
const IEC_WARM: [(f64, f64); 5] = [(40.0, 1.0), (45.0, 0.91), (50.0, 0.82), (55.0, 0.71), (60.0, 0.58)];
/// Table D.3: the loaded conductors of one cable, and its loaded pairs under 1 mm2.
const IEC_CORES: [(usize, f64); 5] = [(3, 1.0), (5, 0.75), (7, 0.65), (10, 0.55), (24, 0.4)];
const IEC_PAIRS: [(usize, f64); 6] = [(1, 1.0), (3, 0.5), (5, 0.39), (7, 0.34), (10, 0.29), (24, 0.21)];
/// Table D.2, method B: cables or circuits together, and pairs under 0.5 mm2.
const IEC_TOGETHER: [(usize, f64); 5] = [(1, 1.0), (2, 0.8), (4, 0.65), (6, 0.57), (9, 0.5)];
const IEC_THIN_TOGETHER: [(usize, f64); 5] = [(1, 1.0), (2, 0.76), (4, 0.57), (6, 0.48), (9, 0.4)];

/// What a conductor lies among.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Among {
    /// Its wire has more cores than one.
    pub cable: bool,
    /// Loaded conductors of its own cable, itself counted.
    pub cores: usize,
    /// All loaded conductors together, and all loaded cables and circuits.
    pub conductors: usize,
    pub circuits: usize,
}

impl Among {
    pub const ALONE: Among = Among { cable: false, cores: 1, conductors: 1, circuits: 1 };
}

/// The amps a conductor carries for ever where it lies, and what that rests on.
#[derive(Clone, Debug, PartialEq)]
pub struct Iz {
    pub amps: f64,
    pub from: String,
}

/// An error says what is missing.
pub fn rating(core: &Core, ambient_c: Option<f64>, among: Among) -> Result<Iz, String> {
    fn step(table: &[(usize, f64)], count: usize) -> Option<f64> {
        table.iter().find(|t| count <= t.0).map(|t| t.1)
    }
    let metric = matches!(core.size, Some(Size::Mm2(_)));
    let (alone, its_ambient, warm, from);
    match (core.amps, core.size) {
        (Some((amps, at)), _) => {
            (alone, its_ambient, from) = (amps, at, "its make says");
            let ambient = ambient_c.unwrap_or(at);
            // No table corrects a maker's figure. The heat goes with amps squared.
            warm = if ambient <= at {
                1.0
            } else {
                let insulation = core.insulation_c.ok_or("its make does not say what temperature its insulation stands")?;
                ((insulation - ambient).max(0.0) / (insulation - at)).sqrt()
            };
        }
        (None, Some(Size::Awg(awg))) => {
            let insulation = core.insulation_c.ok_or("its make does not say what temperature its insulation stands")?;
            let column = [60.0, 75.0, 90.0].iter().rposition(|&c| c <= insulation).ok_or("its insulation stands less than the 60 degC the table begins at")?;
            let amps = NFPA_79.iter().find(|r| r.0 == awg).map(|r| r.1[column]).filter(|&a| a > 0.0);
            (alone, its_ambient, from) = (amps.ok_or_else(|| format!("NFPA 79 has no amps for {awg} AWG with {insulation} degC insulation"))?, 30.0, "NFPA 79 Table 12.5.1");
            let ambient = ambient_c.unwrap_or(30.0);
            warm = NFPA_WARM.iter().find(|t| ambient <= t.0).map_or(0.0, |t| t.1[column]);
        }
        (None, Some(Size::Mm2(area))) => {
            let row = IEC_60204.iter().rev().find(|r| r.0 <= area * (1.0 + 1e-9)).ok_or_else(|| format!("IEC 60204-1 has no amps for {area} mm2"))?;
            (alone, its_ambient, from) = (if among.cable { row.2 } else { row.1 }, 40.0, "IEC 60204-1 Table 6");
            let ambient = ambient_c.unwrap_or(40.0);
            if core.insulation_c.is_some_and(|c| c < 70.0) {
                return Err("its insulation stands less than the 70 degC of IEC 60204-1 Table 6".into());
            }
            warm = IEC_WARM.iter().find(|t| ambient <= t.0).map(|t| t.1).ok_or_else(|| format!("IEC 60204-1 has no amps at {ambient} degC"))?;
        }
        (None, None) => return Err("its make says neither its amps nor its size".into()),
    }
    let together = match core.size {
        Some(Size::Mm2(area)) => {
            let own = match (among.cable, area < 1.0) {
                (false, _) => Some(1.0),
                (true, true) => step(&IEC_PAIRS, among.cores.div_ceil(2)),
                (true, false) => step(&IEC_CORES, among.cores),
            };
            own.zip(step(if area < 0.5 { &IEC_THIN_TOGETHER } else { &IEC_TOGETHER }, among.circuits)).map(|(a, b)| a * b)
        }
        _ => step(&NFPA_TOGETHER, among.conductors),
    }
    .ok_or_else(|| format!("no table derates it among {} loaded conductors", among.conductors))?;
    let mut from = format!("{from}, {} degC", ambient_c.unwrap_or(its_ambient));
    if warm * together < 1.0 {
        from += &format!(", from {} alone at {its_ambient} degC", crate::amperes(alone));
    }
    if together < 1.0 {
        let circuits = if metric && among.circuits > 1 { format!(" in {} cables or circuits", among.circuits) } else { String::new() };
        from += &format!(", {} loaded conductors together{circuits}", among.conductors);
    }
    Ok(Iz { amps: alone * warm * together, from })
}

/// The thinnest of its own row of sizes that carries so much where it lies; none where its maker says its amps, or no size does.
pub fn thick_enough(core: &Core, ambient_c: Option<f64>, among: Among, amps: f64) -> Option<String> {
    let sizes: Vec<Size> = match core.size.filter(|_| core.amps.is_none())? {
        Size::Awg(_) => NFPA_79.iter().map(|r| Size::Awg(r.0)).collect(),
        Size::Mm2(_) => IEC_60204.iter().map(|r| Size::Mm2(r.0)).collect(),
    };
    let carries = |size: &Size| rating(&Core { size: Some(*size), ..core.clone() }, ambient_c, among).map_or(0.0, |iz| iz.amps);
    let size = sizes.into_iter().filter(|s| crate::at_most(amps, carries(s))).min_by(|a, b| carries(a).total_cmp(&carries(b)))?;
    Some(size_name(size))
}

pub(crate) fn size_name(size: Size) -> String {
    match size {
        Size::Awg(awg) => format!("{awg} AWG"),
        Size::Mm2(area) => format!("{area} mm2"),
    }
}

/// Running loss at 20 °C. This gives neither insulation temperature nor allowable current.
pub fn heat(core: &Core, amps: f64) -> Option<String> {
    let size = core.size?;
    let (resistance, basis) = match core.ohm_per_m {
        Some(r) => (r, "using its stated resistance"),
        None => (RHO / area(size), "even with standard copper"),
    };
    let watts = amps * amps * resistance;
    (watts.is_finite() && watts >= 5.).then(|| format!("{} in {} makes about {watts:.0} W of heat in each metre {basis} at 20 °C", crate::amperes(amps), size_name(size)))
}

/// mm2 of copper.
pub(crate) fn area(size: Size) -> f64 {
    match size {
        Size::Awg(awg) => std::f64::consts::FRAC_PI_4 * (0.127 * 92f64.powf((36.0 - awg as f64) / 39.0)).powi(2),
        Size::Mm2(area) => area,
    }
}

/// A2s that a dead short may put into it, for up to 5 s: `k` of insulated copper is 100 at the least (IEC 60364-4-43:2008, 434.5.2 and
/// Table 43A: PVC for 90 degC), and what conducts worse than copper of its size has less of it.
pub(crate) fn withstands(core: &Core) -> Option<f64> {
    let copper = core.size.map(area)?;
    Some((100.0 * core.ohm_per_m.map_or(copper, |r| copper.min(RHO / r))).powi(2))
}

/// A single cold start. Per metre, I²Rt all stays in the copper. Use the
/// resistance at the insulation limit throughout to bound the rise up to
/// that limit. IEC 60364-5-54 Table A.54.1 gives 3.45e-3 J/(mm³ K).
pub fn pulse(core: &Core, ambient: Option<f64>, peak: f64, seconds: f64) -> Option<(f64, f64, f64)> {
    let size = core.size?;
    let start = ambient.or(core.amps.map(|a| a.1)).unwrap_or(if matches!(size, Size::Mm2(_)) { 40. } else { 30. });
    let limit = core.insulation_c?;
    let r = per_metre(core)?;
    let copper = area(size).min(RHO / r);
    let hot = r * (1. + ALPHA * (limit.max(20.) - 20.));
    let rise = peak * peak * seconds * hot / (3.45 * copper);
    (rise.is_finite() && rise > 0.).then_some((start, rise, limit))
}

/// Its resistance at 20 degC and at the most its insulation stands (90 degC where that is not said): where its
/// running temperature lies between.
pub(crate) fn ohms(core: &Core) -> Option<(f64, f64)> {
    let cold = per_metre(core)? * core.length_mm? / 1e3;
    Some((cold, cold * (1.0 + ALPHA * (core.insulation_c.unwrap_or(90.0).max(20.0) - 20.0))))
}

fn per_metre(core: &Core) -> Option<f64> {
    let of_size = |size| match size {
        Size::Awg(_) => RHO / area(size),
        Size::Mm2(area) => IEC_60204.iter().find(|r| r.0 == area).and_then(|r| r.3).map_or(RHO / area, |per_km| per_km / 1e3),
    };
    core.ohm_per_m.or(core.size.map(of_size))
}

pub(crate) struct Heating<'a> {
    pub few: Among,
    pub many: Among,
    pub hold: Option<&'a crate::Bundle>,
    pub uncertain_load: bool,
}

/// The fewest and most loaded neighbours at the worst place, and which hold gives the latter
/// (None for the jacket alone). A wire cannot share more than its own length with another.
pub(crate) fn among(w: &Wiring, i: usize, carries: impl Fn(usize) -> (f64, Option<f64>)) -> Heating<'_> {
    let core = &w.cores[i];
    let cable = |wire: &str| w.cores.iter().filter(|c| c.wire == wire).nth(1).is_some();
    let warms = |j: usize| {
        if j == i {
            return [true; 2];
        }
        let (least, most) = carries(j);
        if most == Some(0.) {
            return [false; 2];
        }
        // IEC 60204-1 D.2.3. Where the rating itself is missing we cannot exclude a loaded neighbour.
        let c = &w.cores[j];
        let Ok(iz) = rating(c, None, Among { cable: cable(&c.wire), ..Among::ALONE }) else { return [false, true] };
        [least > 0.3 * iz.amps, most.is_none_or(|a| a > 0.3 * iz.amps)]
    };
    let mut own = [0; 2];
    for j in (0..w.cores.len()).filter(|&j| w.cores[j].wire == core.wire) {
        let hot = warms(j);
        for k in 0..2 {
            own[k] += usize::from(hot[k]);
        }
    }
    let long = |mm: Option<f64>, k| mm.map_or(k == 1, |mm| mm > 600.);
    let mut worst = [0, 1].map(|k| Among { cable: cable(&core.wire), cores: own[k], conductors: if long(core.length_mm, k) { own[k] } else { 1 }, circuits: 1 });
    let mut hold = None;
    let mut uncertain_load = own[0] != own[1];
    for b in w.bundles.iter().filter(|b| long(b.length_mm, 1) && long(core.length_mm, 1) && b.cores.contains(&i)) {
        let mut wires = BTreeMap::from([(&*core.wire, own)]);
        for &j in &b.cores {
            let c = &w.cores[j];
            if c.wire != core.wire && long(c.length_mm, 1) {
                let hot = warms(j);
                let count = wires.entry(&c.wire).or_default();
                for k in 0..2 {
                    count[k] += usize::from(hot[k]);
                }
            }
        }
        for k in 0..2 {
            if !long(b.length_mm, k) {
                continue;
            }
            let mut singles = 0usize;
            let mut cables = 0;
            for (wire, count) in &wires {
                if count[k] > 0 {
                    if cable(wire) {
                        cables += 1;
                    } else {
                        singles += 1;
                    }
                }
            }
            let conductors = wires.values().map(|count| count[k]).sum();
            let circuits = cables + singles.div_ceil(2);
            let more = match core.size {
                Some(Size::Mm2(_)) => circuits > worst[k].circuits,
                _ => conductors > worst[k].conductors,
            };
            if k == 1 && more {
                hold = Some(b);
                uncertain_load = wires.values().any(|count| count[0] != count[1]);
            }
            worst[k].conductors = worst[k].conductors.max(conductors);
            worst[k].circuits = worst[k].circuits.max(circuits);
        }
    }
    Heating { few: worst[0], many: worst[1], hold, uncertain_load }
}
