use super::basis::{Basis, basis, spanning};
use super::{ModelView, RanKey};
use crate::{FormMetric, InkError, Measured, Outcome, RunOpts};
use ink_core::eval::Ctx;
use ink_core::graph::Var;
use ink_core::interval::{I, add_dir, div_o, mul_dir};
use ink_core::tape::Tape;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Worst {
    at: Option<(Ctx, Vec<String>)>,
    nodes: Vec<u32>,
    all: Vec<(Ctx, Vec<f64>)>,
    gaps: Vec<(f64, f64)>,
}

struct LoadRate {
    param: usize,
    loads: Vec<f64>,
    scale: f64,
}

type WeightedRates = Vec<(usize, f64)>;

fn rate_index(cases: &mut Vec<Vec<f64>>, loads: &[f64]) -> usize {
    cases.iter().position(|v| v == loads).unwrap_or_else(|| {
        cases.push(loads.to_vec());
        cases.len() - 1
    })
}

// A safety factor is the reciprocal of a stress/yield seminorm. Its zero-load
// value is +infinity, with reciprocal zero.
fn reciprocal(x: f64) -> I {
    if x == f64::INFINITY {
        I::point(0.0)
    } else if x == 0.0 {
        I::point(f64::INFINITY)
    } else {
        div_o(I::point(1.0), I::point(x))
    }
}

fn response_band(value: f64, off: f64, smaller: bool) -> (f64, f64) {
    if off == 0.0 {
        return (value, value);
    }
    if !smaller {
        return (add_dir(value, -off, false).max(0.0f64.min(value)), add_dir(value, off, true));
    }
    let nominal = reciprocal(value);
    let least = add_dir(nominal.lo, -off, false).max(0.0);
    (reciprocal(add_dir(nominal.hi, off, true)).lo, reciprocal(least).hi)
}

fn rate_allowance(terms: &[(usize, f64)], readings: &[Option<Measured>], smaller: bool) -> Option<f64> {
    terms.iter().try_fold(0.0, |sum, &(i, width)| {
        let m = readings.get(i)?.as_ref()?;
        if m.unseen.is_some() {
            return None;
        }
        let x = m.value.as_ref().ok()?.abs();
        let (lo, hi) = m.band.as_ref().map_or((x, x), |b| (b.low, b.high));
        // The rate read has its own uncertainty, including when the nominal read is zero.
        let response = if smaller {
            let lower = match m.read_error {
                Some(r) if lo.is_finite() => add_dir(lo, -mul_dir(lo, r.below?, true), false),
                _ => lo,
            };
            if lower <= 0.0 {
                return None;
            }
            reciprocal(lower).hi
        } else {
            match m.read_error {
                Some(r) => add_dir(hi, mul_dir(hi, r.above?, true), true),
                None => hi,
            }
        };
        let total = add_dir(sum, mul_dir(width, response, true), true);
        total.is_finite().then_some(total)
    })
}

fn rate_step(val: f64, read_error: Option<crate::ReadError>, width: f64, smaller: bool) -> f64 {
    if !smaller {
        if !val.is_finite() {
            return f64::INFINITY;
        }
        let x = val.abs();
        let response = match read_error {
            Some(r) => match r.above {
                Some(a) => add_dir(x, mul_dir(x, a, true), true),
                None => return f64::INFINITY,
            },
            None => x,
        };
        if !response.is_finite() { f64::INFINITY } else { mul_dir(width, response, true) }
    } else {
        if val.is_nan() || val <= 0.0 {
            return f64::INFINITY;
        }
        if val.is_infinite() {
            return 0.0;
        }
        let lower = match read_error {
            Some(r) => match r.below {
                Some(b) => add_dir(val, -mul_dir(val, b, true), false),
                None => return f64::INFINITY,
            },
            None => val,
        };
        if lower <= 0.0 { f64::INFINITY } else { mul_dir(width, reciprocal(lower).hi, true) }
    }
}

/// Propagate `unbounded` and non-`possible` linear/seminorm exclusions (such as
/// `sharp-corners`, `support-margin`, and `yield-between-reads`) from active
/// rate runs into the banded measurement. Nonlinear `possible` exclusions
/// (such as buckling) are handled by `Form::check_load_band`.
fn merge_rate_metadata(envelopes: &[WeightedRates; 2], readings: &[Option<Measured>], smaller: bool, nominal: f64, measured: &mut Measured) {
    if measured.unbounded.is_none() {
        'outer: for terms in envelopes {
            for &(i, width) in terms {
                if width > 0.0
                    && let Some(Some(rm)) = readings.get(i)
                    && let Some(why) = &rm.unbounded
                {
                    measured.unbounded = Some(why.clone());
                    break 'outer;
                }
            }
        }
    }
    let mut keys: Vec<&'static str> = Vec::new();
    for ex in &measured.excluded {
        if !ex.possible && !keys.contains(&ex.key) {
            keys.push(ex.key);
        }
    }
    for terms in envelopes {
        for &(i, width) in terms {
            if width > 0.0
                && let Some(Some(rm)) = readings.get(i)
            {
                for ex in &rm.excluded {
                    if !ex.possible && !keys.contains(&ex.key) {
                        keys.push(ex.key);
                    }
                }
            }
        }
    }
    for key in keys {
        let mut off_key = 0.0_f64;
        for terms in envelopes {
            let mut sum = 0.0_f64;
            for &(i, width) in terms {
                if width <= 0.0 {
                    continue;
                }
                let Some(Some(rm)) = readings.get(i) else { continue };
                let step = if let Some(ex) = rm.excluded.iter().find(|e| !e.possible && e.key == key) {
                    rate_step(ex.value, rm.read_error, width, smaller)
                } else if let Ok(v) = rm.value {
                    let base = rm.band.as_ref().map_or(v.abs(), |b| if smaller { b.low } else { b.high });
                    rate_step(base, rm.read_error, width, smaller)
                } else {
                    f64::INFINITY
                };
                sum = if sum.is_infinite() || step.is_infinite() { f64::INFINITY } else { add_dir(sum, step, true) };
            }
            off_key = off_key.max(sum);
        }
        let nom_val = measured.excluded.iter().find(|e| !e.possible && e.key == key).map_or(nominal, |e| e.value);
        let combined = if !off_key.is_finite() {
            if smaller { 0.0 } else { f64::INFINITY }
        } else if smaller {
            response_band(nom_val, off_key, true).0
        } else {
            response_band(nom_val, off_key, false).1
        };
        if let Some(existing) = measured.excluded.iter_mut().find(|e| !e.possible && e.key == key) {
            existing.value = if smaller { existing.value.min(combined) } else { existing.value.max(combined) };
            for terms in envelopes {
                for &(i, width) in terms {
                    if width > 0.0
                        && let Some(Some(rm)) = readings.get(i)
                        && let Some(rex) = rm.excluded.iter().find(|e| !e.possible && e.key == key)
                    {
                        existing.singular |= rex.singular;
                        if existing.at.is_none() {
                            existing.at = rex.at;
                        }
                    }
                }
            }
        } else if let Some(template) =
            envelopes.iter().flatten().find_map(|&(i, width)| (width > 0.0).then(|| readings.get(i)?.as_ref()?.excluded.iter().find(|e| !e.possible && e.key == key)).flatten())
        {
            let mut ex = template.clone();
            ex.value = combined;
            measured.excluded.push(ex);
        }
    }
}

#[derive(Clone)]
pub(super) struct Ran {
    how: RunOpts,
    last: Arc<dyn Outcome>,
    read: Arc<HashMap<(crate::ext::RunBits, &'static str, Option<String>), Measured>>,
}

fn read_of(form: &dyn crate::ext::Form, out: &dyn Outcome, metric: &str, of: Option<&str>) -> Option<Measured> {
    let mut measured = out.metric_of(metric, of)?;
    measured.setup = form.metric_setup(metric, Some(out));
    if let Some(why) = out.failure() {
        measured.value = Err(why);
    }
    Some(measured)
}

impl ModelView {
    pub fn outcome(&mut self, package: Option<&str>, form: &str, opts: RunOpts) -> Result<Arc<dyn Outcome>, InkError> {
        let (key, f) = self.ran_key(package, form)?;
        self.ran(key, &f, opts)
    }

    /// Use only the solve behind this reading. Other failures (missing
    /// inputs, for example) give no grounds for checking a smaller case.
    pub(crate) fn remainder(&mut self, m: &FormMetric, opts: RunOpts) -> Option<ModelView> {
        let (key, form) = self.ran_key(Some(m.package), &m.form).ok()?;
        let ran = self.answers.outcomes.get(&key)?;
        if ran.how != opts || !ran.read.contains_key(&(opts.bits(), m.metric, m.of.clone())) {
            return None;
        }
        let rest = form.remainder(ran.last.as_ref())?;
        let mut doc = self.doc.clone();
        doc.ext.iter_mut().find(|e| Arc::ptr_eq(&e.form, &form))?.form = rest;
        Some(ModelView::new(doc, self.ctx.clone()))
    }

    fn ran_key(&mut self, package: Option<&str>, form: &str) -> Result<(RanKey, Arc<dyn crate::ext::Form>), InkError> {
        let e = self.doc.ext_form(package, form).ok_or_else(|| InkError::msg(format!("no package form named '{form}'")))?;
        let (key, f, inputs) = ((e.package, form.to_string()), e.form.clone(), self.doc.form_motion_inputs(e));
        self.want(&inputs)?;
        Ok(((key, self.scope(&inputs)), f))
    }

    fn ran(&mut self, key: RanKey, f: &Arc<dyn crate::ext::Form>, opts: RunOpts) -> Result<Arc<dyn Outcome>, InkError> {
        if let Some(ran) = self.answers.outcomes.get(&key)
            && ran.how.bits() == opts.bits()
        {
            return Ok(ran.last.clone());
        }
        let ctx = match self.at_worst(Some(key.0.0), &key.0.1)? {
            Some((ctx, _)) => ctx,
            None => self.ctx.clone(),
        };
        let out: Arc<dyn Outcome> = f.run(&mut self.doc, &ctx, &opts)?.into();
        if ink_kernel::stop::reached() {
            return Ok(out);
        }
        let mut read = self.answers.outcomes.remove(&key).map_or_else(Default::default, |ran| ran.read);
        if f.measures_all() {
            let read = Arc::make_mut(&mut read);
            for metric in f.metrics() {
                let whole = f.metric_whole(metric).then_some(None);
                for of in whole.into_iter().chain(f.metric_parts(metric).into_iter().map(Some)) {
                    if let Some(measured) = read_of(f.as_ref(), out.as_ref(), metric, of.as_deref()) {
                        read.insert((opts.bits(), metric, of), measured);
                    }
                }
            }
        }
        self.answers.outcomes.insert(key, Ran { how: opts, last: out.clone(), read });
        Ok(out)
    }

    fn reading(&mut self, m: &FormMetric, opts: RunOpts) -> Result<Measured, InkError> {
        let (key, f) = self.ran_key(Some(m.package), &m.form)?;
        let at = (opts.bits(), m.metric, m.of.clone());
        if let Some(found) = self.answers.outcomes.get(&key).and_then(|ran| ran.read.get(&at)) {
            return Ok(found.clone());
        }
        let out = self.ran(key.clone(), &f, opts)?;
        let measured = read_of(f.as_ref(), out.as_ref(), m.metric, m.of.as_deref()).ok_or_else(|| InkError::msg(format!("'{}' gave no {}", m.form, m.said())))?;
        if !ink_kernel::stop::reached()
            && let Some(ran) = self.answers.outcomes.get_mut(&key)
        {
            Arc::make_mut(&mut ran.read).insert(at, measured.clone());
        }
        Ok(measured)
    }

    const WORST_STEPS: usize = 64;

    pub fn at_worst(&mut self, package: Option<&str>, form: &str) -> Result<Option<(Ctx, Vec<String>)>, InkError> {
        let e = self.doc.ext_form(package, form).ok_or_else(|| InkError::msg(format!("no package form named '{form}'")))?;
        let key = (e.package, form.to_string());
        if let Some(found) = self.worst.get(&key) {
            return Ok(found.at.clone());
        }
        let groups = e.form.worst_reads();
        if groups.is_empty() {
            self.worst.insert(key, Worst::default());
            return Ok(None);
        }
        let nodes: Vec<u32> = groups.iter().flat_map(|(_, nodes)| nodes.iter().copied()).collect();
        self.want(&nodes)?;
        if let Some((k, (low, high))) = self.ranged_reads(&nodes).first().copied() {
            let name = &self.doc.params[k as usize].name;
            return Err(InkError::msg(format!(
                "'{form}' reads what the model works out, which rests on '{name}', ranged {low} to {high}: it is found at one value of each param (--param {name}=V)"
            )));
        }
        let reads = self.doc.params_read(&nodes);
        let span = self.motion.or(self.doc.t_span);
        let mut gaps: Vec<(f64, f64)> = Vec::new();
        let mut how = format!("the middles of {} even steps", Self::WORST_STEPS);
        let times: Vec<f64> = match span {
            Some((a, b)) => {
                let chosen: Vec<crate::Steps> = (self.doc.solves_read(&nodes).into_iter())
                    .filter_map(|i| self.doc.ext[self.doc.solves[i].ext].form.provider(&self.doc)?.steps(&self.ctx.params, (a, b)))
                    .filter_map(Result::ok)
                    .collect();
                match crate::motion::merged(chosen) {
                    Some(steps) if steps.ends.len() > 2 => {
                        gaps = steps.unchecked.iter().chain(&steps.loose).copied().collect();
                        how = format!("the middles of the {} steps the model's own answers are read at, which follow how fast its motion and loads change", steps.ends.len() - 1);
                        std::iter::once(a).chain(steps.ends.windows(2).map(|w| ink_core::eval::span_mid((w[0], w[1])))).chain([b]).collect()
                    }
                    _ => {
                        let h = (b - a) / Self::WORST_STEPS as f64;
                        std::iter::once(a).chain((0..Self::WORST_STEPS).map(|i| a + h * (i as f64 + 0.5))).chain([b]).collect()
                    }
                }
            }
            None => vec![self.ctx.t],
        };
        gaps.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut read: Vec<(Ctx, Vec<f64>)> = Vec::new();
        let mut all: Vec<(Ctx, Vec<f64>)> = Vec::new();
        for &t in &times {
            let (ctx, failed) = self.doc.ctx_at(&self.overrides, t).map_err(InkError::msg)?;
            if let Some((_, why)) = failed.into_iter().find(|(i, _)| self.doc.solves[*i].owns.iter().any(|k| reads.contains(k))) {
                return Err(InkError { message: format!("'{form}' reads what the model does not give at t = {t}: {}", why.message), ..why });
            }
            all.push((Ctx { t_span: None, ..ctx.clone() }, nodes.iter().map(|&n| self.doc.scalar(n, &ctx)).collect()));
            let sizes: Vec<f64> = groups.iter().map(|(_, nodes)| nodes.iter().map(|&n| self.doc.scalar(n, &ctx).powi(2)).sum::<f64>().sqrt()).collect();
            if let Some(g) = sizes.iter().position(|x| !x.is_finite()) {
                return Err(InkError::msg(format!("'{form}': {} is no number at t = {t}: the model does not give what it reads there", groups[g].0)));
            }
            read.push((ctx, sizes));
        }
        let most: Vec<f64> = (0..groups.len()).map(|g| read.iter().map(|(_, s)| s[g]).fold(0.0, f64::max)).collect();
        let score = |sizes: &[f64]| sizes.iter().zip(&most).filter(|(_, m)| **m > 0.0).map(|(s, m)| (s / m).powi(2)).sum::<f64>();
        let at = (0..read.len()).max_by(|&a, &b| score(&read[a].1).total_cmp(&score(&read[b].1))).expect("a moment");
        let (ctx, sizes) = read.swap_remove(at);
        let sig = |x: f64| crate::claims::sig(x);
        let each: Vec<String> = groups
            .iter()
            .zip(&sizes)
            .zip(&most)
            .map(|(((name, _), size), most)| match size == most {
                true => format!("{name} {}", sig(*size)),
                false => format!("{name} {} (its largest at any moment: {})", sig(*size), sig(*most)),
            })
            .collect();
        let note = match span {
            Some((a, b)) => format!(
                "run with what the model works out at t = {}, the moment of t {a} to {b} where it is largest{}: {}. Read at the span's ends and {how}: a \
                 larger value between them, and a smaller one in a direction the part bears worse, are not looked at",
                sig(ctx.t),
                if groups.len() > 1 { " (each over its own largest, together)" } else { "" },
                each.join("; "),
            ),
            None => format!("run with what the model works out at t = {}, the one moment asked (the file states no (t-span A B)): {}", sig(ctx.t), each.join("; ")),
        };
        let at = Some((Ctx { t_span: None, ..ctx }, vec![note]));
        self.worst.insert(key, Worst { at: at.clone(), nodes, all, gaps });
        Ok(at)
    }

    pub fn measure(&mut self, m: &FormMetric, opts: RunOpts) -> Result<Measured, InkError> {
        if let Some(f) = m.shape {
            let p = self.doc.registry.packages.iter().find(|p| p.name() == m.package).expect("a metric's package");
            let accuracy = opts.accuracy.unwrap_or_else(|| self.accuracy());
            return p.shape_metric(self, m.metric, f, opts.res, accuracy);
        }
        let e = self.doc.ext_form(Some(m.package), &m.form).ok_or_else(|| InkError::msg(format!("no package form named '{}'", m.form)))?;
        let form = e.form.clone();
        if let Some(why) = form.unavailable_in(&self.doc, &self.ctx, m.metric) {
            return Ok(Measured::none(why));
        }
        // The reader records each use separately: the same graph node can be
        // a modelled force and a pressure, support move, or material property.
        let mut besides = if form.needs_fixed_besides() { self.doc.form_motion_inputs(e) } else { Vec::new() };
        for i in self.doc.solves_read(&besides) {
            besides.extend(self.doc.solves[i].reads.iter().filter_map(|&k| self.doc.g.var_node(Var::Param(k as u32))));
        }
        self.want(&besides)?;
        let worst = self.at_worst(Some(m.package), &m.form)?;
        let contexts = self.worst_of(m).into_iter().flat_map(|w| w.all.iter().map(|(ctx, _)| ctx));
        if !besides.is_empty()
            && let Some((k, _)) = std::iter::once(&self.ctx).chain(contexts).find_map(|ctx| self.bands_at(&besides, ctx).into_iter().next())
        {
            return Ok(Measured::none(format!("{} varies within a band in a study field besides the modelled loads", self.doc.params[k].name)));
        }
        if let Some((_, notes)) = worst {
            let w = self.worst_of(m).expect("found");
            let several = w.all.len() > 1 || w.all.iter().any(|(ctx, _)| !self.bands_at(&w.nodes, ctx).is_empty());
            let between = crate::motion::not_followed(crate::motion::MODEL_GAP, &w.gaps);
            let measured = self.measure_at_worst(m, opts, &form, several, notes)?;
            return Ok(match between {
                Some(why) if measured.value.is_ok() => Measured { value: Err(why), ..measured },
                _ => measured,
            });
        }
        self.reading(m, opts)
    }

    fn form_of(&self, m: &FormMetric) -> Arc<dyn crate::ext::Form> {
        self.doc.ext_form(Some(m.package), &m.form).expect("found").form.clone()
    }

    fn worst_of(&self, m: &FormMetric) -> Option<&Worst> {
        self.worst.get(&(m.package, m.form.clone()))
    }

    fn measure_at_worst(&mut self, m: &FormMetric, opts: RunOpts, form: &Arc<dyn crate::ext::Form>, several: bool, notes: Vec<String>) -> Result<Measured, InkError> {
        match m.linear_in_worst(form.as_ref()) {
            Some(smaller) if several => {
                let all = self.measure_over(m, opts, form.besides_worst())?;
                let worse = |a: &Measured, b: &Measured| match (&a.value, &b.value) {
                    (Ok(a), Ok(b)) if smaller => b.total_cmp(a),
                    (Ok(a), Ok(b)) => a.total_cmp(b),
                    (a, b) => a.is_err().cmp(&b.is_err()),
                };
                let k = self.pinned.unwrap_or_else(|| (0..all.len()).max_by(|&a, &b| worse(&all[a], &all[b])).expect("a moment"));
                Ok(all[k].clone())
            }
            _ => {
                let mut measured = self.reading(m, opts)?;
                measured.warnings.extend(notes);
                if several && measured.value.is_ok() {
                    let why = if m.of.is_some() { "is asked of one part, which is not summed from runs at a few moments" } else { "is not linear in its loads" };
                    measured.unseen = Some(format!(
                        "{} {why}, so its worst over the motion is not bounded from a few runs: this is its value at one moment, and another \
                             moment's load, smaller but in a direction the part bears worse, may give a worse one",
                        m.said()
                    ));
                    measured.unseen_finer = false;
                }
                Ok(measured)
            }
        }
    }

    pub fn moments_over(&mut self, m: &FormMetric) -> Result<usize, InkError> {
        if m.shape.is_some() || self.at_worst(Some(m.package), &m.form)?.is_none() {
            return Ok(0);
        }
        let form = self.form_of(m);
        let all = self.worst_of(m).map_or(0, |w| w.all.len());
        Ok(if all > 1 && m.linear_in_worst(form.as_ref()).is_some() { self.distinct(m).len() } else { 0 })
    }

    pub fn pin(&mut self, k: Option<usize>) {
        self.pinned = k;
    }

    pub fn worse_moment(&mut self, m: &FormMetric, opts: RunOpts, a: usize, b: usize) -> bool {
        let form = self.form_of(m);
        let (Some(smaller), Ok(all)) = (m.linear_in_worst(form.as_ref()), self.measure_over(m, opts, form.besides_worst())) else { return false };
        match (&all[a].value, &all[b].value) {
            (Ok(a), Ok(b)) if smaller => a < b,
            (Ok(a), Ok(b)) => a > b,
            _ => false,
        }
    }

    pub(crate) fn bands_at(&self, nodes: &[u32], ctx: &Ctx) -> Vec<(usize, f64)> {
        let read = self.doc.params_read(nodes);
        let mut out: Vec<(usize, f64)> = Vec::new();
        for i in self.doc.solves_read(nodes) {
            let s = &self.doc.solves[i];
            let Some(p) = self.doc.ext[s.ext].form.provider(&self.doc) else { continue };
            let mut widths = vec![0.0; s.owns.len()];
            if let Some(w) = p.error(&ctx.params, ctx.t) {
                widths.iter_mut().zip(w).for_each(|(x, w)| *x = add_dir(*x, w, true));
            }
            if let Some((w, centre)) = p.band(&ctx.params, ctx.t, self.motion.or(self.doc.t_span)) {
                for ((x, w), (c, &k)) in widths.iter_mut().zip(w).zip(centre.iter().zip(&s.owns)) {
                    let gap = add_dir(ctx.params[k].max(*c), -ctx.params[k].min(*c), true);
                    *x = add_dir(*x, add_dir(w, gap, true), true);
                }
            }
            out.extend(s.owns.iter().copied().zip(widths).filter(|&(k, w)| read.contains(&k) && w != 0.0));
        }
        out
    }

    fn banded(&self, nodes: &[u32], bands: &[Vec<(usize, f64)>], ctx: &Ctx, all: &[(Ctx, Vec<f64>)]) -> Option<Vec<LoadRate>> {
        let mut ks: Vec<usize> = bands.iter().flatten().map(|b| b.0).collect();
        ks.sort_unstable();
        ks.dedup();
        let varies: Vec<usize> =
            self.doc.params_read(nodes).into_iter().filter(|&p| !ks.contains(&p) && all.iter().any(|(c, _)| c.params[p].to_bits() != ctx.params[p].to_bits())).collect();
        let at = ks.iter().chain(&varies).fold(ctx.clone(), |at, &k| at.with_band(k as u32, (ctx.params[k], ctx.params[k])));
        let mut rates = Vec::new();
        for k in ks {
            let mut coefs = Vec::with_capacity(nodes.len());
            for &node in nodes {
                let c = ink_core::period::form(&Tape::new(&self.doc.g, node), Var::Param(k as u32), &at)?.map_or(I::point(0.0), |c| c.value());
                if !c.is_finite() {
                    return None;
                }
                coefs.push(c);
            }
            let axis = |node: u32| -> Vec<f64> { nodes.iter().map(|&n| f64::from(n == node)).collect() };
            let mut read = nodes.iter().zip(&coefs).filter(|(_, c)| **c != I::point(0.0)).map(|(&n, _)| n);
            let only = read.next().filter(|&n| read.all(|m| m == n));
            // A nonrepresentable coefficient lies between two floats, and rounding it outward can
            // shrink a cancelling response. Read by one expression node alone, the rate is that
            // node's axis times one real coefficient: bound it whole, by its largest magnitude.
            if let Some(node) = only
                && let Some(c) = nodes.iter().zip(&coefs).find(|(n, _)| **n == node).map(|(_, c)| *c)
                && c.lo != c.hi
            {
                rates.push(LoadRate { param: k, loads: axis(node), scale: ink_core::interval::mag(c) });
                continue;
            }
            // Otherwise bound each node's remainder by its own unit-load response. Components
            // that read one expression node share its one real coefficient: one axis for them
            // all, not independent ones that could cancel where they only add.
            for (i, (&node, c)) in nodes.iter().zip(&coefs).enumerate() {
                if c.lo != c.hi && !nodes[..i].contains(&node) {
                    rates.push(LoadRate { param: k, loads: axis(node), scale: add_dir(c.hi, -c.lo, true) });
                }
            }
            let loads: Vec<f64> = coefs.iter().map(|c| c.lo).collect();
            if loads.iter().any(|&r| r != 0.0) {
                rates.push(LoadRate { param: k, loads, scale: 1.0 });
            }
        }
        Some(rates)
    }

    /// The affine rates cover the real load expressions. Independently enclose
    /// IEEE evaluation across the band, relative to the actual nominal RHS.
    fn load_band_cases(&self, nodes: &[u32], moment: &(Ctx, Vec<f64>), band: &[(usize, f64)], rates: &[LoadRate], cases: &mut Vec<Vec<f64>>) -> Option<[WeightedRates; 2]> {
        let (ctx, nominal) = moment;
        let mut point = ctx.clone();
        let mut floats = ctx.clone();
        for &(k, w) in band {
            let p = ctx.params[k];
            if !w.is_finite() || w < 0.0 {
                return None;
            }
            point = point.with_band(k as u32, (p, p));
            // Only representable parameter values inside the closed band can be read as f64.
            floats = floats.with_band(k as u32, (add_dir(p, -w, true), add_dir(p, w, false)));
        }
        let mut affine = Vec::new();
        for r in rates {
            if let Some(&(_, w)) = band.iter().find(|(k, _)| *k == r.param) {
                affine.push((rate_index(cases, &r.loads), mul_dir(w, r.scale, true)));
            }
        }
        let mut rounded = Vec::new();
        for (j, (&node, &value)) in nodes.iter().zip(nominal).enumerate() {
            // Components that read one expression node evaluate to the same float at every
            // parameter value, so they move together: one shared axis, not independent ones
            // that could cancel where the real loads only add.
            if nodes[..j].contains(&node) {
                continue;
            }
            let tape = Tape::new(&self.doc.g, node);
            let xyz = [I::point(0.0); 3];
            if ink_core::eval::eval_interval(&tape, &point, xyz, None) != I::point(value) {
                // The affine response is centred on a different force from the FEM solve.
                return None;
            }
            let range = ink_core::eval::eval_interval_rounded_while(&tape, &floats, xyz, &[], &mut Vec::new(), || Ok::<_, ()>(())).ok()??;
            if !range.is_finite() {
                return None;
            }
            let width = add_dir(value, -range.lo, true).max(add_dir(range.hi, -value, true));
            if width > 0.0 {
                let axis: Vec<f64> = nodes.iter().map(|&n| f64::from(n == node)).collect();
                rounded.push((rate_index(cases, &axis), width));
            }
        }
        Some([affine, rounded])
    }

    fn distinct(&self, m: &FormMetric) -> Vec<usize> {
        let Some(Worst { all, nodes, .. }) = self.worst_of(m) else { return Vec::new() };
        let bands: Vec<Vec<(usize, f64)>> = all.iter().map(|(ctx, _)| self.bands_at(nodes, ctx)).collect();
        let covers = |k: usize, i: usize| bands[i].iter().all(|&(p, w)| bands[k].iter().any(|&(q, v)| q == p && v >= w));
        let mut moments: Vec<usize> = Vec::new();
        for i in 0..all.len() {
            if moments.iter().all(|&k| all[k].1 != all[i].1 || (!bands[i].is_empty() && all[k].0.t != all[i].0.t) || !covers(k, i)) {
                moments.push(i);
            }
        }
        let besides = self.doc.ext_form(Some(m.package), &m.form).is_none_or(|e| e.form.besides_worst());
        if besides || moments.len() < 3 || moments.iter().any(|&i| !bands[i].is_empty()) {
            return moments;
        }
        let loads: Vec<&[f64]> = moments.iter().map(|&i| all[i].1.as_slice()).collect();
        let (picked, weights) = spanning(&loads, false);
        if picked.len() != 1 {
            return moments;
        }
        let by = |pick: fn(f64, f64) -> bool| (1..weights.len()).fold(0, |best, k| if pick(weights[k][0], weights[best][0]) { k } else { best });
        let (most, least) = (by(|a, b| a > b), by(|a, b| a < b));
        let mut kept = vec![moments[most]];
        if weights[least][0] < 0.0 && least != most {
            kept.push(moments[least]);
        }
        kept.sort_unstable();
        kept
    }

    fn measure_over(&mut self, m: &FormMetric, opts: RunOpts, besides: bool) -> Result<Arc<Vec<Measured>>, InkError> {
        debug_assert!(m.of.is_none(), "measure_over sums whole-form metrics only, not (of {:?})", m.of);
        let key = (m.package, m.form.clone(), m.metric, m.of.clone(), opts.bits());
        if let Some(found) = self.over.get(&key) {
            return Ok(found.clone());
        }
        let e = self.doc.ext_form(Some(m.package), &m.form).expect("a form");
        let (form, inputs) = (e.form.clone(), self.doc.form_motion_inputs(e));
        self.want(&inputs)?;
        let (all, nodes) = self.worst_of(m).map_or_else(Default::default, |w| (w.all.clone(), w.nodes.clone()));
        let metric = m.metric;
        let moments = self.distinct(m);
        let every = |one: Measured| Arc::new(vec![one; moments.len()]);
        let measured_of = |out: &dyn Outcome| read_of(form.as_ref(), out, metric, None).ok_or_else(|| InkError::msg(format!("'{}' gave no '{metric}'", form.name())));
        let ctxs: Vec<Ctx> = all.iter().map(|(ctx, _)| ctx.clone()).collect();
        let found = if let Err(why) = form.steady_besides(&mut self.doc, &ctxs, &opts) {
            every(Measured::none(format!(
                "over the motion it reads more than the model's loads change: {why}. Its answer at one moment is no sum of other moments' runs then, and its worst over the \
                 motion is not found; ask it over a span where only the model's loads change, or hold the rest still"
            )))
        } else {
            let bands: Vec<Vec<(usize, f64)>> = moments.iter().map(|&i| self.bands_at(&nodes, &all[i].0)).collect();
            let rates = self.banded(&nodes, &bands, &all[moments[0]].0, &all);
            // A rate nearly parallel to a moment can carry its entire response in their last bit
            // of difference. Solve each rate itself, never reconstruct it from the moment basis.
            let loads: Vec<&[f64]> = moments.iter().map(|&i| all[i].1.as_slice()).collect();
            let Basis { picked, weights, residuals } = basis(&loads, besides, |i| !bands[i].is_empty());
            let how: Vec<_> = picked
                .iter()
                .enumerate()
                .map(|(i, &k)| {
                    let both_ways = opts.both_ways || weights.iter().any(|w| w[i] < 0.0);
                    (all[moments[k]].0.clone(), RunOpts { both_ways, ..opts })
                })
                .collect();
            let mut cases = Vec::new();
            let envelopes: Vec<_> = moments
                .iter()
                .zip(&bands)
                .zip(&residuals)
                .map(|((&k, band), residual)| {
                    if band.is_empty() {
                        return None;
                    }
                    let mut bounds = self.load_band_cases(&nodes, &all[k], band, rates.as_ref()?, &mut cases)?;
                    for &(j, error) in residual {
                        let mut axis = vec![0.0; nodes.len()];
                        axis[j] = 1.0;
                        let i = rate_index(&mut cases, &axis);
                        for terms in &mut bounds {
                            terms.push((i, error));
                        }
                    }
                    Some(bounds)
                })
                .collect();
            let vectors: Vec<_> = cases.iter().map(Vec::as_slice).collect();
            let (runs, rate_runs) = form.run_with_rates(&mut self.doc, &how, &vectors)?;
            if let Some(failed) = runs.iter().find(|r| r.failure().is_some()) {
                every(measured_of(failed.as_ref())?)
            } else {
                let refs: Vec<&dyn Outcome> = runs.iter().map(|r| r.as_ref()).collect();
                let mut sums = form.of_sums(&refs, &weights, metric).ok_or_else(|| InkError::msg(format!("'{}' gave no '{metric}' of its runs' sum", form.name())))?;
                let unit: Vec<_> = rate_runs.iter().map(|run| read_of(form.as_ref(), run.as_ref(), metric, None)).collect();
                let smaller = form.linear_in_worst(metric).unwrap_or(false);
                for (k, (measured, band)) in sums.iter_mut().zip(&bands).enumerate() {
                    let moment: Vec<_> = weights[k].iter().copied().zip(refs.iter().copied()).filter(|(w, _)| *w != 0.0).collect();
                    if band.is_empty() {
                        // A moment summed from several basis solves can cancel what each solve
                        // rounded over its own region, banded loads or not: check its RHS too.
                        if moment.len() >= 2 {
                            form.check_load_band(&moment, &[], metric, measured);
                        }
                        continue;
                    }
                    let Ok(value) = measured.value else { continue };
                    let within = band.iter().map(|&(k, w)| format!("{} within {}", self.doc.params[k].name, crate::claims::sig(w))).collect::<Vec<_>>().join(", ");
                    let off = envelopes[k].as_ref().and_then(|[real, floats]| Some(rate_allowance(real, &unit, smaller)?.max(rate_allowance(floats, &unit, smaller)?)));
                    match off {
                        Some(off) => {
                            let (was_low, was_high) = measured.band.as_ref().map_or((value, value), |b| (b.low, b.high));
                            let low = response_band(was_low, off, smaller).0;
                            let high = response_band(was_high, off, smaller).1;
                            let mut rests: Vec<String> = Vec::new();
                            for s in self.doc.solves.iter().filter(|s| band.iter().any(|&(k, _)| s.owns.contains(&k))) {
                                if let Some(n) = self.doc.ext[s.ext].form.provider(&self.doc).and_then(|p| p.note()).filter(|n| !rests.contains(n)) {
                                    rests.push(n);
                                }
                            }
                            let rests = match rests.is_empty() {
                                true => "what the model says its value rests on: a spinning body slowed or centred on its spin, a mass stated".to_string(),
                                false => format!("what the model says its value rests on: {}", rests.join("; ")),
                            };
                            let mut parts = measured.band.as_ref().map_or(Vec::new(), |b| b.parts.clone());
                            parts.push((crate::ext::Band::MODEL_LOADS.into(), if low == high { 0.0 } else { add_dir(high, -value, true).max(add_dir(value, -low, true)) }));
                            measured.band = Some(crate::ext::Band {
                                low,
                                high,
                                parts,
                                basis: format!(
                                    "its loads are the model's, which it gives within a band ({within}): the response is linear in them, so the answer moves by each band's share of the response to that value alone"
                                ),
                                narrows: measured
                                    .band
                                    .as_ref()
                                    .map_or(Vec::new(), |b| b.narrows.clone())
                                    .into_iter()
                                    .chain([(crate::ext::Band::MODEL_LOADS.to_string(), rests)])
                                    .collect(),
                            });
                            let pair = envelopes[k].as_ref().expect("bounded load cases");
                            merge_rate_metadata(pair, &unit, smaller, value, measured);
                            for terms in pair {
                                let active: Vec<_> = terms.iter().map(|&(i, w)| (w, rate_runs[i].as_ref())).collect();
                                form.check_load_band(&moment, &active, metric, measured);
                            }
                        }
                        None => {
                            measured.value = Err(format!(
                                "its loads are the model's, which it gives within a band, and how far that moves the answer is not found (the nominal load, a linear rate, or its response could not be bounded): {within}"
                            ));
                        }
                    }
                }
                let sig = crate::claims::sig;
                let ran: Vec<String> = how.iter().map(|(ctx, _)| sig(ctx.t)).collect();
                let largest = !besides && picked.len() == 1 && moments.len() <= 2 && all.len() > 2;
                for (k, measured) in sums.iter_mut().enumerate() {
                    let decided = match largest {
                        true => "every moment's loads are those at one moment times a number, and the response is linear in the loads, so it is largest where they are: the claim is decided there".to_string(),
                        false => format!(
                            "every moment's loads are a weighted sum of those at {} of them (t = {}), and the response is linear in the loads, so each moment uses that sum of those {} runs. Any rounding residual is bounded by its own load responses, and the claim is decided at each",
                            picked.len(),
                            ran.join(", "),
                            picked.len()
                        ),
                    };
                    measured.warnings.push(format!(
                        "its answer at t = {}, the least favourable of the {} moments of the motion read: {decided}. The moments follow how fast the model's motion and loads change; between them nothing is bounded",
                        sig(all[moments[k]].0.t),
                        all.len(),
                    ));
                }
                Arc::new(sums)
            }
        };
        self.over.insert(key, found.clone());
        Ok(found)
    }

    pub fn metric_order(&self, m: &FormMetric) -> f64 {
        self.doc.registry.packages.iter().find(|p| p.name() == m.package).map_or(2.0, |p| p.metric_order(m.metric))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_moment_loads_have_distinct_exact_rates() {
        static EMPTY: crate::Registry = crate::Registry::new(&[]);
        let d = crate::Doc::load_str_in(&EMPTY, "(param p 0) (def a (+ 1e18 p)) (def b (+ 1e18 (* 0.9999999999999999 p)))", "rates", std::path::Path::new("."), &[]).unwrap();
        let nodes = ["a", "b"].map(|name| match d.def(name).unwrap() {
            crate::Value::Field(f, _) => *f,
            _ => panic!("{name} is a load"),
        });
        let ctx = d.ctx(&[], 0.0).unwrap();
        let loads = nodes.map(|n| d.scalar(n, &ctx));
        assert_eq!(loads, [1e18; 2]);
        let view = ModelView::new(d, ctx.clone());
        let rates = view.banded(&nodes, &[vec![(0, 1.0)]], &ctx, &[(ctx.clone(), loads.to_vec())]).unwrap();
        assert_eq!(rates.len(), 1);
        assert_eq!(rates[0].loads, [1.0, 1.0f64.next_down()]);
        assert_eq!(rates[0].scale, 1.0);
    }
}
