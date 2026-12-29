mod sources;
mod sums;

pub(super) use sums::size_of;

use self::sources::Placed;
use self::sums::{Apart, Posed, Sums, by, inertia_turns, known_err};
use super::couplings::{compound_sites, times_up};
use super::drives::effort_split;
use super::moves;
use super::spin::about_axis;
use super::springs::Give;
use super::{Applied, InBearing, InBearings, Lot, M3, MOST_TOGETHER, Model, Moment, Num, ROUNDING, V3, Wrench, dot_n, mul, mv, split, tr, vee};
use ink_core::eval::Ctx;
use ink_core::interval::{I, add_up, mag, mul_up, sub_o};
use ink_core::v3::{cross, sub};
use rayon::prelude::*;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

pub(super) struct ProbeValues {
    pub(super) effort: Vec<f64>,
    pub(super) lo: Vec<f64>,
    pub(super) hi: Vec<f64>,
    pub(super) reactions: Vec<Wrench>,
}

/// Precomputed constant reaction wrench and measure changes for a completely stationary body
/// (`r, p, dr, dt2` all `Num::C`, `dq` empty, `released` empty, `spin` none).
pub(super) struct StaticBody {
    force: V3,
    torque_moment: V3,
    noise_0: f64,
    noise_1: f64,
    measure_changes: Vec<Vec<moves::Push>>,
}

impl StaticBody {
    fn add_to(&self, of: &[usize], wr: &mut [Wrench]) {
        for &r in of {
            let w = &mut wr[r];
            for k in 0..3 {
                w.force[k] += self.force[k];
                w.moment[k] += self.torque_moment[k];
            }
            w.noise.0 += self.noise_0;
            w.noise.1 += self.noise_1;
        }
    }
}

fn use_static_bodies() -> bool {
    #[cfg(test)]
    {
        !crate::tests::FULL.get()
    }
    #[cfg(not(test))]
    {
        true
    }
}

/// Between the shares `a` and `b` of one loss, the moment as the power that turns round first after `a` does, and one just past
/// it. What turns falls to nothing there, near enough evenly that two readings on one side say where.
fn turn(at: &mut dyn FnMut(f64) -> Moment, a: (f64, &Moment), b: (f64, &Moment)) -> (Moment, (f64, Moment)) {
    const NEAR: f64 = 1e-6;
    let (first, last) = (a.1.power_ways(), b.1.power_ways());
    // The shares read on each side, and what is left there of what turns.
    let mut before = vec![(a.0, a.1.turning(&last))];
    let mut past = vec![(b.0, b.1.turning(&first))];
    let mut found = b.1.clone();
    let meets = |x: &[(f64, f64)], (lo, hi): (f64, f64)| match x {
        [.., (p, y), (q, z)] => Some(q + (q - p) * z / (y - z)).filter(|x| lo < *x && *x < hi),
        _ => None,
    };
    for n in 0.. {
        let between = (before[before.len() - 1].0, past[past.len() - 1].0);
        let half = 0.5 * (between.0 + between.1);
        let guess = meets(&before, between).or_else(|| meets(&past, between));
        if between.1 - between.0 <= NEAR {
            // With no power there at all, which side of a tooth carries may not settle: then as near it as it does.
            let there = guess.unwrap_or(half);
            let mut m = at(there);
            for by in [-1e-9, 1e-9, -1e-8, 1e-8] {
                if m.not_found() <= a.1.not_found() {
                    break;
                }
                m = at(there + by);
            }
            return (m, (between.1, found));
        }
        let by = if n % 2 == 0 { -0.4 * NEAR } else { 0.4 * NEAR };
        let share = guess.map(|x| x + by).filter(|x| n % 5 != 4 && between.0 < *x && *x < between.1).unwrap_or(half);
        let m = at(share);
        if m.power_ways() == first {
            before.push((share, m.turning(&last)));
        } else {
            past.push((share, m.turning(&first)));
            found = m;
        }
    }
    unreachable!("each half is nearer")
}

struct EffortSplit {
    lo: Vec<f64>,
    hi: Vec<f64>,
    bm: Vec<Vec<f64>>,
    pm: Vec<Vec<f64>>,
    effort: Vec<f64>,
}

impl Model {
    fn static_bodies_table(&self) -> &[Option<StaticBody>] {
        self.static_bodies.get_or_init(|| {
            let gv = self.gravity.map(|x| 1000.0 * x);
            let is_c = |n: &Num| matches!(n, Num::C(_));
            let val = |n: &Num| match *n {
                Num::C(c) => c,
                _ => unreachable!(),
            };
            self.bodies
                .iter()
                .map(|b| {
                    if !b.at.dq.is_empty()
                        || !b.released.is_empty()
                        || b.spin.is_some()
                        || !b.at.r.iter().all(is_c)
                        || !b.at.p.iter().all(is_c)
                        || !b.at.dr.iter().all(is_c)
                        || !b.at.dt2.iter().all(is_c)
                    {
                        return None;
                    }
                    let r = b.at.r.each_ref().map(val);
                    let p = b.at.p.each_ref().map(val);
                    let dr = b.at.dr.each_ref().map(val);
                    let dt2 = b.at.dt2.each_ref().map(val);
                    let posed = Posed::new(&r, &dr, &p, &dt2, &[]);
                    let (x, a, force) = posed.moving(b.mass, b.center, gv);
                    let (iw, torque) = posed.turning(&b.inertia);
                    let big = iw.iter().flatten().fold(0.0f64, |s, x| s.hypot(*x));
                    let size = (1e-6 * b.mass * (size_of(a) + size_of(gv)), 1e-6 * big * (size_of(posed.al) + size_of(posed.w) * size_of(posed.w)));
                    let moment = cross(x, force);
                    let torque_moment: V3 = std::array::from_fn(|k| torque[k] + moment[k]);
                    let noise_0 = size.0;
                    let noise_1 = size.1 + times_up(size_of(x), size.0);
                    let mut measure_changes = Vec::new();
                    if !b.measure.is_empty() {
                        let base = posed.alone(b.mass, b.center, &b.inertia, gv, &mut []);
                        let still = posed.still() && inertia_turns(&b.inertia);
                        let mut inertia_alone = false;
                        for (dm, dc, di) in &b.measure {
                            if !dm.is_finite() || !dc.iter().chain(di.iter().flatten()).all(|x| x.is_finite()) {
                                measure_changes.push(b.of.iter().map(|&r| (r, [f64::INFINITY; 3], [f64::INFINITY; 3], None)).collect());
                                continue;
                            }
                            let c = std::array::from_fn(|k| b.center[k] + dc[k]);
                            let inertia = std::array::from_fn(|i| std::array::from_fn(|j| b.inertia[i][j] + di[i][j]));
                            if still && *dm == 0.0 && *dc == [0.0; 3] && inertia_turns(&inertia) {
                                if inertia_alone {
                                    continue;
                                }
                                inertia_alone = true;
                            }
                            let (mf, mm) = posed.alone(b.mass + dm, c, &inertia, gv, &mut []);
                            let gap = |a: V3, b: V3| -> V3 { std::array::from_fn(|k| a[k] - b[k]) };
                            measure_changes.push(b.of.iter().map(|&r| (r, gap(mf, base.0), gap(mm, base.1), None)).collect());
                        }
                    }
                    Some(StaticBody { force, torque_moment, noise_0, noise_1, measure_changes })
                })
                .collect()
        })
    }

    /// A load's point, the force and torque there, and each coordinate's (and released joint's) partial velocity of it,
    /// dR R^T (x - T) + dT, and of its body's turn.
    #[allow(clippy::type_complexity)]
    pub(super) fn load_partials(&self, ctx: &Ctx, frames: &[(V3, V3, bool)], nq: usize, l: &Applied) -> (V3, [V3; 2], Vec<(usize, V3, V3)>) {
        let vals = |ns: &[Num]| -> Vec<f64> { ns.iter().map(|e| e.at(ctx)).collect() };
        let v3 = |ns: &[Num; 3]| -> V3 { ns.each_ref().map(|e| e.at(ctx)) };
        let x = v3(&l.at);
        let on = vals(&l.on);
        let (ro, o) = split(&on);
        let arm: V3 = std::array::from_fn(|k| x[k] - o[k]);
        let mut partials: Vec<(usize, Vec<f64>)> = l.dq.iter().map(|(k, d)| (*k, vals(d))).collect();
        partials.extend(l.released.iter().map(|&i| (nq + i, self.unit_motion(frames, i, &on[..9], &on[9..]).to_vec())));
        let dq = partials
            .iter()
            .map(|(k, d)| {
                let (dr, dp) = split(d);
                let w = mul(&dr, &tr(&ro));
                (*k, std::array::from_fn(|i| mv(&w, &arm)[i] + dp[i]), vee(&w))
            })
            .collect();
        (x, [v3(&l.force), v3(&l.torque)], dq)
    }

    fn sum_loads(&self, ctx: &Ctx, frames: &[(V3, V3, bool)], nq: usize, sums: &mut Sums, apart: &mut Apart) {
        for l in &self.loads {
            let (x, [force, torque], dq) = self.load_partials(ctx, frames, nq, l);
            sums.adding(l.apart.then_some(&mut *apart), |sums| sums.load(force, torque, x, &dq, &l.of));
        }
    }

    fn is_simulated_actuator(&self, a: usize, bm: &[Vec<f64>]) -> bool {
        let moved: Vec<usize> = (0..self.coords.len()).filter(|&k| bm[a][k] != 0.0).collect();
        !moved.is_empty() && moved.iter().all(|k| self.simulated.iter().any(|s| s.0 == *k))
    }

    // B^T tau = f by least squares of least sum (tau / span)^2: with C = W B, tau = W C (C^T C)^+ f = P f.
    fn split_efforts(&self, ctx: &Ctx, f: &[f64]) -> EffortSplit {
        let nq = self.coords.len();
        let na = self.actuators.len();
        let at = |n: &Num| n.at(ctx);
        let (lo, hi): (Vec<f64>, Vec<f64>) = self.actuators.iter().map(|a| (at(&a.lo), at(&a.hi))).unzip();
        let span: Vec<f64> = (0..na).map(|a| 0.5 * hi[a] - 0.5 * lo[a]).collect();
        let bm: Vec<Vec<f64>> = self
            .actuators
            .iter()
            .map(|a| {
                let s = if a.turn { std::f64::consts::PI / 180.0 } else { 1.0 };
                a.along.iter().map(|x| s * x.at(ctx)).collect()
            })
            .collect();
        let fixed: Vec<_> = (0..na).map(|a| if lo[a] == hi[a] { lo[a] } else { 0.0 }).collect();
        let (pm, offset) = effort_split(&bm, &span, &fixed, nq);
        let effort: Vec<f64> = (0..na)
            .map(|a| match &self.actuators[a] {
                act if act.coupled.is_empty() => f64::NAN,
                act if self.is_simulated_actuator(a, &bm) => act.command.as_ref().map_or(0.0, |c| at(c).max(lo[a]).min(hi[a])),
                _ => offset[a] + dot_n(&pm[a], f),
            })
            .collect();
        EffortSplit { lo, hi, bm, pm, effort }
    }

    fn unsolved_moment(&self, t: f64, why: String) -> Moment {
        let nq = self.coords.len();
        let nr = self.springs.as_ref().map_or(0, |s| s.joints.len());
        let (na, nan) = (self.actuators.len(), f64::NAN);
        Moment {
            t,
            q: vec![[nan; 3]; nq],
            f: vec![nan; nq],
            unpowered: vec![None; nq],
            effort: vec![nan; na],
            rate: vec![nan; na],
            lo: vec![nan; na],
            hi: vec![nan; na],
            reflected: vec![nan; na],
            noise_f: vec![0.0; nq],
            noise: vec![0.0; na],
            pm: vec![vec![0.0; nq]; na],
            joints: vec![Vec::new(); na],
            bound_f: vec![0.0; nq],
            bound: vec![0.0; na],
            mass: vec![0.0; na],
            mass_w: moves::Writing::new(self.reactions.len()).done(),
            mass_t: Vec::new(),
            uncovered: vec![vec![0.0; nq]; nq],
            bound_u: vec![0.0; nq],
            reactions: self.reactions.iter().map(|_| Wrench { force: [nan; 3], moment: [nan; 3], frame: [nan; 12], noise: (0.0, 0.0) }).collect(),
            tensions: Vec::new(),
            tension_noise: Vec::new(),
            tension_scale: Vec::new(),
            reach: Vec::new(),
            rounding_reach: Default::default(),
            fixed: Vec::new(),
            tension_modes: Vec::new(),
            invalid_motion: None,
            frictions: Vec::new(),
            coupling: None,
            coupling_refusals: Vec::new(),
            shared: Vec::new(),
            joint_errors: Vec::new(),
            dead_point: None,
            closure: Default::default(),
            unplaced: Vec::new(),
            unsplit: Vec::new(),
            lossless: Vec::new(),
            idle: Vec::new(),
            loss_bound: vec![0.0; na],
            f_ideal: vec![nan; nq],
            apart: vec![nan; nq],
            worst: vec![0.0; na],
            bm: vec![vec![nan; nq]; na],
            sites: Vec::new(),
            gm: vec![vec![nan; nq + nr]; nq + nr],
            heft: vec![nan; nq + nr],
            command: vec![None; na],
            fr: vec![nan; nr],
            noise_r: vec![0.0; nr],
            springs: None,
            bearings: Default::default(),
            unsolved: Some(why),
        }
    }

    pub fn at_once(&self, t: f64) -> Moment {
        self.compute(t, &vec![false; self.groups.len()])
    }

    pub fn at(&self, t: f64) -> Arc<Moment> {
        self.moment(t, &vec![false; self.groups.len()])
    }

    /// `at` of each of `ts`, worked out beside each other and kept for who asks for them one after another.
    pub fn make_ready(&self, ts: &[f64]) {
        ts.par_iter().for_each(|&t| drop(self.at(t)));
    }

    /// `at`, kept by nothing: a long series reads each of its moments once.
    pub(crate) fn uncached(&self, t: f64) -> Arc<Moment> {
        self.fresh(t, &vec![false; self.groups.len()])
    }

    /// Where actuator `a`'s joint is at `t`, deg or mm. No number where the motion has no value.
    pub(crate) fn position(&self, a: usize, t: f64) -> f64 {
        self.ctx(t).map_or(f64::NAN, |c| self.actuators[a].drive.at(&c))
    }

    pub(super) fn moment(&self, t: f64, rest: &[bool]) -> Arc<Moment> {
        let key = (t.to_bits(), rest.to_vec());
        if let Some(m) = self.moments.lock().unwrap().get(&key) {
            return m.clone();
        }
        let m = self.fresh(t, rest);
        self.moments.lock().unwrap().insert(key, m.clone());
        m
    }

    /// Nominal-only probe for turn-back bisection: computes exact `effort`, `lo`, `hi`, and `reactions`
    /// (identical to `probe(t, rest)` to the bit) without mass-uncertainty, reach, or `mass_w` work.
    pub(super) fn probe_nominal(&self, t: f64, rest: &[bool]) -> Option<ProbeValues> {
        if let Some(m) = self.moments.lock().unwrap().get(&(t.to_bits(), rest.to_vec())).cloned() {
            return m.unsolved.is_none().then(|| ProbeValues { effort: m.effort.clone(), lo: m.lo.clone(), hi: m.hi.clone(), reactions: m.reactions.clone() });
        }
        let ctx = self.ctx(t).ok()?;
        let nq = self.coords.len();
        let nr = self.springs.as_ref().map_or(0, |s| s.joints.len());
        let n = nq + nr;
        let gv = self.gravity.map(|x| 1000.0 * x);
        let frames = self.spring_frames(&ctx);
        let mut f = vec![0.0; n];
        let mut scale = vec![0.0; n];
        let mut gm = vec![vec![0.0; n]; n];
        let mut reactions: Vec<Wrench> =
            self.reactions.iter().map(|r| Wrench { force: [0.0; 3], moment: [0.0; 3], frame: std::array::from_fn(|k| r.frame[k].at(&ctx)), noise: (0.0, 0.0) }).collect();
        let mut sums = Sums { f: &mut f, scale: &mut scale, gm: &mut gm, heft: None, wr: &mut reactions, gv };
        let mut apart = Apart { f: vec![0.0; nq], size: vec![0.0; nq], scale: vec![0.0; nq] };
        let static_bodies = use_static_bodies().then(|| self.static_bodies_table());
        for (bi, b) in self.bodies.iter().enumerate() {
            if let Some(sb) = static_bodies.and_then(|t| t[bi].as_ref()) {
                sb.add_to(&b.of, sums.wr);
                continue;
            }
            let (c, inertia) = match b.spin {
                Some((g, axis)) if rest[g] => about_axis(b.mass, b.center, &b.inertia, axis),
                _ => (b.center, b.inertia),
            };
            let Placed { r, p: pp, dq, dr, dt2 } = self.placed(b, &ctx, &frames);
            let posed = Posed::new(&r, &dr, &pp, &dt2, &dq);
            sums.adding(b.apart.then_some(&mut apart), |sums| sums.rigid(&posed, b.mass, c, &inertia, &b.of));
        }
        self.sum_loads(&ctx, &frames, nq, &mut sums, &mut apart);
        for s in &self.strips {
            sums.adding(s.apart.then_some(&mut apart), |sums| self.carry(s, &ctx, s.mass, sums, None));
        }
        f.truncate(nq);
        scale.truncate(nq);
        if !self.couplings.is_empty() {
            let mut rounded = vec![0.0; nq];
            let mut mass_f = vec![0.0; nq];
            let mut frictions = Vec::new();
            let (mut tension_noise, mut tension_scale, mut mass_t) = (Vec::new(), Vec::new(), Vec::new());
            let (mut changes, mut line_wrenches) = (Vec::new(), Vec::new());
            let (mut reach, mut unmoved, mut tension_modes, mut idle, mut pushed, mut joint_errors) = Default::default();
            let (mut rounding_reach, mut closure) = Default::default();
            let (mut coupling_refusals, mut shared, mut dead_point) = (Vec::new(), Vec::new(), None);
            let _ = self.couple(
                &ctx,
                &mut reactions,
                &mut f,
                &mut scale,
                &mut rounded,
                &mut mass_f,
                &mut frictions,
                &mut tension_noise,
                &mut tension_scale,
                &mut changes,
                &mut line_wrenches,
                &mut mass_t,
                &mut reach,
                &mut rounding_reach,
                &mut unmoved,
                &mut tension_modes,
                &mut idle,
                &mut pushed,
                &mut joint_errors,
                &mut coupling_refusals,
                &mut shared,
                &mut dead_point,
                &mut closure,
                &mut None,
                &mut Vec::new(),
                &mut Vec::new(),
                true,
                &[],
                &[],
            );
        }
        let EffortSplit { lo, hi, bm, mut effort, .. } = self.split_efforts(&ctx, &f);
        for r in self.read_own(t, &reactions, &f, &bm, (&lo, &hi)) {
            effort[r.a] = r.effort;
        }
        Some(ProbeValues { effort, lo, hi, reactions })
    }

    fn fresh(&self, t: f64, rest: &[bool]) -> Arc<Moment> {
        Arc::new(self.banded(self.compute(t, rest)))
    }

    /// `m` with how far what is not known of its bodies' roundness moves it.
    fn banded(&self, mut m: Moment) -> Moment {
        let ctx = Ctx::new(m.t, self.params.clone());
        let (coupled, through) = match self.balances.is_empty() {
            true => (vec![0.0; self.coords.len()], Vec::new()),
            false => {
                let reach = self.spread(&m, &self.departures(&[], &ctx, &ctx));
                let passing = m.may_pass(&reach);
                m.lossless.extend(passing);
                (reach.f, reach.r)
            }
        };
        let unknown: Vec<f64> = self.unknown_moves(&ctx).iter().zip(&coupled).map(|(x, y)| x + y).collect();
        if unknown.iter().any(|b| *b != 0.0) && m.pm.iter().all(|p| p.len() == unknown.len()) {
            m.set_coordinate_band(m.bound_f.iter().zip(&unknown).map(|(x, y)| x + y).collect());
        }
        self.shake_joints(&mut m, |r| self.unknown_shakes(r, &ctx, &ctx), &through);
        m
    }

    fn compute(&self, t: f64, rest: &[bool]) -> Moment {
        self.compute_in(t, self.ctx(t), rest)
    }

    fn withhold_installation(&self, mut m: Moment) -> Moment {
        // Keep the balance arithmetic local to the solve. Even a reader of the raw
        // moment must not see a load or margin for a train missing its installation.
        if m.unsolved.is_none() && self.couplings.iter().any(|c| c.pretension.is_none()) {
            for (a, effort) in m.effort.iter_mut().enumerate() {
                if self.missing_effort_pretension(a).is_some() {
                    *effort = f64::NAN;
                }
            }
            for k in 0..self.coords.len() {
                if self.missing_pretension(&[k]).is_some() {
                    m.f[k] = f64::NAN;
                    m.unpowered[k] = None;
                }
            }
            for (r, w) in m.reactions.iter_mut().enumerate() {
                if self.missing_reaction_pretension(r).is_some() {
                    w.force = [f64::NAN; 3];
                    w.moment = [f64::NAN; 3];
                }
            }
            for (ci, c) in self.couplings.iter().enumerate() {
                if !m.tensions.is_empty() && self.missing_line_pretension(ci).is_some() {
                    m.tensions[c.line_range()].fill(f64::NAN);
                }
            }
        }
        m
    }

    pub(super) fn compute_in(&self, t: f64, ctx: Result<Ctx, String>, rest: &[bool]) -> Moment {
        self.compute_moved(t, ctx, rest, None)
    }

    /// The moment, the mass source `moved` (as `mass_sources` numbers them) alone that share of the way to the far side
    /// of its bounds: what it asks of the coordinates through the couplings' losses, which the change in a body's own
    /// need does not say. A moment with no bounds has no far side: it is moved that share of its own size (of 1,
    /// where it is less), a change that says what it reaches and not by how much.
    pub(super) fn compute_moved(&self, t: f64, ctx: Result<Ctx, String>, rest: &[bool], moved: Option<(usize, f64)>) -> Moment {
        let (mut m, rounded, mass_f) = self.compute_raw(t, ctx, rest, moved, &[], &[]);
        self.own_joints(&mut m, (&rounded, &mass_f));
        m
    }

    /// The moment with its couplings' friction as its coordinates creep by `creep` past their own rates: what stands still has
    /// a way to be moved, and nothing else in it moves otherwise. Of the losses of the wheels `in_bearing`, those shares are in their
    /// own bearings.
    pub(super) fn compute_creeping(&self, t: f64, creep: &[f64], in_bearing: &[InBearing]) -> Moment {
        let (mut m, rounded, mass_f) = self.compute_raw(t, self.ctx(t), &vec![false; self.groups.len()], None, creep, in_bearing);
        self.own_joints(&mut m, (&rounded, &mass_f));
        m
    }

    /// `m`, creeping by `creep`, with the losses that may as well be in their wheels' own bearings as on the arm they turn past
    /// (`Friction::open`) in those bearings. Where lines hold an arm no motor does, one such loss moves the pull another is a share
    /// of, or turns the power round in a line whose loss is then open too: those are found every way they may fall together. The
    /// rest add.
    pub(super) fn in_bearings(&self, m: &Moment, creep: &[f64]) -> InBearings {
        type Hub = (usize, usize);
        let open = |x: &Moment| x.frictions.iter().filter_map(|fr| fr.open).collect::<BTreeSet<Hub>>();
        let whole = |hubs: &[Hub]| hubs.iter().map(|&hub| (hub, 1.0)).collect::<Vec<InBearing>>();
        let there = |hubs: &[Hub]| self.banded(self.compute_creeping(m.t, creep, &whole(hubs)));
        let hubs = open(m);
        let mut lots: Vec<Lot> = Vec::new();
        for &hub in &hubs {
            let x = there(&[hub]);
            let pulled = (0..m.tensions.len()).filter(|&l| !x.tensions.get(l).is_some_and(|a| (a - m.tensions[l]).abs() <= m.tension_noise[l])).collect();
            let own = m.frictions.iter().filter(|fr| fr.open == Some(hub)).flat_map(|fr| &fr.all).flat_map(|&(c, _)| self.couplings[c].line_range()).collect();
            let mut lot = Lot { hubs: open(&x).difference(&hubs).copied().chain([hub]).collect(), pulled, own, turns: Vec::new(), ways: vec![x], found: true };
            for with in lots.extract_if(.., |x| x.meets(&lot)).collect::<Vec<_>>() {
                lot.hubs.extend(with.hubs);
                lot.pulled.extend(with.pulled);
                lot.own.extend(with.own);
                lot.ways.extend(with.ways);
            }
            lots.push(lot);
        }
        for lot in lots.iter_mut().filter(|lot| lot.hubs.len() > 1) {
            loop {
                lot.found = lot.hubs.len() <= MOST_TOGETHER && !ink_kernel::stop::reached();
                if !lot.found {
                    break;
                }
                let some = |way: usize| lot.hubs.iter().enumerate().filter(|(i, _)| way >> i & 1 == 1).map(|(_, hub)| *hub).collect::<Vec<_>>();
                lot.ways = (1..1 << lot.hubs.len()).map(|way| there(&some(way))).collect();
                let before = lot.hubs.len();
                lot.hubs.extend(lot.ways.iter().flat_map(open).filter(|hub| !hubs.contains(hub)));
                if lot.hubs.len() == before {
                    break;
                }
            }
        }
        'lots: for lot in lots.iter_mut().filter(|lot| lot.found) {
            let hubs: Vec<Hub> = lot.hubs.iter().copied().collect();
            let mut first: Option<BTreeSet<usize>> = None;
            let of = |way: usize| if way == 0 { m } else { &lot.ways[way - 1] };
            for (way, i) in (0..1usize << hubs.len()).flat_map(|way| (0..hubs.len()).map(move |i| (way, i))).filter(|(way, i)| way >> i & 1 == 0) {
                if ink_kernel::stop::reached() {
                    lot.found = false;
                    continue 'lots;
                }
                let mut with = whole(&(0..hubs.len()).filter(|j| way >> j & 1 == 1).map(|j| hubs[j]).collect::<Vec<_>>());
                with.push((hubs[i], 0.0));
                let mut at = |share: f64| {
                    with.last_mut().expect("pushed").1 = share;
                    self.compute_creeping(m.t, creep, &with)
                };
                let (mut from, end) = ((0.0, Cow::Borrowed(of(way))), of(way | 1 << i));
                let mut turned = 0;
                while from.1.power_ways() != end.power_ways() {
                    turned += 1;
                    if turned > MOST_TOGETHER {
                        lot.found = false;
                        break;
                    }
                    let (there, past) = turn(&mut at, (from.0, &from.1), (1.0, end));
                    lot.turns.push(self.banded(there));
                    // Where power turns round in two couplings apart, some mix of the losses may turn both at once, and what is
                    // read may be least or most there, which no one loss moving alone finds.
                    let turns = self.turned(&from.1, &past.1);
                    if hubs.len() > 1 && *first.get_or_insert_with(|| turns.clone()) != turns {
                        lot.found = false;
                        continue 'lots;
                    }
                    from = (past.0, Cow::Owned(past.1));
                }
            }
        }
        InBearings(lots)
    }

    /// The couplings that power passes another way in `b` than in `a`.
    fn turned(&self, a: &Moment, b: &Moment) -> BTreeSet<usize> {
        let ((lost, pulls), (lost_b, pulls_b)) = (a.power_ways(), b.power_ways());
        let lines = (0..pulls.len()).filter(|&l| pulls.get(l) != pulls_b.get(l));
        let of = |l: usize| self.couplings.iter().position(|c| c.line_range().contains(&l));
        lost.symmetric_difference(&lost_b).flatten().map(|on| on.0).chain(lines.filter_map(of)).collect()
    }

    /// The moment at `t`, and `in_bearings` of it.
    pub(super) fn bearings(&self, t: f64) -> (Arc<Moment>, Arc<InBearings>) {
        let m = self.at(t);
        if let Some(there) = m.bearings.get() {
            return (m.clone(), there.clone());
        }
        let there = Arc::new(self.in_bearings(&m, &[]));
        // One the call's limit cut short is for that call alone.
        if !ink_kernel::stop::reached() {
            let _ = m.bearings.set(there.clone());
        }
        (m, there)
    }

    /// How far those move reaction `r`, force and moment: each way they may fall, by the sum of some of these.
    pub(crate) fn bearing_moves(&self, r: usize, t: f64) -> Vec<(V3, V3)> {
        let (m, there) = self.bearings(t);
        let by = |x: &Moment| (sub(x.reactions[r].force, m.reactions[r].force), sub(x.reactions[r].moment, m.reactions[r].moment));
        there.0.iter().flat_map(|lot| lot.apart(by)).filter(|d| *d != ([0.0; 3], [0.0; 3])).collect()
    }

    /// Signed errors at a single moment. Project each solved placement into the requested frame or lines
    /// before taking the range: losses in one lot are alternatives, only independent lots add.
    pub(crate) fn bearing_errors(&self, t: f64, read: impl Fn(&Moment) -> Option<(Vec<f64>, Vec<f64>)>) -> Option<Vec<I>> {
        use ink_core::interval::{add_dir, add_o, hull};
        let (m, there) = self.bearings(t);
        let (here, widths) = read(&m)?;
        let zero = I::point(0.0);
        let mut errors: Vec<_> = widths.iter().map(|&w| I::new(-w, w)).collect();
        for lot in &there.0 {
            let mut span = vec![zero; here.len()];
            for way in lot.ways.iter().chain(&lot.turns) {
                let Some((values, bands)) = read(way) else { return Some(vec![I::ENTIRE; here.len()]) };
                for i in 0..here.len() {
                    let by = sub_o(I::point(values[i]), I::point(here[i]));
                    // As for effort, the reading's own band is already in errors.
                    let extra = add_dir(bands[i], -widths[i], true).max(0.0);
                    let shift = if by.is_finite() && (lot.found || by == zero) { add_o(by, I::new(-extra, extra)) } else { I::ENTIRE };
                    span[i] = hull(span[i], shift);
                }
            }
            errors.iter_mut().zip(span).for_each(|(e, by)| *e = add_o(*e, by));
        }
        errors.iter().any(|x| *x != zero).then_some(errors)
    }

    /// Each coordinate's need shared among all the motors reading it, with how far its couplings round it and its bodies'
    /// measures may move it.
    pub(super) fn compute_raw(
        &self,
        t: f64,
        ctx: Result<Ctx, String>,
        rest: &[bool],
        moved: Option<(usize, f64)>,
        creep: &[f64],
        in_bearing: &[InBearing],
    ) -> (Moment, Vec<f64>, Vec<f64>) {
        let nq = self.coords.len();
        let nr = self.springs.as_ref().map_or(0, |s| s.joints.len());
        let ctx = match ctx {
            Ok(ctx) => ctx,
            Err(why) => return (self.unsolved_moment(t, why), vec![0.0; nq], vec![0.0; nq]),
        };
        let gv = self.gravity.map(|x| 1000.0 * x);
        let n = nq + nr;
        let frames = self.spring_frames(&ctx);
        let mut carried = vec![0.0; nr];
        let mut f = vec![0.0; n];
        // |J| |F|: a dot product of orthogonal vectors rounds to 1e-16 of that, not 0.
        let mut scale = vec![0.0; n];
        let mut gm = vec![vec![0.0; n]; n];
        let mut heft = vec![0.0; n];
        let mut reactions: Vec<Wrench> =
            self.reactions.iter().map(|r| Wrench { force: [0.0; 3], moment: [0.0; 3], frame: std::array::from_fn(|k| r.frame[k].at(&ctx)), noise: (0.0, 0.0) }).collect();
        let mut sums = Sums { f: &mut f, scale: &mut scale, gm: &mut gm, heft: Some(&mut heft), wr: &mut reactions, gv };
        let mut apart = Apart { f: vec![0.0; nq], size: vec![0.0; nq], scale: vec![0.0; nq] };
        let mut mass_f = vec![0.0; nq];
        let mut mass_apart = vec![0.0; nq];
        let mut changes: Vec<Vec<moves::Push>> = Vec::new();
        let mut line_wrenches = Vec::new();
        let (mut base_f, mut moved_f) = (vec![0.0; n], vec![0.0; n]);
        let static_bodies = (moved.is_none() && use_static_bodies()).then(|| self.static_bodies_table());
        let (swings, mut give) = (self.swings(&ctx, &frames), Give::none(if nr > 0 { n } else { 0 }, nr));
        let mut source = 0;
        for (bi, b) in self.bodies.iter().enumerate() {
            if let Some(sb) = static_bodies.and_then(|t| t[bi].as_ref()) {
                sb.add_to(&b.of, sums.wr);
                if !sb.measure_changes.is_empty() {
                    changes.extend(sb.measure_changes.iter().cloned());
                }
                continue;
            }
            let round = |mass: f64, c: V3, inertia: &M3| match b.spin {
                Some((g, axis)) if rest[g] => about_axis(mass, c, inertia, axis),
                _ => (c, *inertia),
            };
            let (c, inertia) = round(b.mass, b.center, &b.inertia);
            let Placed { r, p: pp, dq, dr, dt2 } = self.placed(b, &ctx, &frames);
            for &i in &b.released {
                carried[i] += b.mass;
            }
            let posed = Posed::new(&r, &dr, &pp, &dt2, &dq);
            let own = if moved.is_some() { b.moved() } else { Vec::new() };
            let far = moved.and_then(|(j, by)| Some((own.get(j.checked_sub(source)?)?, by))).map(|(&(mass, center, inertia), by)| {
                // The far side itself, to the bit, where it is the whole way.
                let part = |here: f64, far: f64| {
                    if !far.is_finite() {
                        here + by * here.abs().max(1.0)
                    } else if by == 1.0 {
                        far
                    } else {
                        here + by * (far - here)
                    }
                };
                let mass = part(b.mass, mass);
                let center = std::array::from_fn(|k| part(b.center[k], center[k]));
                let inertia = std::array::from_fn(|i| std::array::from_fn(|j| part(b.inertia[i][j], inertia[i][j])));
                let (c, inertia) = round(mass, center, &inertia);
                (mass, c, inertia)
            });
            source += own.len();
            let (mass, about, turning) = far.unwrap_or((b.mass, c, inertia));
            sums.adding(b.apart.then_some(&mut apart), |sums| sums.rigid(&posed, mass, about, &turning, &b.of));
            if !b.released.is_empty() {
                posed.give(b.at.dp.each_ref().map(|n| n.at(&ctx)), gv, mass, about, &turning, &b.released, &swings, &mut give);
            }
            if !b.measure.is_empty() {
                let mut along: Vec<usize> = dq.iter().map(|d| d.0).filter(|&k| k < nq).collect();
                along.sort_unstable();
                along.dedup();
                base_f.fill(0.0);
                let base = posed.alone(b.mass, c, &inertia, gv, &mut base_f);
                // Still: every measure moving the inertia alone gives the same numbers, so the first stands for all.
                let still = posed.still() && inertia_turns(&inertia);
                let mut inertia_alone = false;
                for (dm, dc, di) in &b.measure {
                    if !dm.is_finite() || !dc.iter().chain(di.iter().flatten()).all(|x| x.is_finite()) {
                        for &(k, _) in dq.iter().filter(|(k, _)| *k < nq) {
                            mass_f[k] = f64::INFINITY;
                            if b.apart {
                                mass_apart[k] = f64::INFINITY;
                            }
                        }
                        changes.push(b.of.iter().map(|&r| (r, [f64::INFINITY; 3], [f64::INFINITY; 3], None)).collect());
                        continue;
                    }
                    let (c, inertia) =
                        round(b.mass + dm, std::array::from_fn(|k| b.center[k] + dc[k]), &std::array::from_fn(|i| std::array::from_fn(|j| b.inertia[i][j] + di[i][j])));
                    if still && *dm == 0.0 && *dc == [0.0; 3] && inertia_turns(&inertia) {
                        if inertia_alone {
                            continue;
                        }
                        inertia_alone = true;
                    }
                    moved_f.fill(0.0);
                    let (force, moment) = posed.alone(b.mass + dm, c, &inertia, gv, &mut moved_f);
                    for &k in &along {
                        let d = mag(sub_o(I::point(moved_f[k]), I::point(base_f[k])));
                        mass_f[k] = add_up(mass_f[k], d);
                        if b.apart {
                            mass_apart[k] = add_up(mass_apart[k], d);
                        }
                    }
                    let gap = |a: V3, b: V3| -> V3 { std::array::from_fn(|k| a[k] - b[k]) };
                    changes.push(b.of.iter().map(|&r| (r, gap(force, base.0), gap(moment, base.1), None)).collect());
                }
            }
        }
        self.sum_loads(&ctx, &frames, nq, &mut sums, &mut apart);
        for l in self.loads.iter().filter(|l| !l.leans.is_empty()) {
            let (x, wrench, rows) = self.load_partials(&ctx, &frames, nq, l);
            super::springs::lean(x, wrench, &rows, &l.leans, &swings, &mut give);
        }
        for s in &self.strips {
            let far = moved.filter(|m| s.err != 0.0 && m.0 == source).map_or(0.0, |m| m.1);
            source += usize::from(s.err != 0.0);
            let strip_mass = if far == 0.0 { s.mass } else { s.mass + far * known_err(s) };
            if s.err != 0.0 {
                let mut af = vec![0.0; n];
                let mut awr: Vec<Wrench> = self.reactions.iter().map(|_| Wrench { force: [0.0; 3], moment: [0.0; 3], frame: [0.0; 12], noise: (0.0, 0.0) }).collect();
                sums.adding(s.apart.then_some(&mut apart), |sums| self.carry(s, &ctx, strip_mass, sums, Some((&mut af, &mut awr))));
                let err = known_err(s);
                for (k, y) in af[..nq].iter().enumerate() {
                    let d = by(err, *y).abs();
                    mass_f[k] = add_up(mass_f[k], d);
                    if s.apart {
                        mass_apart[k] = add_up(mass_apart[k], d);
                    }
                }
                changes.push(
                    awr.iter()
                        .enumerate()
                        .filter(|(_, w)| w.force != [0.0; 3] || w.moment != [0.0; 3])
                        .map(|(r, w)| (r, w.force.map(|x| by(err, x)), w.moment.map(|x| by(err, x)), None))
                        .collect(),
                );
            } else {
                sums.adding(s.apart.then_some(&mut apart), |sums| self.carry(s, &ctx, strip_mass, sums, None));
            }
        }
        let fr = f.split_off(nq);
        let noise_r: Vec<f64> = scale.split_off(nq).iter().map(|s| ROUNDING * s).collect();
        let springs = self.springs.as_ref().map(|_| Arc::new(self.springs_at(&ctx, &frames, carried, give)));
        let f_ideal = f.clone();
        let mut frictions = Vec::new();
        let (mut tension_noise, mut tension_scale) = (Vec::new(), Vec::new());
        let mut mass_t = Vec::new();
        let mut rounded = vec![0.0; nq];
        let (mut reach, mut unmoved, mut tension_modes, mut idle, mut pushed, mut joint_errors) = Default::default();
        let (mut rounding_reach, mut closure) = Default::default();
        let mut coupling_refusals: Vec<Option<String>> = Vec::new();
        let mut shared = Vec::new();
        let mut dead_point: Option<String> = None;
        let (mut invalid_motion, mut unplaced, mut unsplit) = (None, Vec::new(), Vec::new());
        let (tensions, coupling, mut lossless, sites) = self.couple(
            &ctx,
            &mut reactions,
            &mut f,
            &mut scale,
            &mut rounded,
            &mut mass_f,
            &mut frictions,
            &mut tension_noise,
            &mut tension_scale,
            &mut changes,
            &mut line_wrenches,
            &mut mass_t,
            &mut reach,
            &mut rounding_reach,
            &mut unmoved,
            &mut tension_modes,
            &mut idle,
            &mut pushed,
            &mut joint_errors,
            &mut coupling_refusals,
            &mut shared,
            &mut dead_point,
            &mut closure,
            &mut invalid_motion,
            &mut unplaced,
            &mut unsplit,
            false,
            creep,
            in_bearing,
        );
        let coupling = coupling.or_else(|| {
            let off = self.belts_off(&ctx);
            if off.is_some() {
                shared.clear();
                invalid_motion = off.clone();
            }
            off
        });
        for c in self.idle_apart(&idle, &[&apart.size, &apart.scale, &mass_apart]) {
            if !lossless.contains(&c) {
                lossless.push(c);
            }
        }
        let na = self.actuators.len();
        let at = |n: &Num| n.at(&ctx);
        let EffortSplit { lo, hi, bm, pm, effort } = self.split_efforts(&ctx, &f);
        let noise_f: Vec<f64> = scale.iter().map(|s| mul_up(ROUNDING, *s)).collect();
        let carried = |a: usize, k: usize, by: f64| times_up(pm[a][k].abs(), by);
        let noise: Vec<f64> = (0..na).map(|a| (0..nq).fold(0.0, |s, k| add_up(s, carried(a, k, add_up(noise_f[k], rounded[k]))))).collect();
        // A simulated coordinate's residual is read to its own sums' rounding (drives cancelling along k).
        let own: Vec<f64> = (0..na).map(|a| (0..nq).fold(0.0, |s, k| add_up(s, carried(a, k, noise_f[k])))).collect();
        let unpowered = (0..nq)
            .map(|k| {
                let (supplied, rounding) = (0..na)
                    .filter(|&a| bm[a][k] != 0.0)
                    .map(|a| (bm[a][k] * effort[a], bm[a][k].abs() * (own[a] + ROUNDING * effort[a].abs())))
                    .fold((0.0, noise_f[k]), |(s, n), (x, e)| (s + x, n + e));
                let r = f[k] - supplied;
                (self.needs_drive(k) && !(r.abs() <= rounding)).then_some(r)
            })
            .collect();
        let uncovered = (0..nq)
            .map(|k| (0..nq).map(|l| (f64::from(u8::from(k == l)) - (0..na).filter(|&a| bm[a][k] != 0.0).map(|a| bm[a][k] * pm[a][l]).sum::<f64>()).abs()).collect())
            .collect();
        // Reflected inertia: B^+ = (B^T B)^+ B^T.
        let unit_shares = effort_split(&bm, &vec![1.0; na], &vec![0.0; na], nq).0;
        let reflected = (0..na).map(|a| (0..nq).map(|k| (0..nq).map(|l| pm[a][k] * gm[k][l] * unit_shares[a][l]).sum::<f64>()).sum()).collect();
        let worst: Vec<f64> = (0..na)
            .map(|a| {
                let act = &self.actuators[a];
                let moving = |s: &super::Site| act.coupled.iter().any(|&k| s.weights[k] != 0.0);
                sub_o(I::point(compound_sites(&sites, moving)), I::point(1.0)).hi
            })
            .collect();
        let loss_bound = (0..na).map(|a| worst[a] * pm[a].iter().zip(&apart.f).map(|(p, f)| (p * f).abs()).sum::<f64>()).collect();
        let mut mass_w = moves::Writing::new(self.reactions.len());
        mass_w.lines(line_wrenches);
        for ch in &changes {
            mass_w.change(ch);
        }
        let pushing = |c: usize| pushed.contains(&self.trains[c]);
        for r in 0..self.reactions.len() {
            if (0..self.couplings.len()).any(|c| pushing(c) && self.reaches(c, r)) {
                mass_w.only(r, ([f64::INFINITY; 3], [f64::INFINITY; 3]));
            }
        }
        let refused = |a: usize| {
            self.couplings
                .iter()
                .enumerate()
                .any(|(c, k)| pushing(c) && k.moves(&self.actuators[a].coupled) && k.efficiency.as_ref().is_none_or(|(e, b)| e.at(&ctx) != 1.0 || b.at(&ctx) != 1.0))
        };
        let mass = (0..na)
            .map(|a| match self.is_simulated_actuator(a, &bm) {
                true => 0.0,
                false if refused(a) => f64::INFINITY,
                false => {
                    let direct = (0..nq).fold(0.0, |s, k| add_up(s, times_up(pm[a][k].abs(), mass_f[k])));
                    let apart = times_up(worst[a], (0..nq).fold(0.0, |s, k| add_up(s, times_up(pm[a][k].abs(), mass_apart[k]))));
                    add_up(direct, apart)
                }
            })
            .collect();
        let m = self.withhold_installation(Moment {
            t,
            q: self.coords.iter().map(|c| [at(&c.q), at(&c.dq), at(&c.ddq)]).collect(),
            f,
            unpowered,
            rate: self.actuators.iter().map(|a| at(&a.rate)).collect(),
            lo,
            hi,
            effort,
            reflected,
            noise_f,
            noise,
            pm,
            joints: vec![Vec::new(); na],
            bound_f: vec![0.0; nq],
            bound: vec![0.0; na],
            mass,
            mass_w: mass_w.done(),
            mass_t,
            loss_bound,
            uncovered,
            bound_u: vec![0.0; nq],
            reactions: reactions.into_iter().map(|w| Wrench { noise: (times_up(ROUNDING, w.noise.0), times_up(ROUNDING, w.noise.1)), ..w }).collect(),
            tensions,
            tension_noise,
            tension_scale,
            reach,
            rounding_reach,
            fixed: unmoved,
            tension_modes,
            invalid_motion,
            frictions,
            coupling,
            coupling_refusals,
            shared,
            joint_errors,
            dead_point,
            closure,
            unplaced,
            unsplit,
            lossless,
            idle,
            f_ideal,
            apart: apart.f,
            worst,
            bm,
            bearings: Default::default(),
            sites,
            command: self.actuators.iter().map(|a| a.command.as_ref().map(at)).collect(),
            gm,
            heft,
            fr,
            noise_r,
            springs,
            unsolved: None,
        });
        (m, rounded, mass_f)
    }
}
