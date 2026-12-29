use super::*;
use crate::graph::{MotionRead, OffsetRead};
use std::sync::Arc;

pub(super) const USE_IN_FIELDS: &str = "use it in fields (placements, shapes, claims), where answers that read it are measured. (A study's load may read it: \
    (load NAME (force FX FY FZ) ...) with a reaction's or a tension's components, taken at the motion's worst moment when the study is asked)";

pub(super) fn sampled_from(samples: &[Arc<crate::grid::Source>]) -> String {
    samples.iter().map(|s| format!("{} of {} at {}", s.kind, s.what, s.at)).collect::<Vec<_>>().join("; ")
}

const TYPICAL: &str = "typical strength: ";
/// On what is worked out from numbers that are themselves worked out: whatever reads it is an estimate, by this reason.
const ESTIMATED: &str = "estimated: ";

/// Why what is tagged so is an estimate, if the tag says that.
pub(crate) fn estimate(tag: &str) -> Option<&str> {
    tag.strip_prefix(ESTIMATED)
}

const EITHER: &str = "\u{1}either ";

/// A number that may be another, as a record holds it until something reads it, and as it is read.
pub(crate) fn either_said(x: f64, why: &str) -> String {
    format!("{EITHER}{x:?} {why}")
}

pub(crate) fn either_read(text: &str) -> Option<(f64, &str)> {
    let (x, why) = text.strip_prefix(EITHER)?.split_once(' ')?;
    Some((x.parse().ok()?, why))
}

#[derive(Clone, Debug, Default)]
pub struct Inexact {
    pub samples: Vec<Arc<crate::grid::Source>>,
    pub solved: Vec<u32>,
    pub unsettled: Vec<(u32, String)>,
    pub notes: Vec<String>,
    pub left_out: Vec<String>,
    pub typical: Vec<String>,
    /// Why what it reads is an estimate (`Doc::estimated`).
    pub estimated: Vec<String>,
    /// Each `(offset-shape f d)` read whose f is not shown to be a distance, so the shape built (f - d) is not
    /// the one the spec says: why, as `ink check` warns it.
    pub offsets: Vec<String>,
}

impl Inexact {
    pub(crate) fn only_features(&self) -> bool {
        !self.estimated.is_empty() && self.estimated.iter().all(|s| s.starts_with("feature ")) && !self.inexact_geometry()
    }

    pub fn any(&self) -> bool {
        self.inexact_geometry() || !self.estimated.is_empty()
    }

    /// An estimate tag alone (for example, a wire's calculated rest)
    /// qualifies the physical answer, but leaves a definite field to box.
    pub(crate) fn inexact_geometry(&self) -> bool {
        !self.samples.is_empty() || !self.solved.is_empty() || !self.typical.is_empty() || !self.offsets.is_empty()
    }
}

impl Doc {
    /// What `roots` read that is not exact, each offset's shortfall judged in `ctx`, the context its answers are
    /// proven in: the moment or span (--t, --t-span, the claim's motion), a case's values, the params' spans. An
    /// offset that grows at the load's values may shrink there, where its field is no distance.
    pub fn inexact(&self, roots: &[NodeId], certified: &[u32], ctx: &Ctx) -> Inexact {
        let mut x = Inexact { offsets: self.offsets_read(roots, ctx), ..self.inexact_inputs(roots, certified) };
        if self.as_measured() {
            x.estimated.extend(self.built_on());
        }
        // One of two designs may be meant, and what is measured is measured of one.
        x.estimated.extend(self.either.clone().filter(|_| self.unfounded.is_some()));
        x
    }

    /// Is a number measured on an estimate a number like any other to this load (`Origin::as_measured`)?
    fn as_measured(&self) -> bool {
        self.source.as_ref().is_some_and(|s| s.as_measured)
    }

    /// Notes that the load takes a number from what is an estimate, by these reasons. Is it to be a plain one?
    pub(crate) fn measures(&self, estimated: &[String]) -> bool {
        self.measured.borrow_mut().extend(estimated.iter().cloned());
        !estimated.is_empty() && self.as_measured()
    }

    /// What every answer of such a load rests on.
    fn built_on(&self) -> Vec<String> {
        let mut whys: Vec<String> = self.measured.borrow().iter().map(|why| format!("the design is built by a number measured on an estimate: {why}")).collect();
        whys.sort();
        whys
    }

    pub(super) fn say_measured(&mut self) {
        if self.as_measured() {
            let whys = self.built_on();
            whys.into_iter().for_each(|why| self.warn_once(format!("{why}. Every answer about it is an estimate")));
        }
    }

    /// The caveat of each offset the roots read whose shape is not the spec's (`Doc::offset_shortfall`) in `ctx`. Not
    /// polarity-aware: a grown shape too small makes a disjoint claim unsafe and a subset one safe, and "not proven,
    /// and why" is true of both.
    fn offsets_read(&self, roots: &[NodeId], ctx: &Ctx) -> Vec<String> {
        let read: HashSet<OffsetRead> = roots
            .iter()
            .flat_map(|&r| self.g.motion_reads(r))
            .filter_map(|r| match *r {
                MotionRead::Offset(o) if self.g.as_const(o.by) != Some(0.0) => Some(o),
                _ => None,
            })
            .collect();
        let mut out: Vec<String> = read
            .into_iter()
            .filter_map(|o| {
                let ctx = &self.on_clock(o.clock, ctx);
                let why = self.offset_shortfall(o.field, self.offset_distance(o.by, ctx), ctx)?;
                let c = &self.checks[o.written as usize];
                Some(format!("it reads an offset not shown to be the shape it says, {}: {}: {why}", c.site, c.text))
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// `ctx` at the moments `clock` gives.
    fn on_clock(&self, clock: Option<NodeId>, ctx: &Ctx) -> Ctx {
        let Some(clock) = clock else { return ctx.clone() };
        let t = eval::eval_interval_scope(&Tape::new(&self.g, clock), ctx, [ink_core::interval::I::ENTIRE; 3], None);
        Ctx { t: t.mid(), t_span: (t.lo < t.hi).then_some((t.lo, t.hi)), ..ctx.clone() }
    }

    /// What `inexact` reads other than offsets, which no context changes: sampled data, solved values, typical strengths.
    pub fn inexact_inputs(&self, roots: &[NodeId], certified: &[u32]) -> Inexact {
        let [typical, estimated] = self.tags_read(roots);
        if self.solves.is_empty() && self.g.grids.is_empty() {
            return Inexact { typical, estimated, ..Inexact::default() };
        }
        let mut all = roots.to_vec();
        let mut todo = self.params_read(roots);
        let mut seen = HashSet::new();
        let (mut solved, mut unsettled, mut notes) = (Vec::new(), Vec::new(), Vec::new());
        let mut left_out = Vec::new();
        while let Some(k) = todo.pop() {
            if !seen.insert(k) {
                continue;
            }
            for s in self.solves.iter().filter(|s| s.owns.contains(&k)) {
                if !certified.contains(&(k as u32)) {
                    solved.push(k as u32);
                    if let Some(why) = self.provided.borrow().get(&s.ext).and_then(|p| p.unsettled.clone()) {
                        unsettled.push((k as u32, why));
                    }
                    if let Some(p) = self.ext[s.ext].form.provider(self) {
                        if let Some(n) = p.note().filter(|n| !notes.contains(n)) {
                            notes.push(n);
                        }
                        if let Some(n) = p.left_out().filter(|n| !left_out.contains(n)) {
                            left_out.push(n);
                        }
                    }
                }
                let inputs = self.form_inputs(&self.ext[s.ext]);
                todo.extend(self.params_read(&inputs));
                all.extend(inputs);
            }
        }
        solved.sort_unstable();
        unsettled.sort_unstable();
        let mut samples = self.g.sources(&all);
        let mut grew = true;
        while grew {
            grew = false;
            for (found, from) in &self.found_from {
                if samples.iter().any(|x| Arc::ptr_eq(x, found)) {
                    for f in from {
                        if !samples.iter().any(|x| Arc::ptr_eq(x, f)) {
                            samples.push(f.clone());
                            grew = true;
                        }
                    }
                }
            }
        }
        let [typical, estimated] = if typical.is_empty() || estimated.is_empty() { self.tags_read(&all) } else { [typical, estimated] };
        Inexact { samples, solved, unsettled, notes, left_out, typical, estimated, offsets: Vec::new() }
    }

    /// `f` as an estimate, for a reason: so is every answer that reads it.
    pub(crate) fn estimated(&mut self, why: &str, f: NodeId) -> NodeId {
        self.g.tag(&format!("{ESTIMATED}{why}"), f)
    }

    /// Does it read an estimate, a value solved or one of a tag that says so?
    pub(crate) fn is_estimate(&self, f: NodeId) -> bool {
        !self.solves_read(&[f]).is_empty() || !self.tags_read(&[f])[1].is_empty()
    }

    /// The typical strengths `roots` read, and why anything they read is an estimate.
    fn tags_read(&self, roots: &[NodeId]) -> [Vec<String>; 2] {
        let (seen, found) = self.typical_seen.get();
        let found = found || self.g.tag_names[seen..].iter().any(|n| n.starts_with(TYPICAL) || n.starts_with(ESTIMATED));
        self.typical_seen.set((self.g.tag_names.len(), found));
        if !found {
            return Default::default();
        }
        let mut out: [Vec<String>; 2] = Default::default();
        for n in self.g.reachable(roots) {
            if let crate::graph::Node::Tag(t, _) = self.g.nodes[n as usize] {
                let name = &self.g.tag_names[t as usize];
                for (found, prefix) in out.iter_mut().zip([TYPICAL, ESTIMATED]) {
                    found.extend(name.strip_prefix(prefix).map(str::to_string));
                }
            }
        }
        out.iter_mut().for_each(|found| {
            found.sort();
            found.dedup();
        });
        out
    }

    pub(super) fn typical_strength(&mut self, record: &Data, key: &str, v: Value) -> Value {
        let Value::Field(f, said) = v else { return v };
        if !["yield", "tensile", "compressive", "bending"].contains(&key) {
            return Value::Field(f, said);
        }
        let Some(kinds) = record.get("strength-kind").and_then(|k| k.value().as_str().map(str::to_string)) else { return Value::Field(f, said) };
        let kind = kinds.split(';').map(str::trim).find_map(|p| p.strip_prefix(&format!("{key}:")).map(|k| k.trim().to_string()));
        match kind {
            Some(k) if k == "specification minimum" => Value::Field(f, said),
            k => {
                let field = |k: &str| record.get(k).and_then(|n| n.value().as_str().map(str::to_string));
                let name = field("evidence").and_then(|e| e.rsplit('#').next().map(str::to_string)).or_else(|| field("name")).unwrap_or_else(|| "a material".into());
                let what = format!("{TYPICAL}{name} {key} ({})", k.unwrap_or_else(|| "kind not given".into()));
                Value::Field(self.g.tag(&what, f), said)
            }
        }
    }

    pub(super) fn load_number(&self, e: &Sexp, f: NodeId) -> R<Option<f64>> {
        let (value, either) = self.load_settled(e, f)?;
        either.into_iter().for_each(|why| self.load_reads.note_either(why));
        Ok(value)
    }

    /// A number as the model loads, and why it may be another: a shape read at a point is known within its allowance. The load goes
    /// by one of its values, and what it makes of that one is shown for no other.
    pub(super) fn load_settled(&self, e: &Sexp, f: NodeId) -> R<(Option<f64>, Option<String>)> {
        self.exact_at_load(e, f)?;
        let value = self.load_value(f);
        let either = value
            .and_then(|_| self.within_allowance(f))
            .filter(|(all, _)| all.lo != all.hi)
            .map(|(all, k)| self.at_an_edge(&format!("a number the file goes by as it loads is anything from {} to {}", all.lo, all.hi), k));
        Ok((value, either))
    }

    /// Whether an `if` takes its first value: where that turns on such an allowance, nothing is shown of what it chose.
    pub(super) fn load_condition(&self, e: &Sexp, f: NodeId) -> R<Option<bool>> {
        self.exact_at_load(e, f)?;
        let Some(value) = self.load_value(f) else { return Ok(None) };
        if let Some((_, k)) = self.within_allowance(f).filter(|(all, _)| all.lo <= 0. && all.hi >= 0. && all.lo != all.hi) {
            self.load_reads.note_either(self.at_an_edge("an if the file goes by as it loads may go either way", k));
        }
        Ok(Some(value != 0.))
    }

    /// `f` jumps where it goes through 0 (a `select` by it, a comparison), or at every whole number. A claim is asked on both sides
    /// where an allowance may take it to either, but a wire is laid by one, and a box found by one.
    pub(super) fn jumps(&self, f: NodeId, at_wholes: bool) {
        if self.allowances.is_empty() || self.g.depends_on_spatial(f) {
            return;
        }
        if let Some((_, k)) = self.within_allowance(f).filter(|(all, _)| if at_wholes { all.lo.floor() != all.hi.floor() } else { all.lo < 0. && all.hi >= 0. }) {
            self.load_reads.note_jump(k, self.at_an_edge("a choice may go either way", k));
        }
    }

    /// `jumps`, of each choice in `f`.
    pub(super) fn jumps_in(&self, f: NodeId) {
        use crate::graph::Node;
        if self.allowances.is_empty() {
            return;
        }
        for n in self.g.reachable(&[f]) {
            match self.g.nodes[n as usize] {
                Node::Select(by, ..) => self.jumps(by, false),
                Node::Un(crate::graph::UnOp::Floor, of) => self.jumps(of, true),
                _ => {}
            }
        }
    }

    /// Why a wire may be laid by one side of a choice (`Doc::either`): one that something the design places reads, or that the load
    /// went by. What is only defined is no part of the design.
    pub(super) fn laid_by_one(&self) -> Option<String> {
        if self.assemblies.iter().all(|a| a.wirings.is_empty()) {
            return None;
        }
        let read = || {
            let placed = self.assemblies.iter().flat_map(|a| a.instances.iter().flat_map(|i| i.at.entries()));
            let parts = self.bodies.iter().flat_map(|b| std::iter::once(b.shape).chain(b.frames.iter().flat_map(|(_, f)| f.entries())));
            self.params_read(&placed.chain(parts).collect::<Vec<_>>())
        };
        self.load_reads.laid_by_one(read)
    }

    /// Why nothing, or nothing of its wires, is shown of this design: it is drawn by one of the values of a number.
    pub fn doubt(&self) -> Option<&str> {
        self.unfounded.as_deref().or(self.either.as_deref())
    }

    /// What is found at load of a shape that such a choice may change is found of one of its values.
    pub(super) fn found_by_one(&self, f: NodeId) {
        if let Some(why) = self.load_reads.jumped(&self.params_read(&[f])) {
            self.load_reads.note_either(why);
        }
    }

    fn at_an_edge(&self, what: &str, k: usize) -> String {
        format!(
            "{what}, at {}, within the '{}' it reads. Write the number in or, where a point on or very near a shape's edge picks a side of it, move the point clear of the edge",
            self.form_at, self.params[k].name
        )
    }

    /// What the number `f` may be as the model loads over the allowances it reads, and one of them. None where it reads none, for
    /// all that a decided `select`, `min` or `max` leaves out.
    fn within_allowance(&self, f: NodeId) -> Option<(ink_core::interval::I, usize)> {
        if self.allowances.is_empty() || self.g.constant_value(f).is_some() {
            return None;
        }
        let read = self.params_read(&[f]);
        let band: Vec<_> = self.allowances.iter().copied().filter(|(k, w)| *w != 0. && read.contains(k)).collect();
        if band.is_empty() {
            return None;
        }
        let tape = Tape::new(&self.g, f);
        let mut choices = vec![ink_core::tape::BOTH; tape.len()];
        let over = crate::claims::over_band_in(&self.load_reads.quietly(|| self.ctx_for(&[f])), &band);
        let all = crate::eval::eval_interval(&tape, &over, [ink_core::interval::I::point(0.); 3], Some(&mut choices));
        let left = tape.simplify(&choices);
        let reads = |k: usize| left.code.iter().any(|i| matches!(i.op, ink_core::tape::Op::Var(Var::Param(p)) if p as usize == k));
        band.iter().find(|b| reads(b.0)).map(|b| (all, b.0))
    }

    pub(super) fn exact_at_load(&self, e: &Sexp, f: NodeId) -> R<()> {
        // A constant reads no solve, sampled data or typical strength.
        if self.g.constant_value(f).is_some() {
            return Ok(());
        }
        // An offset's shape is exact as built, and may shape the model: only its spec is not shown.
        let x = self.inexact_inputs(&[f], &[]);
        if !x.any() || !x.inexact_geometry() && self.measures(&x.estimated) {
            return Ok(());
        }
        let what = match () {
            _ if !x.solved.is_empty() => "a solved value".to_string(),
            _ if !x.inexact_geometry() => format!("an estimate ({})", x.estimated.join("; ")),
            _ => format!("sampled data ({})", sampled_from(&x.samples)),
        };
        Err(self.err_hint(e, format!("this reads {what}, which cannot shape the model at load time (a list, a condition, a count, a form's setting)"), Some(USE_IN_FIELDS.into())))
    }

    pub(super) fn measured_box(&mut self, e: &Sexp, what: &Sexp, lo: V3, hi: V3, from: &[Arc<crate::grid::Source>]) -> Value {
        let out = |v: f64, up: bool| {
            let s = v as f32;
            match (s as f64).partial_cmp(&v) {
                Some(std::cmp::Ordering::Less) if up => s.next_up(),
                Some(std::cmp::Ordering::Greater) if !up => s.next_down(),
                _ => s,
            }
        };
        let six: Vec<f32> = (0..6).map(|i| if i < 3 { out(lo[i], false) } else { out(hi[i - 3], true) }).collect();
        let values = (0..24).map(|l| six[l % 6]).collect();
        let mut text = what.to_string();
        if text.chars().count() > 80 {
            text = text.chars().take(77).chain("...".chars()).collect();
        }
        let source = crate::grid::Source {
            what: text,
            at: format!("{}:{}", self.file, e.line),
            kind: "bounds",
            res: from.iter().map(|s| s.res).fold(0.0, f64::max),
            band: None,
            measured: None,
            note: Some(format!("a box found from sampled data ({}): no error bound to what that was sampled from", sampled_from(from))),
            unit: "",
            span: None,
            component: None,
            undecided: undecided_from(from),
        };
        let data = Arc::new(crate::grid::GridData::new([0.0; 3], 1.0, [6, 2, 2], values).holding().with_source(source));
        if let Some(s) = data.source() {
            self.found_from.push((s.clone(), from.to_vec()));
        }
        let zero = self.g.constant(0.0);
        let mut n: Vec<Value> = (0..6)
            .map(|i| {
                let x = self.g.constant(i as f64);
                Value::Field(self.g.grid(data.clone(), [x, zero, zero]), None)
            })
            .collect();
        let hi = n.split_off(3);
        Value::list(vec![Value::list(n), Value::list(hi)])
    }

    pub(super) fn bake(&self, nodes: &[NodeId]) {
        self.pin(&self.params_read(nodes));
        let mut sites = self.materialized.borrow_mut();
        for &f in nodes {
            for read in self.g.motion_reads(f) {
                if let crate::graph::MotionRead::Param(k) = *read {
                    sites.entry(k as usize).or_insert_with(|| self.form_at.clone());
                }
            }
        }
    }

    /// What `read` materializes that nothing had before, noted as only a cable's (`cabled`).
    pub(super) fn by_cable<T>(&mut self, read: impl FnOnce(&mut Doc) -> R<T>) -> R<T> {
        let before = std::mem::take(&mut *self.materialized.borrow_mut());
        let cabled = self.cabled.borrow().clone();
        let r = read(self);
        let mut m = self.materialized.borrow_mut();
        let new = std::mem::replace(&mut *m, before);
        let mut only = self.cabled.borrow_mut();
        *only = cabled;
        for (k, site) in new {
            m.entry(k).or_insert_with(|| {
                only.insert(k);
                site
            });
        }
        drop((m, only));
        r
    }

    pub(super) fn pin(&self, ks: &[usize]) {
        self.load_reads.note(ks.iter().map(|&k| load_reads::Read::Param(k)));
        {
            let (mut m, mut cabled) = (self.materialized.borrow_mut(), self.cabled.borrow_mut());
            for &k in ks {
                if cabled.remove(&k) {
                    m.insert(k, self.form_at.clone());
                }
                m.entry(k).or_insert_with(|| self.form_at.clone());
            }
        }
        self.baked.borrow_mut().extend(ks);
    }

    pub fn claim_roots(&self, claim: &Claim) -> Vec<NodeId> {
        match claim {
            Claim::Metric { metric, .. } => self.metric_roots(metric),
            c => c.fields(),
        }
    }

    pub(crate) fn claim_motion_inputs(&self, claim: &Claim, bound: Option<NodeId>) -> Vec<NodeId> {
        let mut inputs = match claim {
            Claim::Metric { metric, .. } if metric.shape.is_none() => self.ext_form(Some(metric.package), &metric.form).map(|e| self.form_motion_inputs(e)).unwrap_or_default(),
            _ => self.claim_roots(claim),
        };
        inputs.extend(bound);
        inputs
    }

    pub fn metric_roots(&self, metric: &FormMetric) -> Vec<NodeId> {
        if let Some(f) = metric.shape {
            return vec![f];
        }
        self.ext_form(Some(metric.package), &metric.form).map(|e| self.form_inputs(e)).unwrap_or_default()
    }
}

pub(crate) fn undecided_from(from: &[Arc<crate::grid::Source>]) -> Option<String> {
    from.iter().find_map(|s| s.undecided.clone())
}

impl crate::view::ModelView {
    /// `Doc::inexact` in the context this view's answers are proven in (`validity::scope`): its moment, or its motion's
    /// span, and its params' values and spans.
    pub fn inexact(&self, roots: &[NodeId], certified: &[u32]) -> Inexact {
        self.doc.inexact(roots, certified, &crate::validity::scope(self))
    }
}
