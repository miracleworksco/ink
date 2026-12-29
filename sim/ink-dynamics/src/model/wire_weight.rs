//! Estimate the effect of omitted wire weight on actuator ratings.
use super::{Model, Moment, V3, mv, rot, split, tr};
use ink_core::v3::{cross, dot, norm, sub};
use ink_lang::claims::sig;

impl Model {
    /// A reason to withhold force and power bounds. The rate of a prescribed drive is independent.
    pub(crate) fn wire_omission(&self, a: usize) -> Option<String> {
        self.effort_wires(a).or_else(|| self.effort_wires_off(a))
    }

    pub fn effort_wires_off(&self, a: usize) -> Option<String> {
        Some(self.wires_off.get(a)?.as_ref()?.note.clone())
    }

    /// Test gravity at a sampled pose and, for rigid translation, the
    /// extra load if the entire wire also follows that acceleration.
    /// Neither case assigns a support or bounds a tether's tension.
    /// The two nonnegative amounts by which the load could decrease or
    /// increase signed effort. Either side includes the no-contact case.
    pub fn wire_effect(&self, a: usize, m: &Moment) -> Option<[f64; 2]> {
        let off = self.wires_off.get(a)?.as_ref()?;
        let Some(grams) = off.grams else { return Some([f64::INFINITY; 2]) };
        let Ok(ctx) = self.ctx(m.t) else { return Some([f64::INFINITY; 2]) };
        // The most of c + w . x over a body's box. One that spins is read at any angle, for its spin's own angle is not followed.
        let most = |b: &super::Body, w: V3, c: f64| {
            let corner = |k: usize| -> V3 { std::array::from_fn(|i| b.reach[k >> i & 1][i]) };
            let at = |x: V3| match b.spin {
                Some((_, (on, axis))) => {
                    let (from, axis) = (sub(x, on), axis.map(|x| x / norm(axis)));
                    (c + dot(w, on) + dot(w, axis) * dot(from, axis)) + norm(cross(w, axis)) * norm(cross(from, axis))
                }
                None => c + dot(w, x),
            };
            (0..8).map(|k| at(corner(k))).map(|v| if v.is_finite() { v } else { f64::INFINITY }).fold(0.0, f64::max)
        };
        let down = self.gravity;
        let pose = |d: &[super::Num; 12]| split(&d.each_ref().map(|n| n.at(&ctx)));
        // The inertial force on a translating mass is opposite to its
        // acceleration. Ink stores linear acceleration in mm/s².
        let translating = |b: &super::Body| {
            b.at.dr.iter().all(|n| matches!(n, super::Num::C(x) if *x == 0.0)).then(|| std::array::from_fn::<_, 3, _>(|i| down[i] - b.at.dt2[9 + i].at(&ctx) * 1e-3))
        };
        let falls = |k: usize, sign: f64| {
            let down = down.map(|v| sign * v);
            let of = |b: &super::Body| b.at.dq.iter().find(|d| d.0 == k).map(|(_, d)| pose(d));
            self.bodies
                .iter()
                .filter_map(|b| {
                    let (r, p) = of(b)?;
                    let at = |g: V3| most(b, mv(&tr(&r), &g), dot(g, p));
                    let stationary = at(down);
                    Some(translating(b).map_or(stationary, |g| stationary.max(at(g.map(|v| sign * v)))))
                })
                .fold(0.0, f64::max)
        };
        let bears = |r: usize, axis: usize, turn: bool| {
            let (turned, o) = split(&m.reactions[r].frame);
            let along: V3 = std::array::from_fn(|i| turned[i][axis]);
            let carried = self.bodies.iter().filter(|b| self.reactions[r].carries.contains(&b.label));
            if !turn {
                return carried.filter_map(translating).map(|g| dot(along, g).abs()).fold(dot(along, down).abs(), f64::max);
            }
            let lever = cross(down, along);
            let at = |b: &super::Body| (b.at.r.each_ref().map(|n| n.at(&ctx)), b.at.p.each_ref().map(|n| n.at(&ctx)));
            carried
                .map(|b| (b, at(b)))
                .map(|(b, (r, p))| {
                    let w = mv(&tr(&rot(&r)), &lever);
                    let c = dot(sub(p, o), lever);
                    most(b, w, c).max(most(b, w.map(|v| -v), -c))
                })
                .fold(0.0, f64::max)
        };
        let side = |direction: f64| m.pm[a].iter().enumerate().filter(|&(_, &p)| p != 0.0).map(|(k, p)| p.abs() * falls(k, direction * p.signum())).sum::<f64>();
        // What a coupling joins to what a joint carries may push back on it with more than the weight, so that has no bound here.
        let coupled = |r: usize, axis: usize, turn: bool| if (0..self.couplings.len()).any(|c| self.reaches(c, r)) { f64::INFINITY } else { bears(r, axis, turn) };
        // What rides on more than one joint this moves can fall little and still load the gears between them, which lose a part of all they pass on.
        if off.stacked && self.losing(&self.actuators[a].coupled, m.t).next().is_some() {
            return Some([f64::INFINITY; 2]);
        }
        // Required effort opposes the gravitational force. The reactions
        // of shared drives and losses may change either side.
        let (less, more) = (side(1.0), side(-1.0));
        let both = less.max(more) * m.worst[a] + self.at_joints(&m.joints[a], coupled);
        Some([less, more].map(|x| {
            let extra = grams * 1e-3 * (x + both);
            if extra.is_finite() { extra } else { f64::INFINITY }
        }))
    }

    /// The tighter side after applying the allowance. This matters for
    /// asymmetric limits, e.g. a lift can brake harder than it can pull.
    pub(crate) fn wire_margin(&self, a: usize, m: &Moment, tol: f64) -> Option<(f64, f64)> {
        let [less, more] = self.wire_effect(a, m)?;
        let (base, [least, most]) = (self.effort_band(a, m), self.effort_ends(a, m));
        let lo = super::refusal::eased_margin(least, m.lo[a], f64::INFINITY, tol) - base;
        let hi = super::refusal::eased_margin(most, f64::NEG_INFINITY, m.hi[a], tol) - base;
        Some(if !less.is_finite() || lo - less < hi - more { (lo, less) } else { (hi, more) })
    }

    pub(super) fn wires_may_take(&self, a: usize, m: &Moment, tol: f64) -> Option<String> {
        let (left, share) = self.wire_margin(a, m, tol)?;
        if share.is_finite() && left >= share {
            return None;
        }
        let unit = if self.actuators[a].turn { "N mm" } else { "N" };
        let why = if share.is_finite() {
            format!("The wire weight allowance of {} {unit} exceeds the remaining margin of {} {unit}.", sig(share), sig(left))
        } else {
            "No finite allowance for wire weight is available.".into()
        };
        Some(format!("{why} {}", self.effort_wires_off(a)?))
    }
}
