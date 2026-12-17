mod choose;
mod refine;

use super::{Model, Moment, Num, ROUNDING, V3};
use crate::steps::{MAX_STEPS, START_STEPS};
use ink_core::eval::{Ctx, span_mid};
use ink_core::graph::{NodeId, Var};
use ink_core::interval::I;
use ink_core::tape::Tape;
use ink_lang::{Doc, Steps};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(super) struct Tracked {
    pub(super) curvature: Vec<Tape>,
    pub(super) values: Vec<Num>,
    pub(super) rates: Vec<Num>,
    pub(super) unit: Option<f64>,
    pub(super) group: Option<usize>,
    pub(super) serves: Vec<usize>,
}

impl Tracked {
    /// Taylor bound on f'' about the step's centre. Every order's rate must be finite:
    /// differentiating either side of a jump can give zero.
    ///
    /// `kept` holds each order's coefficient and rate over the step once found (one pair a derivative): they turn on the
    /// step alone, and the step's own bound (`fits`) on what else the round reads.
    pub(super) fn curvature_fits(&self, step: (f64, f64), params: &[f64], kept: &[Taylor], parent_next: Option<&[Option<f64>]>, fits: impl Fn(f64) -> bool) -> bool {
        use ink_core::interval::{add_up, mag, mul_up};
        if self.curvature.is_empty() {
            return false;
        }
        let t = span_mid(step);
        let centre = Ctx { t_span: Some((t, t)), ..Ctx::new(t, params.to_vec()) };
        let radius = (t - step.0).max(step.1 - t).next_up();
        let origin = [I::point(0.0); 3];
        // Fast pass using sound parent-step rate bounds: for `step ⊆ parent`, every finite parent rate
        // bound is a valid upper bound on `step` (and proves continuity on `step`). If any order fits
        // with the parent bound, the tighter child bound is guaranteed to fit too with zero rate calls.
        // Also records `p_prefix` (length of leading prefix proven continuous by `parent_next`) along with
        // `(sum[k], factor_next[k], est[k])` so we can evaluate orders in `0..p_prefix` in tightest-first order.
        let n_ord = self.curvature.len();
        let mut p_prefix = 0usize;
        let mut sums = [0.0f64; 8];
        let mut factors_next = [0.0f64; 8];
        let mut p_est = [f64::INFINITY; 8];
        if let Some(p_next) = parent_next {
            let (mut sum, mut factor) = (0.0, 1.0);
            for (k, derivative) in self.curvature.iter().enumerate() {
                let coefficient = *kept[k].0.get_or_init(|| mag(ink_core::eval::eval_interval(derivative, &centre, origin, None)));
                sum = add_up(sum, mul_up(factor, coefficient));
                if !fits(sum) {
                    return false;
                }
                let Some(next) = p_next[k] else { break };
                factor = mul_up(factor, (radius / (k + 1) as f64).next_up());
                let est = add_up(sum, mul_up(factor, next));
                if fits(est) {
                    return true;
                }
                if k < 8 {
                    sums[k] = sum;
                    factors_next[k] = factor;
                    p_est[k] = est;
                    p_prefix = k + 1;
                }
            }
        }
        let over = Ctx { t_span: Some(step), ..centre.clone() };
        // For orders `0..p_prefix`, `fits(sums[k])` is already verified and continuity (`rate_in` is `Some`)
        // is already certified by `parent ⊇ step`. Check already-cached orders first, then tightest parent
        // estimate first: if a high order fits, we skip computing rates for all lower orders.
        if p_prefix > 0 {
            let mut idx = [0usize; 8];
            for (j, slot) in idx.iter_mut().take(p_prefix).enumerate() {
                *slot = j;
            }
            idx[..p_prefix].sort_by(|&a, &b| kept[a].1.get().is_none().cmp(&kept[b].1.get().is_none()).then_with(|| p_est[a].total_cmp(&p_est[b])));
            for &k in &idx[..p_prefix] {
                let Some(next) = *kept[k].1.get_or_init(|| crate::steps::rate_in(&self.curvature[k], &over, origin)) else {
                    return false;
                };
                if fits(add_up(sums[k], mul_up(factors_next[k], next))) {
                    return true;
                }
            }
            if p_prefix == n_ord {
                return false;
            }
        }
        let (mut sum, mut factor) = if p_prefix > 0 { (sums[p_prefix - 1], factors_next[p_prefix - 1]) } else { (0.0, 1.0) };
        for (k, derivative) in self.curvature.iter().enumerate().skip(p_prefix) {
            let coefficient = *kept[k].0.get_or_init(|| mag(ink_core::eval::eval_interval(derivative, &centre, origin, None)));
            sum = add_up(sum, mul_up(factor, coefficient));
            if !fits(sum) {
                return false;
            }
            let Some(next) = *kept[k].1.get_or_init(|| crate::steps::rate_in(derivative, &over, origin)) else {
                return false;
            };
            factor = mul_up(factor, (radius / (k + 1) as f64).next_up());
            if fits(add_up(sum, mul_up(factor, next))) {
                return true;
            }
        }
        false
    }
}

/// A Taylor bound's order over one step: its coefficient at the step's centre and its rate over the step, each once found.
pub(super) type Taylor = (std::sync::OnceLock<f64>, std::sync::OnceLock<Option<f64>>);

pub struct Serve<'a> {
    pub reaction: usize,
    pub claim: usize,
    pub frame: Option<&'a (dyn Fn(f64) -> [f64; 12] + Sync)>,
}

impl Serve<'_> {
    pub(super) fn wrench(&self, m: &Moment) -> (V3, V3) {
        let w = &m.reactions[self.reaction];
        match self.frame {
            Some(frame) => w.in_frame(&frame(m.t)),
            None => w.local(),
        }
    }
}

pub(super) struct Chosen {
    pub(super) steps: Steps,
    pub(super) rest: Vec<bool>,
    pub(super) bounds: Vec<Vec<f64>>,
}

impl Chosen {
    /// Where `over` reads the steps: the span's ends and each step's middle.
    fn read_at(&self, (a, b): (f64, f64)) -> impl Iterator<Item = (u64, &[bool])> {
        let middles = self.steps.ends.windows(2).map(|w| span_mid((w[0], w[1])));
        [a, b].into_iter().chain(middles).map(|t| (t.to_bits(), self.rest.as_slice()))
    }

    fn step_at(&self, t: f64) -> (usize, (f64, f64)) {
        let ends = &self.steps.ends;
        let j = ends.partition_point(|&e| e <= t).clamp(1, ends.len() - 1) - 1;
        (j, (ends[j], ends[j + 1]))
    }
}

pub const STEPS: &str = "measured at the span's two ends and at the middle of each step, each moment an actuator's limit may jump (a select \
    or floor on t) isolated by bisection to the resolution of t in a step of its own, so jumps apart in t are found apart; a step a limit may \
    jump in whose range over it, by intervals, can cross the effort is loose; steps split until, inside each, no coordinate's speed or \
    acceleration, no moving body's rotation, translation's acceleration or partial velocity, no carried body's shift's speed or acceleration, and no \
    load's force or torque, can stray from its value at the middle by more than 1% (of its peak; of a turn, of a radian's sine): max|f''| h^2 / 8 from \
    bounds of their rates over the step, the bodies spinning with one link read with the spin at rest where they are round about its axis, or where \
    their departure from round (their mass off the axis, their inertia not round about it), bounded over each step with the spin's and its frame's \
    rates, can move no effort by more than 1% of its peak, or, their spin past the steps' budget, no actuator's effort past its claim's margin: read \
    round, each effort then within that bound of the real one at any angle; then until each effort lies within 4% of its peak of the line through \
    its neighbours; and a step of its own where an actuator's effort, or its margin to a limit, turns back near its extreme between the moments \
    measured (by bisection on the sign of its rate); a directly ranged rating that can still cross the measured effort inside its step leaves it loose: an estimate between steps";

pub const REACTION_STEPS: &str = "for this claim on a reaction, besides: what only the reaction carries (a part t moves) tracked so too, and each of its \
    components in the claim's frame within 4% of its peak of the line through its neighbours, and what is not known of a spinning body it \
    carries moving it by no more than that over a step, with a step at each located component extreme";

pub(super) const SHARE: f64 = 0.01;

pub const OFF_LINE: f64 = 4.0 * SHARE;

#[derive(Default)]
pub(super) struct Tracker {
    seen: HashMap<(Vec<NodeId>, Option<usize>, Vec<usize>), usize>,
    out: Vec<Tracked>,
    partials: Vec<[Vec<(NodeId, Option<usize>)>; 2]>,
}

impl Tracker {
    pub(super) fn add(&mut self, d: &mut Doc, values: &[NodeId], unit: Option<f64>, group: Option<usize>, serves: &[usize]) {
        if unit.is_none() && values.len() > 1 {
            for n in values {
                self.track(d, std::slice::from_ref(n), None, group, serves);
            }
        } else {
            self.track(d, values, unit, group, serves);
        }
    }

    fn track(&mut self, d: &mut Doc, values: &[NodeId], unit: Option<f64>, group: Option<usize>, serves: &[usize]) -> Option<usize> {
        if !values.iter().any(|&n| d.g.depends_on(n, |x| x == Var::T) || d.solves_read(&[n]).iter().any(|&i| d.solves[i].on_t)) {
            return None;
        }
        let index = self.seen.entry((values.to_vec(), group, serves.to_vec())).or_insert_with(|| {
            let rates: Vec<NodeId> = values.iter().map(|&n| d.derivative(n, Var::T)).collect();
            let values = values.iter().map(|&n| Num::of(&d.g, n)).collect();
            let rates = rates.iter().map(|&n| Num::timed(d, n)).collect();
            self.out.push(Tracked { curvature: Vec::new(), values, rates, unit, group, serves: serves.to_vec() });
            self.out.len() - 1
        });
        Some(*index)
    }

    /// A body's partial velocity along one coordinate, its rotation (frame entries and spin, per unit of the
    /// coordinate) apart from its translation (mm per unit): only entries in one unit are compared.
    pub(super) fn partial(&mut self, d: &mut Doc, [rotation, translation]: [&[NodeId]; 2], group: Option<usize>, serves: &[usize]) {
        let parts = [rotation, translation].map(|part| {
            part.iter()
                .map(|&n| {
                    let index = self.track(d, &[n], None, group, serves).filter(|_| !d.solves_read(&[n]).iter().any(|&i| d.solves[i].on_t));
                    (n, index)
                })
                .collect::<Vec<_>>()
        });
        if parts.iter().flatten().any(|(_, i)| i.is_some()) {
            self.partials.push(parts);
        }
    }

    /// An entry that is zero apart from rounding at any moment read, the one the model is built at and, over
    /// the file's span, the step choice's first moments (its ends and middles), takes derivative tapes for a
    /// Taylor bound: its own peak is then rounding, which no interval bound over a step reaches. Zero apart
    /// from rounding: so by its own enclosure, or at most ROUNDING of the largest entry of its part.
    pub(super) fn finish(mut self, d: &mut Doc, model: &Model, t: f64) -> Vec<Tracked> {
        debug_assert_eq!(model.params.len(), d.params.len(), "tracking requires the compiled document's full parameter table");
        if self.partials.is_empty() {
            return self.out;
        }
        let halves = 2 * START_STEPS;
        let span = d.t_span.into_iter().flat_map(|(a, b)| (0..=halves).map(move |k| if k == halves { b } else { a + (b - a) * (k as f64 / halves as f64) }));
        let points: Vec<Ctx> = std::iter::once(t).chain(span).filter_map(|t| model.ctx(t).ok()).map(|c| Ctx { t_span: Some((c.t, c.t)), ..c }).collect();
        let mut near_zero: std::collections::BTreeMap<usize, NodeId> = Default::default();
        for part in self.partials.iter().flatten() {
            let tapes: Vec<Tape> = part.iter().map(|&(n, _)| Tape::new(&d.g, n)).collect();
            for at in &points {
                let values: Vec<f64> = tapes.iter().map(|tape| ink_core::eval::eval_point(tape, at, [0.0; 3]).abs()).collect();
                let peak = values.iter().copied().fold(0.0, f64::max);
                for ((&(n, index), value), tape) in part.iter().zip(&values).zip(&tapes) {
                    if let Some(i) = index.filter(|i| !near_zero.contains_key(i))
                        && (*value <= ROUNDING * peak || super::rounds_to_zero(tape, at))
                    {
                        near_zero.insert(i, n);
                    }
                }
            }
        }
        for (i, n) in near_zero {
            let q = &mut self.out[i];
            let mut derivative = d.g.derivative(n, Var::T);
            for _ in 0..5 {
                if d.g.reachable(&[derivative]).len() > 8192 {
                    break;
                }
                derivative = d.g.derivative(derivative, Var::T);
                q.curvature.push(Tape::new(&d.g, derivative));
            }
        }
        self.out
    }
}

/// NaN (an infinite bound times a zero weight) is no bound and must stay one, never 0.
pub(super) fn worst(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) }
}

#[cfg(test)]
thread_local! {
    pub(crate) static CHOSEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static PEAK_MOMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static PRUNE_DURING_CHOOSE: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

impl Model {
    pub fn over(&self, span: (f64, f64), t: f64) -> Arc<Moment> {
        let c = self.chosen(span, None, None);
        let m = self.moment(t, &c.rest);
        let (j, step) = c.step_at(t);
        let reach = self.through(&m, &c.rest, step);
        let mut m = m.passing_within(&reach);
        let coupled = reach.f;
        if c.bounds[j].iter().chain(&coupled).all(|b| *b == 0.0) {
            return m;
        }
        Arc::make_mut(&mut m).set_coordinate_band(c.bounds[j].iter().zip(&coupled).map(|(x, y)| x + y).collect());
        m
    }

    pub fn rms(&self, a: usize, span: (f64, f64)) -> Result<(f64, f64), String> {
        let steps = self.steps(span);
        if let Some(&(x, y)) = steps.unchecked.first() {
            return Err(format!("its effort over [{x}, {y}] is not measured (a coordinate's position or speed may jump there: an impulse), so its RMS over the span is not found"));
        }
        let (mut sum, mut time, mut band) = (0.0, 0.0, 0.0f64);
        for w in steps.ends.windows(2) {
            let m = self.over(span, span_mid((w[0], w[1])));
            if let Some(why) = self.refusal(a, &m) {
                return Err(why);
            }
            sum += (w[1] - w[0]) * m.effort[a] * m.effort[a];
            time += w[1] - w[0];
            band = band.max(self.effort_band(a, &m));
        }
        Ok(((sum / time).sqrt(), band))
    }

    pub fn read(&self, t: f64) -> Arc<Moment> {
        match self.span {
            Some(s) if s.0 <= t && t <= s.1 => self.over(s, t),
            _ => self.at(t),
        }
    }

    pub fn steps(&self, span: (f64, f64)) -> Steps {
        self.chosen(span, None, None).steps.clone()
    }

    pub fn steps_eased(&self, span: (f64, f64), a: usize, tol: f64) -> Steps {
        self.chosen(span, None, (tol > 0.0).then_some((a, tol))).steps.clone()
    }

    pub fn steps_for(&self, span: (f64, f64), serve: &Serve) -> Steps {
        self.chosen(span, Some(serve), None).steps.clone()
    }

    pub fn shaken(&self, span: (f64, f64), serve: Option<&Serve>, r: usize, t: f64) -> (Arc<Moment>, Vec<(f64, f64, V3)>) {
        let c = self.chosen(span, serve, None);
        let m = self.moment(t, &c.rest);
        let (_, step) = c.step_at(t);
        let mut shakes = self.spin_shakes(r, &c.rest, &self.step_ctx(step), &Ctx::new(t, self.params.clone()));
        let reach = self.through(&m, &c.rest, step);
        let m = m.passing_within(&reach);
        let (f, mo) = reach.r[r];
        if (f, mo) != (0.0, 0.0) {
            shakes.push((f, mo, std::array::from_fn(|k| m.reactions[r].frame[9 + k])));
        }
        (m, shakes)
    }

    fn spin_shakes(&self, r: usize, rest: &[bool], over: &Ctx, at: &Ctx) -> Vec<(f64, f64, V3)> {
        self.groups
            .iter()
            .enumerate()
            .filter(|&(g, _)| rest[g] && self.carries(r, g))
            .map(|(_, gr)| {
                let (f, mo, _) = gr.shakes(self.departure(gr), over, self.gravity);
                (f, mo, std::array::from_fn(|k| gr.turn.frame[9 + k].at(at)))
            })
            .chain(self.unknown_shakes(r, over, at))
            .collect()
    }

    pub fn tension_band(&self, c: usize, t: f64, span: Option<(f64, f64)>) -> Option<(Vec<f64>, Vec<f64>)> {
        if self.balances.is_empty() {
            return None;
        }
        let (m, reach) = match span {
            Some(span) if span.0 <= t && t <= span.1 => {
                let c = self.chosen(span, None, None);
                let m = self.moment(t, &c.rest);
                let (_, step) = c.step_at(t);
                let reach = self.through(&m, &c.rest, step);
                (m, reach)
            }
            _ => {
                let (m, ctx) = (self.at(t), Ctx::new(t, self.params.clone()));
                let reach = self.spread(&m, &self.departures(&[], &ctx, &ctx));
                (m, reach)
            }
        };
        let lines = self.couplings[c].line_range();
        if self.tension_refusal(&m, c).is_some() {
            return None;
        }
        if self.tension_loss_unknown(&m, c).is_some() {
            let centre: Vec<f64> = lines.map(|l| m.tensions[l]).collect();
            return Some((vec![f64::INFINITY; centre.len()], centre));
        }
        let (centre, widths): (Vec<f64>, Vec<f64>) = lines
            .map(|l| {
                let (x, w) = (*m.tensions.get(l)?, *reach.t.get(l)?);
                Some((x, if m.fixed.get(l) == Some(&true) && x - w < 0.0 { f64::INFINITY } else { w }))
            })
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .unzip();
        widths.iter().any(|w| *w != 0.0).then_some((widths, centre))
    }

    #[cfg(test)]
    pub(crate) fn round_read(&self, t: f64, step: (f64, f64)) -> (Arc<Moment>, Vec<f64>, Vec<f64>, Vec<Vec<(f64, f64, V3)>>) {
        let rest = vec![true; self.groups.len()];
        let m = self.moment(t, &rest);
        let (at, over) = (Ctx::new(t, self.params.clone()), self.step_ctx(step));
        let reach = self.through(&m, &rest, step);
        let m = m.passing_within(&reach);
        let own = self.bounds(&[step], &rest).remove(0);
        let unknown = self.unknown_moves(&over);
        let bound_f: Vec<f64> = (0..self.coords.len()).map(|k| own.iter().map(|d| d[k]).sum::<f64>() + unknown[k] + reach.f[k]).collect();
        let shakes = (0..self.reactions.len())
            .map(|r| {
                let mut out = self.spin_shakes(r, &rest, &over, &at);
                out.push((reach.r[r].0, reach.r[r].1, std::array::from_fn(|k| m.reactions[r].frame[9 + k])));
                out
            })
            .collect();
        let bound = m.pm.iter().map(|p| p.iter().zip(&bound_f).map(|(p, b)| super::times(p.abs(), *b)).sum()).collect();
        (m, bound, reach.t, shakes)
    }

    pub(super) fn step_ctx(&self, s: (f64, f64)) -> Ctx {
        Ctx { t: span_mid(s), t_span: Some(s), ..Ctx::new(0.0, self.params.clone()) }
    }

    pub(super) fn through(&self, m: &Moment, rest: &[bool], step: (f64, f64)) -> super::Reach {
        let deps = match self.balances.is_empty() {
            true => Vec::new(),
            false => self.departures(rest, &self.step_ctx(step), &Ctx::new(m.t, self.params.clone())),
        };
        self.spread(m, &deps)
    }

    #[cfg(test)]
    pub(super) fn note_peak_moments(&self) {
        let n = self.moments.lock().unwrap().len();
        PEAK_MOMENTS.with(|p| p.set(p.get().max(n)));
    }

    /// Drop cached moments for `rest` at `drop_ts` unless another finished choice reads them
    /// or they are cached refusals. Locks `chosen` before `moments`, matching `Model::chosen`.
    pub(super) fn drop_unused_moments(&self, drop_ts: impl IntoIterator<Item = u64>, rest: &[bool]) {
        #[cfg(test)]
        if !PRUNE_DURING_CHOOSE.get() {
            return;
        }
        let mut iter = drop_ts.into_iter().peekable();
        if iter.peek().is_none() {
            return;
        }
        let mut dropped = Vec::new();
        {
            let chosen = self.chosen.lock().unwrap();
            let read: HashSet<u64> =
                chosen.iter().filter(|(_, c)| c.rest.as_slice() == rest).flat_map(|(k, c)| c.read_at((f64::from_bits(k.0), f64::from_bits(k.1))).map(|(t, _)| t)).collect();
            let mut moments = self.moments.lock().unwrap();
            let mut key = (0u64, rest.to_vec());
            for t in iter {
                if read.contains(&t) {
                    continue;
                }
                key.0 = t;
                if moments.get(&key).is_some_and(|m| m.unsolved.is_none())
                    && let Some(m) = moments.remove(&key)
                {
                    dropped.push(m);
                }
            }
        }
        drop(dropped);
    }

    fn chosen(&self, span: (f64, f64), serve: Option<&Serve>, eased: Option<(usize, f64)>) -> Arc<Chosen> {
        let key = (span.0.to_bits(), span.1.to_bits(), serve.map(|s| s.claim), eased.map(|(a, tol)| (a, tol.to_bits())));
        if let Some(c) = self.chosen.lock().unwrap().get(&key) {
            return c.clone();
        }
        let c = Arc::new(self.choose(span, serve, eased));
        #[cfg(test)]
        self.note_peak_moments();
        let mut chosen = self.chosen.lock().unwrap();
        chosen.insert(key, c.clone());
        // The moments every choice's steps are read at stay; those a choice made on its way (superseded
        // split midpoints are already dropped per round; turns may still splice a few steps) are not read
        // again. Cached refusals and moments outside the span being trimmed are left intact.
        let read: HashSet<(u64, &[bool])> = chosen.iter().flat_map(|(k, c)| c.read_at((f64::from_bits(k.0), f64::from_bits(k.1)))).collect();
        self.moments.lock().unwrap().retain(|(t, rest), m| {
            let tf = f64::from_bits(*t);
            m.unsolved.is_some() || tf < span.0 || tf > span.1 || read.contains(&(*t, rest.as_slice()))
        });
        c
    }

    pub(super) fn jumps(&self, fields: &[&Num], span: (f64, f64)) -> Vec<(f64, f64)> {
        let most = MAX_STEPS / 8;
        let mut out = Vec::new();
        for n in fields {
            let mut open = vec![span];
            while let Some(s) = open.pop() {
                if out.len() >= most {
                    return out;
                }
                if self.rate(n, s).is_some() {
                    continue;
                }
                let m = span_mid(s);
                if !(s.0 < m && m < s.1) {
                    out.push(s);
                    continue;
                }
                open.extend([(m, s.1), (s.0, m)]);
            }
        }
        out
    }

    pub(crate) fn rating_gaps(&self, a: usize, span: (f64, f64), steps: &Steps, tol: f64) -> Vec<(f64, f64)> {
        if !(matches!(self.actuators[a].lo, Num::T(_)) || matches!(self.actuators[a].hi, Num::T(_))) {
            return Vec::new();
        }
        let c = self.chosen(span, None, None);
        let unchecked: HashSet<(u64, u64)> = steps.unchecked.iter().map(|&(x, y)| (x.to_bits(), y.to_bits())).collect();
        let loose: HashSet<(u64, u64)> = steps.loose.iter().map(|&(x, y)| (x.to_bits(), y.to_bits())).collect();
        steps
            .ends
            .par_windows(2)
            .filter_map(|w| {
                let s = (w[0], w[1]);
                let key = (s.0.to_bits(), s.1.to_bits());
                if unchecked.contains(&key) || loose.contains(&key) || s.0.next_up() >= s.1 {
                    return None;
                }
                let m = self.moment(span_mid(s), &c.rest);
                (m.eased_margin(a, tol) >= 0.0 && self.rating_dip(a, s, m.effort[a], tol)).then_some(s)
            })
            .collect()
    }

    pub(crate) fn rating_dip(&self, k: usize, step: (f64, f64), effort: f64, tol: f64) -> bool {
        let act = &self.actuators[k];
        if !(matches!(act.lo, Num::T(_)) || matches!(act.hi, Num::T(_))) || !effort.is_finite() {
            return false;
        }
        let ctx = self.step_ctx(step);
        (matches!(act.lo, Num::T(_)) && super::eased(act.lo.over(&ctx), tol).0 > effort) || (matches!(act.hi, Num::T(_)) && super::eased(act.hi.over(&ctx), tol).1 < effort)
    }

    pub(crate) fn limit_undecided(&self, k: usize, s: (f64, f64), effort: f64, tol: f64) -> bool {
        let act = &self.actuators[k];
        let over = self.step_ctx(s);
        let crosses = |n: &Num, below: bool| {
            self.rate(n, s).is_none() && {
                let r = n.over(&over);
                if below { !(super::eased(r, tol).0 <= effort) } else { !(super::eased(r, tol).1 >= effort) }
            }
        };
        crosses(&act.lo, true) || crosses(&act.hi, false)
    }

    pub(super) fn split(&self, steps: &[(f64, f64)], shortest: f64, wants: impl Fn(usize) -> bool) -> (Vec<(f64, f64)>, Vec<u64>, bool) {
        let mut out = Vec::with_capacity(steps.len());
        let mut room = MAX_STEPS.saturating_sub(steps.len());
        let mut superseded = Vec::new();
        let mut split = false;
        for (i, &s) in steps.iter().enumerate() {
            let m = span_mid(s);
            if room > 0 && s.1 - s.0 > shortest && s.0 < m && m < s.1 && wants(i) {
                let (left, right) = ((s.0, m), (m, s.1));
                out.extend([left, right]);
                if span_mid(left) != m && span_mid(right) != m {
                    superseded.push(m.to_bits());
                }
                room -= 1;
                split = true;
            } else {
                out.push(s);
            }
        }
        (out, superseded, split)
    }
}
