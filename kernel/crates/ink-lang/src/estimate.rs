use super::{Doc, Env, Form, Param, ParamProvider, R, Reads, Refused, Sexp, Value};
use crate::eval::{Ctx, eval_interval, eval_point};
use crate::graph::{Node, NodeId, Var};
use crate::tape::Tape;
use ink_core::interval::I;
use ink_core::save::{Loader, Save, Saver};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct Estimate {
    owns: [usize; 1],
    root: NodeId,
    condition: Tape,
    on_t: bool,
    reason: String,
    deferred: bool,
    /// Allowances of what stands round a wire and of nothing that holds it, which its rest is worked out at one value of.
    round: Vec<usize>,
}

pub(super) const KEPT: &[super::Kept] = &[super::Kept::form::<Estimate>()];

impl Save for Estimate {
    fn save(&self, w: &mut Saver) {
        let Estimate { owns, root, condition: _, on_t, reason, deferred, round } = self;
        ink_core::saved!(to w; owns, root, on_t, reason, deferred, round);
    }
    fn load(r: &mut Loader) -> Option<Estimate> {
        let ((owns, root, on_t, reason, deferred), round) = Save::load(r)?;
        Some(Estimate { owns, root, condition: Tape::new(r.graph()?, root), on_t, reason, deferred, round })
    }
}

pub(super) fn read(doc: &mut Doc, env: &mut Env, e: &Sexp, args: &[Sexp]) -> R<Value> {
    let [value, condition, reason] = args else { return Err(doc.err(e, "expected (estimate-when value condition reason)")) };
    let c = doc.field(condition, env)?;
    let Value::Str(why) = doc.eval(reason, env)? else { return Err(doc.err(reason, "an estimate needs a reason for refusing")) };
    let Value::Field(f, unit) = doc.eval(value, env)? else { return Err(doc.err(value, "an estimate needs a number expression")) };
    let guard = marker(doc, e, c, why)?;
    Ok(Value::Field(doc.g.add(f, guard), unit))
}

pub(crate) fn marker(doc: &mut Doc, site: &Sexp, root: NodeId, reason: String) -> R<NodeId> {
    condition(doc, site, root, reason, false, Vec::new())
}

/// [`marker`] of a wire laid where what stands round it is at the numbers written, whatever within these allowances is built.
pub(crate) fn marker_round(doc: &mut Doc, site: &Sexp, root: NodeId, reason: String, round: Vec<usize>) -> R<NodeId> {
    condition(doc, site, root, reason, false, round)
}

/// A question deliberately left for a fuller load. It has no value here,
/// but asking about feasibility at load must not report it as impossible.
pub(crate) fn deferred(doc: &mut Doc, site: &Sexp, reason: String) -> R<NodeId> {
    let zero = doc.g.constant(0.);
    condition(doc, site, zero, reason, true, Vec::new())
}

fn condition(doc: &mut Doc, site: &Sexp, root: NodeId, reason: String, deferred: bool, round: Vec<usize>) -> R<NodeId> {
    if doc.g.depends_on_spatial(root) {
        return Err(doc.err(site, "an estimate's condition must be independent of position"));
    }
    let k = doc.add_param(Param { name: "conditional estimate".into(), default: f64::NAN, tol: None });
    let estimate = Estimate { owns: [k], root, condition: Tape::new(&doc.g, root), on_t: doc.g.depends_on_t(root), reason, deferred, round };
    doc.solved_params.insert(k);
    doc.keep_form("std", "estimate-when", site, Arc::new(estimate), Reads { fields: vec![root], ..Reads::default() })?;
    Ok(doc.g.marker(k as u32))
}

pub(super) fn retime(doc: &mut Doc, site: &Sexp, value: &Value, map: &mut Vec<(Var, NodeId)>) -> R<()> {
    let mut roots = Vec::new();
    value.fields_into(&mut roots, false);
    let mut needed: HashSet<_> = doc.params_read(&roots).into_iter().collect();
    let mut guards = Vec::new();
    for form in doc.ext.iter().rev() {
        if let Some(guard) = Estimate::of(form)
            && needed.contains(&guard.owns[0])
        {
            needed.extend(doc.params_read(&[guard.root]));
            guards.push((guard.owns[0], guard.root, guard.reason.clone(), guard.round.clone()));
        }
    }
    for (k, root, reason, round) in guards.into_iter().rev() {
        let at_time = doc.g.subst(root, map);
        if at_time != root {
            map.push((Var::Param(k as u32), marker_round(doc, site, at_time, reason, round)?));
        }
    }
    Ok(())
}

impl Estimate {
    /// Whether its condition admits it at one pose.
    pub(super) fn applies(&self, ctx: &Ctx) -> bool {
        let ok = eval_point(&self.condition, ctx, [0.; 3]);
        ok.is_finite() && ok != 0.0
    }

    pub(super) fn root(&self) -> NodeId {
        self.root
    }

    pub(super) fn of(form: &super::ExtForm) -> Option<&Self> {
        (form.form.as_ref() as &dyn std::any::Any).downcast_ref()
    }

    pub(super) fn provide_over(&self, ctx: &mut Ctx) -> Result<(), String> {
        let ok = eval_interval(&self.condition, ctx, [I::point(0.0); 3], None);
        if ok.lo.is_finite() && ok.hi.is_finite() && (ok.lo > 0.0 || ok.hi < 0.0) {
            ctx.params[self.owns[0]] = 0.0;
            Ok(())
        } else {
            Err(self.reason.clone())
        }
    }
}

pub(super) fn not_over(why: &str, span: (f64, f64)) -> String {
    let sig = crate::claims::sig;
    format!("an estimate it reads applies only under a condition, which is read at every moment of t {} to {} and not shown at each: {why}", sig(span.0), sig(span.1))
}

/// A body of a wire that was refused, as a picture shows it.
pub struct Guess {
    /// Which target it is.
    pub label: String,
    /// What it is a body of: what an item is an instance of.
    pub body: String,
    /// Why the wire is not laid, and what to change.
    pub why: String,
    /// What is said of the picture.
    pub said: String,
}

/// A wire that was refused, where it is placed, with why, and the labels of its bodies.
#[derive(Clone, Debug, PartialEq)]
pub struct NotLaid {
    pub wire: String,
    pub why: String,
    pub bodies: Vec<String>,
}

impl std::fmt::Display for NotLaid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "wire {} is not laid: {}", self.wire, self.why)
    }
}

impl AsRef<str> for NotLaid {
    fn as_ref(&self) -> &str {
        &self.wire
    }
}

/// How the claim of a moving wire's reach goes on where it is proven too short: `Doc::wires_too_short` reads the reason after it.
pub(crate) const SHORT_AT: &str = ". At ";

/// What every answer over many wires says first, whatever it counts or adds up: which of them it is without. A piece of one may be
/// in it still, for a cable's cores may lie where its jacket finds no place. None where all lie.
pub fn not_laid_note<S: AsRef<str>>(wires: &[S]) -> Option<String> {
    let names: Vec<&str> = wires.iter().map(AsRef::as_ref).collect();
    let count = match names.len() {
        0 => return None,
        1 => "1 wire".to_string(),
        n => format!("{n} wires"),
    };
    let names = names.join(", ");
    Some(format!("Ink could not lay all of {count}: {names}. These results cover no more than the pieces it laid. Run `ink require FILE --name 'wiring:*/laid/*'` to see why."))
}

/// Each wire that has a body in `of` (its name, and why it is there), as often as `items` place it.
fn placed_wires(items: &[super::Item], of: &HashMap<String, (&str, &str)>) -> Vec<NotLaid> {
    let mut out: Vec<NotLaid> = Vec::new();
    for it in items {
        let Some((name, why)) = it.instance.as_ref().and_then(|(body, _)| of.get(body)) else { continue };
        let wire = format!("{}{name}", it.label.rsplit_once('/').map_or(String::new(), |(on, _)| format!("{on}/")));
        match out.iter_mut().find(|w| w.wire == wire) {
            Some(w) => w.bodies.push(it.label.clone()),
            None => out.push(NotLaid { wire, why: why.to_string(), bodies: vec![it.label.clone()] }),
        }
    }
    out
}

impl Doc {
    /// The cuts whose motion was left to a later load, by their claim names.
    pub fn deferred_wires(&self) -> Vec<&str> {
        self.asserts
            .iter()
            .filter_map(|a| {
                let path = a.name.strip_prefix("wiring:")?.strip_suffix("/motion/reach")?;
                let crate::Claim::Value(n, _, _) = a.claim else { return None };
                self.solves_read(&[n]).iter().any(|&i| Estimate::of(&self.ext[self.solves[i].ext]).is_some_and(|e| e.deferred)).then_some(path)
            })
            .collect()
    }

    /// The bodies of the wires that were refused: each wire's name, and why.
    pub fn bodies_not_laid(&self) -> HashMap<String, (&str, &str)> {
        let wires = self.assemblies.iter().flat_map(|a| a.wirings.iter().map(move |w| (a, w))).flat_map(|(a, w)| w.wires.iter().map(move |x| (a, w, x)));
        wires
            .filter_map(|(a, w, x)| Some((a, w, x, x.refused.as_ref()?)))
            .flat_map(|(a, w, x, why)| x.bodies().map(move |body| (format!("{}/{}/{body}", a.name, w.name), (x.name.as_str(), why.as_str()))))
            .collect()
    }

    /// The wires among these that were refused, each as often as it is placed: what every answer that is without them reads.
    pub fn wires_not_laid(&self, items: &[super::Item]) -> Vec<NotLaid> {
        placed_wires(items, &self.bodies_not_laid())
    }

    /// The wires among these that are proven too short for where their ends come, as the claims of the model have it already: laid
    /// where the model loads or not, none is to be cut that long. A no that rests on an estimated place is one too, and says so. One
    /// whose way is only not settled is none of them.
    pub fn wires_too_short(&self, items: &[super::Item]) -> Vec<NotLaid> {
        let short: HashMap<&str, String> = self
            .asserts
            .iter()
            .filter_map(|a| {
                let body = a.name.strip_prefix("wiring:")?.strip_suffix("/motion/reach")?;
                let (_, why) = a.text.split_once(SHORT_AT)?;
                let crate::Claim::Value(n, _, _) = a.claim else { return None };
                let by = if self.is_estimate(n) { "by estimate, " } else { "" };
                (self.load_eval(n) < 0.0).then(|| (body, format!("{by}at {}", why.replacen(" they need", " its ends need", 1))))
            })
            .collect();
        if short.is_empty() {
            return Vec::new();
        }
        // (One stretch of it too short, all of it is.)
        let mut whole: HashMap<String, (&str, &str)> = HashMap::new();
        for a in &self.assemblies {
            for (w, x) in a.wirings.iter().flat_map(|w| w.wires.iter().map(move |x| (w, x))) {
                let bodies: Vec<String> = x.bodies().map(|body| format!("{}/{}/{body}", a.name, w.name)).collect();
                if let Some(why) = bodies.iter().find_map(|b| short.get(b.as_str())) {
                    whole.extend(bodies.into_iter().map(|b| (b, (x.name.as_str(), why.as_str()))));
                }
            }
        }
        placed_wires(items, &whole)
    }

    /// [`Doc::wires_not_laid`], and after them those that the file claims lie in an assembly it places nowhere, each once.
    pub fn wires_not_laid_in_file(&self, items: &[super::Item]) -> Vec<NotLaid> {
        let placed: std::collections::HashSet<&str> = items.iter().filter_map(|it| it.instance.as_ref()).map(|(of, _)| of.as_str()).collect();
        let asks = self.asked_of_file();
        let claimed: std::collections::HashSet<&str> = self.asserts.iter().filter(|a| asks(a)).map(|a| a.name.as_str()).collect();
        let mut out = self.wires_not_laid(items);
        for a in &self.assemblies {
            for (w, x) in a.wirings.iter().flat_map(|w| w.wires.iter().map(move |x| (w, x))) {
                let Some(why) = x.refused.as_ref().filter(|_| claimed.contains(format!("wiring:{}/{}/laid/{}", a.name, w.name, x.name).as_str())) else { continue };
                let bodies: Vec<String> = x.bodies().map(|body| format!("{}/{}/{body}", a.name, w.name)).collect();
                if !bodies.iter().any(|b| placed.contains(b.as_str())) {
                    let wire = format!("{}/{}/{} (in {}, which nothing places here)", a.name, w.name, x.name, a.name);
                    out.push(NotLaid { wire, why: why.to_string(), bodies });
                }
            }
        }
        out
    }

    /// Shows each body of a wire that was refused as it is guessed to lie, for a picture, which answers nothing.
    pub fn show_guesses(&mut self, items: &mut [super::Item]) -> Vec<Guess> {
        let mut out = Vec::new();
        let refused: HashMap<String, String> = self.bodies_not_laid().into_iter().map(|(body, (_, why))| (body, why.to_string())).collect();
        let mut ctx = self.load_ctx();
        for it in items {
            let Some((body, why)) = it.instance.as_ref().and_then(|(of, _)| refused.get_key_value(of)) else { continue };
            let guards: Vec<usize> =
                self.solves_read(&[it.shape]).into_iter().filter(|&i| Estimate::of(&self.ext[self.solves[i].ext]).is_some_and(|g| g.provide_over(&mut ctx).is_err())).collect();
            // (Its other stretches may lie.)
            if guards.is_empty() {
                continue;
            }
            let zero = self.g.constant(0.0);
            let shown: Vec<(Var, NodeId)> = guards.into_iter().flat_map(|i| self.solves[i].owns.clone()).map(|k| (Var::Param(k as u32), zero)).collect();
            it.shape = self.g.subst(it.shape, &shown);
            let said = format!("wire {} is not laid: it is drawn see-through where it was last tried, a guess", it.label);
            out.push(Guess { label: it.label.clone(), body: body.clone(), why: why.clone(), said });
        }
        out
    }

    pub(crate) fn guard_over(&self, i: usize, over: &Ctx) -> Option<Result<(), String>> {
        let guard = Estimate::of(&self.ext[self.solves[i].ext])?;
        Some(guard.provide_over(&mut over.clone()))
    }

    /// [`Doc::guard_over`], at every value too of the allowances its condition reads, but for those of what stands round a wire:
    /// they are ranged where that itself is asked, and the wire is an estimate laid at the numbers written.
    pub(crate) fn guard_within_allowances(&self, i: usize, over: &Ctx) -> Option<Result<(), String>> {
        let guard = Estimate::of(&self.ext[self.solves[i].ext])?;
        let read = self.params_read(&[guard.root]);
        let mut band: Vec<(usize, f64)> = Vec::new();
        for &(k, w) in self.allowances.iter().filter(|(k, _)| read.contains(k) && !guard.round.contains(k) && over.p_spans.get(*k as u32).is_none()) {
            match band.iter_mut().find(|b| b.0 == k) {
                Some(b) => b.1 = ink_core::interval::add_up(b.1, w.abs()),
                None => band.push((k, w.abs())),
            }
        }
        // (At the numbers written for the rest.)
        Some(guard.provide_over(&mut crate::claims::over_band_in(over, &band)))
    }

    pub(crate) fn show_guard(&self, i: usize, ctx: &Ctx) -> Option<Result<(), String>> {
        let s = &self.solves[i];
        let guard = Estimate::of(&self.ext[s.ext])?;
        let at = Ctx { t_span: None, ..ctx.clone() };
        Some(guard.provide_over(&mut at.clone()).and_then(|()| match self.guard_clock(i).filter(|_| s.on_t) {
            None => Ok(()),
            Some(Err(r)) => Err(r.why),
            Some(Ok(span)) => {
                let mut over = Ctx { t: ink_core::eval::span_mid(span), t_span: Some(span), ..at };
                guard.provide_over(&mut over).map_err(|why| not_over(&why, span))
            }
        }))
    }

    pub(crate) fn is_conditional(&self, solve: usize) -> bool {
        Estimate::of(&self.ext[self.solves[solve].ext]).is_some()
    }

    pub fn estimates_apply_over(&self, roots: &[NodeId], params: &[f64], span: (f64, f64)) -> Result<(), String> {
        for i in self.solves_read(roots) {
            if let Some(guard) = Estimate::of(&self.ext[self.solves[i].ext]).filter(|g| g.on_t) {
                let mut over = Ctx { t_span: Some(span), ..Ctx::new(ink_core::eval::span_mid(span), params.to_vec()) };
                guard.provide_over(&mut over).map_err(|why| not_over(&why, span))?;
            }
        }
        Ok(())
    }
}

impl Form for Estimate {
    fn name(&self) -> &str {
        "conditional estimate"
    }
    fn provider(&self, _: &Doc) -> Option<Arc<dyn ParamProvider>> {
        Some(Arc::new(self.clone()))
    }
}

impl ParamProvider for Estimate {
    fn name(&self) -> &str {
        Form::name(self)
    }
    fn owns(&self) -> &[usize] {
        &self.owns
    }
    fn uses_t(&self) -> bool {
        self.on_t
    }
    fn warm_starts(&self) -> bool {
        false
    }
    fn on_demand(&self) -> bool {
        true
    }
    fn feasibility(&self, params: &[f64], t: f64, _: Option<&[super::ProvidedParam]>) -> Result<Option<String>, Refused> {
        if self.deferred { Ok(Some(self.reason.clone())) } else { self.refusal(params, t).map_or(Ok(None), Err) }
    }
    fn provide(&self, params: &mut [f64], t: f64) -> Result<Option<String>, Refused> {
        if !self.applies(&Ctx::new(t, params.to_vec())) {
            return Err(Refused::from(self.reason.clone()));
        }
        params[self.owns[0]] = 0.0;
        Ok(None)
    }
}

/// `rate`, a rate of `root`, with the conditions of the estimates `root` reads that no longer show in it: where one is
/// refused, so is the rate. One behind a branch counts only where that branch is taken.
pub(super) fn keep_conditions(doc: &mut Doc, root: NodeId, mut rate: NodeId) -> NodeId {
    let mut estimates = doc.forms::<Estimate>().peekable();
    if estimates.peek().is_none() {
        return rate;
    }
    let inputs: HashSet<_> = doc.params_read(&[root]).into_iter().collect();
    let kept: HashSet<_> = doc.params_read(&[rate]).into_iter().collect();
    let missing: Vec<_> = estimates.map(|e| e.owns[0]).filter(|k| inputs.contains(k) && !kept.contains(k)).collect();
    for k in missing {
        // What each node reads of the marker, 0 where the estimate applies. (Nodes come after what they read.)
        let mut marks: HashMap<NodeId, NodeId> = HashMap::new();
        for n in doc.g.reachable(&[root]) {
            let node = doc.g.nodes[n as usize];
            let mark = match node {
                Node::Var(Var::Param(p)) if p as usize == k => Some(n),
                Node::Select(c, a, b) if !doc.g.depends_on_spatial(c) && !marks.contains_key(&c) => match (marks.get(&a).copied(), marks.get(&b).copied()) {
                    (None, None) => None,
                    (a, b) if a == b => a,
                    (a, b) => {
                        let zero = doc.g.constant(0.0);
                        Some(doc.g.select(c, a.unwrap_or(zero), b.unwrap_or(zero)))
                    }
                },
                _ => {
                    let (of, len) = node.children();
                    let mut read: Vec<NodeId> = of[..len].iter().filter_map(|c| marks.get(c).copied()).collect();
                    read.sort_unstable();
                    read.dedup();
                    read.into_iter().reduce(|a, b| doc.g.add(a, b))
                }
            };
            if let Some(mark) = mark {
                marks.insert(n, mark);
            }
        }
        if let Some(&mark) = marks.get(&root) {
            rate = doc.g.add(rate, mark);
        }
    }
    rate
}
