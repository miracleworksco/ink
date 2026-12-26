//! What pushes a simulated state from outside it, each as an expression of the moment and the state: a load's force,
//! torque and point, a command within its limits, a written coordinate's acceleration. A simulation's steps read them at
//! a few moments each (`simulate::unread`); here they are read over all the moments between.

use super::{Ctx, I, Model, Num, V3, cross, eval_point};
use ink_core::eval::{Inputs, ParamSpans, eval_interval, eval_interval_rates};
use ink_core::interval::{hull, mag, meet};

pub(crate) struct Forcing<'a> {
    field: Field<'a>,
    /// What a unit of it adds to what drives each coordinate, then each released joint, at the first moment asked of;
    /// a written coordinate's acceleration is one of `Source::Written`, whose share is its inertia's.
    pub(crate) drives: Source,
    /// The most it adds at any of the moments, whichever way it or what it pushes is turned.
    pub(crate) most: Vec<f64>,
}

pub(crate) enum Source {
    Effort(Vec<f64>),
    Written(usize),
}

/// A written coordinate's place, rate or acceleration (its `jet`th rate).
pub(crate) struct Written<'a> {
    pub(crate) jet: usize,
    field: &'a Num,
}

impl Written<'_> {
    pub(crate) fn at(&self, ctx: &Ctx) -> f64 {
        self.field.at(ctx)
    }

    pub(crate) fn over(&self, ctx: &Ctx) -> (I, I) {
        over(self.field, ctx)
    }
}

enum Field<'a> {
    Plain(&'a Num),
    Clamped(&'a Num, &'a Num, &'a Num),
}

/// How far a coordinate may be, over some moments about one, from where its place, rate and acceleration there carry it.
pub(crate) type Strays = [f64; 3];

/// A field's bound and its rate's over some moments (none where it has none).
fn over(n: &Num, ctx: &Ctx) -> (I, I) {
    let origin = [I::point(0.0); 3];
    match n {
        Num::T(t) => {
            let (v, d) = eval_interval_rates(t, ctx, origin, &Inputs { t: true, params: Vec::new() });
            (meet(v, eval_interval(t, ctx, origin, None)), d.first().copied().unwrap_or(I::point(0.0)))
        }
        n => (n.over(ctx), if matches!(n, Num::C(_)) { I::point(0.0) } else { I::ENTIRE }),
    }
}

impl Forcing<'_> {
    pub(crate) fn at(&self, ctx: &Ctx) -> f64 {
        match self.field {
            Field::Plain(n) => n.at(ctx),
            Field::Clamped(c, lo, hi) => c.at(ctx).max(lo.at(ctx)).min(hi.at(ctx)),
        }
    }

    pub(crate) fn over(&self, ctx: &Ctx) -> (I, I) {
        match self.field {
            Field::Plain(n) => over(n, ctx),
            Field::Clamped(c, lo, hi) => {
                let ((c, dc), (lo, dl), (hi, dh)) = (over(c, ctx), over(lo, ctx), over(hi, ctx));
                let v = I { lo: c.lo.max(lo.lo).min(hi.lo), hi: c.hi.max(lo.hi).min(hi.hi) };
                let mut d: Option<I> = None;
                for (reached, rate) in [(c.hi >= lo.lo && c.lo <= hi.hi, dc), (c.lo <= lo.hi, dl), (c.hi >= hi.lo, dh)] {
                    if reached {
                        d = Some(d.map_or(rate, |d| hull(d, rate)));
                    }
                }
                (v, d.unwrap_or(I::ENTIRE))
            }
        }
    }
}

impl Model {
    /// Those that change with the moment or the state and may move something over the step `span`, each share read at
    /// these moments and states of it.
    pub(crate) fn forcings(&self, moments: &[(f64, Vec<[f64; 3]>)], span: (f64, f64)) -> Result<Vec<Forcing<'_>>, String> {
        let (nq, size) = (self.coords.len(), |v: &V3| v.iter().map(|x| x * x).sum::<f64>().sqrt());
        let ctxs: Vec<Ctx> = moments.iter().map(|(t, sim)| self.near_ctx(*t, &self.beside(*t, sim)?)).collect::<Result<_, String>>()?;
        let whole = Ctx { t_span: Some(span), ..ctxs[0].clone() };
        let changes = |n: &Num| matches!(n, Num::T(_));
        let mut out = Vec::new();
        let mut frames: Option<Vec<_>> = None;
        for l in &self.loads {
            let parts = [&l.force, &l.torque, &l.at];
            if !parts.iter().any(|p| p.iter().any(changes)) {
                continue;
            }
            let frames = frames.get_or_insert_with(|| ctxs.iter().map(|ctx| self.spring_frames(ctx)).collect());
            let partials: Vec<_> = ctxs.iter().zip(frames.iter()).map(|(ctx, frames)| self.load_partials(ctx, frames, nq, l).2).collect();
            // A point's push turns a body by its arm: as far as the force may be over the step.
            let force: V3 = l.force.each_ref().map(|n| match mag(n.over(&whole)) {
                m if m.is_finite() => m,
                _ => ctxs.iter().map(|ctx| eval_abs(n, ctx)).fold(0.0, f64::max),
            });
            let mut most = [(); 3].map(|()| vec![0.0f64; nq + self.released().len()]);
            for dq in &partials {
                let mut here = [(); 3].map(|()| vec![0.0; nq + self.released().len()]);
                for (k, jv, jw) in dq {
                    for (row, x) in here.iter_mut().zip([size(jv), size(jw), size(&force) * size(jw)]) {
                        row[*k] += x;
                    }
                }
                for (most, here) in most.iter_mut().zip(here) {
                    most.iter_mut().zip(here).for_each(|(m, x)| *m = m.max(x));
                }
            }
            for (what, part) in parts.into_iter().enumerate() {
                for (j, n) in part.iter().enumerate().filter(|(_, n)| changes(n)) {
                    let mut share = vec![0.0; nq + self.released().len()];
                    for (k, jv, jw) in &partials[0] {
                        share[*k] += match what {
                            0 => jv[j],
                            1 => jw[j],
                            _ => (0..3).map(|i| (force[i] * cross(std::array::from_fn(|m| f64::from(u8::from(m == i))), *jw)[j]).abs()).sum(),
                        };
                    }
                    if most[what].iter().any(|x| *x != 0.0) {
                        out.push(Forcing { field: Field::Plain(n), drives: Source::Effort(share), most: most[what].clone() });
                    }
                }
            }
        }
        for (a, act) in self.actuators.iter().enumerate().filter(|(a, _)| self.commanded(*a)) {
            let Some(c) = act.command.as_ref().filter(|c| [*c, &act.lo, &act.hi].into_iter().any(changes)) else { continue };
            let unit = if self.actuators[a].turn { std::f64::consts::PI / 180.0 } else { 1.0 };
            let mut share = vec![0.0; nq + self.released().len()];
            act.along.iter().enumerate().for_each(|(k, x)| share[k] = unit * x.at(&ctxs[0]));
            let mut most = vec![0.0; nq + self.released().len()];
            act.along.iter().enumerate().for_each(|(k, x)| most[k] = ctxs.iter().map(|ctx| unit * x.at(ctx).abs()).fold(0.0, f64::max));
            out.push(Forcing { field: Field::Clamped(c, &act.lo, &act.hi), drives: Source::Effort(share), most });
        }
        for (k, c) in self.coords.iter().enumerate() {
            if c.moves && changes(&c.ddq) && !self.simulated.iter().any(|s| s.0 == k) {
                out.push(Forcing { field: Field::Plain(&c.ddq), drives: Source::Written(k), most: Vec::new() });
            }
        }
        Ok(out)
    }

    /// Where each written coordinate is, its rate and its acceleration, those that change with the moment. All that
    /// lands on a simulated one turns with them: its weight, its loads' ways and arms, what flings it outward.
    pub(crate) fn rides(&self) -> Vec<Written<'_>> {
        let own = |k: usize| self.simulated.iter().any(|s| s.0 == k);
        (self.coords.iter().enumerate())
            .filter(|(k, c)| c.moves && !own(*k))
            .flat_map(|(_, c)| [(&c.q, 0), (&c.dq, 1), (&c.ddq, 2)].map(|(field, jet)| Written { jet, field }))
            .filter(|w| matches!(w.field, Num::T(_)))
            .collect()
    }

    /// The moment `t` and the simulated state as a written motion reads them, and over the moments `span` about it
    /// where the state may stray `strays` from what its rates carry it to.
    pub(crate) fn aside(&self, t: f64, sim: &[[f64; 3]], span: (f64, f64), strays: &[Strays]) -> (Ctx, Ctx) {
        let mut params = self.params.clone();
        let mut spans = Vec::new();
        for ((&(_, [x, v, a, j, s, t0]), at), by) in self.simulated.iter().zip(sim).zip(strays) {
            (params[x], params[v], params[a], params[j], params[s], params[t0]) = (at[0], at[1], at[2], 0.0, 0.0, t);
            for (k, by) in [x, v, a].into_iter().zip(*by).filter(|(_, by)| *by > 0.0) {
                spans.push((k as u32, ((params[k] - by).next_down(), (params[k] + by).next_up())));
            }
        }
        let ctx = Ctx::new(t, params);
        let mut over = Ctx { t_span: Some(span), ..ctx.clone() };
        over.p_spans = ParamSpans::new(spans);
        (ctx, over)
    }

    /// The state at `t`, and over the moments `span` about it, where the simulated coordinates may stray `strays` from
    /// what their rates there carry them to.
    pub(crate) fn around(&self, t: f64, sim: &[[f64; 3]], span: (f64, f64), strays: &[Strays]) -> Result<(Ctx, Ctx), String> {
        let ctx = Ctx::new(t, self.state_params(t, &self.beside(t, sim)?));
        let mut over = Ctx { t_span: Some(span), ..ctx.clone() };
        let half = (span.1 - t).max(t - span.0);
        let stray: Vec<Strays> = (self.coords.iter().enumerate())
            .map(|(k, c)| match self.simulated.iter().position(|s| s.0 == k) {
                Some(i) => strays[i],
                None => {
                    let (here, all) = (c.ddq.at(&ctx), c.ddq.over(&over));
                    let far = if matches!(c.ddq, Num::C(_)) { 0.0 } else { (all.hi - here).max(here - all.lo).max(0.0) };
                    [0.5 * far * half * half, far * half, far]
                }
            })
            .collect();
        let mut spans: Vec<(u32, (f64, f64))> = Vec::new();
        let mut about = |k: usize, by: f64| {
            if by > 0.0 {
                let x = ctx.params[k];
                spans.push((k as u32, ((x - by).next_down(), (x + by).next_up())));
            }
        };
        if let Some(st) = &self.states {
            for (&(k, jet), s) in st.of.iter().zip(&stray) {
                if let Some((r, a)) = jet {
                    [k, r, a].into_iter().zip(*s).for_each(|(p, by)| about(p, by));
                }
            }
        }
        for &(k, [x, v, a, ..]) in &self.simulated {
            [x, v, a].into_iter().zip(stray[k]).for_each(|(p, by)| about(p, by));
        }
        over.p_spans = ParamSpans::new(spans);
        Ok((ctx, over))
    }
}

fn eval_abs(n: &Num, ctx: &Ctx) -> f64 {
    match n {
        Num::C(c) => c.abs(),
        Num::T(t) | Num::S(t, _) => eval_point(t, ctx, [0.0; 3]).abs(),
    }
}
