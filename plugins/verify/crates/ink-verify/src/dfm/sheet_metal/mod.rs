//! `sheet-metal`: bend radius against the catalog bend tables, flange length, hole-to-bend
//! distance, bend reliefs, and flat-pattern self-overlap.
//!
//! Two entry points:
//! - [`check`] probes any part's exact SDF: thickness from opposing faces or wall chords, bends as concave arcs
//!   (inside radius from the concave probe), flanges from the bend's tangent line to the free
//!   edge, and closed cuts in a section through each flange.
//! - [`check_sheet_metal_spec`] checks an explicit folded-first [`SheetMetalDesign`]: it unfolds
//!   every flange with the K-factor bend allowance into the flat blank and intersects the pieces.
//!
//! Ink's sheet rules (`kernel/std/std.ink`) require a flange of at least `4 t + R` from
//! the mold line through 90°. For bends past 90°, leave at least `3 t` of straight
//! stock beyond the tangent. Hole edges need `2.5 t` past the bend zone (`2.5 t + R` from the
//! adjacent flange's inside face at 90°). Reliefs must be at least `t` wide and `t + R` deep
//! past the bend zone. The catalog tables supply the minimum inside radius.

mod cutouts;
mod flat;
mod laser;
pub(super) use laser::sendcutsend;

pub use flat::check_sheet_metal_spec;
pub(super) use flat::check_spec;

use super::geom::{ConcaveHit, PartField, Sample, axpy, basis, cluster, cross, dist, dot, normalize, scale, sub};
use super::{DfmDiagnostic, DfmSeverity, PartCtx, diag, fmt_pt, sort_take};
use ink_core::V3;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Folded-first sheet-metal part: a flat base outline and flanges bent up from its edges.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetMetalDesign {
    pub name: String,
    /// Alloy, e.g. `"5052-H32"`, `"mild-steel"`, `"316-stainless"`, `"aluminum"`.
    pub material: String,
    pub thickness_mm: f64,
    /// K-factor (neutral axis from the inside face, fraction of `t`). Default: the matching
    /// catalog bend-table row, else 0.4.
    #[serde(default)]
    pub k_factor: Option<f64>,
    /// Base outline at the mold lines (outside dimensions), counter-clockwise, in the flat plane.
    pub base: Vec<[f64; 2]>,
    #[serde(default)]
    pub flanges: Vec<SheetFlange>,
    /// Holes in flat-blank coordinates (same frame as `base`; flanges unfold outward from it).
    #[serde(default)]
    pub holes: Vec<SheetHole>,
}

/// A flange bent from base edge `edge` (from `base[edge]` to `base[edge + 1]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetFlange {
    pub name: String,
    pub edge: usize,
    #[serde(default = "ninety")]
    pub angle_deg: f64,
    pub inside_radius_mm: f64,
    /// Outside length from the mold line (where the outside faces meet, extended) to the edge.
    pub length_mm: f64,
    /// Distance the flange starts after `base[edge]` (negative: it reaches past the corner).
    #[serde(default)]
    pub start_inset_mm: f64,
    /// Distance the flange stops before `base[edge + 1]`.
    #[serde(default)]
    pub end_inset_mm: f64,
    /// Relief cut at each inset end.
    #[serde(default)]
    pub relief: Option<BendRelief>,
}

fn ninety() -> f64 {
    90.0
}

/// Bend relief slot: `width_mm` along the bend line, `depth_mm` into the base past the bend zone.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BendRelief {
    pub width_mm: f64,
    pub depth_mm: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetHole {
    pub center: [f64; 2],
    pub diameter_mm: f64,
}

// ---------------------------------------------------------------------------------------------
// Direct SDF check

/// One concave bend measurement taken from a flat-face sample next to it.
#[derive(Clone, Copy, Debug)]
struct BendRec {
    radius: f64,
    hit: V3,
    /// The flange inside face's normal and the in-plane direction to the bend.
    n: V3,
    dir: V3,
    /// Where the bend zone starts on this flange's inside face.
    tangent: V3,
    /// Flat inside-face length from the zone start to the free edge.
    flat: f64,
    free_edge: bool,
    edge: V3,
}

/// Half the chord that reaches the actual bend span. A hole just tangent
/// to the end has no area abreast of the bend.
fn hole_reach(radius: f64, beyond_end: f64) -> Option<f64> {
    (beyond_end < radius).then(|| ((radius - beyond_end) * (radius + beyond_end)).sqrt())
}

impl BendRec {
    /// A tapered end can have material at the tangent but stop before
    /// the measured hit. Check both at the same station along the axis.
    fn covers_station(&self, field: &PartField, point: V3, t: f64) -> bool {
        let axis = cross(self.n, self.dir);
        let at = |p| axpy(p, dot(sub(point, p), axis), axis);
        let arc = at(self.hit);
        if field.f(arc).abs() < 1e-5 * t && field.f(axpy(arc, -0.25 * t, self.n)) < 0.0 {
            return true;
        }
        // Just past tangency the inside normal turns back toward the
        // flange by step / radius. A flat continuing beside a tab does not.
        let turn = 1e-5;
        let (f, normal) = field.grad(axpy(at(self.tangent), turn * self.radius, self.dir));
        f.abs() < 1e-5 * t && normal.is_some_and(|n| dot(n, self.n) > 1.0 - 1e-8 && dot(n, self.dir) < -0.5 * turn)
    }

    /// Follow the measured arc along its axis to the hole's station. If
    /// the bend stops first, locate that end instead of extending the
    /// tangent across the end relief.
    fn beyond_end(&self, field: &PartField, center: V3, t: f64) -> f64 {
        let axis = cross(self.n, self.dir);
        let offset = dot(sub(center, self.hit), axis);
        let along = scale(axis, offset.signum());
        let covers = |s| self.covers_station(field, axpy(self.hit, s, along), t);
        let span = offset.abs();
        if covers(span) {
            return 0.0;
        }
        let (mut lo, mut hi) = (0.0, span);
        while hi - lo > 1e-6 {
            let mid = 0.5 * (lo + hi);
            if mid == lo || mid == hi {
                break;
            }
            if covers(mid) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        span - lo
    }
}

/// Where the bend findings come from: native radii, sampled bends only, or neither. Sampling
/// finds bends only from flat faces with a free edge, so it never proves a part has no bend.
fn bend_coverage(name: &str, native: Option<&crate::scene::NativeSheet>, tangents: &[BendRec], t: f64, flat_plate: bool, centre: V3) -> DfmDiagnostic {
    let sampled = cluster(&tangents.iter().map(|b| b.hit).collect::<Vec<_>>(), (2.0 * t).max(1.0)).len();
    let found = format!("sampling located {sampled} bend group(s)");
    let (severity, code, message, fix) = match native {
        Some(s) if !s.bends.is_empty() => {
            let lo = s.bends.iter().map(|b| b.inside_radius_mm).fold(f64::INFINITY, f64::min);
            let hi = s.bends.iter().map(|b| b.inside_radius_mm).fold(f64::NEG_INFINITY, f64::max);
            (
                DfmSeverity::Info,
                "sheet_bend_coverage",
                format!(
                    "Bend radii from native sheet data: {} bend(s), inside radius {lo:.3}–{hi:.3} mm, each checked against the bend table; {found} for flange and hole checks.",
                    s.bends.len()
                ),
                "None needed.",
            )
        }
        Some(_) => (
            DfmSeverity::Warning,
            "sheet_bend_data_missing",
            format!("Native sheet data is present but its bends could not be read at load (unfixed parameters); {found}, and only those radii were checked."),
            "Fix the sheet's thickness, angles and radii at load time so every bend is checked.",
        ),
        None if sampled > 0 => (
            DfmSeverity::Warning,
            "sheet_bend_data_missing",
            format!(
                "No native sheet data (the body's shape is not (sheet-folded S) of a named sheet S; a subtraction around it hides the data); {found} and checked only those: bends sampling misses are unchecked, and no flat pattern or brake plan exists."
            ),
            "Make the body's shape (sheet-folded S) directly, and cut features into the sheet itself, so its native bends are checked.",
        ),
        None if flat_plate => (DfmSeverity::Info, "sheet_bend_coverage", "No native bends and no sampled bends: checked as flat stock.".to_string(), "None needed."),
        None => (
            DfmSeverity::Warning,
            "sheet_bend_data_missing",
            "No native sheet data and sampling found no bend, but the part is not one flat plate: any bends it has are unchecked.".to_string(),
            "Make the body's shape (sheet-folded S) directly so its bends are checked, or check it as another process.",
        ),
    };
    diag(severity, code, name, "bend evidence: native sheet data, else sampled free-edge bends", sampled as f64, 0.0, "count", centre, message, fix)
}

/// A repair stated to the micrometre must still clear the unrounded limit.
fn repair_mm(minimum: f64) -> f64 {
    // Compare in mm. Scaling first can round a sum down to an exact integer.
    let microns = (minimum * 1000.0).round();
    let mm = microns / 1000.0;
    if mm < minimum { (microns + 1.0) / 1000.0 } else { mm }
}

/// Outside setback and minimum outside length, both measured to the extended faces.
/// Only the die's straight-stock requirement stops changing at a right angle.
fn flange_dimensions(t: f64, r: f64, angle: f64) -> (f64, f64) {
    let setback = (r + t) * (angle * 0.5).tan();
    let minimum = if angle > std::f64::consts::FRAC_PI_2 { setback + 3.0 * t } else { 4.0 * t + r };
    (setback, minimum)
}

/// Does the material entered at surface point `p` (outward normal `n`) end `[lo, hi] * t`
/// straight behind it (searched to `reach * t`), on a face turned within `acos(cos)` of `-n`?
fn thickness_behind(field: &PartField, p: V3, n: V3, t: f64, (lo, hi): (f64, f64), reach: f64, cos: f64, slots: &mut Vec<ink_core::interval::I>) -> bool {
    let start = 0.05 * t;
    let Some(exit) = field.march(axpy(p, -start, n), scale(n, -1.0), 0.0, reach * t - start, true, slots) else { return false };
    let depth = start + exit;
    lo * t <= depth && depth <= hi * t && field.normal(axpy(p, -depth, n)).is_some_and(|m| dot(m, n) < -cos)
}

/// A short wall chord can run across a narrow bridge between two cuts.
/// Check the gauge through its midpoint using a sheet face that extends
/// beyond a chord endpoint. Two sides of a milled tongue can also be one
/// gauge apart, but terminate at the floor and the underside.
fn gauge_across_web(field: &PartField, spot: &crate::types::WallSpot, t: f64, samples: &[Sample]) -> Option<f64> {
    let m = axpy(spot.point_a, -0.5 * spot.thickness_mm, spot.normal_a);
    // If the part itself fits within one gauge along the short chord,
    // a step in square stock is indistinguishable from a side notch.
    // Keep the thickness warning unless the sheet is demonstrably wider.
    let (mut lo, mut hi) = (0.0_f64, 0.0_f64);
    for s in samples {
        let x = dot(sub(s.p, m), spot.normal_a);
        lo = lo.min(x);
        hi = hi.max(x);
        if hi - lo > t + 1e-6 * t {
            break;
        }
    }
    if hi - lo <= t + 1e-6 * t {
        return None;
    }
    let mut slots = Vec::new();
    for &Sample { p, n, crease } in samples {
        if crease || dot(n, spot.normal_a).abs() > 1e-6 || dot(n, spot.normal_b).abs() > 1e-6 {
            continue;
        }
        let rel = sub(p, m);
        let front = dot(rel, n);
        if front <= 0.0 || front > 1.1 * t || dot(rel, spot.normal_a).abs() <= 0.5 * spot.thickness_mm + 1e-6 * t {
            continue;
        }
        let (f, normal) = field.grad(axpy(m, front, n));
        if f.abs() > 1e-6 * t || !normal.is_some_and(|a| dot(a, n) > 1.0 - 1e-6) {
            continue;
        }
        let (back, exit) = field.chord(m, n, 2.0 * t, &mut slots);
        if (exit - front).abs() < 1e-5 * t
            && (0.9 * t..=1.1 * t).contains(&(back + exit))
            && field.normal(axpy(m, -back, n)).is_some_and(|a| dot(a, n) < -1.0 + 1e-6)
            && thickness_behind(field, p, n, t, (0.9, 1.1), 1.2, 1.0 - 1e-6, &mut slots)
        {
            return Some(back + exit);
        }
    }
    None
}

/// On a flat blank the walls of slots can outnumber the stock faces.
/// Two nonparallel normals give the possible extrusion directions: one
/// of them is a face normal, or both lie in the plane of the sheet.
fn flat_gauge(field: &PartField, samples: &[Sample], median: f64, chords: &(impl Iterator<Item = crate::types::WallSpot> + Clone)) -> Option<f64> {
    let faces = || samples.iter().filter(|s| !s.crease);
    let first = faces().next()?;
    let u = first.n;
    let v = faces().find(|s| dot(s.n, u).abs() < 1.0 - 1e-6)?.n;
    let axes = [u, v, normalize(cross(u, v))?];
    let position = |s: &Sample, axis| dot(sub(s.p, first.p), axis);
    let span = |axis| {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for s in samples {
            let x = position(s, axis);
            lo = lo.min(x);
            hi = hi.max(x);
        }
        (hi - lo, axis, lo, hi)
    };
    let (t, n, lo, hi) = axes.map(span).into_iter().min_by(|a, b| a.0.total_cmp(&b.0))?;
    let mut sides = [false; 2];
    for s in faces() {
        let cos = dot(s.n, n);
        if cos.abs() > 1.0 - 1e-12 {
            let side = usize::from(cos > 0.0);
            if (position(s, n) - [lo, hi][side]).abs() > 1e-6 * t {
                return None; // an intermediate floor or step
            }
            sides[side] = true;
        } else if cos.abs() > 1e-7 {
            return None; // neither a stock face nor a perpendicular cut
        }
    }
    if !(t > 0.0 && sides == [true; 2]) {
        return None;
    }
    // A tall step across a strip can make its width the shortest span.
    // Only raise the median if most shorter chords run across webs:
    // continuing the ray past either end finds metal across an air gap.
    // This works for slots open to the edge as well as enclosed cuts.
    let eps = 1e-6 * t;
    if t > median + eps {
        let mut slots = Vec::new();
        let mut balance = 0;
        for c in chords.clone().take_while(|c| c.thickness_mm < t - eps) {
            let mut across_gap = |p, d| field.march(p, d, eps, field.diag, false, &mut slots).is_some_and(|x| x > eps);
            let web = across_gap(c.point_a, c.normal_a) || across_gap(c.point_b, scale(c.normal_a, -1.0));
            balance += if web { 1 } else { -1 };
        }
        if balance <= 0 {
            return None;
        }
    }
    Some(t)
}

pub(super) fn check(ctx: &PartCtx) -> Result<Vec<DfmDiagnostic>, String> {
    let placed = ctx.walls.part(ctx.idx, Some(0.0))?;
    let wall = &placed.report;
    let chords = placed.chords();
    let field = PartField::new(ctx.scene, ctx.idx);
    let name = field.name.clone();
    let samples = placed.surface_samples();
    if samples.is_empty() {
        return Err(format!("part '{name}': no surface samples converged"));
    }
    // Bends the model states natively, as the press-brake planner reads them.
    let native = ctx.scene.native_sheet(ctx.idx, ctx.brake_profile());
    let native_t = native.map(|s| s.thickness_mm).filter(|t| t.is_finite() && *t > 0.0);
    let computed_flat_gauge = (native.is_none() && wall.median_mm.is_finite()).then(|| flat_gauge(&field, &samples, wall.median_mm, &chords)).flatten();
    let (t, gauge_source) = match (ctx.opts.sheet.thickness_mm, native_t) {
        (Some(t), _) if t > 0.0 && t.is_finite() => (t, "specified gauge".to_owned()),
        (Some(t), _) => return Err(format!("sheet.thickness_mm must be > 0, got {t}")),
        (None, Some(t)) => (t, "native sheet data".to_owned()),
        (None, None) if wall.median_mm.is_finite() => match computed_flat_gauge {
            Some(t) => (t, "opposite flat faces".to_owned()),
            None => (wall.median_mm, format!("median of {} wall chords", wall.n_valid_hits)),
        },
        (None, None) => return Err(format!("part '{}': could not measure a sheet thickness", wall.part)),
    };
    let material = ctx.material();
    let laser = laser::Laser::read(ctx, t);
    let general_limits = ctx.rules.bend_limits(material, t, None);
    let shop_r = ctx.opts.sheet.min_bend_radius(native.map_or(ctx.brake_profile(), |s| s.profile));
    let min_r_general = shop_r.as_ref().map_or(general_limits.min_inside_radius_mm, |r| r.0);
    let r_src_general = shop_r.as_ref().map_or_else(|| general_limits.source.clone(), |r| r.1.clone());
    let mut out = vec![diag(
        DfmSeverity::Info,
        "sheet_thickness",
        &name,
        if shop_r.is_some() {
            format!("min inside bend radius {min_r_general:.3} mm ({r_src_general})")
        } else {
            format!("fallback min inside bend radius {min_r_general:.3} mm ({r_src_general})")
        },
        t,
        min_r_general,
        "mm",
        wall.worst_point_a.unwrap_or(field.aabb.center()),
        if shop_r.is_some() {
            format!(
                "Sheet is {t:.3} mm thick ({gauge_source}; {} material); bends require an inside radius of at least {min_r_general:.3} mm ({r_src_general}).",
                material.unwrap_or("unspecified")
            )
        } else {
            format!(
                "Sheet is {t:.3} mm thick ({gauge_source}; {} material); fallback minimum inside bend radius is {min_r_general:.3} mm ({r_src_general}; angle-matched vendor rows override per bend).",
                material.unwrap_or("unspecified")
            )
        },
        "None needed.",
    )];

    // Keep the narrowest example of each. A bridge must not hide an
    // actual change in gauge elsewhere on the same sheet.
    let mut web = None;
    let mut thin = None;
    for s in chords.clone().take_while(|s| s.thickness_mm < t - 1e-6 * t) {
        if web.is_some() && s.thickness_mm >= 0.9 * t {
            break;
        }
        if let Some(gauge) = gauge_across_web(&field, &s, t, &samples) {
            web.get_or_insert((s.thickness_mm, s.point_a, gauge));
        } else if s.thickness_mm < 0.9 * t {
            thin.get_or_insert(s);
        }
        if web.is_some() && thin.is_some() {
            break;
        }
    }
    if let Some(s) = thin {
        out.push(diag(
            DfmSeverity::Warning,
            "sheet_thickness_nonuniform",
            &name,
            format!("uniform gauge {t:.3} mm ±10%"),
            s.thickness_mm,
            0.9 * t,
            "mm",
            s.point_a,
            format!("Material is only {:.3} mm thick at {}, but the sheet is {t:.3} mm: sheet stock has one thickness.", s.thickness_mm, fmt_pt(s.point_a)),
            "Make this region the full sheet thickness, or make it a separate part (or a machined feature).",
        ));
    }

    let coarse = (0.2 * t).clamp(0.05, 0.5);
    let l_max = 4.0 * t + 2.0 * min_r_general + 4.0 * coarse;
    let probes: Vec<(Option<BendRec>, Option<(V3, f64)>)> = samples
        .par_iter()
        .map_init(Vec::new, |slots, s| {
            let (u, v) = basis(s.n);
            let mut best: Option<(ConcaveHit, V3)> = None;
            let mut hole = None;
            for dir in [u, v, scale(u, -1.0), scale(v, -1.0)] {
                let Some(h) = field.concave_radius(s.p, s.n, dir, coarse, l_max, slots) else { continue };
                if field.is_full_round(&h, s.n, dir) {
                    hole = Some((axpy(h.hit, h.radius, h.hit_normal), h.radius));
                } else if !s.crease && h.radius < 50.0 * t && best.is_none_or(|b| h.radius < b.0.radius) {
                    best = Some((h, dir));
                }
            }
            let rec = best.and_then(|(h, dir)| {
                // A press-brake bend joins two broad faces a sheet thickness apart through a
                // shell of that same thickness: the sample needs the opposite face `t` behind
                // it, and the inside arc the outside arc `t` behind it. A cut edge (the sheet's
                // width behind it) seeing an in-plane relief corner (flat sheet behind it for
                // as far as the sheet goes) has neither.
                // The outside skin must turn with the inside arc. A straight edge across
                // a narrow web can be a gauge away, but its normal stays opposite s.n.
                let turn = dot(s.n, h.hit_normal);
                if !thickness_behind(&field, s.p, s.n, t, (0.80, 1.25), 1.4, 0.90, slots)
                    || !thickness_behind(&field, h.hit, h.hit_normal, t, (0.75, 1.30), 1.45, turn.max(0.80), slots)
                {
                    return None;
                }
                // The probe line may cross the bend obliquely; flange lengths run square to the bend
                // line, along the in-plane part of the arc normal (which points back at us).
                let perp = normalize(scale(axpy(h.hit_normal, -dot(s.n, h.hit_normal), s.n), -1.0))?;
                let cos_phi = dot(dir, perp);
                if cos_phi < 0.2 {
                    return None;
                }
                // Only flat flange-face samples measure a flange (not samples on the arc itself):
                // the normal must not turn a quarter-radius either way along `perp`.
                let eps = (0.25 * h.radius).min(0.5 * h.dist * cos_phi);
                if eps < 0.01 {
                    return None;
                }
                let flat = [eps, -eps].iter().all(|&e| field.normal(axpy(s.p, e, perp)).is_some_and(|m| 1.0 - dot(m, s.n) < 0.02 * eps * eps / (h.radius * h.radius)));
                if !flat {
                    return None;
                }
                let dir = perp;
                let delta = ((1.0 - dot(s.n, h.hit_normal)) * h.radius).max(1e-9);
                let to_tangent = (h.dist * cos_phi - (2.0 * h.radius * delta - delta * delta).max(0.0).sqrt()).max(0.0);
                let m = axpy(s.p, -0.5 * t, s.n);
                if !(field.f(m) < 0.0) {
                    return None;
                }
                let back = scale(dir, -1.0);
                let e = field.march(m, back, 0.0, 2.0 * field.diag, true, slots)?;
                // Metal beyond this edge (a hole or the opposite lip)
                // rules out a flange length, but the bend tangent still
                // locates the cutout section on this side.
                let free_edge = field.march(axpy(m, e + 1e-3, back), back, 0.0, 2.0 * field.diag, false, slots).is_none();
                Some(BendRec { radius: h.radius, hit: h.hit, n: s.n, dir, tangent: axpy(s.p, to_tangent, dir), flat: to_tangent + e, free_edge, edge: axpy(m, e, back) })
            });
            (rec, hole)
        })
        .collect();
    let tangents: Vec<BendRec> = probes.iter().filter_map(|x| x.0).collect();
    let bends: Vec<_> = tangents.iter().filter(|b| b.free_edge).copied().collect();
    let holes: Vec<(V3, f64)> = probes.iter().filter_map(|x| x.1).collect();

    let bend_groups = cluster(&bends.iter().map(|b| b.hit).collect::<Vec<_>>(), (2.0 * t).max(2.0 * min_r_general).max(1.0));
    if laser.named && laser.row.is_none() {
        let why = if (laser.temper || material.is_some_and(|m| m.ends_with("5052")))
            && let Some(closest) = ctx.rules.sendcutsend_5052.iter().min_by(|a, b| (a.thickness - t).abs().total_cmp(&(b.thickness - t).abs()))
        {
            format!("{t:.4} mm is not a stock thickness at SendCutSend for 5052. The nearest is {} ({:.4} mm).", closest.stock, closest.thickness)
        } else {
            format!("No SendCutSend laser row for {} at {t:.4} mm.", material.unwrap_or("unspecified stock"))
        };
        out.push(laser.question(&name, field.aabb.center(), &why));
    }
    let has_bends = !bend_groups.is_empty() || native.is_some_and(|s| !s.bends.is_empty());
    let missing_temper = material.is_some_and(|m| m.contains("5052")) && !laser.temper;
    if has_bends
        && missing_temper
        && shop_r.is_none()
        && (laser.named
            || bends.iter().any(|b| b.radius < min_r_general * (1. - 1e-3))
            || native.is_some_and(|s| s.bends.iter().any(|b| b.inside_radius_mm < min_r_general * (1. - 1e-3))))
    {
        out.push(laser.question(&name, field.aabb.center(), "5052 bend limits depend on temper. Is this 5052-H32?"));
    }
    if laser.named
        && laser.row.is_some()
        && laser.temper
        && has_bends
        && native.map_or_else(|| false, |s| s.bends.iter().any(|b| ctx.rules.bend_limits(material, t, Some(b.angle_deg)).k_factor.is_none()))
    {
        out.push(laser.question(&name, field.aabb.center(), "No SendCutSend bend row matches the specified stock and angle."));
    }
    if shop_r.is_none() && !ctx.rules.knows_sheet(material) && (!bend_groups.is_empty() || native.is_some_and(|s| !s.bends.is_empty())) {
        out.push(diag(
            DfmSeverity::Warning,
            "sheet_unknown_stock",
            &name,
            "bend radius by sheet metal",
            0.0,
            min_r_general,
            "mm",
            field.aabb.center(),
            format!(
                "No bend rule for {}. Its bends were judged by a general estimate, one thickness.",
                material.map_or("a sheet of no stated material".into(), |m| format!("'{m}'"))
            ),
            "Name the sheet's metal, or give the shop's least radius: --min-bend-radius.",
        ));
    }
    let mut radius_d = Vec::new();
    let mut flange_d = Vec::new();
    for g in &bend_groups {
        let worst = g.iter().map(|&i| &bends[i]).min_by(|a, b| a.radius.total_cmp(&b.radius)).expect("non-empty");
        let r = worst.radius;
        // Bend angle: the widest turn between the flange-face normals seen on either side.
        let mut ang: f64 = 0.0;
        for &i in g {
            for &j in g {
                ang = ang.max(dot(bends[i].n, bends[j].n).clamp(-1.0, 1.0).acos());
            }
        }
        let angular_resolution = 1e-3;
        let known_angle = ang >= angular_resolution;
        let limits = ctx.rules.bend_limits(material, t, known_angle.then(|| ang.to_degrees()));
        let min_r = shop_r.as_ref().map_or(limits.min_inside_radius_mm, |r| r.0);
        let r_src = shop_r.as_ref().map_or_else(|| limits.source.clone(), |r| r.1.clone());
        if r < min_r * (1.0 - 1e-3) {
            radius_d.push(diag(
                if (missing_temper || laser.named && limits.k_factor.is_none()) && shop_r.is_none() { DfmSeverity::Warning } else { DfmSeverity::Error },
                "sheet_bend_radius",
                &name,
                format!("min inside bend radius {min_r:.3} mm ({r_src})"),
                r,
                min_r,
                "mm",
                worst.hit,
                format!(
                    "Bend at {} has an inside radius of {r:.3} mm, under the {min_r:.3} mm minimum for {t:.2} mm {}: check the temper, grain direction and tooling with the shop.",
                    fmt_pt(worst.hit),
                    material.unwrap_or("sheet")
                ),
                format!("Set this bend's inside radius to at least {:.3} mm (e.g. the `r` of its sheet-bend).", repair_mm(min_r)),
            ));
        }
        // Flanges: per side (normal), the shortest outside length to the free edge.
        // A hem has no finite mold line. A probe seeing only one face cannot locate it either.
        let outside = known_angle && std::f64::consts::PI - ang >= angular_resolution;
        let (setback, limit) = if outside { flange_dimensions(t, r, ang) } else { (0.0, 3.0 * t) };
        let mut sides: Vec<&BendRec> = Vec::new();
        for &i in g {
            let b = &bends[i];
            match sides.iter_mut().find(|s| dot(s.n, b.n) > 0.95) {
                Some(s) if b.flat < s.flat => *s = b,
                Some(_) => {}
                None => sides.push(b),
            }
        }
        for s in sides {
            let len = s.flat + setback;
            let vendor = limits.vendor_min_flange_mm.filter(|_| outside && laser.named && laser.row.is_some());
            let limit = vendor.unwrap_or(limit);
            let vendor_short = outside && limits.vendor_min_flange_mm.is_some_and(|v| len < v);
            if len < limit || vendor_short {
                let lim = if len < limit { limit } else { limits.vendor_min_flange_mm.unwrap_or(limit) };
                let reference = if outside { "outside, from the mold line" } else { "straight, from the bend tangent" };
                let rule = if vendor.is_some() || len >= limit {
                    format!("vendor min flange {lim:.3} mm ({})", limits.source)
                } else if !outside {
                    format!("min straight flange 3 t = {limit:.3} mm")
                } else if ang > std::f64::consts::FRAC_PI_2 {
                    format!("min flange 3 t + outside setback = {limit:.3} mm")
                } else {
                    format!("min flange 4 t + R = {limit:.3} mm from the mold line")
                };
                flange_d.push(diag(
                    if len < limit && (!laser.named || vendor.is_some()) { DfmSeverity::Error } else { DfmSeverity::Warning },
                    "sheet_short_flange",
                    &name,
                    rule,
                    len,
                    lim,
                    "mm",
                    s.edge,
                    format!("Flange ending at {} is {len:.3} mm ({reference}), under the {lim:.3} mm minimum for die support.", fmt_pt(s.edge)),
                    // The setback cancels in the deficit, even when a tight return amplifies radius measurement error.
                    format!("Extend the straight leg by at least {:.3} mm, or remove the bend.", repair_mm(lim - len)),
                ));
            }
        }
    }
    // Native radii are exact. Report each one under its minimum that no sampled bend already
    // shows; sampling cannot tie a flat-blank bend line to a world location.
    let mut native_d = Vec::new();
    for b in native.map_or(&[][..], |s| &s.bends[..]) {
        let limits = ctx.rules.bend_limits(material, t, Some(b.angle_deg));
        let min_r = shop_r.as_ref().map_or(limits.min_inside_radius_mm, |r| r.0);
        let r = b.inside_radius_mm;
        let sampled = radius_d.iter().any(|d| (d.measured - r).abs() <= 0.05 * min_r.max(r) + 0.01);
        if r < min_r * (1.0 - 1e-3) && !sampled {
            let r_src = shop_r.as_ref().map_or_else(|| limits.source.clone(), |r| r.1.clone());
            native_d.push(diag(
                if (missing_temper || laser.named && limits.k_factor.is_none()) && shop_r.is_none() {DfmSeverity::Warning} else {DfmSeverity::Error},
                "sheet_bend_radius",
                &name,
                format!("min inside bend radius {min_r:.3} mm ({r_src}); native bend {}", b.index),
                r,
                min_r,
                "mm",
                field.aabb.center(),
                format!(
                    "Native bend {} ({:.0}°, flat-blank line ({:.2}, {:.2}) to ({:.2}, {:.2})) has an inside radius of {r:.3} mm, under the {min_r:.3} mm minimum for {t:.2} mm {}: check the temper, grain direction and tooling with the shop. Sampling did not locate it; the location given is the part's centre.",
                    b.index,
                    b.angle_deg,
                    b.from[0],
                    b.from[1],
                    b.to[0],
                    b.to[1],
                    material.unwrap_or("sheet")
                ),
                format!("Set bend {}'s inside radius to at least {:.3} mm (the `r` of its sheet-bend).", b.index, repair_mm(min_r)),
            ));
        }
    }
    out.extend(sort_take(radius_d, ctx.opts.max_findings_per_check));
    out.extend(sort_take(native_d, ctx.opts.max_findings_per_check));
    out.extend(sort_take(flange_d, ctx.opts.max_findings_per_check));
    let flat_plate = gauge_source == "opposite flat faces" || computed_flat_gauge.is_some();
    out.push(bend_coverage(&name, native, &tangents, t, flat_plate, field.aabb.center()));

    if let Some((sheet, gap)) = native.and_then(|s| Some((s, s.sequence.as_ref()?))) {
        // The planner returns a whole order or none. Its tooling is nominal and may
        // differ from the shop's, so even a collision warrants review, not rejection.
        let (message, hint) = sequence_message(gap, sheet.profile);
        out.push(diag(
            DfmSeverity::Warning,
            "sheet_bend_sequence",
            &name,
            "complete forming order with the modeled punches and V-die",
            gap.formed.len() as f64,
            sheet.bends.len() as f64,
            "bends",
            field.aabb.center(),
            message,
            hint,
        ));
    }

    // Native flat-blank bend relief, bend-zone self-overlap, and close-parallel-bend checks.
    if let Some(sheet) = native {
        let part_pose = &ctx.scene.parts[ctx.idx].pose;
        let map_flat = |uv: [f64; 2]| -> (V3, bool) {
            let p_world = part_pose.apply_point([uv[0], uv[1], 0.5 * t]);
            if field.f(p_world).abs() <= 2.5 * t { (p_world, true) } else { (field.aabb.center(), false) }
        };

        out.extend(shop_tooling(sheet, &name, &map_flat));

        for message in &sheet.support_issues {
            // A change to the planner's wording must not hide the failure.
            let (reach, need, unit, loc) = match support_dimensions(message) {
                Some((reach, need, point)) => (reach, need, "mm", map_flat(point).0),
                None => (1.0, 0.0, "count", field.aabb.center()),
            };
            out.push(diag(
                DfmSeverity::Error,
                "sheet_flange_support",
                &name,
                "flat stock must reach both shoulders of the V-die",
                reach,
                need,
                unit,
                loc,
                message.clone(),
                "Extend the flange or move the cut out of the die support area.",
            ));
        }
        for message in &sheet.unverified {
            out.push(diag(
                DfmSeverity::Warning,
                "sheet_brake_unverified",
                &name,
                "press-brake checks on the flat blank",
                1.0,
                0.0,
                "count",
                field.aabb.center(),
                message.clone(),
                "Review the flat pattern and tooling with the shop.",
            ));
        }

        let mut relief_d = Vec::new();
        for rel in &sheet.relief_issues {
            let (loc, on_part) = map_flat(rel.flat_pt);
            let loc_note =
                if on_part { format!("near {}", fmt_pt(loc)) } else { format!("near flat-blank ({:.2}, {:.2}) (world witness at part centre)", rel.flat_pt[0], rel.flat_pt[1]) };
            if let Some(depth) = laser.row.and_then(|r| r.relief_depth) {
                relief_d.push(laser.question(&name,loc,&format!("Bend {} needs relief. Ink measures {:.4} mm past the bend zone. SendCutSend lists {:.4} mm without naming the starting line. Confirm where the shop measures from.",rel.bend,rel.min_depth_mm,depth)));
                continue;
            }
            relief_d.push(diag(
                DfmSeverity::Error,
                "sheet_relief_cut",
                &name,
                format!("bend relief >= {:.3} mm wide and >= {:.3} mm deep past the bend zone", rel.min_width_mm, rel.min_depth_mm),
                0.0,
                rel.min_width_mm,
                "mm",
                loc,
                format!("Native bend {} ends inside stock {loc_note} without relief: the base will tear when bent ({}).", rel.bend, rel.message),
                format!(
                    "Add a bend relief notch at least {:.3} mm wide and {:.3} mm deep past the bend zone, or run bend {} to the blank edge.",
                    repair_mm(rel.min_width_mm),
                    repair_mm(rel.min_depth_mm),
                    rel.bend
                ),
            ));
        }
        out.extend(sort_take(relief_d, ctx.opts.max_findings_per_check));

        // Flat-pattern bend-zone self-overlap between any pair of native bends.
        let mut overlap_pairs: Vec<(usize, usize)> = Vec::new();
        let mut overlap_d = Vec::new();
        let bend_strip = |b: &crate::scene::NativeBend| -> Option<Vec<[f64; 2]>> {
            let dx = b.to[0] - b.from[0];
            let dy = b.to[1] - b.from[1];
            let len = dx.hypot(dy);
            let half = 0.5 * b.allowance_mm;
            if len <= 1e-9 || half <= 1e-9 {
                return None;
            }
            let (nx, ny) = (-dy / len * half, dx / len * half);
            Some(flat::ccw(vec![[b.from[0] - nx, b.from[1] - ny], [b.to[0] - nx, b.to[1] - ny], [b.to[0] + nx, b.to[1] + ny], [b.from[0] + nx, b.from[1] + ny]]))
        };
        let strips: Vec<Option<Vec<[f64; 2]>>> = sheet.bends.iter().map(bend_strip).collect();
        for i in 0..sheet.bends.len() {
            let Some(sa) = &strips[i] else { continue };
            for j in (i + 1)..sheet.bends.len() {
                let Some(sb) = &strips[j] else { continue };
                let clip = flat::clip_convex(sa, sb, None);
                let area = flat::polygon_area(&clip);
                if area > 1e-4 {
                    let c2 = flat::centroid(&clip);
                    let (loc, _) = map_flat(c2);
                    let (ba, bb) = (sheet.bends[i].index, sheet.bends[j].index);
                    overlap_pairs.push((ba.min(bb), ba.max(bb)));
                    overlap_d.push(diag(
                        DfmSeverity::Error,
                        "sheet_flat_overlap",
                        &name,
                        "flat-blank bend zones must not overlap",
                        area,
                        0.0,
                        "mm^2",
                        loc,
                        format!(
                            "Bend zones of native bends {ba} and {bb} overlap by {area:.2} mm^2 in the flat blank around ({:.2}, {:.2}): the blank cannot fold cleanly.",
                            c2[0], c2[1]
                        ),
                        format!(
                            "Separate bend lines {ba} and {bb} by at least {:.3} mm (plus V-die support) or add corner relief cutouts.",
                            repair_mm(0.5 * (sheet.bends[i].allowance_mm + sheet.bends[j].allowance_mm))
                        ),
                    ));
                }
            }
        }
        out.extend(sort_take(overlap_d, ctx.opts.max_findings_per_check));

        let mut spacing_d = Vec::new();
        for sp in &sheet.spacing_issues {
            let pair = (sp.bend_a.min(sp.bend_b), sp.bend_a.max(sp.bend_b));
            if overlap_pairs.contains(&pair) {
                continue;
            }
            let mid2 = sheet.bends.iter().find(|b| b.index == sp.bend_a).map(|b| [0.5 * (b.from[0] + b.to[0]), 0.5 * (b.from[1] + b.to[1])]);
            let loc = mid2.map(|p| map_flat(p).0).unwrap_or_else(|| field.aabb.center());
            spacing_d.push(diag(
                DfmSeverity::Error,
                "sheet_bend_spacing",
                &name,
                format!("flat web between parallel bends >= {:.3} mm for V-die support", sp.required_mm),
                sp.web_mm,
                sp.required_mm,
                "mm",
                loc,
                format!("{} (native sheet data).", sp.message),
                format!(
                    "Increase the spacing between bends {} and {} by at least {:.3} mm so the second bend has full V-die support.",
                    sp.bend_a,
                    sp.bend_b,
                    repair_mm((sp.required_mm - sp.web_mm).max(0.0))
                ),
            ));
        }
        out.extend(sort_take(spacing_d, ctx.opts.max_findings_per_check));
    }

    // Hole edge to the start of the bend zone, within the actual bend span.
    let mut hole_d = Vec::new();
    // A published round-hole minimum can reject a round hole on a
    // matching order. For other cuts it can only prompt a question.
    let smallest = ctx.rules.sendcutsend_5052.iter().map(|r| r.hole).reduce(f64::min);
    let mut small_cuts = Vec::new();
    let hole_groups = cluster(&holes.iter().map(|h| h.0).collect::<Vec<_>>(), t.max(0.5));
    for hg in hole_groups {
        let (c, rh) = hg.iter().map(|&i| holes[i]).fold(([0.0; 3], 0.0), |(a, r), (p, hr)| (axpy(a, 1.0, p), r + hr));
        let c = scale(c, 1.0 / hg.len() as f64);
        let rh = rh / hg.len() as f64;
        if 2.0 * rh < t * (1.0 - 1e-3) {
            small_cuts.extend(laser.cut(&name, c, 2. * rh, true));
            if laser.row.is_none()
                && let Some(limit) = smallest.filter(|&l| 2. * rh < l - super::geom::CROSSING_MM)
            {
                out.push(diag(
                    DfmSeverity::Warning,
                    "sheet_hole_tool_unknown",
                    &name,
                    "below the smallest listed laser hole",
                    2. * rh,
                    limit,
                    "mm",
                    c,
                    format!("Hole Ø{:.5} mm at {} is smaller than any listed laser hole.", 2. * rh, fmt_pt(c)),
                    "Confirm this diameter with the shop or enlarge the hole.",
                ));
            }
        }
        let lim = 2.5 * t;
        let worst = bends
            .iter()
            .filter_map(|b| {
                let rel = sub(b.tangent, c);
                let ahead = dot(rel, b.dir);
                if dot(rel, b.n).abs() > 1.5 * t || dot(rel, cross(b.n, b.dir)).abs() > rh + t || ahead <= 0.0 || ahead - rh >= lim {
                    return None;
                }
                let reach = hole_reach(rh, b.beyond_end(&field, c, t))?;
                Some(ahead - reach)
            })
            .min_by(f64::total_cmp);
        if let Some(m) = worst.filter(|&d| d < lim) {
            let loc = c;
            hole_d.push(diag(
                DfmSeverity::Error,
                "sheet_hole_to_bend",
                &name,
                format!("hole edge >= 2.5 t = {lim:.3} mm past the bend zone (Ink's sheet-holes-near-bends)"),
                m,
                lim,
                "mm",
                loc,
                format!(
                    "Hole of diameter {:.2} mm centred at {} has its edge {m:.2} mm from the bend zone, under {lim:.2} mm: it will stretch into an oval when bent.",
                    2.0 * rh,
                    fmt_pt(loc)
                ),
                format!("Move the hole at least {:.3} mm perpendicular to the bend away from its zone, or add a relief slot through the bend line.", repair_mm(lim - m)),
            ));
        }
    }
    // The native flat blank also sees cuts that wrap across a bend, which leave no flat
    // face beside it for sampling to start from.
    // Match each sampled round hole to at most one flat-pattern finding
    // at the same measured clearance. Keep the location on the solid.
    let mut sampled: Vec<_> = hole_d.iter().map(|d| (d.measured, d.limit)).collect();
    for cut in native.map_or(&[][..], |s| &s.cut_clearances[..]) {
        if let Some(i) = sampled.iter().position(|&(m, l)| (cut.gap_mm - m).abs() < 0.001 && (cut.required_mm - l).abs() < 0.001) {
            sampled.swap_remove(i);
            continue;
        }
        let (gap, keep) = (cut.gap_mm, cut.required_mm);
        hole_d.push(diag(
            DfmSeverity::Error,
            "sheet_hole_to_bend",
            &name,
            format!("native flat pattern: {keep:.3} mm of flat between a cut and the bend zone (generic air bending)"),
            gap,
            keep,
            "mm",
            field.aabb.center(),
            format!("{cut} (native sheet data, flat-blank numbering; the location given is the part's centre): it may tear or distort when bent."),
            format!("Move the cut at least {:.3} mm away from the bend zone in the flat blank, or add a relief through the bend line.", repair_mm(keep - gap)),
        ));
    }
    let mut section_small = Vec::new();
    cutouts::check(ctx, &field, &samples, laser, &tangents, chords, &mut hole_d, &mut section_small, &mut out);
    // Prefer section-measured cutout widths (exact for both holes and slots); keep sampled micro-holes not in a section.
    for d in small_cuts {
        if section_small.iter().all(|s| dist(s.location_mm, d.location_mm) > t.max(0.5)) {
            section_small.push(d);
        }
    }
    out.extend(sort_take(section_small, ctx.opts.max_findings_per_check));
    if let Some((width, point, gauge)) = web
        && !out.iter().any(|d| d.code == "sheet_narrow_web" && d.measured <= width + 0.001)
    {
        // A thin strip can disappear from the section entirely. A chord
        // below both published limits fails whichever side is a hole.
        if let Some(row) = laser.row {
            if width < row.edge.min(row.bridge) - 1e-6 {
                out.extend(laser.web(&name, point, width, row.bridge < row.edge));
            }
        } else {
            out.push(diag(
                DfmSeverity::Warning,
                "sheet_narrow_web",
                &name,
                format!("review web widths below the {t:.3} mm sheet gauge"),
                width,
                t,
                "mm",
                point,
                format!("Only {:.3} mm of metal remains between cut edges near {}. The sheet here is {gauge:.3} mm thick.", width, fmt_pt(point)),
                "Ask your shop about the minimum bridge width for this stock. Move the cut edges apart if needed.",
            ));
        }
    }
    out.extend(sort_take(hole_d, ctx.opts.max_findings_per_check));
    Ok(out)
}

/// The planner reports die support in flat coordinates and rounded millimetres.
fn support_dimensions(message: &str) -> Option<(f64, f64, [f64; 2])> {
    let (_, rest) = message.split_once("reaches only ")?;
    let (reach, rest) = rest.split_once(" mm from the bend line (missing near (")?;
    let (point, rest) = rest.split_once("))")?;
    let (x, y) = point.split_once(", ")?;
    let (_, need) = rest.split_once(" needs ")?;
    Some((reach.parse().ok()?, need.strip_suffix(" mm")?.parse().ok()?, [x.parse().ok()?, y.parse().ok()?]))
}

/// The `sheet_bend_sequence` message and hint: the planner's verdict, how far its deepest attempt
/// got, and whether a measured clash or only unmeasured tooling stopped it there.
fn sequence_message(gap: &crate::scene::SequenceGap, profile: super::BrakeProfile) -> (String, &'static str) {
    let profile = profile.rules().name;
    let mut msg = format!("No complete press-brake sequence verified with {profile} tooling: {}.", gap.verdict.trim_end_matches('.'));
    let blocked = gap.collisions.len() + gap.unresolved.len();
    if blocked == 0 {
        return (msg, "Inspect the press_brake report in ink check, then confirm the sequence with the shop.");
    }
    let formed = if gap.formed.is_empty() { "the flat blank".to_string() } else { format!("bends {:?} formed", gap.formed) };
    msg += &format!(
        " Deepest attempt: from {formed}, every remaining bend was blocked with every punch tried ({blocked} attempts: {} measured collision(s), {} unresolved).",
        gap.collisions.len(),
        gap.unresolved.len()
    );
    let hint = if gap.collisions.is_empty() {
        msg += &format!(
            " No measured collision blocks it; clearance is unresolved only against {}, whose size the planner assumes rather than measures. First: {}",
            gap.unresolved_against.join(", "),
            gap.unresolved[0]
        );
        "Not a proven clash: confirm the order against the shop's ram, clamp and die widths before changing the part."
    } else {
        msg += &format!(" First collision: {}", gap.collisions[0]);
        "Check tool access around deep walls and returns (a wider web, a shorter return, gooseneck throat room), then confirm the sequence with the shop."
    };
    (msg, hint)
}

/// The kernel's stock tolerance (`brake::rules`): a profile's thickness and radius match within it.
const STOCK_TOL_MM: f64 = 1e-3;
const K_FACTOR_TOL: f64 = 1e-6;

/// A shop profile that names its stock, tooling radius or K-factor (`--brake-profile`) forms only
/// those: a native sheet drawn otherwise will not fold to the modeled size there.
fn shop_tooling(sheet: &crate::scene::NativeSheet, name: &str, map_flat: &dyn Fn([f64; 2]) -> (V3, bool)) -> Vec<DfmDiagnostic> {
    let rules = sheet.profile.rules();
    let shop = rules.name;
    let mut out = Vec::new();
    let at = |bends: &[&crate::scene::NativeBend]| map_flat([0.5 * (bends[0].from[0] + bends[0].to[0]), 0.5 * (bends[0].from[1] + bends[0].to[1])]).0;
    let list = |bends: &[&crate::scene::NativeBend]| bends.iter().map(|b| b.index.to_string()).collect::<Vec<_>>().join(", ");
    if let Some(t0) = rules.thickness.filter(|t0| (sheet.thickness_mm - t0).abs() > STOCK_TOL_MM)
        && let Some(first) = sheet.bends.first()
    {
        out.push(diag(
            DfmSeverity::Error,
            "sheet_shop_tooling",
            name,
            format!("{shop} stock is {t0:.4} mm"),
            sheet.thickness_mm,
            t0,
            "mm",
            at(&[first]),
            format!("The sheet is {:.4} mm thick; {shop} is {t0:.4} mm stock, so its tooling, radius and K-factor do not apply.", sheet.thickness_mm),
            format!("Draw the sheet at {t0:.4} mm, or check it with a profile for this stock."),
        ));
        return out;
    }
    if let Some(r0) = rules.inside_radius {
        let off: Vec<_> = sheet.bends.iter().filter(|b| (b.inside_radius_mm - r0).abs() > STOCK_TOL_MM).collect();
        if let Some(worst) = off.iter().max_by(|a, b| (a.inside_radius_mm - r0).abs().total_cmp(&(b.inside_radius_mm - r0).abs())) {
            out.push(diag(
                DfmSeverity::Error,
                "sheet_shop_tooling",
                name,
                format!("inside radius = {shop} tooling radius {r0:.4} mm"),
                worst.inside_radius_mm,
                r0,
                "mm",
                at(&off),
                format!(
                    "Native bend(s) {} have inside radius {:.4} mm; {shop} tooling forms {r0:.4} mm, so the formed part will not match the model's flange positions or flat blank.",
                    list(&off),
                    worst.inside_radius_mm
                ),
                format!("Set the sheet-bend radius to {r0:.4} mm and recheck flange and hole positions, or use a shop whose tooling forms the modeled radius."),
            ));
        }
    }
    if let Some(k0) = rules.k_factor {
        let off: Vec<_> = sheet.bends.iter().filter(|b| (b.k_factor - k0).abs() > K_FACTOR_TOL).collect();
        if let Some(first) = off.first() {
            out.push(diag(
                DfmSeverity::Error,
                "sheet_shop_tooling",
                name,
                format!("K-factor = {shop} K {k0}"),
                first.k_factor,
                k0,
                "ratio",
                at(&off),
                format!("Native bend(s) {} unfold at K-factor {}; {shop} bends at K {k0}, so the flat blank will not fold to the modeled size.", list(&off), first.k_factor),
                format!("Set the sheet's K-factor to {k0}."),
            ));
        }
    }
    out
}
