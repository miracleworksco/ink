use super::sampling::Tracker;
use super::{M3, Model, Moment, Num, Point, Strip, V3, mul, mv, rot, tr, vee};
use ink_carried::{Carried, PathPiece};
use ink_core::eval::Ctx;
use ink_core::graph::{Graph, NodeId, Var};
use ink_core::v3::{add, cross, scale, sub};
use ink_kernel::query::Measured;
use ink_kernel::stop::{Limit, Stopped};
use ink_lang::Doc;
use ink_lang::view::ModelView;

pub(super) fn path_numbers(c: &Carried) -> Vec<NodeId> {
    let mut ns: Vec<NodeId> = c.pieces.iter().flat_map(PathPiece::numbers).collect();
    ns.extend(c.starts.iter().chain(&c.lengths).chain([&c.total, &c.shift]));
    ns
}

pub(super) fn weigh(v: &mut ModelView, shape: NodeId, rho: Option<NodeId>, inertia: bool) -> Result<Option<Measured>, Stopped> {
    let limit = Limit::current();
    let mass = v.moments_checked(shape, rho, None, inertia)?;
    if limit.reached() { Err(Stopped) } else { Ok(mass) }
}

pub(super) fn strip_cut(v: &mut ModelView, c: &Carried, rho: NodeId) -> (f64, NodeId, NodeId) {
    let length = v.doc.scalar(c.length, &v.ctx);
    let g = &mut v.doc.g;
    let x = g.var(Var::X);
    // Only mass is used. Stack identical pitches on the first one, counting
    // the last partial pitch once more up to the cut, at the original phase.
    let (span, density) = if !g.depends_on(rho, |v| v == Var::X)
        && let Some(pitch) = g.repeat_pitch(c.profile, x)
        && length >= pitch
        && length / pitch < (1u64 << 52) as f64
    {
        let n = (length / pitch).floor();
        let remainder = g.constant((-n).mul_add(pitch, length));
        let before_cut = g.sub(x, remainder);
        let (more, full) = (g.constant(n + 1.), g.constant(n));
        let copies = g.select(before_cut, more, full);
        (pitch, g.mul(rho, copies))
    } else {
        (length, rho)
    };
    let l = g.constant(span);
    let (before, after) = (g.neg(x), g.sub(x, l));
    let ends = g.max(before, after);
    let cut = g.max(c.profile, ends);
    (length, cut, density)
}

/// Material station m sits at a = m + shift - start along a piece, so at fixed m:
/// d/dt = (d/da) a' + ∂/∂t, d/dq = (d/da) da/dq + ∂/∂q.
pub(super) fn strip(
    v: &mut ModelView,
    label: &str,
    c: &Carried,
    xf: &ink_lang::Xf,
    mass_per_mm: f64,
    along: &[usize],
    eps: &[u32],
    of: Vec<usize>,
    tracker: &mut Tracker,
) -> (Strip, Vec<[[NodeId; 3]; 2]>) {
    let d = &mut v.doc;
    let x = d.g.var(Var::X);
    let speed = d.derivative(c.shift, Var::T);
    let acc = d.derivative(speed, Var::T);
    tracker.add(d, &[speed], None, None, &[]);
    tracker.add(d, &[acc], None, None, &[]);
    let mut pieces = Vec::new();
    let mut ends = Vec::new();
    for i in 0..c.pieces.len() {
        let g = &mut d.g;
        let placed = |g: &mut Graph, p: [NodeId; 3]| -> [NodeId; 3] {
            std::array::from_fn(|k| {
                let terms: [NodeId; 3] = std::array::from_fn(|j| g.mul(xf.r[k][j], p[j]));
                let s = g.add(terms[0], terms[1]);
                let s = g.add(s, terms[2]);
                g.add(s, xf.t[k])
            })
        };
        let p = c.point(g, i, x);
        let w = placed(g, p);
        let zero = g.constant(0.0);
        let (p0, p1) = (c.point(g, i, zero), c.point(g, i, c.lengths[i]));
        ends.push([placed(g, p0), placed(g, p1)]);
        let rel = g.sub(c.shift, c.starts[i]);
        let rate = d.derivative(rel, Var::T);
        let material = |d: &mut Doc, e: NodeId| {
            let (ea, et) = (d.derivative(e, Var::X), d.derivative(e, Var::T));
            let p = d.g.mul(ea, rate);
            d.g.add(p, et)
        };
        let acc: [NodeId; 3] = w.map(|e| {
            let de = material(d, e);
            material(d, de)
        });
        let mut dq = Vec::new();
        for &k in along {
            let da = d.derivative(rel, Var::Param(eps[k]));
            let dk: [NodeId; 3] = w.map(|e| {
                let (ea, eq) = (d.derivative(e, Var::X), d.derivative(e, Var::Param(eps[k])));
                let p = d.g.mul(ea, da);
                d.g.add(p, eq)
            });
            if dk.iter().any(|&x| d.g.constant_value(x) != Some(0.0)) {
                dq.push((k, dk.map(|n| Num::of(&d.g, n))));
            }
        }
        pieces.push(Point { pos: w.map(|n| Num::of(&d.g, n)), acc: acc.map(|n| Num::of(&d.g, n)), dq });
    }
    let g = &d.g;
    let num = |n: NodeId| Num::of(g, n);
    let strip = Strip {
        label: label.to_string(),
        mass: mass_per_mm,
        err: 0.0,
        shift: num(c.shift),
        length: num(c.length),
        closed: c.closed,
        total: num(c.total),
        starts: c.starts.iter().map(|&n| num(n)).collect(),
        lengths: c.lengths.iter().map(|&n| num(n)).collect(),
        sweeps: c.pieces.iter().map(|p| if let PathPiece::Arc { sweep, .. } = p { Some(num(*sweep)) } else { None }).collect(),
        pieces,
        ends: ends.iter().map(|e| e.map(|p| p.map(num))).collect(),
        on: Vec::new(),
        of,
        apart: false,
    };
    (strip, ends)
}

struct FrameSample {
    rotation: M3,
    omega_world: V3,
    position: V3,
    velocity: V3,
}

impl FrameSample {
    fn rotation_resolved(&self, end: &Self, dt: f64) -> bool {
        // R' = [omega_world]× R, so the Rodrigues step acts on the left of the starting pose.
        let step = scale(add(scale(self.omega_world, 0.5), scale(end.omega_world, 0.5)), dt);
        let length = |v: V3| v[0].hypot(v[1]).hypot(v[2]);
        let angle = length(step);
        let mut predicted = self.rotation;
        if angle > 0.0 {
            let axis = step.map(|v| v / angle);
            let sin = angle.sin();
            let one_minus_cos = 2.0 * (0.5 * angle).sin().powi(2);
            for j in 0..3 {
                let column = self.rotation.map(|row| row[j]);
                let tangent = cross(axis, column);
                let delta = add(scale(tangent, sin), scale(cross(axis, tangent), one_minus_cos));
                for i in 0..3 {
                    predicted[i][j] += delta[i];
                }
            }
        }
        let residual = predicted.iter().flatten().zip(end.rotation.iter().flatten()).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
        // Estimate integration error from the sampled change in angular velocity. An angular
        // error d contributes at most sqrt(2) |d| in Frobenius norm, at any starting phase.
        let variation = std::f64::consts::FRAC_1_SQRT_2 * dt.abs() * length(sub(end.omega_world, self.omega_world));
        let rounding = 64.0 * f64::EPSILON * angle.max(1.0);
        angle.is_finite() && variation.is_finite() && residual.is_finite() && residual <= variation + rounding
    }

    fn translation_resolved(&self, end: &Self, dt: f64, curvature: V3) -> bool {
        (0..3).all(|i| {
            let (x, y) = (self.position[i], end.position[i]);
            let travel = dt * (0.5 * self.velocity[i] + 0.5 * end.velocity[i]);
            let error = ((y - x) - travel).abs();
            let allowance = (dt * curvature[i]).abs();
            let rounding = 64.0 * f64::EPSILON * x.abs().max(y.abs()).max(travel.abs()).max(1.0);
            error.is_finite() && allowance.is_finite() && error <= allowance + rounding
        })
    }
}

struct MomentumSample {
    t: f64,
    frames: Vec<FrameSample>,
    // N s and N mm s about the same fixed point.
    momenta: [V3; 2],
}

impl MomentumSample {
    fn motion_resolved(&self, mid: &Self, end: &Self) -> bool {
        self.frames.iter().zip(&mid.frames).zip(&end.frames).all(|((a, b), c)| {
            // Departure from linear velocity interpolation estimates the translation quadrature error.
            let curvature = sub(b.velocity, add(scale(a.velocity, 0.5), scale(c.velocity, 0.5)));
            [(a, b, mid.t - self.t), (b, c, end.t - mid.t)].into_iter().all(|(start, end, dt)| start.rotation_resolved(end, dt) && start.translation_resolved(end, dt, curvature))
        })
    }

    fn slope(&self, end: &Self, k: usize) -> Option<V3> {
        let (a, b) = (self.momenta[k], end.momenta[k]);
        let slope = sub(b, a).map(|v| v / (end.t - self.t));
        a.into_iter().chain(b).chain(slope).all(f64::is_finite).then_some(slope)
    }
}

impl Model {
    /// Each carried rigid body's mass (g) and world centre at t (mm), and the carried labels no rigid sum can count.
    #[allow(clippy::type_complexity)]
    pub fn carried_masses(&self, r: usize, t: f64) -> Option<(Vec<(f64, V3)>, Vec<&str>)> {
        let ctx = self.ctx(t).ok()?;
        let carries = &self.reactions[r].carries;
        let mut bodies = Vec::new();
        for b in self.bodies.iter().filter(|b| carries.contains(&b.label)) {
            let (rot, p) = (b.at.r.each_ref().map(|n| n.at(&ctx)), b.at.p.each_ref().map(|n| n.at(&ctx)));
            let c: V3 = std::array::from_fn(|i| rot[3 * i] * b.center[0] + rot[3 * i + 1] * b.center[1] + rot[3 * i + 2] * b.center[2] + p[i]);
            bodies.push((b.mass, c));
        }
        let other = carries.iter().filter(|l| !self.bodies.iter().any(|b| b.label == **l)).chain(&self.reactions[r].belts).map(String::as_str).collect();
        Some((bodies, other))
    }

    /// Instantaneous angular momentum (N mm s) about a fixed world point, from the pose and its first
    /// derivative. In body coordinates the skew matrix Rᵀ R' gives the angular velocity directly.
    pub fn carried_momentum(&self, r: usize, t: f64, about: V3) -> Option<V3> {
        let angular = self.momentum_sample(r, t, about)?.momenta[1];
        angular.into_iter().all(f64::is_finite).then_some(angular)
    }

    fn momentum_sample(&self, r: usize, t: f64, about: V3) -> Option<MomentumSample> {
        let carries = &self.reactions[r].carries;
        let ctx = self.ctx(t).ok()?;
        let at = |n: &Num| n.at(&ctx);
        let mut sample = MomentumSample { t, frames: Vec::new(), momenta: [[0.0; 3]; 2] };
        for b in self.bodies.iter().filter(|b| carries.contains(&b.label)) {
            let (r, dr) = (b.at.r.each_ref().map(at), b.at.dr.each_ref().map(at));
            let (p, dp) = (b.at.p.each_ref().map(at), b.at.dp.each_ref().map(at));
            let (rotation, rate) = (rot(&r), rot(&dr));
            let arm = add(sub(p, about), mv(&rotation, &b.center));
            let velocity = add(dp, mv(&rate, &b.center));
            let linear = scale(velocity, b.mass * 1e-6);
            let omega_world = vee(&mul(&rate, &tr(&rotation)));
            let omega_local = mv(&tr(&rotation), &omega_world);
            sample.frames.push(FrameSample { rotation, omega_world, position: p, velocity: dp });
            let spin = mv(&rotation, &mv(&b.inertia.map(|row| scale(row, 1e-6)), &omega_local));
            sample.momenta[0] = add(sample.momenta[0], linear);
            sample.momenta[1] = add(sample.momenta[1], add(cross(arm, linear), spin));
        }
        Some(sample)
    }

    /// Independent force and moment from differences of linear and angular momentum. Check both
    /// resolutions and each side of the instant, using only the inward side at a span endpoint.
    pub fn carried_momentum_rates(&self, r: usize, t: f64, about: V3, span: Option<(f64, f64)>) -> [Option<V3>; 2] {
        let Some(center) = self.momentum_sample(r, t, about) else { return [None; 2] };
        let h = span.map_or(1e-4, |(a, b)| (b - a) * 1e-4);
        let (lo, hi) = span.unwrap_or((f64::NEG_INFINITY, f64::INFINITY));
        let window = ((t - h).max(lo), (t + h).min(hi));
        // Bound continuity of each body's pose on the entire stencil. A fixed jump can leave
        // both momenta unchanged, however fast the body spins or where the switch falls.
        let base = Ctx::new(window.0.midpoint(window.1), self.params.clone());
        let over = Ctx { t_span: Some(window), ..base.clone() };
        let endpoint = t == lo || t == hi;
        for body in self.bodies.iter().filter(|b| self.reactions[r].carries.contains(&b.label)) {
            let pose = &body.at;
            let smooth = |n: &Num| super::bounded::smooth(n, &over, &base, window);
            if pose.reads_time_solve || !pose.r.iter().chain(&pose.p).all(smooth) {
                return [None; 2];
            }
            // At a stop the endpoint velocity can agree with the braking branch even though its
            // acceleration differs. Without a second side, require continuity of the acceleration
            // on the closed inward stencil before using its momentum difference.
            if endpoint && !pose.dt2.iter().all(smooth) {
                return [None; 2];
            }
        }
        let mut sides = Vec::with_capacity(2);
        for end in [window.0, window.1] {
            if end == t && (end == lo || end == hi) {
                continue;
            }
            let mid = t.midpoint(end);
            if mid == t || mid == end {
                return [None; 2];
            }
            let (Some(mid), Some(end)) = (self.momentum_sample(r, mid, about), self.momentum_sample(r, end, about)) else { return [None; 2] };
            if !center.motion_resolved(&mid, &end) {
                return [None; 2];
            }
            sides.push((mid, end));
        }
        let length = |v: V3| v[0].hypot(v[1]).hypot(v[2]);
        std::array::from_fn(|k| {
            let slopes = |(mid, end): &(MomentumSample, MomentumSample)| Some((center.slope(mid, k)?, center.slope(end, k)?));
            let (fine, coarse) = slopes(sides.first()?)?;
            // Allow the stencil a tenth of the tighter balance tolerance, independent of the solver.
            let close = |a: V3, b: V3| {
                let error = length(sub(a, b));
                let tolerance = 1e-4 * length(a) + 1e-7;
                error.is_finite() && tolerance.is_finite() && error <= tolerance
            };
            if let Some(side) = sides.get(1) {
                let (fine2, coarse2) = slopes(side)?;
                let mean = |a, b| add(scale(a, 0.5), scale(b, 0.5));
                let rate = mean(fine, fine2);
                // Extrapolate each one-sided slope to the instant. Smooth jerk cancels, an acceleration kink survives.
                let inward = |f, c| add(f, sub(f, c));
                (close(rate, mean(coarse, coarse2)) && close(rate, inward(fine, coarse)) && close(rate, inward(fine2, coarse2))).then_some(rate)
            } else {
                close(fine, coarse).then_some(fine)
            }
        })
    }

    /// Moment about `about` (N mm) of all but the joint; `gravity` in m/s². Each term keeps its own
    /// application point: bodies' weights pull at their centres, loads at their `at`, coupling lines
    /// where they meet each body. Computing about the joint's origin directly avoids differencing a
    /// world-origin sum, whose shift would scale an unmatched force (an ancestor load counted in the
    /// force check but not here) by the joint's arm into a fictitious moment.
    pub fn carried_moment(&self, r: usize, m: &Moment, gravity: V3, about: V3) -> Option<V3> {
        let ctx = self.ctx(m.t).ok()?;
        let (bodies, _) = self.carried_masses(r, m.t)?;
        let mut sum = [0.0; 3];
        for (mass, c) in bodies {
            let arm: V3 = std::array::from_fn(|i| c[i] - about[i]);
            let w = cross(arm, gravity.map(|g| mass * 1e-3 * g));
            (0..3).for_each(|i| sum[i] += w[i]);
        }
        for load in self.loads.iter().filter(|l| l.of.contains(&r)) {
            let (f, tq, at) = (load.force.each_ref().map(|n| n.at(&ctx)), load.torque.each_ref().map(|n| n.at(&ctx)), load.at.each_ref().map(|n| n.at(&ctx)));
            let arm: V3 = std::array::from_fn(|i| at[i] - about[i]);
            let lever = cross(arm, f);
            (0..3).for_each(|i| sum[i] += tq[i] + lever[i]);
        }
        if self.couplings.iter().any(|c| c.side[r] != 0) {
            if self.reaction_tensions_refused(r, m) {
                return None;
            }
            for c in self.couplings.iter().filter(|c| c.side[r] != 0) {
                for (i, (_, _, pitch, _)) in c.lines.iter().enumerate() {
                    let super::line::Line { p, u, .. } = c.line_at(i, &ctx);
                    let f = u.map(|x| f64::from(c.side[r]) * m.tensions[c.first + i] * x);
                    let arm: V3 = std::array::from_fn(|i| p[i] - about[i]);
                    let lever = if c.torque { [0.0; 3] } else { cross(arm, f) };
                    (0..3).for_each(|k| sum[k] += lever[k] + pitch.at(&ctx) * f[k]);
                }
            }
        }
        for fr in m.frictions.iter().filter(|fr| self.bears(fr, r)) {
            // fr.moment is about the world origin; shift to `about` so a friction force at an offset
            // joint does not leave a false `about × fr.force` moment.
            let shift = cross(about, fr.force);
            (0..3).for_each(|k| sum[k] += fr.moment[k] - shift[k]);
        }
        Some(sum)
    }

    /// Force (N) on the bodies this reaction carries, using the same compiled load membership
    /// `carried_moment` uses so the books' force and moment sums can never disagree on which loads
    /// belong here. A load on a rigid subassembly path a carried item lies under is included; a load
    /// on an ancestor (including the study root) is not.
    pub fn carried_force(&self, r: usize, m: &Moment) -> Option<V3> {
        let ctx = self.ctx(m.t).ok()?;
        let mut sum = [0.0; 3];
        for load in self.loads.iter().filter(|l| l.of.contains(&r)) {
            let f = load.force.each_ref().map(|n| n.at(&ctx));
            (0..3).for_each(|k| sum[k] += f[k]);
        }
        Some(sum)
    }

    /// Mass g, centre mm, inertia about it g mm², in the body's frame.
    #[cfg(any(test, feature = "exact-masses"))]
    pub fn set_mass(&mut self, label: &str, mass: f64, center: V3, inertia: super::M3) {
        let b = self.bodies.iter_mut().find(|b| b.label == label).unwrap_or_else(|| panic!("no moving body {label}"));
        (b.mass, b.center, b.inertia) = (mass, center, inertia);
        self.moments.lock().unwrap().clear();
        self.chosen.lock().unwrap().clear();
        self.swept.lock().unwrap().clear();
        self.static_bodies.take();
    }

    /// Nominal mass and the sum of its source bounds (g), for checking the motion against the measured inputs.
    #[cfg(test)]
    pub(crate) fn measured_mass(&self, label: &str) -> (f64, f64) {
        let b = self.bodies.iter().find(|b| b.label == label).expect("a moving body");
        (b.mass, b.measure.iter().map(|d| d.0.abs()).sum())
    }

    #[cfg(test)]
    pub(crate) fn mass_source_count(&self) -> usize {
        self.bodies.iter().map(|b| b.measure.len()).sum()
    }

    #[cfg(test)]
    pub(crate) fn move_source(&mut self, j: usize, by: f64) {
        let (b, k) = self.bodies.iter().flat_map(|b| (0..b.measure.len()).map(move |k| (b.label.clone(), k))).nth(j).expect("a source");
        let b = self.bodies.iter_mut().find(|x| x.label == b).expect("its body");
        let (dm, dc, di) = b.measure[k];
        b.mass += by * dm;
        (0..3).for_each(|i| b.center[i] += by * dc[i]);
        (0..3).for_each(|i| (0..3).for_each(|l| b.inertia[i][l] += by * di[i][l]));
        self.moments.lock().unwrap().clear();
        self.swept.lock().unwrap().clear();
        self.static_bodies.take();
    }

    /// What a spin leaves unknown of the bodies' departures from round, each alone at the far side of it (`Body::moved`).
    #[cfg(test)]
    pub(crate) fn unknown_sources(&self) -> Vec<(usize, (f64, V3, M3))> {
        self.bodies.iter().enumerate().flat_map(|(i, b)| b.moved().split_off(b.measure.len()).into_iter().map(move |far| (i, far))).collect()
    }

    /// The body's departure from round known to no nearer than this, its first moment (g mm) and its second (g mm^2).
    #[cfg(test)]
    pub(crate) fn unknow(&mut self, label: &str, by: [f64; 2]) {
        self.bodies.iter_mut().find(|b| b.label == label).unwrap_or_else(|| panic!("no moving body {label}")).unknown = by;
        self.moments.lock().unwrap().clear();
        self.swept.lock().unwrap().clear();
        self.static_bodies.take();
    }

    /// Body `i` with this mass, centre and inertia, and what it had.
    #[cfg(test)]
    pub(crate) fn weigh(&mut self, i: usize, (mass, center, inertia): (f64, V3, M3)) -> (f64, V3, M3) {
        let b = &mut self.bodies[i];
        let had = (b.mass, b.center, b.inertia);
        (b.mass, b.center, b.inertia) = (mass, center, inertia);
        self.moments.lock().unwrap().clear();
        self.swept.lock().unwrap().clear();
        self.static_bodies.take();
        had
    }

    /// The body's mass not measured: as a density published with no bounds leaves it.
    #[cfg(test)]
    pub(crate) fn unmeasure(&mut self, label: &str) {
        let b = self.bodies.iter_mut().find(|b| b.label == label).unwrap_or_else(|| panic!("no moving body {label}"));
        b.measure = vec![(f64::INFINITY, [0.0; 3], [[0.0; 3]; 3])];
        self.moments.lock().unwrap().clear();
        self.swept.lock().unwrap().clear();
        self.static_bodies.take();
    }

    /// (mass per mm g, its error g, length mm).
    #[cfg(test)]
    pub(crate) fn strip(&self, label: &str) -> (f64, f64, f64) {
        let s = self.strips.iter().find(|s| s.label == label).unwrap_or_else(|| panic!("no carried body {label}"));
        (s.mass, s.err, s.length.at(&ink_core::eval::Ctx::new(0.0, self.params.clone())))
    }

    #[cfg(test)]
    pub(crate) fn set_strip_mass(&mut self, label: &str, mass: f64) {
        self.strips.iter_mut().find(|s| s.label == label).unwrap_or_else(|| panic!("no carried body {label}")).mass = mass;
        self.moments.lock().unwrap().clear();
    }
}
