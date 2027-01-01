//! Angular height sections: an annular footprint about z whose floor and roof rise with the
//! angle (`(emax ring (slab-z h (+ h s)))`, h a function of `atan2`), a split washer's spring.
//!
//! The angle jumps once a turn, so the lifted ring is no solid until a wedge through the axis
//! is cut from it (`subtract`), leaving a sector the heights are continuous on. Where both
//! heights are affine in the angle there, with one slope, the meridian section is one
//! rectangle carried by a screw motion: SolidCore's screw sweep, its inner and outer walls
//! exact cylinders, its ends the wedge's own planes, its spring faces helicoids within
//! `TOLERANCE`. The same screw motion carries a ball groove's circular section.

use std::f64::consts::{FRAC_PI_2, TAU};

use cad_values::{Loop2, Seg2};
use solidcore_ops::sweep::{Curve, screw_sweep};

use super::*;

/// How far a helicoid face may stray from its screw surface, mm.
const TOLERANCE: f64 = 1e-5;
/// Relative zero for the footprint, the wedge's planes and the heights read back.
const EPS: f64 = 1e-9;

/// `max` / `emax` of a 2D footprint with variable heights, and `subtract` of a wedge from
/// that lifted footprint. `None` for any other call.
pub(super) fn evaluate(name: &str, args: &[Val]) -> Option<Result<Val, EvalError>> {
    match name {
        "max" | "emax" if args.iter().any(|a| matches!(a, Val::Heights(_))) => Some(lift(args)),
        "subtract" if matches!(args.first(), Some(Val::Lifted(_))) => Some(trim(args)),
        _ => None,
    }
}

fn refuse(msg: impl Into<String>) -> EvalError {
    EvalError::Refused(Refusal::new(
        "freeform",
        "freeform-fit",
        msg,
        "Use a ring about z between heights that rise evenly with the angle, with a wedge through the axis cut over the angle's jump.",
    ))
}

/// The footprint (the `max` of every other term) kept with its heights until a cut bounds it.
fn lift(args: &[Val]) -> Result<Val, EvalError> {
    let mut heights = None;
    let mut rest = Vec::new();
    for a in args {
        match a {
            Val::Heights(h) if heights.is_none() => heights = Some(h.clone()),
            Val::Heights(_) => return Err(refuse("two slabs with variable heights bound one shape")),
            other => rest.push(other.clone()),
        }
    }
    let Some(heights) = heights else {
        return Err(refuse("no variable heights to lift a footprint between"));
    };
    let footprint = match rest.len() {
        0 => return Err(refuse("a slab with variable heights has no footprint to bound it")),
        1 => rest.remove(0),
        _ => eval_max_inner(rest)?,
    };
    match footprint {
        Val::Profile(p) => Ok(Val::Lifted(Box::new((p, heights)))),
        Val::Opaque(r) => Ok(Val::Opaque(r)),
        _ => Err(refuse("variable heights need a 2D footprint (a profile) to lift")),
    }
}

/// The lifted footprint less the first wedge through the axis, built; then less the rest.
fn trim(args: &[Val]) -> Result<Val, EvalError> {
    let [Val::Lifted(lifted), tools @ ..] = args else {
        return Err(refuse("no lifted footprint to cut"));
    };
    let (profile, heights) = &**lifted;
    let radii = annulus(profile)?;
    let Some((cut, [from, to])) = tools.iter().enumerate().find_map(|(i, t)| Some((i, wedge(t)?))) else {
        return Err(refuse("heights that vary with the angle jump once a turn: cut a wedge bounded by planes through the z axis over the jump"));
    };
    // What is kept runs counter-clockwise from the wedge's far side round to its near side.
    let span = TAU - (to - from);
    let body = sweep(radii, heights, to, span)?;
    let mut provenance = profile.provenance.clone();
    provenance.push("freeform".into());
    let solid = Val::Solid(SolidVal::single(body, provenance, profile.threads.clone()));
    let mut rest: Vec<Val> = tools.iter().enumerate().filter(|(i, _)| *i != cut).map(|(_, t)| t.clone()).collect();
    if rest.is_empty() {
        return Ok(solid);
    }
    rest.insert(0, solid);
    eval_subtract(rest)
}

/// The inner and outer radius of a footprint that is one ring about the z axis.
fn annulus(p: &Profile2D) -> Result<[f64; 2], EvalError> {
    let ring = || refuse("heights that vary with the angle are built only on a ring about the z axis (one circle with one concentric bore)");
    if p.deferred_blend.is_some() {
        return Err(ring());
    }
    let [region] = p.regions.as_slice() else { return Err(ring()) };
    let [hole] = region.holes.as_slice() else { return Err(ring()) };
    match (circle(hole), circle(&region.outer)) {
        (Some(ri), Some(ro)) if ri > EPS && ro - ri > EPS => Ok([ri, ro]),
        _ => Err(ring()),
    }
}

/// The radius of a loop that is one full circle about the origin, in however many arcs.
pub(super) fn circle(l: &Loop2) -> Option<f64> {
    let mut r: Option<f64> = None;
    let mut turned = 0.0;
    for s in &l.segs {
        let Seg2::Arc { center, radius, sweep, .. } = s else { return None };
        if center.x.hypot(center.y) > EPS * radius || r.is_some_and(|r| (r - radius).abs() > EPS * radius) {
            return None;
        }
        r = Some(*radius);
        turned += sweep;
    }
    r.filter(|_| (turned.abs() - TAU).abs() < EPS)
}

/// The angles `[from, to]` (counter-clockwise, `to - from <= pi`) a tool covers, where it is an
/// intersection of half-spaces whose planes all hold the z axis. `None` for any other tool.
fn wedge(tool: &Val) -> Option<[f64; 2]> {
    let mut planes: Vec<([f64; 3], f64)> = Vec::new();
    for item in to_clip_item(tool)? {
        match item {
            ClipItem::Slab(s) => {
                let mut n = [0.0; 3];
                *n.get_mut(s.axis)? = 1.0;
                if s.hi.is_finite() {
                    planes.push((n, s.hi));
                }
                if s.lo.is_finite() {
                    planes.push((scale3(n, -1.0), -s.lo));
                }
            }
            ClipItem::HalfSpace(h) => planes.push((h.normal, h.offset)),
            ClipItem::Convex(c) => {
                let hs = c.halfspaces();
                if hs.is_empty() {
                    return None;
                }
                planes.extend(hs);
            }
        }
    }
    // Each half-space `n . p <= 0` is the half turn of directions centred opposite `n`. Read
    // the others relative to the first's centre: their overlap with it cannot wrap.
    let mut centre = None;
    let (mut lo, mut hi) = (-FRAC_PI_2, FRAC_PI_2);
    for (n, d) in planes {
        let len = n[0].hypot(n[1]);
        if !(len > EPS) || n[2].abs() > EPS * len || d.abs() > EPS * len {
            return None;
        }
        let mid = (-n[1]).atan2(-n[0]);
        let Some(c) = centre else {
            centre = Some(mid);
            continue;
        };
        let rel = (mid - c + PI).rem_euclid(TAU) - PI;
        lo = lo.max(rel - FRAC_PI_2);
        hi = hi.min(rel + FRAC_PI_2);
    }
    let c = centre?;
    (hi - lo > EPS).then_some([c + lo, c + hi])
}

/// Prove the height is affine over the entire kept sector. For atan2 of
/// two orthogonal, equally scaled coordinates the slope is ±1. The cut
/// must fall in the removed wedge, never in the interior of the sector.
fn affine(h: &Scalar, start: f64, span: f64) -> Result<[f64; 2], EvalError> {
    use Scalar::*;
    let fail = || refuse("The height is not affine in angle over this sector");
    let value = match h {
        Number(x) => [*x, 0.],
        Sum(a, b) => {
            let [x, dx] = affine(a, start, span)?;
            let [y, dy] = affine(b, start, span)?;
            [x + y, dx + dy]
        }
        Product(a, b) => {
            let [x, dx] = affine(a, start, span)?;
            let [y, dy] = affine(b, start, span)?;
            if dx != 0. && dy != 0. {
                return Err(fail());
            }
            [x * y, x * dy + y * dx]
        }
        Angle(y, x) => {
            let (Linear(y), Linear(x)) = (y.as_ref(), x.as_ref()) else { return Err(fail()) };
            let [u, v, w] = x.a;
            let [r, s, t] = y.a;
            if [w, t, x.c, y.c] != [0.; 4] || (u == 0. && v == 0.) {
                return Err(fail());
            }
            let slope = if [r, s] == [-v, u] {
                1.
            } else if [r, s] == [v, -u] {
                -1.
            } else {
                return Err(fail());
            };
            let mid = start + span / 2.;
            let theta = h.at([mid.cos(), mid.sin(), 0.]);
            if theta.abs() + span / 2. > PI {
                return Err(fail());
            }
            [theta - slope * span / 2., slope]
        }
        _ => return Err(fail()),
    };
    if !value.iter().all(|x| x.is_finite()) {
        return Err(fail());
    }
    Ok(value)
}

/// The ring's rectangular meridian section at angle `start`, carried `span` radians
/// counter-clockwise about z as its heights rise.
fn sweep(radii: [f64; 2], heights: &[Scalar; 2], start: f64, span: f64) -> Result<Body, EvalError> {
    let [lo, hi] = heights;
    let [z0, rise] = affine(lo, start, span)?;
    let [z1, roof_rise] = affine(hi, start, span)?;
    if !(z1 - z0 > EPS) {
        return Err(refuse(format!("the lower height ({z0:.6}) is not below the upper ({z1:.6})")));
    }
    if (roof_rise - rise).abs() * span > EPS * (1.0 + z0.abs().max(z1.abs())) {
        return Err(refuse("the two heights rise at different rates with the angle, so the section changes as it turns (no screw motion carries it)"));
    }
    let pitch = rise * TAU;
    if pitch.abs() <= 1e-6 {
        return Err(refuse("the heights do not rise with the angle: write them as numbers, `(slab-z z0 z1)`"));
    }
    let [ri, ro] = radii;
    let (c, s) = (start.cos(), start.sin());
    let at = |r: f64, z: f64| [r * c, r * s, z];
    let (a, b, d, e) = (at(ri, z0), at(ro, z0), at(ro, z1), at(ri, z1));
    let section = [(a, b), (b, d), (d, e), (e, a)].map(|(start, end)| Curve::Line { start, end });
    screw_sweep(&section, [0.0; 3], [0.0, 0.0, 1.0], pitch, span / TAU, None, TOLERANCE).map_err(|e| refuse(format!("SolidCore's screw sweep of the ring's section failed: {e}")))
}

/// At angle theta the ball track has circular axial sections centered at
/// z = lead * (theta / tau + k). Sweep the cutter past both ends of the blank.
pub(super) fn ball_track(s: &SolidVal, center: f64, radius: f64, lead: f64) -> Result<Val, EvalError> {
    let refuse = |msg: &str| EvalError::Refused(Refusal::new("subtract", "freeform-fit", msg, "Use a single shaft with non-overlapping circular tracks."));
    let [body] = s.bodies.as_slice() else { return Err(refuse("expected a single shaft")) };
    if !(center > radius && radius > 0.0 && lead > 2.0 * radius) {
        return Err(refuse("invalid or overlapping ball tracks"));
    }
    let (lo, hi) = body.bounds().map_err(|e| refuse(&e.to_string()))?;
    let z = ((lo[2] - radius) / lead).floor() * lead;
    let turns = ((hi[2] + radius - z) / lead).ceil();
    let section = [Curve::Arc { center: [center, 0.0, z], axis: [0.0, 1.0, 0.0], reference: [1.0, 0.0, 0.0], radius, start: 0.0, end: TAU }];
    let tool = screw_sweep(&section, [0.0; 3], [0.0, 0.0, 1.0], lead, turns, None, TOLERANCE).map_err(|e| refuse(&format!("ball track screw sweep: {e}")))?;
    let tool = SolidVal::single(tool, vec!["freeform".into(), "ball-track".into()], vec![]);
    eval_subtract(vec![Val::Solid(s.clone()), Val::Solid(tool)])
}
