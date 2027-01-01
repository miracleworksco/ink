//! Vertical scans of the exact SDF: surface heights, air/solid crossings, surface slope, and
//! bead sections inverted for height or width.

pub(crate) use crate::profile::bead_width_from_area;
use crate::sdf::SdfField;
use serde::{Deserialize, Serialize};

/// Height resolution of the vertical scans: a sliver of solid or of air thinner than this can
/// remain unresolved, and any such bracket is reported rather than discarded (mm).
pub(crate) const Z_RESOLVE_MM: f64 = 0.004;

/// A vertical scan bracket narrower than [`Z_RESOLVE_MM`] whose endpoints had the same sign
/// while the interval evaluator could not certify the whole bracket all air or all solid.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnresolvedScanInterval {
    pub xy_mm: [f64; 2],
    pub z_range_mm: [f64; 2],
}

/// Invert [`bead_cross_section_area_mm2`] for bead height given `width_mm` and `area_mm2`,
/// matching both the stadium (`width >= height`) and elliptical (`width < height`) branches.
pub(crate) fn bead_height_from_area(width_mm: f64, area_mm2: f64) -> f64 {
    if !(width_mm > 0.0) || !(area_mm2 > 0.0) {
        return 0.0;
    }
    let crit = std::f64::consts::FRAC_PI_4 * width_mm * width_mm;
    if area_mm2 <= crit {
        let k = 1.0 - std::f64::consts::FRAC_PI_4;
        (width_mm - (width_mm * width_mm - 4.0 * k * area_mm2).max(0.0).sqrt()) / (2.0 * k)
    } else {
        area_mm2 / (std::f64::consts::FRAC_PI_4 * width_mm)
    }
}

/// Every change between air and solid along the vertical line through `(x, y)` from `z0` up to
/// `z1`, lowest first, as `(z_below, z_above, enters_solid)` brackets no wider than
/// [`Z_RESOLVE_MM`], together with any terminal brackets that remained unresolved.
pub(crate) fn column_crossings_checked(
    sdf: &SdfField,
    x: f64,
    y: f64,
    z0: f64,
    z1: f64,
) -> (Vec<(f64, f64, bool)>, Vec<[f64; 2]>) {
    let mut out = Vec::new();
    let mut unresolved = Vec::new();
    if !(z1 > z0) {
        return (out, unresolved);
    }
    let mut stack = vec![(z0, sdf.eval([x, y, z0]), z1, sdf.eval([x, y, z1]))];
    while let Some((a, fa, b, fb)) = stack.pop() {
        let iv = sdf.eval_interval_box([x, y, a], [x, y, b]);
        if iv.lo > 0.0 || iv.hi <= 0.0 {
            continue;
        }
        if b - a <= Z_RESOLVE_MM {
            if (fa <= 0.0) != (fb <= 0.0) {
                let gz = sdf.eval_interval_grad_box([x, y, a], [x, y, b])[2];
                // By Rolle's theorem, three crossings inside [a, b] require the derivative to
                // reverse sign (gz < 0 for a rising crossing, or gz > 0 for a falling one).
                let unique = (fa <= 0.0 && gz.lo >= 0.0) || (fa > 0.0 && gz.hi <= 0.0);
                if !unique {
                    unresolved.push([a, b]);
                }
                out.push((a, b, fb <= 0.0));
            } else if (fa > 0.0 && fb > 0.0 && iv.lo <= 0.0)
                || (fa <= 0.0 && fb <= 0.0 && iv.hi > 0.0)
            {
                unresolved.push([a, b]);
            }
            continue;
        }
        let m = 0.5 * (a + b);
        let fm = sdf.eval([x, y, m]);
        stack.push((m, fm, b, fb));
        stack.push((a, fa, m, fm));
    }
    (out, unresolved)
}

/// Every resolved crossing along the vertical line through `(x, y)` from `z0` up to `z1`.
pub(crate) fn column_crossings(
    sdf: &SdfField,
    x: f64,
    y: f64,
    z0: f64,
    z1: f64,
) -> Vec<(f64, f64, bool)> {
    column_crossings_checked(sdf, x, y, z0, z1).0
}

/// A nearby CSG branch can reverse the derivative bound without intersecting
/// the column (e.g. just outside a raised rim). Narrow only when the entire
/// discarded half is certified solid or air. A hidden sheet stays unresolved.
fn unique_top_crossing(sdf: &SdfField, x: f64, y: f64, mut a: f64, mut b: f64) -> bool {
    for _ in 0..16 {
        if sdf.eval_interval_grad_box([x, y, a], [x, y, b])[2].lo >= 0.0 {
            return true;
        }
        let m = (a + b) * 0.5;
        if sdf.eval_interval_box([x, y, m], [x, y, b]).lo > 0.0 {
            b = m;
        } else if sdf.eval_interval_box([x, y, a], [x, y, m]).hi <= 0.0 {
            a = m;
        } else {
            break;
        }
    }
    false
}

/// Topmost root of `f(x, y, z) = 0` below `z_top`, together with any terminal brackets above it
/// that the interval evaluator could not certify all air.
pub fn top_surface_z_checked(
    sdf: &SdfField,
    x: f64,
    y: f64,
    z_top: f64,
) -> (Option<f64>, Vec<[f64; 2]>) {
    let mut unresolved = Vec::new();
    if !(z_top > 0.0) || sdf.eval([x, y, z_top]) <= 0.0 {
        return (None, unresolved);
    }
    let mut stack = [(0.0f64, 0.0f64); 64];
    let mut sp = 1usize;
    stack[0] = (0.0, z_top);
    let mut overflow: Vec<(f64, f64)> = Vec::new();
    while sp > 0 || !overflow.is_empty() {
        let (a, b) = if let Some(pair) = overflow.pop() {
            pair
        } else {
            sp -= 1;
            stack[sp]
        };
        if sdf.eval_interval_box([x, y, a], [x, y, b]).lo > 0.0 {
            continue;
        }
        if b - a > Z_RESOLVE_MM {
            let m = 0.5 * (a + b);
            if sp + 2 <= stack.len() && overflow.is_empty() {
                stack[sp] = (a, m);
                stack[sp + 1] = (m, b);
                sp += 2;
            } else {
                overflow.push((a, m));
                overflow.push((m, b));
            }
            continue;
        }
        // Everything above `b` was air, `b` included.
        let mut fa = sdf.eval([x, y, a]);
        if fa <= 0.0 {
            if !unique_top_crossing(sdf, x, y, a, b) {
                unresolved.push([a, b]);
            }
            let (mut solid, mut air) = (a, b);
            let mut fb = sdf.eval([x, y, b]);
            for iter in 0..48 {
                let width = air - solid;
                if width <= 1e-11 {
                    break;
                }
                let m = if iter % 4 != 3 && fb > 0.0 && fa < 0.0 && (fb - fa) > 1e-18 {
                    let s = solid + (-fa / (fb - fa)) * width;
                    if s >= solid + 0.1 * width && s <= air - 0.1 * width {
                        s
                    } else {
                        0.5 * (solid + air)
                    }
                } else {
                    0.5 * (solid + air)
                };
                let fm = sdf.eval([x, y, m]);
                if fm <= 0.0 {
                    solid = m;
                    fa = fm;
                } else {
                    air = m;
                    fb = fm;
                }
            }
            return (Some(0.5 * (solid + air)), unresolved);
        }
        // Both endpoints are air yet the interval bound could not rule out solid inside [a, b].
        unresolved.push([a, b]);
    }
    (None, unresolved)
}

/// Topmost root of `f(x, y, z) = 0` below `z_top`: the height of the surface seen from above.
pub fn top_surface_z(sdf: &SdfField, x: f64, y: f64, z_top: f64) -> Option<f64> {
    top_surface_z_checked(sdf, x, y, z_top).0
}

/// Unit outward normal of the part at a point on its surface; straight up where the field has
/// no usable gradient.
pub(super) fn surface_normal(sdf: &SdfField, p: [f64; 3]) -> [f64; 3] {
    surface_slope_and_normal(sdf, p).2
}

/// Slope of the surface at a point on it, in degrees from horizontal, with its uphill
/// direction in XY (zero vector when flat). 90 when the surface does not face up.
pub(super) fn surface_slope(sdf: &SdfField, p: [f64; 3]) -> (f64, [f64; 2]) {
    let (slope, grad, _) = surface_slope_and_normal(sdf, p);
    (slope, grad)
}

/// Combined `(slope_deg, uphill_grad_xy, unit_outward_normal)` computed from a single exact
/// gradient evaluation.
pub(super) fn surface_slope_and_normal(sdf: &SdfField, p: [f64; 3]) -> (f64, [f64; 2], [f64; 3]) {
    let (_, g) = sdf.eval_grad(p);
    let gh = g[0].hypot(g[1]);
    let norm = gh.hypot(g[2]);
    let normal = if norm.is_finite() && norm > 1e-9 {
        [g[0] / norm, g[1] / norm, g[2] / norm]
    } else {
        [0.0, 0.0, 1.0]
    };
    if !(g[2] > 1e-9) {
        return (90.0, [0.0, 0.0], normal);
    }
    (
        gh.atan2(g[2]).to_degrees(),
        [-g[0] / g[2], -g[1] / g[2]],
        normal,
    )
}

/// The placed part sunk `depth` into the bed: `lowered(p) = placed(p + depth * z)`. Under the
/// skin's footprint its top is the leveling surface, where the leveling pass leaves the print
/// before the finishing shell; everywhere else it lies within the planar print around it.
///
/// The same tape with its model bounds raised by `depth`, so placing it flat on the bed sinks
/// the part by that much. Its bed bounds still read from the bed up, which only over-states how
/// far it reaches; the clearance checks never read them.
pub(super) fn lowered_on_bed(
    placed: &SdfField,
    machine: &crate::profile::MachineSpec,
    depth: f64,
) -> crate::error::Result<SdfField> {
    let (blo, bhi) = placed.bed_bounds();
    let (lo, hi) = (placed.to_model(blo), placed.to_model(bhi));
    SdfField::from_tape(
        format!("{} lowered {depth:.3} mm", placed.name),
        placed.tape().clone(),
        placed.ctx().clone(),
        [lo[0], lo[1], lo[2] + depth],
        [hi[0], hi[1], hi[2] + depth],
    )?
    .placed_on_bed(machine)
}
