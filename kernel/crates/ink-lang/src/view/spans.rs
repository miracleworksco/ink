use super::load::zones_bounded;
use super::{Answers, ClaimScope, ModelView};
use crate::InkError;
use ink_core::eval::Ctx;
use ink_core::graph::{Node, Var};
use ink_core::tape::Tape;

struct OverRanged {
    provider: std::sync::Arc<dyn crate::ParamProvider>,
    owns: [u32; 1],
    reads: Vec<u32>,
}

impl ink_core::eval::Derive for OverRanged {
    fn owns(&self) -> &[u32] {
        &self.owns
    }
    fn reads(&self) -> &[u32] {
        &self.reads
    }
    fn derive(&self, ctx: &mut Ctx) {
        let ranged: Vec<(usize, (f64, f64))> = self.reads.iter().filter_map(|&k| ctx.p_spans.get(k).map(|s| (k as usize, s))).collect();
        if let Some(Ok((value, band))) = self.provider.over_ranged(&ctx.params, ctx.t, &ranged) {
            ctx.p_spans.set_span(self.owns[0], band);
            ctx.params[self.owns[0] as usize] = value;
        }
    }
    fn rates(&self, _: &Ctx) -> Vec<Vec<f64>> {
        vec![vec![0.0; self.reads.len()]]
    }
}

impl ModelView {
    pub fn stated(&self, fact: &crate::Stated) -> Result<(f64, Option<(f64, f64)>), String> {
        use ink_core::graph::{undefined_bin_over, undefined_un_over};
        let g = &self.doc.g;
        let range = |n| {
            let over = ink_core::eval::eval_interval_scope(&Tape::new(g, n), &self.ctx, [ink_core::interval::I::point(0.0); 3], None);
            [over.lo, over.hi]
        };
        if let Some(why) = crate::validity::numbers(&self.doc, &self.ctx, &[fact.value]) {
            return Err(why);
        }
        if let Some(k) = self.doc.params_read(&[fact.value]).into_iter().find(|&k| self.doc.solves.iter().any(|s| s.owns.contains(&k))) {
            return Err(format!("it reads '{}', which ink works out at a run (a solve, an estimate): a fact does not read one yet", self.doc.params[k].name));
        }
        if g.may_lack_a_result(fact.value) {
            for n in g.reachable(&[fact.value]) {
                let lacks = match g.nodes[n as usize] {
                    Node::Un(ink_core::graph::UnOp::Sqrt, a) if range(a)[0] < 0.0 => Some("the square root of a negative"),
                    Node::Un(op, a) => undefined_un_over(op, range(a)),
                    Node::Bin(op, a, b) => undefined_bin_over(op, range(a), range(b)),
                    _ => None,
                };
                if let Some(what) = lacks {
                    return Err(format!("{what}, or what may be one, is in it"));
                }
            }
        }
        let ([low, high], value) = (range(fact.value), self.doc.scalar(fact.value, &self.ctx));
        if !(value.is_finite() && low.is_finite() && high.is_finite()) {
            return Err(format!("it is somewhere from {low} to {high}"));
        }
        Ok((value, (!self.ranged_reads(&[fact.value]).is_empty()).then_some((low, high))))
    }

    pub fn declared_spans(&self) -> Result<Vec<(usize, (f64, f64))>, InkError> {
        let mut out = Vec::new();
        for (k, p) in self.doc.params.iter().enumerate().filter(|(_, p)| p.tol.is_some()) {
            let band = p.band(self.ctx.params[k]).ok_or_else(|| InkError::msg(format!("'{}': its tolerance band around {} overflows", p.name, self.ctx.params[k])))?;
            out.push((k, band));
        }
        Ok(out)
    }

    pub fn cannot_range(&self, k: usize) -> Option<InkError> {
        let name = &self.doc.params[k].name;
        if let Some(site) = self.doc.materialized(k) {
            let (what, or) = match self.doc.ranged.iter().any(|r| r.0 == k) {
                true => ("(ranged lo hi)", ""),
                false => ("ranged (a tolerance)", ", remove its (tol lo hi), or check at the values with --nominal"),
            };
            return Some(InkError {
                hint: Some(format!("make that use symbolic (a field of the param, not a number at load time){or}")),
                ..InkError::msg(format!("'{name}' is {what}, but its value is used at load time at {site}, where it becomes one fixed number. No proof there covers its range"))
            });
        }
        let providers = self.doc.providers();
        if let Some(p) = providers.owner(k) {
            return Some(InkError::msg(format!("'{name}' is solved by '{}', so it has no range of its own", p.name())));
        }
        None
    }

    pub fn ranged_reads(&self, nodes: &[u32]) -> Vec<(u32, (f64, f64))> {
        let spans = &self.ctx.p_spans;
        if spans.is_empty() {
            return Vec::new();
        }
        let mut ks: Vec<u32> = self
            .doc
            .g
            .reachable(nodes)
            .into_iter()
            .filter_map(|n| match self.doc.g.nodes[n as usize] {
                Node::Var(Var::Param(k)) if spans.get(k).is_some() => Some(k),
                _ => None,
            })
            .flat_map(|k| spans.sources(k))
            .collect();
        ks.sort_unstable();
        ks.dedup();
        ks.into_iter().filter_map(|k| Some((k, spans.get(k)?))).collect()
    }

    pub fn scope_question(&mut self) -> Result<(), InkError> {
        if self.doc.ranged.iter().all(|&(k, r)| self.ctx.p_spans.get(k as u32) == Some(r)) {
            return Ok(());
        }
        let given: Vec<(usize, (f64, f64))> = self.ctx.p_spans.iter().filter(|p| !p.derived).map(|p| (p.k as usize, p.span)).collect();
        self.set_param_spans(&given)
    }

    pub fn certified(&self) -> Vec<u32> {
        let (spans, mut out) = (&self.ctx.p_spans, Vec::new());
        for s in &self.doc.solves {
            let own: Vec<u32> = out.iter().copied().chain(s.owns.iter().map(|&u| u as u32)).collect();
            if s.owns.iter().all(|&u| spans.is_derived(u as u32))
                && crate::estimate::Estimate::of(&self.doc.ext[s.ext]).is_none()
                && self.doc.inexact(&self.doc.form_inputs(&self.doc.ext[s.ext]), &own).solved.is_empty()
            {
                out.extend(s.owns.iter().map(|&u| u as u32));
            }
        }
        out
    }

    pub fn scope_spans(&self, spans: &[(usize, (f64, f64))]) -> Result<ink_core::eval::ParamSpans, InkError> {
        let spans: Vec<(usize, (f64, f64))> = spans.iter().filter(|s| !self.doc.ranged.iter().any(|r| r.0 == s.0)).chain(&self.doc.ranged).copied().collect();
        let spans = &spans[..];
        for &(k, (lo, hi)) in spans {
            if !(lo <= hi && lo.is_finite() && hi.is_finite()) {
                return Err(InkError::msg(format!("'{}': a range needs finite lo <= hi, got {lo}:{hi}", self.doc.params[k].name)));
            }
            if let Some(e) = self.cannot_range(k) {
                return Err(e);
            }
            if let Some(((a, b), site)) = self.doc.covered(k)
                && !(a <= lo && hi <= b)
            {
                return Err(InkError {
                    hint: Some(format!("range it within {a}..{b}, or widen its band where it is declared")),
                    ..InkError::msg(format!("'{}' is ranged over {lo}..{hi}, beyond {a}..{b}, the band a box found at load at {site} holds over", self.doc.params[k].name))
                });
            }
        }
        let mut ctx = Ctx { p_spans: ink_core::eval::ParamSpans::new(spans.iter().map(|&(k, s)| (k as u32, s))), ..self.ctx.clone() };
        let doc = &self.doc;
        for (i, s) in doc.solves.iter().enumerate().filter(|&(i, _)| doc.provided_always(i)) {
            let e = &doc.ext[s.ext];
            let Some(p) = e.form.provider(doc) else { continue };
            let ranged: Vec<usize> = s.reads.iter().copied().filter(|&k| ctx.p_spans.get(k as u32).is_some()).collect();
            if ranged.is_empty() {
                continue;
            }
            let names = ranged.iter().map(|&k| format!("'{}'", doc.params[k].name)).collect::<Vec<_>>().join(", ");
            let what = format!("{} '{}' depends on ranged {names}", e.head, e.form.name());
            let hint = Some(doc.at_one_value(&ranged, &ctx.p_spans));
            for &u in p.owns() {
                if let Some(site) = doc.materialized(u) {
                    return Err(InkError {
                        hint,
                        ..InkError::msg(format!(
                            "{what}, but what it solves, '{}', is used at load time at {site}, where it is one number. No proof there covers the range",
                            doc.params[u].name
                        ))
                    });
                }
            }
            if crate::estimate::Estimate::of(e).is_some() {
                if !(s.on_t && self.motion.is_some()) {
                    doc.show_guard(i, &ctx).expect("a guard").map_err(|m| InkError { hint, ..InkError::msg(format!("{what}: {m}")) })?;
                }
                continue;
            }
            if let [own] = p.owns()
                && let Some(over) = p.over_ranged(&ctx.params, ctx.t, &ranged.iter().filter_map(|&k| ctx.p_spans.get(k as u32).map(|s| (k, s))).collect::<Vec<_>>())
            {
                let (value, band) = over.map_err(|r| InkError { hint: hint.clone(), open: r.open, ..InkError::msg(format!("{what}: {}", r.why)) })?;
                ctx.params[*own] = value;
                let derive = OverRanged { provider: p.clone(), owns: [*own as u32], reads: ranged.iter().map(|&k| k as u32).collect() };
                ctx.p_spans = ctx.p_spans.derived(std::sync::Arc::new(derive), &[(*own as u32, band)]);
                continue;
            }
            return Err(InkError { hint, ..InkError::msg(format!("{what}, and what it solves has no proven range: it sets its params at single values only")) });
        }
        if !ctx.p_spans.is_empty() {
            doc.check_conditions(&ctx, self.motion, &self.unsolved_solves(), false, None)?;
            zones_bounded(doc, &ctx)?;
        }
        Ok(ctx.p_spans)
    }

    pub fn set_param_spans(&mut self, spans: &[(usize, (f64, f64))]) -> Result<(), InkError> {
        let nominal = self.ctx.p_spans.is_empty();
        self.ctx.p_spans = self.scope_spans(spans)?;
        self.reshow_guards();
        // A check asks about the same bodies again after setting the claim
        // scope. At nominal values the geometry keys already include every
        // time and parameter read, including any guard we just recomputed.
        if nominal && self.ctx.p_spans.is_empty() {
            self.answers.found.clear();
            self.answers.outcomes.clear();
        } else {
            self.answers = Answers::default();
        }
        Ok(())
    }

    fn reshow_guards(&mut self) {
        for i in 0..self.doc.solves.len() {
            if !self.doc.provided_always(i) || crate::estimate::Estimate::of(&self.doc.ext[self.doc.solves[i].ext]).is_none() {
                continue;
            }
            let shown = match self.ctx.p_spans.is_empty() {
                false => self.doc.show_guard(i, &self.ctx).expect("a guard"),
                true => self.doc.provide_one(i, &mut self.ctx.params, self.ctx.t).map_err(|r| r.why),
            };
            Self::mark_guard(&mut self.ctx, &self.doc.solves[i].owns, shown.is_ok());
            self.unsolved.retain(|(j, _)| *j != i);
            if let Err(m) = shown {
                self.unsolved.push((i, self.doc.solve_error(i, m)));
            }
        }
    }

    pub(super) fn mark_guard(ctx: &mut Ctx, owns: &[usize], holds: bool) {
        let marker = if holds { 0.0 } else { f64::NAN };
        for &k in owns {
            ctx.params[k] = marker;
        }
    }

    pub fn set_claim_scope(&mut self, scope: &ClaimScope) -> Result<(), InkError> {
        self.by_file = scope.by_file.then_some(self.ctx.t);
        if self.by_file.is_some() && self.doc.spans_hull().is_some() {
            self.t_param();
        }
        self.set_motion(scope.motion)?;
        self.set_param_spans(&scope.spans)?;
        if self.doc.claim_materials && self.ctx.p_spans.is_empty() && scope.motion.is_none() && !(scope.by_file && self.doc.spans_hull().is_some()) {
            self.doc.check_magnitudes(&self.ctx, None, &self.unsolved_solves(), false, None)?;
        }
        Ok(())
    }

    pub fn unspanned_moment(&self) -> Option<f64> {
        self.by_file.filter(|_| self.motion.is_none())
    }

    pub fn motion_of(&mut self, file: crate::Scope) -> Result<(), InkError> {
        self.motion_over(self.doc.span_of(file))
    }

    pub fn motion_over(&mut self, span: Option<(f64, f64)>) -> Result<(), InkError> {
        let Some(t) = self.by_file else { return Ok(()) };
        if span == self.motion {
            return Ok(());
        }
        self.set_moment(t)?;
        self.set_motion(span)
    }
}
