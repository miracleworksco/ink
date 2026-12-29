use super::*;
use ink_core::interval::I;
use std::sync::Arc;

ink_core::saved! {
#[derive(Clone, Debug, PartialEq)]
pub struct ProvidedParam {
    pub param: usize,
    pub range: I,
    pub(crate) allocation: Option<Arc<materials::Allocation>>,
}
}

ink_core::saved! {
/// Where a number param's default is written: what "apply to file" rewrites.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamSource {
    pub file: std::path::PathBuf,
    pub line: u32,
    /// 1-based, in characters (as `Sexp::col`).
    pub col: u32,
}
}

/// How a viewer shows a param changed live (`Doc::live`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Live {
    /// It reaches joint drives alone: a viewer poses the parts it moves.
    Pose,
    /// It reaches shapes, paints or placements, never read at load: a viewer sweeps it as the timeline.
    Sweep,
    /// Something read its value at load (a count, a range, a box, an import, a solve): only a reload shows it changed.
    Rebuild,
    /// It reaches claims alone: nothing drawn changes.
    Claims,
    /// Ink works it out (a solve, a measured or published mass, an estimate): it follows what it
    /// reads, and a value given it is refused, so a viewer offers no control for it.
    Solved,
}

impl Live {
    pub fn name(self) -> &'static str {
        match self {
            Live::Pose => "pose",
            Live::Sweep => "sweep",
            Live::Rebuild => "rebuild",
            Live::Claims => "claims",
            Live::Solved => "solved",
        }
    }
}

/// `k`'s value `v` refused by its `(limits lo hi)`.
pub(crate) fn beyond_limits(k: &str, (lo, hi): (f64, f64), v: f64) -> String {
    format!("'{k}' is (limits {lo} {hi}): a value of it lies in [{lo}, {hi}], not {v}")
}

/// `k` given the canonical `(from, to)`, one value twice or a range's two ends, refused by its `(limits lo hi)`
/// when either end lies beyond them. A tolerance band is no given value: it is not held to the limits.
pub(crate) fn given_beyond_limits(k: &str, (lo, hi): (f64, f64), (from, to): (f64, f64)) -> Option<String> {
    let beyond: Vec<String> = [from, to].iter().filter(|v| !(lo <= **v && **v <= hi)).map(f64::to_string).collect();
    match beyond.len() {
        0 => None,
        _ if from == to => Some(beyond_limits(k, (lo, hi), from)),
        _ => Some(format!("'{k}' is (limits {lo} {hi}): a range of it lies in [{lo}, {hi}], but {from}:{to} reaches {}", beyond.join(" and "))),
    }
}

/// The definitions behind a missing-mass refusal, for grouping check diagnostics.
#[derive(Clone)]
pub struct MissingMass {
    pub actuator: String,
    pub definitions: Vec<String>,
    pub hint: &'static str,
}

pub trait ParamProvider: Send + Sync {
    fn name(&self) -> &str;
    fn owns(&self) -> &[usize];
    fn uses_t(&self) -> bool;
    fn provide(&self, params: &mut [f64], t: f64) -> Result<Option<String>, Refused>;
    fn over_ranged(&self, _params: &[f64], _t: f64, _ranged: &[(usize, (f64, f64))]) -> Option<Result<(f64, (f64, f64)), Refused>> {
        None
    }
    fn provide_with_bounds(&self, params: &mut [f64], t: f64, _inputs: &[ProvidedParam], _bounds: &mut Vec<ProvidedParam>) -> Result<Option<String>, Refused> {
        self.provide(params, t)
    }
    fn refusal(&self, params: &[f64], t: f64) -> Option<Refused> {
        self.provide(&mut params.to_vec(), t).err()
    }
    fn feasibility(&self, params: &[f64], t: f64, _inputs: Option<&[ProvidedParam]>) -> Result<Option<String>, Refused> {
        self.refusal(params, t).map_or(Ok(None), Err)
    }
    fn missing_mass(&self, _error: &InkError) -> Option<MissingMass> {
        None
    }
    fn on_demand(&self) -> bool {
        false
    }
    fn warm_starts(&self) -> bool {
        true
    }
    fn reads(&self) -> Option<Vec<usize>> {
        None
    }
    fn steps(&self, _params: &[f64], _span: (f64, f64)) -> Option<Result<Steps, Refused>> {
        None
    }
    fn band(&self, _params: &[f64], _t: f64, _span: Option<(f64, f64)>) -> Option<(Vec<f64>, Vec<f64>)> {
        None
    }
    fn error(&self, _params: &[f64], _t: f64) -> Option<Vec<f64>> {
        None
    }
    /// Signed offsets for a numeric comparison. The default error covers
    /// both directions. Providers with unequal sides still give the larger
    /// width in `error` for consumers that need a symmetric band.
    fn error_intervals(&self, params: &[f64], t: f64) -> Option<Vec<I>> {
        Some(self.error(params, t)?.into_iter().map(|w| I::new(-w, w)).collect())
    }
    fn note(&self) -> Option<String> {
        None
    }
    /// A physical effect omitted from this answer, even if the solve converged.
    fn left_out(&self) -> Option<String> {
        None
    }
}

#[derive(Clone, Debug)]
pub struct Steps {
    pub ends: Vec<f64>,
    pub unchecked: Vec<(f64, f64)>,
    pub loose: Vec<(f64, f64)>,
    /// What moves faster than the loose steps follow, by name: none where that is no one part.
    pub strays: Vec<String>,
    pub basis: String,
}

#[derive(Clone, Default)]
pub struct Providers(pub Vec<Arc<dyn ParamProvider>>);

impl Providers {
    pub fn owned(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().flat_map(|p| p.owns().iter().copied())
    }

    pub fn owner(&self, k: usize) -> Option<&dyn ParamProvider> {
        self.0.iter().find(|p| p.owns().contains(&k)).map(|p| p.as_ref())
    }
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct Solve {
    pub ext: usize,
    pub owns: Vec<usize>,
    pub reads: Vec<usize>,
    pub on_t: bool,
    pub on_demand: bool,
    pub warm_starts: bool,
}
}

impl Solve {
    fn input_key(&self, params: &[f64], t: f64) -> Vec<u64> {
        let moment = self.on_t.then_some(t.to_bits());
        let guesses = if self.warm_starts { &self.owns[..] } else { &[] };
        moment.into_iter().chain(self.reads.iter().chain(guesses).map(|&k| params[k].to_bits())).collect()
    }
}

pub(super) fn solve_order(solves: &[(&[usize], &[usize])]) -> Result<Vec<usize>, Vec<usize>> {
    let n = solves.len();
    let mut owners: HashMap<usize, Vec<usize>> = HashMap::new();
    for (j, (owns, _)) in solves.iter().enumerate() {
        owns.iter().for_each(|&k| owners.entry(k).or_default().push(j));
    }
    // What each must follow, and so what each lets follow: each solve is placed once, the first
    // free (all it follows placed) by index, the order a scan from the first would give.
    let after: Vec<Vec<usize>> = (0..n)
        .map(|i| {
            let mut a: Vec<usize> = solves[i].1.iter().filter_map(|k| owners.get(k)).flatten().copied().filter(|&j| j != i).collect();
            a.sort_unstable();
            a.dedup();
            a
        })
        .collect();
    let mut lets = vec![Vec::new(); n];
    after.iter().enumerate().for_each(|(i, a)| a.iter().for_each(|&j| lets[j].push(i)));
    let mut waits: Vec<usize> = after.iter().map(Vec::len).collect();
    let mut free: std::collections::BinaryHeap<std::cmp::Reverse<usize>> = (0..n).filter(|&i| waits[i] == 0).map(std::cmp::Reverse).collect();
    let mut placed = vec![false; n];
    let mut order = Vec::with_capacity(n);
    while order.len() < n {
        match free.pop() {
            Some(std::cmp::Reverse(i)) => {
                placed[i] = true;
                order.push(i);
                for &r in &lets[i] {
                    waits[r] -= 1;
                    if waits[r] == 0 {
                        free.push(std::cmp::Reverse(r));
                    }
                }
            }
            None => {
                let mut path = vec![(0..n).find(|&i| !placed[i]).expect("one left")];
                loop {
                    let last = *path.last().expect("not empty");
                    let j = *after[last].iter().find(|&&j| !placed[j]).expect("reads one left");
                    if let Some(at) = path.iter().position(|&p| p == j) {
                        return Err(path.split_off(at));
                    }
                    path.push(j);
                }
            }
        }
    }
    Ok(order)
}

ink_core::saved! {
#[derive(Clone)]
pub(crate) struct Provided {
    inputs: Vec<u64>,
    input_bounds: Option<Vec<ProvidedParam>>,
    values: Vec<f64>,
    bounds: Vec<ProvidedParam>,
    pub(crate) unsettled: Option<String>,
}
}

impl Follow {
    fn measure(&self, i: usize, s: &Solve, params: &mut [f64], t: f64, inputs: Vec<u64>, input_bounds: Option<Vec<ProvidedParam>>) -> Result<Provided, Refused> {
        let mut bounds = Vec::new();
        let unsettled = self.provide_with_bounds(i, params, t, input_bounds.as_deref().unwrap_or_default(), &mut bounds)?;
        if input_bounds.is_none() {
            bounds.clear();
        }
        let values = s.owns.iter().map(|&k| params[k]).collect();
        Ok(Provided { inputs, input_bounds, values, bounds, unsettled })
    }
}

impl Doc {
    pub fn provide_one(&self, i: usize, params: &mut [f64], t: f64) -> Result<(), Refused> {
        let s = &self.solves[i];
        if let Some(guard) = crate::estimate::Estimate::of(&self.ext[s.ext]).filter(|_| s.on_t)
            && let Some(clock) = self.guard_clock(i)
        {
            let (a, b) = clock?;
            for span in [(t, t), (a, b)] {
                let mut over = Ctx { t_span: Some(span), ..Ctx::new(ink_core::eval::span_mid(span), params.to_vec()) };
                guard.provide_over(&mut over).map_err(|why| match span == (t, t) {
                    true => Refused::from(why),
                    false => Refused::from(crate::estimate::not_over(&why, (a, b))),
                })?;
            }
            params[s.owns[0]] = 0.0;
            return Ok(());
        }
        let inputs = s.input_key(params, t);
        let input_bounds = self.measurement_inputs(i, params, t);
        if let Some(last) = self.provided.borrow().get(&s.ext)
            && last.inputs == inputs
            && last.input_bounds == input_bounds
        {
            for (&k, &v) in s.owns.iter().zip(&last.values) {
                params[k] = v;
            }
            return Ok(());
        }
        let provided = self.follow().measure(i, s, params, t, inputs, input_bounds)?;
        self.provided.borrow_mut().insert(s.ext, provided);
        Ok(())
    }

    /// Independent published masses from one wave. Only populate the usual exact-key
    /// cache. Consumers still install values (or retry failures) in dependency order.
    pub(crate) fn measure_wave(&self, wave: &[usize], params: &[f64], t: f64) {
        use rayon::prelude::*;
        let jobs: Vec<_> = wave
            .iter()
            .filter_map(|&i| {
                let s = &self.solves[i];
                let inputs = s.input_key(params, t);
                let bounds = self.measurement_inputs(i, params, t);
                if self.provided.borrow().get(&s.ext).is_some_and(|p| p.inputs == inputs && p.input_bounds == bounds) {
                    return None;
                }
                Some((i, s, inputs, bounds))
            })
            .collect();
        if jobs.len() < 2 {
            return;
        }
        let follow = self.follow();
        let results: Vec<_> = jobs
            .into_par_iter()
            .filter_map(|(i, s, inputs, bounds)| {
                let p = follow.measure(i, s, &mut params.to_vec(), t, inputs, bounds).ok()?;
                Some((s.ext, p))
            })
            .collect();
        self.provided.borrow_mut().extend(results);
    }

    pub(crate) fn guard_clock(&self, i: usize) -> Option<Result<(f64, f64), Refused>> {
        let mut clocks: Vec<(f64, f64)> = Vec::new();
        for e in &self.ext {
            if !e.reads.own_clock.is_empty() && self.solves_under(&self.params_read(&e.reads.own_clock)).contains(&i) {
                match e.form.clock() {
                    Some(c) => clocks.push(c),
                    None => return Some(Err(Refused::from(format!("{} '{}' reads it on its own clock and says no times: its condition is not shown there", e.head, e.name)))),
                }
            }
        }
        clocks.into_iter().reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).map(Ok)
    }

    pub(crate) fn measurement_inputs(&self, i: usize, params: &[f64], t: f64) -> Option<Vec<ProvidedParam>> {
        let s = &self.solves[i];
        if self.ext[s.ext].package != "mass" {
            return None;
        }
        if !self.g.grids.is_empty() && !self.g.sources(&self.form_inputs(&self.ext[s.ext])).is_empty() {
            return None;
        }
        self.bounds_for_reads(&s.reads, params, t, None)
    }

    fn bounds_for_reads(&self, reads: &[usize], params: &[f64], t: f64, scope: Option<&Ctx>) -> Option<Vec<ProvidedParam>> {
        let cache = self.provided.borrow();
        let mut known = HashMap::new();
        for i in self.solves_under(reads) {
            let s = &self.solves[i];
            if scope.is_some_and(|c| (s.on_t && c.t_span.is_some()) || s.reads.iter().chain(&s.owns).any(|&k| c.p_spans.get(k as u32).is_some())) {
                return None;
            }
            let last = cache.get(&s.ext)?;
            if last.inputs != s.input_key(params, t) || last.input_bounds.as_ref()?.iter().ne(s.reads.iter().filter_map(|k| known.get(k).copied())) {
                return None;
            }
            for &k in &s.owns {
                known.insert(k, last.bounds.iter().find(|b| b.param == k)?);
            }
        }
        Some(reads.iter().filter_map(|k| known.get(k).copied().cloned()).collect())
    }

    pub fn provided_bounds(&self, field: NodeId, ctx: &Ctx) -> Option<I> {
        let graph::Node::Var(Var::Param(k)) = self.g.nodes[field as usize] else { return None };
        self.bounds_for_reads(&[k as usize], &ctx.params, ctx.t, Some(ctx))?.first().map(|b| b.range)
    }

    pub(crate) fn solve_at_load(&mut self) {
        let mut params = self.load_params();
        let _ = self.provide_each(&mut params, 0.0);
        let failed = self.provide_each(&mut params, 0.0);
        let first = failed.iter().find(|(i, _)| !self.solves[*i].on_t);
        self.unsolved = first.map(|(i, m)| self.solve_error(*i, m.clone()));
        if self.unsolved.is_none() {
            for k in self.solves.iter().flat_map(|s| s.owns.clone()).collect::<Vec<_>>() {
                self.params[k].default = params[k];
            }
            *self.follow.borrow_mut() = None;
        }
        self.unsolved_t = failed.into_iter().map(|(i, m)| (i, self.solve_error(i, m))).collect();
    }

    pub fn follow(&self) -> Arc<Follow> {
        if let Some(f) = self.follow.borrow().as_ref() {
            return f.clone();
        }
        let solve = |s: &Solve| (self.ext[s.ext].form.provider(self).expect("a solve provides params"), s.reads.clone(), s.on_t, self.ext[s.ext].said());
        let solves = self.solves.iter().map(solve).collect();
        let f = Arc::new(Follow::new(solves));
        *self.follow.borrow_mut() = Some(f.clone());
        f
    }

    fn provide_each(&self, params: &mut [f64], t: f64) -> Vec<(usize, Refused)> {
        let mut failed = Vec::new();
        // The params as the estimates read them, made once for all of them that follow one another.
        let mut pose: Option<Ctx> = None;
        for (i, s) in self.solves.iter().enumerate() {
            if !self.provided_always(i) {
                // A conditional estimate costs a number to work out, so any pose has it where it applies. Refused, it has no
                // value there, and is an error to those alone who read it (`available`).
                if let Some(guard) = estimate::Estimate::of(&self.ext[s.ext]) {
                    let ctx = pose.get_or_insert_with(|| Ctx::new(t, params.to_vec()));
                    let known = s.reads.iter().all(|&k| !params[k].is_nan());
                    let applies = known && if s.on_t { self.provide_one(i, params, t).is_ok() } else { guard.applies(ctx) };
                    for &k in &s.owns {
                        params[k] = if applies { 0.0 } else { f64::NAN };
                        ctx.params[k] = params[k];
                    }
                }
                continue;
            }
            pose = None;
            let before: Vec<f64> = s.owns.iter().map(|&k| params[k]).collect();
            if let Err(m) = self.provide_one(i, params, t) {
                for (&k, v) in s.owns.iter().zip(before) {
                    params[k] = v;
                }
                failed.push((i, m));
            }
        }
        failed
    }

    pub fn solve_error(&self, i: usize, refused: impl Into<Refused>) -> InkError {
        let e = &self.ext[self.solves[i].ext];
        let Refused { why, open } = refused.into();
        InkError { message: why, file: e.file.to_string(), line: e.line, col: e.col, hint: None, called_from: Vec::new(), open }
    }

    pub fn solves_under(&self, ks: &[usize]) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        let mut todo = ks.to_vec();
        let mut seen = HashSet::new();
        while let Some(k) = todo.pop() {
            if !seen.insert(k) {
                continue;
            }
            for (i, s) in self.solves.iter().enumerate() {
                if s.owns.contains(&k) && !out.contains(&i) {
                    out.push(i);
                    todo.extend(&s.reads);
                }
            }
        }
        out.sort_unstable();
        out
    }

    pub fn solves_read(&self, roots: &[NodeId]) -> Vec<usize> {
        if self.solves.is_empty() { Vec::new() } else { self.solves_under(&self.params_read(roots)) }
    }

    /// The solves `roots` read, upstream first, each with the params its provider reads now.
    pub(crate) fn solves_behind(&self, roots: &[NodeId]) -> std::collections::BTreeMap<usize, Vec<usize>> {
        let (mut todo, mut under) = (self.params_read(roots), std::collections::BTreeMap::new());
        while let Some(k) = todo.pop() {
            for (i, s) in self.solves.iter().enumerate() {
                if s.owns.contains(&k) && !under.contains_key(&i) {
                    let reads = self.ext[s.ext].form.provider(self).and_then(|p| p.reads()).unwrap_or_else(|| s.reads.clone());
                    todo.extend(&reads);
                    under.insert(i, reads);
                }
            }
        }
        under
    }

    pub fn want(&mut self, roots: &[NodeId]) {
        let ks = self.params_read(roots);
        self.want_params(&ks);
    }

    pub(crate) fn provided_always(&self, i: usize) -> bool {
        let s = &self.solves[i];
        !s.on_demand || s.owns.iter().any(|k| self.wanted.contains(k))
    }

    pub(crate) fn want_params(&mut self, ks: &[usize]) {
        if self.for_weighing() {
            return;
        }
        let under = self.solves_under(ks);
        self.want_solves(&under);
    }

    pub(crate) fn want_solves(&mut self, under: &[usize]) {
        if self.for_weighing() {
            return;
        }
        self.settle_masses(under);
        for &i in under {
            if self.solves[i].on_demand {
                self.wanted.extend(self.solves[i].owns.iter().copied());
            }
        }
    }

    pub fn unmeasured(&self, roots: &[NodeId]) -> Vec<usize> {
        if self.solves.iter().all(|s| !s.on_demand) {
            return Vec::new();
        }
        let mut ks: Vec<usize> = self.params_read(roots).into_iter().filter(|&k| self.unmeasured_param(k)).collect();
        ks.sort_unstable();
        ks
    }

    pub fn unmeasured_param(&self, k: usize) -> bool {
        !self.wanted.contains(&k) && self.solves.iter().any(|s| s.on_demand && s.owns.contains(&k))
    }

    pub(crate) fn ctx_at(&self, overrides: &[(String, crate::Given)], t: f64) -> Result<(Ctx, Vec<(usize, InkError)>), String> {
        self.covers_t(t, None).map_err(|e| format!("{} ({})", e.message, e.hint.unwrap_or_default()))?;
        let providers = self.providers();
        let mut params: Vec<f64> = self.params.iter().map(|p| p.default).collect();
        for (k, v) in overrides.iter().map(|(k, g)| (k, &g.value)) {
            if self.texts.iter().any(|p| p.name == *k) {
                continue;
            }
            if v.is_nan() {
                return Err(crate::command::not_a_number(k, overrides.iter().find(|o| o.0 == *k).and_then(|o| o.1.text.as_deref()).unwrap_or("")));
            }
            if self.param_index(k).is_none()
                && let Some((i, (lo, hi))) = self.ranged_named(k)
            {
                if !(lo..=hi).contains(v) {
                    return Err(format!("'{k}' is (ranged {lo} {hi}): a value of it lies in [{lo}, {hi}], not {v}"));
                }
                params[i] = *v;
                continue;
            }
            // What ink works out (a published mass's density) has a param but no name in scope: it is refused as solved, not unknown.
            let solved = |i: &usize| providers.owner(*i).is_some() || self.solved_params.contains(i);
            let i = self.param_index(k).or_else(|| self.params.iter().position(|p| p.name == *k).filter(solved)).ok_or_else(|| {
                let hint = match self.def(k) {
                    Some(v) if let Some((r, _)) = self.ranged_of(v) => {
                        let n = &self.params[r].name;
                        format!("'{k}' is another name for the (ranged lo hi) '{n}'. eval, check and render take one value, --param {n}=V, and require and interfere range it")
                    }
                    Some(_) => format!("'{k}' is a value its file defines (a def: change it there), not a param"),
                    None => crate::choices(k, "Its params", self.params.iter().map(|p| p.name.as_str()).chain(self.texts.iter().map(|p| p.name.as_str()))),
                };
                format!("unknown param '{k}'. {hint}").trim().to_string()
            })?;
            if let Some(p) = providers.owner(i) {
                return Err(format!("'{k}' is solved by '{}'; override its inputs instead", p.name()));
            }
            if self.solved_params.contains(&i) {
                return Err(format!("'{k}' is set by a solve; override its inputs instead"));
            }
            if let Some(&limits) = self.param_limits.get(&i)
                && !(limits.0 <= *v && *v <= limits.1)
            {
                return Err(beyond_limits(k, limits, *v));
            }
            params[i] = *v;
        }
        for (k, (lo, hi), site) in &self.covered {
            let v = params[*k];
            if !(*lo <= v && v <= *hi) {
                return Err(format!("'{}' is {v}, beyond {lo}..{hi}, the values a box found at load at {site} holds over", self.params[*k].name));
            }
        }
        let failed = self.provide_each(&mut params, t);
        Ok((Ctx::new(t, params), failed.into_iter().map(|(i, m)| (i, self.solve_error(i, m))).collect()))
    }

    pub(crate) fn order_solves(&self, solves: Vec<Solve>, new: Option<&str>) -> Result<Vec<Solve>, String> {
        let pairs: Vec<(&[usize], &[usize])> = solves.iter().map(|s| (&s.owns[..], &s.reads[..])).collect();
        match solve_order(&pairs) {
            Ok(order) => Ok(order.into_iter().map(|i| solves[i].clone()).collect()),
            Err(cycle) => {
                let name = |i: usize| match self.ext.get(solves[i].ext) {
                    Some(e) => e.said(),
                    None => format!("solve '{}'", new.unwrap_or("?")),
                };
                let steps: Vec<String> = (0..cycle.len())
                    .map(|c| {
                        let (i, j) = (cycle[c], cycle[(c + 1) % cycle.len()]);
                        let k = solves[i].reads.iter().find(|k| solves[j].owns.contains(k)).expect("an edge of the cycle");
                        format!("{} reads '{}', which {} sets", name(i), self.params[*k].name, name(j))
                    })
                    .collect();
                Err(format!(
                    "{}: what each sets depends on the other, so they are one system of equations. Write one solve with all their unknowns and equations",
                    steps.join(", and ")
                ))
            }
        }
    }
}
