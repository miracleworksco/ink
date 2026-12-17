mod bounds;
mod losses;
mod queries;
mod solve;
#[cfg(test)]
mod tests;
mod uncertainty;
mod validate;

pub(super) use bounds::compound_sites;
pub(crate) use bounds::times_up;
#[cfg(test)]
pub(super) use bounds::{along_move, leaves, stage_worst, without_refused};
#[cfg(test)]
pub(crate) use bounds::{compound, passes_bound, shared_move, shares_move};
pub use bounds::{enters, losses, times, unfed_need};
pub(super) use validate::belt_pieces;

use super::inverse::size_of;
use super::{Input, Moment, ROUNDING, V3, Wrench};
use ink_core::eval::Ctx;
use ink_core::interval::add_up;
use ink_core::v3::{cross, dot, sub};

/// A joint's line (a link's, a shaft coupling's) is held to its parts moving as one along it to this share of their motion.
pub(crate) const CLOSES: f64 = 1e-9;

/// Measured: a belt pretensioned to 1e6..1e15 N (`counter`, every 0.05 s) was off by at most 0.23 of `held_roundoff`.
pub(super) const HELD_ROUNDING: f64 = 16.0;

#[derive(Clone, Debug, Default)]
pub struct Site {
    pub held: f64,
    /// EPSILON-scaled roundoff of the summed products; `held` is off by at most HELD_ROUNDING of it.
    pub held_roundoff: f64,
    pub rate: f64,
    pub eff: f64,
    pub worst: f64,
    pub weights: Vec<f64>,
    pub gain: Vec<(usize, f64)>,
    pub total: f64,
    pub shared: bool,
    pub unfed: f64,
    pub stage: usize,
    pub(super) lin: Option<std::sync::Arc<Linear>>,
}

pub(super) struct Linear {
    pub(super) input: super::Input,
    pub(super) per_need: Vec<f64>,
    pub(super) lift0: f64,
    pub(super) lift1: Vec<f64>,
    pub(super) cancels: bool,
}

impl std::fmt::Debug for Linear {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Linear")
            .field("joint", &self.input.joint)
            .field("per_need", &self.per_need)
            .field("lift0", &self.lift0)
            .field("lift1", &self.lift1)
            .field("cancels", &self.cancels)
            .finish()
    }
}

/// Per unit change of one balance's need: each line's tension (N), each coordinate's effort, and each
/// reaction's force (N) and moment about its frame's origin (N mm).
#[derive(Clone, Debug, Default)]
pub struct Reach {
    pub t: Vec<f64>,
    pub f: Vec<f64>,
    pub r: Vec<(f64, f64)>,
}

pub(super) struct Acts {
    pub(super) joint: (bool, V3, V3),
    pub(super) parts: Vec<PartActs>,
    pub(super) all: Vec<(usize, usize)>,
    pub(super) partner: Option<((usize, usize), Option<(bool, V3, V3)>)>,
}

pub(super) type PartActs = (Vec<(usize, usize)>, Vec<(usize, f64)>, Option<V3>);

#[derive(Clone, Debug)]
pub struct Friction {
    pub(super) on: Vec<(usize, usize)>,
    pub(super) all: Vec<(usize, usize)>,
    pub force: V3,
    pub moment: V3,
    pub paired: bool,
}

impl Moment {
    pub(crate) fn may_pass(&self, reach: &Reach) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        for (c, coef, room) in &self.idle {
            let moved: f64 = coef.iter().map(|&(l, x)| times(x.abs(), reach.t.get(l).copied().unwrap_or(f64::INFINITY))).sum();
            if !(moved <= *room) && !out.contains(c) && !self.lossless.contains(c) {
                out.push(*c);
            }
        }
        out
    }

    pub(crate) fn passing_within(self: std::sync::Arc<Self>, reach: &Reach) -> std::sync::Arc<Self> {
        let passing = self.may_pass(reach);
        if passing.is_empty() {
            return self;
        }
        let mut m = (*self).clone();
        m.lossless.extend(passing);
        std::sync::Arc::new(m)
    }
}

#[inline]
pub(super) fn frame_axes(axis: usize) -> [usize; 3] {
    [axis, 3 + axis, 6 + axis]
}

#[inline]
pub(super) fn unit_of(turn: bool) -> f64 {
    if turn { std::f64::consts::PI / 180.0 } else { 1.0 }
}

#[inline]
pub(super) fn joint_of(inp: &Input, ctx: &Ctx) -> (bool, V3, V3) {
    let a = frame_axes(inp.axis).map(|k| inp.frame[k].at(ctx));
    let o = [9, 10, 11].map(|k| inp.frame[k].at(ctx));
    (inp.turn, a, o)
}

#[inline]
pub(super) fn rate_of(inp: &Input, ctx: &Ctx) -> f64 {
    inp.rate.at(ctx) * unit_of(inp.turn)
}

#[inline]
pub(super) fn along_joint((turn, a, o): (bool, V3, V3), force: V3, moment: V3) -> f64 {
    if turn { dot(sub(moment, cross(o, force)), a) } else { dot(force, a) }
}

#[inline]
pub(super) fn read_wrench(joint: (bool, V3, V3), w: &Wrench) -> (f64, f64) {
    let (turn, _, o) = joint;
    let need = along_joint(joint, w.force, w.moment);
    let noise = times_up(ROUNDING, if turn { add_up(w.noise.1, times_up(size_of(o), w.noise.0)) } else { w.noise.0 });
    (need, noise)
}

pub(super) fn push_joint_error(joint_errors: &mut Vec<(usize, String)>, ci: usize, why: &str) {
    if !joint_errors.iter().any(|(k, _)| *k == ci) {
        joint_errors.push((ci, why.to_string()));
    }
}

pub(super) fn attach_component_error(components_of_coupling: &[Vec<usize>], b: usize, why: &str, joint_errors: &mut Vec<(usize, String)>) {
    for (ci, comps) in components_of_coupling.iter().enumerate() {
        if comps.contains(&b) {
            push_joint_error(joint_errors, ci, why);
        }
    }
}
