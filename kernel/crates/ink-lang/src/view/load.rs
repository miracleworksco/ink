use super::ModelView;
use crate::{Doc, Given, InkError, Registry};
use ink_core::eval::Ctx;
use ink_core::graph::Var;
use std::path::{Path, PathBuf};

pub(super) fn zones_bounded(doc: &Doc, ctx: &Ctx) -> Result<Vec<(u32, crate::Reach)>, InkError> {
    use rayon::prelude::*;
    use std::collections::HashMap;

    let over = if ctx.t_span.is_some() || !ctx.p_spans.is_empty() { " over the motion and param ranges" } else { "" };
    let zoned: Vec<(&String, &crate::Relation, crate::Zone)> = doc.assemblies.iter().flat_map(|a| a.relations.iter().filter_map(move |r| Some((&a.name, r, r.zone?)))).collect();
    if zoned.is_empty() {
        return Ok(Vec::new());
    }

    let (g, window) = (&doc.g, doc.domain());

    // Deduplicate and bound all primary zone fields in parallel.
    let mut uniq_a: Vec<u32> = zoned.iter().map(|(_, _, z)| z.a).collect();
    uniq_a.sort_unstable();
    uniq_a.dedup();
    let reaches_a: Vec<(u32, crate::Reach)> = if uniq_a.len() == 1 {
        vec![(uniq_a[0], crate::reach_in(g, window, uniq_a[0], ctx))]
    } else {
        uniq_a.par_iter().map(|&f| (f, crate::reach_in(g, window, f, ctx))).collect()
    };
    let map_a: HashMap<u32, crate::Reach> = reaches_a.iter().copied().collect();

    // Only check fallback `z.b` for zones where `z.a` was not proven bounded.
    let mut uniq_b: Vec<u32> = zoned.iter().filter(|(_, _, z)| !map_a[&z.a].whole).filter_map(|(_, _, z)| z.b).collect();
    uniq_b.sort_unstable();
    uniq_b.dedup();
    let reaches_b: Vec<(u32, crate::Reach)> = if uniq_b.len() <= 1 {
        uniq_b.iter().map(|&f| (f, crate::reach_in(g, window, f, ctx))).collect()
    } else {
        uniq_b.par_iter().map(|&f| (f, crate::reach_in(g, window, f, ctx))).collect()
    };
    let map_b: HashMap<u32, crate::Reach> = reaches_b.iter().copied().collect();

    // Verify in deterministic assembly/relation declaration order.
    for (asm, r, z) in zoned {
        let a = map_a[&z.a];
        if a.whole {
            continue;
        }
        let b = z.b.map(|f| map_b[&f]);
        if b.is_some_and(|b| b.whole) {
            continue;
        }
        let zone = format!("assembly '{asm}': the contact zone of '{}' and '{}'", r.a, r.b);
        if a.stopped || b.is_some_and(|b| b.stopped) {
            return Err(InkError::time_limit(format!("{zone} bounds search")));
        }
        return Err(InkError {
            hint: Some("clip the zone to where the parts engage, e.g. (max (shape-of screw thread) (slab-z -10 0))".into()),
            ..InkError::msg(format!("{zone} is not proven bounded{over}"))
        });
    }
    let mut all = reaches_a;
    all.extend(reaches_b);
    Ok(all)
}

impl ModelView {
    pub fn load_in(registry: &'static Registry, path: &Path, overrides: &[(String, Given)], t: f64) -> Result<ModelView, InkError> {
        Self::load_for(registry, path, overrides, t, false, &[], false)
    }

    /// Only for a query at the load pose. A wire needed at other poses
    /// requires [Self::load_in] or [Self::load_for_claims].
    pub fn load_pose(registry: &'static Registry, path: &Path, overrides: &[(String, Given)]) -> Result<ModelView, InkError> {
        Self::loaded(Doc::load_pose(registry, path, overrides)?, path, 0.)
    }

    pub fn load_with_construction(registry: &'static Registry, path: &Path, overrides: &[(String, Given)], t: f64) -> Result<ModelView, InkError> {
        Self::load_for(registry, path, overrides, t, false, &[], true)
    }

    pub fn load_importing(registry: &'static Registry, path: &Path, overrides: &[(String, Given)], t: f64, dirs: &[PathBuf]) -> Result<ModelView, InkError> {
        Self::load_for(registry, path, overrides, t, false, dirs, false)
    }

    pub fn load_importing_with_construction(registry: &'static Registry, path: &Path, overrides: &[(String, Given)], t: f64, dirs: &[PathBuf]) -> Result<ModelView, InkError> {
        Self::load_for(registry, path, overrides, t, false, dirs, true)
    }

    pub fn load_for_claims(registry: &'static Registry, path: &Path, overrides: &[(String, Given)], t: f64) -> Result<ModelView, InkError> {
        Self::load_for(registry, path, overrides, t, true, &[], false)
    }

    /// Keep the loaded model before running checks. Packages can mutate the
    /// whole view (including which on-demand providers are wanted). Rebuild
    /// the claims context only after the check has released its copy.
    pub fn claims_snapshot(&self) -> impl FnOnce() -> Result<ModelView, InkError> + use<> {
        let path = self.path.clone();
        let t = self.ctx.t;
        let mut doc = self.doc.clone();
        move || {
            let path = path.ok_or_else(|| InkError::msg("claims need a file"))?;
            doc.claim_materials = true;
            Self::loaded(doc, &path, t)
        }
    }

    fn load_for(
        registry: &'static Registry,
        path: &Path,
        overrides: &[(String, Given)],
        t: f64,
        claim_materials: bool,
        dirs: &[PathBuf],
        record_construction: bool,
    ) -> Result<ModelView, InkError> {
        let doc = if record_construction {
            Doc::read_file_with_construction(registry, path, overrides, claim_materials, dirs)
        } else {
            Doc::read_file(registry, path, overrides, claim_materials, dirs)
        }
        .map_err(|(e, _)| e)?;
        Self::loaded(doc, path, t)
    }

    fn loaded(doc: Doc, path: &Path, t: f64) -> Result<ModelView, InkError> {
        let overrides = doc.overrides.clone();
        let (ctx, unsolved, zone_reaches) = if doc.refused.is_empty() {
            let (ctx, unsolved) = doc.ctx_at(&overrides, t)?;
            doc.check_conditions(&ctx, None, &unsolved.iter().map(|u| u.0).collect::<Vec<_>>(), false, None)?;
            let zr = zones_bounded(&doc, &ctx)?;
            (ctx, unsolved, zr)
        } else {
            (Ctx::new(t, Vec::new()), Vec::new(), Vec::new())
        };
        let mut view = ModelView { path: Some(path.to_path_buf()), overrides, unsolved, ..ModelView::new(doc, ctx) };
        for (f, r) in zone_reaches {
            if !r.stopped {
                let key = (f, view.scope(&[f]));
                view.answers.reaches.insert(key, r);
            }
        }
        Ok(view)
    }

    /// [`Doc::laid_for`], of each target asked for.
    pub fn laid_for<'a>(self, targets: impl IntoIterator<Item = &'a str>) -> Result<ModelView, InkError> {
        if !targets.into_iter().any(|t| self.doc.lacks_wires(t)) {
            return Ok(self);
        }
        let path = self.path.clone().unwrap_or_default();
        Ok(ModelView { path: self.path.clone(), ..Self::loaded(self.doc.with_wires()?, &path, self.ctx.t)? })
    }

    pub fn reload(&self, changes: &[(String, Given)]) -> Result<ModelView, InkError> {
        let v = self.reload_at(changes, self.ctx.t)?;
        if let Some((_, e)) = v.unsolved.first() {
            return Err(e.clone());
        }
        Ok(v)
    }

    pub fn reload_at(&self, changes: &[(String, Given)], t: f64) -> Result<ModelView, InkError> {
        self.reload_at_reading(changes, t, |_| Ok(()))
    }

    /// Report the inputs even if loading failed, so a watcher can notice a repair.
    pub fn reload_at_reading(&self, changes: &[(String, Given)], t: f64, read: impl FnMut(&(PathBuf, Option<u128>)) -> Result<(), InkError>) -> Result<ModelView, InkError> {
        let path = self.path.as_ref().ok_or_else(|| InkError::msg("only a model loaded from a file can be reloaded with other params"))?;
        let mut overrides = self.overrides.clone();
        for (k, g) in changes {
            let mut next = g.clone();
            if next.unit.is_none() && next.text.is_none() && next.case.is_none() {
                next.unit = self.doc.param_unit(k);
            }
            match overrides.iter_mut().find(|(n, _)| n == k) {
                Some((_, was)) => *was = next,
                None => overrides.push((k.clone(), next)),
            }
        }
        let result = Doc::read_file(self.doc.registry, path, &overrides, self.doc.claim_materials, self.doc.given_import_dirs());
        match &result {
            Ok(doc) => doc.files_to_watch().try_for_each(read)?,
            Err((_, files)) => files.iter().try_for_each(read)?,
        }
        Self::loaded(result.map_err(|(e, _)| e)?, path, t)
    }

    pub fn want(&mut self, roots: &[u32]) -> Result<(), InkError> {
        self.provide(roots, false)
    }

    /// Get the inputs of a claim or a placed field in dependency order.
    /// A motion search retries only the solves that read time. Continue
    /// past those so a later fixed refusal cannot be lost.
    pub(crate) fn want_for(&mut self, roots: &[u32], retry_t: bool) -> Result<(), InkError> {
        // A dynamics provider may narrow the inputs it needs for its
        // own solve. The magnitude checks still read the densities
        // derived from published masses throughout the claim.
        let mut fields = roots.to_vec();
        for i in self.doc.solves_read(roots) {
            let solve = &self.doc.solves[i];
            if self.doc.ext[solve.ext].package == "mass" {
                fields.push(self.doc.g.var(crate::graph::Var::Param(solve.owns[0] as u32)));
            }
        }
        self.provide(&fields, retry_t)?;
        if let Some(why) = &self.doc.either
            && roots.iter().any(|&r| self.doc.is_estimate(r))
        {
            return Err(InkError::msg(format!("it is an estimate, and {why}")));
        }
        match self.refusal_for(roots, retry_t) {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn provide(&mut self, roots: &[u32], retry_t: bool) -> Result<(), InkError> {
        if self.doc.solves.iter().all(|s| !s.on_demand) {
            return self.doc.check_magnitudes(&self.ctx, self.motion, &self.unsolved_solves(), false, Some(roots));
        }
        self.doc.want(roots);
        let behind = self.doc.solves_behind(roots);
        let ids: Vec<usize> = behind.keys().copied().collect();
        self.doc.want_solves(&ids);
        for (i, reads) in behind {
            let s = &self.doc.solves[i];
            if !s.on_demand {
                continue;
            }
            self.unsolved.retain(|(j, _)| *j != i);
            let ranged = reads.iter().copied().find(|&k| self.ctx.p_spans.get(k as u32).is_some());
            let shown = (!self.ctx.p_spans.is_empty()).then(|| self.doc.show_guard(i, &self.ctx)).flatten();
            let result = if let Some(shown) = shown {
                Self::mark_guard(&mut self.ctx, &s.owns, shown.is_ok());
                shown.map_err(|m| self.doc.solve_error(i, m))
            } else if let Some(k) = ranged.filter(|_| !s.owns.iter().all(|&o| self.ctx.p_spans.is_derived(o as u32))) {
                let what: Vec<String> = s.owns.iter().map(|&o| format!("'{}'", self.doc.params[o].name)).collect();
                Err(InkError {
                    hint: Some(self.doc.at_one_value(&[k], &self.ctx.p_spans)),
                    open: Some(crate::Open::Outside),
                    ..self.doc.solve_error(
                        i,
                        format!(
                            "{} is found at one value of each param, but reads ranged '{}'. That value says nothing of the rest of its range",
                            what.join(", "),
                            self.doc.params[k].name
                        ),
                    )
                })
            } else {
                self.doc.provide_one(i, &mut self.ctx.params, self.ctx.t).map_err(|m| self.doc.solve_error(i, m))
            };
            if let Err(e) = result {
                self.unsolved.push((i, e.clone()));
                if !(retry_t && s.on_t) {
                    return Err(e);
                }
            }
        }
        self.doc.check_magnitudes(&self.ctx, self.motion, &self.unsolved_solves(), false, Some(roots))
    }

    pub fn mass_refusals(&mut self) -> Vec<(Vec<usize>, InkError)> {
        self.mass_checks().into_iter().filter(|(_, impossible, _)| *impossible).map(|(k, _, e)| (k, e)).collect()
    }

    pub fn mass_checks(&mut self) -> Vec<(Vec<usize>, bool, InkError)> {
        use rayon::prelude::*;
        let demand: Vec<usize> = (0..self.doc.solves.len()).filter(|&i| self.doc.solves[i].on_demand).collect();
        if demand.is_empty() {
            return Vec::new();
        }
        let reads: Vec<usize> = demand.iter().flat_map(|&i| self.doc.solves[i].reads.clone()).collect();
        self.doc.want_params(&reads);
        self.doc.settle_masses(&demand);

        // Partition `demand` into topological dependency waves (`doc.solves` is already topologically sorted).
        // Only `"mass"` feasibility checks are run in parallel within a wave: non-mass providers (such as
        // multi-actuator `effort` checks) share whole-assembly inertia integrals via the in-memory `KEPT`
        // cache and would duplicate that work if run concurrently.
        let deps: Vec<Vec<usize>> = demand.iter().map(|&i| self.doc.solves_under(&self.doc.solves[i].reads)).collect();
        let mut wave_of: std::collections::HashMap<usize, usize> = std::collections::HashMap::with_capacity(demand.len());
        let mut waves: Vec<Vec<usize>> = Vec::new();
        for (pos, &i) in demand.iter().enumerate() {
            let w = deps[pos].iter().filter_map(|j| wave_of.get(j).map(|&jw| jw + 1)).max().unwrap_or(0);
            wave_of.insert(i, w);
            if w >= waves.len() {
                waves.resize_with(w + 1, Vec::new);
            }
            waves[w].push(pos);
        }

        let mut unresolved = std::collections::HashSet::new();
        let mut outcomes: Vec<Option<(Vec<usize>, bool, InkError)>> = vec![None; demand.len()];

        let needed: std::collections::HashSet<_> = deps.iter().flatten().copied().collect();
        for wave in waves {
            // Apply dependencies in solve order, checking the exact inputs again.
            for &pos in &wave {
                for &j in &deps[pos] {
                    if self.doc.solves[j].on_demand {
                        let _ = self.doc.provide_one(j, &mut self.ctx.params, self.ctx.t);
                    }
                }
            }

            let mut parallel_mass = Vec::new();
            let mut sequential = Vec::new();
            for &pos in &wave {
                let i = demand[pos];
                let solve = &self.doc.solves[i];
                let is_mass = self.doc.ext[solve.ext].package == "mass";
                let inner = deps[pos].iter().find(|j| unresolved.contains(*j));
                if let Some(&j) = inner.filter(|_| is_mass) {
                    let name = self.doc.ext[self.doc.solves[j].ext].form.name().to_string();
                    let why = crate::Refused::from(format!("published mass feasibility depends on an unresolved inner mass ({name})"));
                    unresolved.insert(i);
                    outcomes[pos] = Some((solve.owns.clone(), false, self.doc.solve_error(i, why)));
                } else if is_mass {
                    let p = self.doc.ext[solve.ext].form.provider(&self.doc).expect("a solve provides params");
                    let inputs = self.doc.measurement_inputs(i, &self.ctx.params, self.ctx.t);
                    parallel_mass.push((pos, i, p, inputs));
                } else {
                    sequential.push((pos, i));
                }
            }

            if !parallel_mass.is_empty() {
                let measurements: Vec<_> = parallel_mass.iter().map(|&(_, i, ..)| i).filter(|i| needed.contains(i)).collect();
                let params_snap = &self.ctx.params;
                let t = self.ctx.t;
                let results: Vec<_> = if parallel_mass.len() == 1 {
                    parallel_mass.into_iter().map(|(pos, i, p, inputs)| (pos, i, p.feasibility(params_snap, t, inputs.as_deref()))).collect()
                } else {
                    parallel_mass.into_par_iter().map(|(pos, i, p, inputs)| (pos, i, p.feasibility(params_snap, t, inputs.as_deref()))).collect()
                };
                self.doc.measure_wave(&measurements, params_snap, t);
                for (pos, i, status) in results {
                    let (impossible, why) = match status {
                        Err(m) => (m.open != Some(crate::Open::Stopped), m),
                        Ok(Some(m)) => (false, crate::Refused::from(m)),
                        Ok(None) => continue,
                    };
                    unresolved.insert(i);
                    outcomes[pos] = Some((self.doc.solves[i].owns.clone(), impossible, self.doc.solve_error(i, why)));
                }
            }

            for (pos, i) in sequential {
                let solve = &self.doc.solves[i];
                let p = self.doc.ext[solve.ext].form.provider(&self.doc).expect("a solve provides params");
                let inputs = self.doc.measurement_inputs(i, &self.ctx.params, self.ctx.t);
                let status = p.feasibility(&self.ctx.params, self.ctx.t, inputs.as_deref());
                let (impossible, why) = match status {
                    Err(m) => (m.open != Some(crate::Open::Stopped), m),
                    Ok(Some(m)) => (false, crate::Refused::from(m)),
                    Ok(None) => continue,
                };
                unresolved.insert(i);
                outcomes[pos] = Some((solve.owns.clone(), impossible, self.doc.solve_error(i, why)));
            }
        }
        outcomes.into_iter().flatten().collect()
    }

    pub(crate) fn unsolved_solves(&self) -> Vec<usize> {
        self.unsolved.iter().map(|u| u.0).collect()
    }

    pub fn unsolved_params(&self) -> Vec<usize> {
        let failed = self.unsolved_solves();
        let d = &self.doc;
        (0..d.solves.len()).filter(|&i| d.solves_under(&d.solves[i].owns).iter().any(|j| failed.contains(j))).flat_map(|i| d.solves[i].owns.clone()).collect()
    }

    pub fn refusal(&self, roots: &[u32]) -> Option<InkError> {
        self.refusal_for(roots, false)
    }

    fn refusal_for(&self, roots: &[u32], retry_t: bool) -> Option<InkError> {
        if self.unsolved.is_empty() {
            return None;
        }
        let solves = self.doc.solves_read(roots);
        self.unsolved.iter().find(|(i, _)| solves.contains(i) && !(retry_t && self.doc.solves[*i].on_t)).map(|(_, e)| e.clone())
    }

    pub fn set_motion(&mut self, span: Option<(f64, f64)>) -> Result<(), InkError> {
        if let Some((a, b)) = span
            && !(a < b && a.is_finite() && b.is_finite())
        {
            return Err(InkError::msg("a time span needs finite a < b"));
        }
        self.doc.covers_t(self.ctx.t, span)?;
        if let Some((a, b)) = span
            && !(a <= self.ctx.t && self.ctx.t <= b)
        {
            self.set_moment(a)?;
        }
        if span.is_some() {
            self.doc.check_conditions(&self.ctx, span, &self.unsolved_solves(), false, None)?;
            zones_bounded(&self.doc, &Ctx { t_span: span, ..self.ctx.clone() })?;
            self.t_param();
        }
        self.motion = span;
        Ok(())
    }

    pub fn t_param(&mut self) -> u32 {
        if let Some(k) = self.t_param {
            return k;
        }
        self.doc.add_param(crate::Param { name: "t".into(), default: self.ctx.t, tol: None });
        let k = self.doc.params.len() - 1;
        if self.ctx.params.len() <= k {
            self.ctx.params.resize(k + 1, f64::NAN);
        }
        self.ctx.params[k] = self.ctx.t;
        self.t_param = Some(k as u32);
        k as u32
    }

    pub fn set_moment(&mut self, t: f64) -> Result<(), InkError> {
        if self.ctx.t == t {
            return Ok(());
        }
        self.doc.covers_t(t, None)?;
        let guard = |doc: &Doc, i: usize| crate::estimate::Estimate::of(&doc.ext[doc.solves[i].ext]).is_some();
        let again: Vec<usize> = (0..self.doc.solves.len()).filter(|&i| self.doc.solves[i].on_t && (self.doc.provided_always(i) || guard(&self.doc, i))).collect();
        if !again.is_empty() {
            let (ctx, unsolved) = if self.ctx.p_spans.is_empty() {
                self.doc.ctx_at(&self.overrides, t)?
            } else {
                if !again.iter().all(|&i| guard(&self.doc, i)) {
                    let ks: Vec<usize> = self.ctx.p_spans.iter().filter(|p| !p.derived).map(|p| p.k as usize).collect();
                    return Err(InkError::msg(format!(
                        "a solve that reads t is not solved again over ranged params at each step: {}",
                        self.doc.at_one_value(&ks, &self.ctx.p_spans)
                    )));
                }
                let mut ctx = Ctx { t, ..self.ctx.clone() };
                let mut unsolved: Vec<(usize, InkError)> = self.unsolved.iter().filter(|(j, _)| !again.contains(j)).cloned().collect();
                for &i in &again {
                    let shown = self.doc.show_guard(i, &ctx).expect("a guard");
                    Self::mark_guard(&mut ctx, &self.doc.solves[i].owns, shown.is_ok());
                    if let (Err(m), true) = (shown, self.doc.provided_always(i)) {
                        unsolved.push((i, self.doc.solve_error(i, m)));
                    }
                }
                (ctx, unsolved)
            };
            if !self.doc.claim_materials {
                self.doc.check_magnitudes(&ctx, None, &unsolved.iter().map(|u| u.0).collect::<Vec<_>>(), false, None)?;
            }
            (self.ctx, self.unsolved) = (ctx, unsolved);
            self.answers.outcomes.clear();
        } else {
            let was = std::mem::replace(&mut self.ctx.t, t);
            if !self.doc.claim_materials
                && let Err(e) = self.doc.check_magnitudes(&self.ctx, None, &self.unsolved_solves(), false, None)
            {
                self.ctx.t = was;
                return Err(e);
            }
        }
        let on_t: Vec<u32> = (0..self.doc.solves.len()).filter(|&i| self.doc.solves[i].on_t).flat_map(|i| self.doc.solves[i].owns.iter().map(|&k| k as u32)).collect();
        let g = &self.doc.g;
        let memo = std::cell::RefCell::new(std::mem::take(&mut self.timeless));
        let still = |f: &u32| *memo.borrow_mut().entry(*f).or_insert_with(|| !g.depends_on(*f, |v| v == Var::T || matches!(v, Var::Param(k) if on_t.contains(&k))));
        self.answers.reaches.retain(|k, _| still(&k.0));
        self.answers.boxes.retain(|k, _| still(&k.0));
        self.answers.tapes.retain(|k, _| still(&k.0));
        self.answers.found.retain(|k, _| still(&k.0.1) && k.0.2.iter().all(still));
        let doc = &self.doc;
        self.answers.outcomes.retain(|k, _| doc.ext_form(Some(k.0.0), &k.0.1).is_none_or(|e| doc.form_motion_inputs(e).iter().all(still)));
        self.timeless = memo.into_inner();
        Ok(())
    }
}
