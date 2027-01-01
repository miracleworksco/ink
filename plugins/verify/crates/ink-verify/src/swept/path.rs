//! The path as simple segments and the pose enclosures they sweep.

use super::geom::{inv_rotate, unit_interval};
use crate::rigid::{IntervalRigid, RigidTransform};
use crate::types::{Aabb, SweptPath};
use ink_core::V3;
use ink_core::interval::{self, I};
use ink_core::v3::{add, dot, scale, sub};

#[derive(Clone, Copy, Debug)]
enum Motion {
    Linear { dir: [I; 3] },
    Helical { origin: [I; 3], axis: [I; 3], pitch: f64 },
    Rotate { origin: [I; 3], axis: [I; 3], sign: f64 },
}

/// One simple motion of the path, with everything travelled before it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Segment {
    motion: Motion,
    /// Outward-rounded motion accumulated over the earlier segments.
    pub(super) before: IntervalRigid,
    pub(super) length: f64,
    /// Travel accumulated over the earlier segments.
    pub(super) offset: f64,
}

impl Segment {
    /// Enclosure of a body's pose over the travel range `s`; `base` is its interval pose at `s = 0`.
    pub(super) fn frame(&self, base: &IntervalRigid, s: I) -> IntervalRigid {
        match self.motion {
            Motion::Linear { dir } => IntervalRigid::linear_sweep_interval(base, dir, s),
            Motion::Helical { origin, axis, pitch } => IntervalRigid::helical_sweep_interval(base, origin, axis, pitch, s),
            Motion::Rotate { origin, axis, sign } => {
                let deg_to_rad = I::new((std::f64::consts::PI / 180.0).next_down(), (std::f64::consts::PI / 180.0).next_up());
                let signed_s = if sign < 0.0 { I::new(-s.hi, -s.lo) } else { s };
                let theta = interval::mul_o(signed_s, deg_to_rad);
                IntervalRigid::rotation_sweep_interval(base, origin, axis, theta)
            }
        }
    }

    /// The same motion seen from the rigid frame `f` (`F^-1 M F`, outward-rounded), so a pose
    /// `F^-1 base` swept by it is `F^-1` of the pose `base` swept by this one. Travel is
    /// unchanged: `f` is an isometry. The identity frame returns the segment as it is.
    pub(super) fn in_frame(&self, f: &RigidTransform) -> Segment {
        if *f == RigidTransform::IDENTITY {
            return *self;
        }
        let point = |p: [I; 3]| f.inv_apply_box(&p);
        let motion = match self.motion {
            Motion::Linear { dir } => Motion::Linear { dir: inv_rotate(f, dir) },
            Motion::Helical { origin, axis, pitch } => Motion::Helical { origin: point(origin), axis: inv_rotate(f, axis), pitch },
            Motion::Rotate { origin, axis, sign } => Motion::Rotate { origin: point(origin), axis: inv_rotate(f, axis), sign },
        };
        let before = in_frame(f, &self.before.compose(&IntervalRigid::from_rigid(f)));
        Segment { motion, before, ..*self }
    }

    pub(super) fn is_rotation(&self) -> bool {
        matches!(self.motion, Motion::Rotate { .. })
    }

    /// The travel direction of a translating motion (the midpoint of its outward-rounded unit
    /// vector) and, for a helix, its axis origin; `None` for a rotation, which carries no
    /// fixed direction.
    pub(super) fn coaxial_motion(&self) -> Option<(V3, Option<V3>)> {
        match self.motion {
            Motion::Linear { dir } => Some((dir.map(|d| d.mid()), None)),
            Motion::Helical { origin, axis, .. } => Some((axis.map(|a| a.mid()), Some(origin.map(|o| o.mid())))),
            Motion::Rotate { .. } => None,
        }
    }

    /// A straight segment run the other way: the same motion relative to the mover, seen from
    /// it. Only for a first segment (nothing travelled before it).
    pub(super) fn reversed(&self) -> Option<Segment> {
        match self.motion {
            Motion::Linear { dir } => Some(Segment { motion: Motion::Linear { dir: dir.map(|d| I::new(-d.hi, -d.lo)) }, ..*self }),
            _ => None,
        }
    }

    /// A straight segment's outward-rounded unit direction.
    pub(super) fn linear_dir(&self) -> Option<[I; 3]> {
        match self.motion {
            Motion::Linear { dir } => Some(dir),
            _ => None,
        }
    }

    /// A helical segment's axis origin and outward-rounded unit axis.
    pub(super) fn helix(&self) -> Option<([I; 3], [I; 3])> {
        match self.motion {
            Motion::Helical { origin, axis, .. } => Some((origin, axis)),
            _ => None,
        }
    }

    /// Approximate speed scale (mm per unit travel) used only to balance spatial vs travel
    /// splitting heuristics; never relied upon for enclosure soundness.
    pub(super) fn max_speed(&self, x: &Aabb) -> f64 {
        match self.motion {
            Motion::Linear { .. } => 1.0,
            Motion::Helical { origin, axis, pitch } => {
                let (origin, axis_mid) = (origin.map(|o| o.mid()), axis.map(|a| a.mid()));
                // Shift origin near `x.center()` along `axis` first so a far-off axis origin
                // never causes catastrophic cancellation in the perpendicular radius.
                let c = x.center();
                let near_origin = add(origin, scale(axis_mid, dot(sub(c, origin), axis_mid)));
                let mut r2 = 0.0_f64;
                for corner in 0..8 {
                    let pick = |k: usize| if corner >> k & 1 == 0 { x.lo[k] } else { x.hi[k] };
                    let d = sub([pick(0), pick(1), pick(2)], near_origin);
                    let along = dot(d, axis_mid);
                    let perp = sub(d, scale(axis_mid, along));
                    r2 = r2.max(dot(perp, perp));
                }
                let turn = std::f64::consts::TAU * interval::sqrt_up(r2.max(0.0)) / pitch.abs();
                interval::sqrt_up(1.0 + turn * turn) * (1.0 + 1e-12)
            }
            Motion::Rotate { origin, axis, .. } => {
                let (origin, axis_mid) = (origin.map(|o| o.mid()), axis.map(|a| a.mid()));
                let c = x.center();
                let near_origin = add(origin, scale(axis_mid, dot(sub(c, origin), axis_mid)));
                let mut r2 = 0.0_f64;
                for corner in 0..8 {
                    let pick = |k: usize| if corner >> k & 1 == 0 { x.lo[k] } else { x.hi[k] };
                    let d = sub([pick(0), pick(1), pick(2)], near_origin);
                    let along = dot(d, axis_mid);
                    let perp = sub(d, scale(axis_mid, along));
                    r2 = r2.max(dot(perp, perp));
                }
                (interval::sqrt_up(r2.max(0.0)) * (std::f64::consts::PI / 180.0) * (1.0 + 1e-12)).max(1e-6)
            }
        }
    }
}

/// The path as simple segments, each starting where the last one ended.
pub(super) fn segments_of(path: &SweptPath) -> Result<Vec<Segment>, String> {
    fn unit(v: V3, what: &str) -> Result<[I; 3], String> {
        unit_interval(v).ok_or_else(|| format!("{what} must be a finite non-zero vector, got {v:?}"))
    }
    fn travel(t: f64) -> Result<f64, String> {
        if t.is_finite() && t >= 0.0 { Ok(t) } else { Err(format!("travel_mm must be finite and >= 0, got {t}")) }
    }
    fn walk(path: &SweptPath, out: &mut Vec<Segment>) -> Result<(), String> {
        let (motion, length) = match path {
            SweptPath::Linear { direction, travel_mm } => (Motion::Linear { dir: unit(*direction, "linear direction")? }, travel(*travel_mm)?),
            SweptPath::Helical { axis_origin, axis, pitch_mm, travel_mm } => {
                if !axis_origin.iter().all(|v| v.is_finite()) {
                    return Err(format!("helical axis_origin must be finite, got {axis_origin:?}"));
                }
                if !(pitch_mm.is_finite() && *pitch_mm != 0.0) {
                    return Err(format!("helical pitch_mm must be finite and non-zero, got {pitch_mm}"));
                }
                let length = travel(*travel_mm)?;
                let turns = interval::bin(ink_core::graph::BinOp::Div, I::new(0.0, length), I::point(*pitch_mm)).0;
                let tau = I::new(std::f64::consts::TAU.next_down(), std::f64::consts::TAU.next_up());
                let theta = interval::mul_o(turns, tau);
                if !(theta.lo.is_finite() && theta.hi.is_finite()) {
                    return Err(format!("helical motion with pitch_mm {pitch_mm} and travel_mm {length} overflows finite rotation angle"));
                }
                (Motion::Helical { origin: axis_origin.map(I::point), axis: unit(*axis, "helical axis")?, pitch: *pitch_mm }, length)
            }
            SweptPath::Rotate { axis_origin, axis, angle_deg } => {
                if !axis_origin.iter().all(|v| v.is_finite()) {
                    return Err(format!("rotation axis_origin must be finite, got {axis_origin:?}"));
                }
                if !angle_deg.is_finite() {
                    return Err(format!("rotation angle_deg must be finite, got {angle_deg}"));
                }
                let sign = if *angle_deg < 0.0 { -1.0 } else { 1.0 };
                let length = angle_deg.abs();
                let deg_to_rad = I::new((std::f64::consts::PI / 180.0).next_down(), (std::f64::consts::PI / 180.0).next_up());
                let theta = interval::mul_o(I::new(0.0, length), deg_to_rad);
                if !(theta.lo.is_finite() && theta.hi.is_finite()) {
                    return Err(format!("rotation angle_deg {angle_deg} overflows finite radians"));
                }
                (Motion::Rotate { origin: axis_origin.map(I::point), axis: unit(*axis, "rotation axis")?, sign }, length)
            }
            SweptPath::MultiSegment { segments } => {
                if segments.is_empty() {
                    return Err("multi-segment path has no segments".into());
                }
                return segments.iter().try_for_each(|s| walk(s, out));
            }
        };
        let (before, offset) = match out.last() {
            None => (IntervalRigid::IDENTITY, 0.0),
            Some(prev) => {
                let end = prev.frame(&prev.before, I::point(prev.length));
                let offset = prev.offset + prev.length;
                if !end.is_finite() || !offset.is_finite() {
                    return Err("multi-segment motion overflows finite pose or travel bounds".into());
                }
                (end, offset)
            }
        };
        let seg = Segment { motion, before, length, offset };
        if !seg.frame(&seg.before, I::new(0.0, length)).is_finite() || !(offset + length).is_finite() {
            return Err("segment motion overflows finite pose or travel bounds".into());
        }
        out.push(seg);
        Ok(())
    }
    let mut out = Vec::new();
    walk(path, &mut out)?;
    Ok(out)
}

/// The pose `a` seen from the rigid frame `f` (`F^-1 a`, outward-rounded, with `F^-1` taken as
/// `p -> R^T (p - t)` like every pose map here). A frame seen from itself is exactly the
/// identity, and the identity frame leaves `a` as it is.
pub(super) fn in_frame(f: &RigidTransform, a: &IntervalRigid) -> IntervalRigid {
    if *f == RigidTransform::IDENTITY {
        return *a;
    }
    if (0..3).all(|i| a.t[i] == I::point(f.t[i]) && (0..3).all(|j| a.r[i][j] == I::point(f.r[i][j]))) {
        return IntervalRigid::IDENTITY;
    }
    let r: [[I; 3]; 3] = std::array::from_fn(|i| inv_rotate(f, std::array::from_fn(|k| a.r[k][i])));
    let t = f.inv_apply_box(&a.t);
    IntervalRigid { r: std::array::from_fn(|i| std::array::from_fn(|j| r[j][i])), t }
}
