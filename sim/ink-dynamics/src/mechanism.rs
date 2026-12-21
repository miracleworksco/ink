use crate::supports::supports_near;
use crate::{Ctx, Model, R};
use ink_core::graph::{NodeId, Var};
use ink_lang::view::ModelView;
use ink_lang::{Doc, InkError, Reload};
use std::sync::Arc;

pub fn joints(doc: &mut Doc, target: &str) -> Result<Vec<String>, InkError> {
    let items = doc.items(target).map_err(InkError::msg)?;
    let mut out = vec![target.to_string()];
    for l in items.iter().flat_map(|it| &it.links).filter(|l| l.joint.is_some()) {
        if !out.contains(&l.path) {
            out.push(l.path.clone());
        }
    }
    Ok(out)
}

pub fn build(reload: &Reload, target: &str, gravity: [f64; 3], t: f64, reactions: &[String], claimed: bool) -> R<Model> {
    build_as(reload, target, gravity, t, reactions, claimed, false, &[])
}

pub fn drive_rate(doc: &mut Doc, joint: &ink_lang::Joint) -> Option<NodeId> {
    let rate = doc.derivative(joint.drive, Var::T);
    doc.solves_read(&[rate]).is_empty().then_some(rate)
}

pub fn rate_bounds(doc: &Doc, rate: NodeId, ctx: &Ctx, span: (f64, f64)) -> (f64, f64) {
    let scope = Ctx { t: 0.5 * (span.0 + span.1), t_span: Some(span), ..ctx.clone() };
    let i = ink_core::eval::eval_interval_scope(&ink_core::tape::Tape::new(&doc.g, rate), &scope, [ink_core::interval::I::point(0.0); 3], None);
    (i.lo, i.hi)
}

/// A drive's speed over spans of t: its rate's formula (`drive_rate`) bounded by intervals, where its
/// position is shown not to jump there (a step in position is an unbounded speed, which the rate's
/// formula, each branch's own slope, drops). Compiled once, asked over any span.
pub struct SpeedBound {
    drive: ink_core::tape::Tape,
    rate: ink_core::tape::Tape,
}

impl SpeedBound {
    pub fn new(doc: &Doc, drive: NodeId, rate: NodeId) -> SpeedBound {
        SpeedBound { drive: ink_core::tape::Tape::new(&doc.g, drive), rate: ink_core::tape::Tape::new(&doc.g, rate) }
    }

    /// The rate at moment `t`, as `Doc::scalar` reads it.
    pub fn at(&self, ctx: &Ctx, t: f64) -> f64 {
        ink_core::eval::eval_point(&self.rate, &Ctx { t, ..ctx.clone() }, [0.0; 3])
    }

    /// Whether the drive may jump in `span` (false only where it is shown not to).
    pub fn jumps(&self, ctx: &Ctx, span: (f64, f64)) -> bool {
        // The tape's switch list omits partial operations. For example, a
        // negative base to a varying power can jump with a zero symbolic rate.
        !ink_core::eval::continuous_in_time(&self.drive, ctx, [ink_core::interval::I::point(0.0); 3], span)
    }

    /// The least and most the rate's formula can be at any moment of `span`, where the drive does not jump
    /// there (`jumps`); None where the bound is not finite. Each switch read by cases too: a clamp's slope,
    /// read in each term of a product's rate, is one case of its switch in all of them at once, where plain
    /// bounds pair one term's branch with another's (a smoothstep's rate of 0 at its top read as 4/3 of
    /// its peak, however short the span).
    pub fn rate(&self, ctx: &Ctx, span: (f64, f64)) -> Option<(f64, f64)> {
        let scope = Ctx { t: 0.5 * (span.0 + span.1), t_span: Some(span), ..ctx.clone() };
        let b = [ink_core::interval::I::point(0.0); 3];
        let plain = ink_core::eval::eval_interval_scope(&self.rate, &scope, b, None);
        let i = ink_core::interval::meet(plain, ink_core::eval::eval_interval_cases(&self.rate, &scope, b));
        (i.lo.is_finite() && i.hi.is_finite() && i.lo <= i.hi).then_some((i.lo, i.hi))
    }
}

pub fn build_kinematic(reload: &Reload, target: &str, gravity: [f64; 3], t: f64, reactions: &[String]) -> R<Model> {
    build_as(reload, target, gravity, t, reactions, false, true, &[])
}

pub(super) fn build_as(reload: &Reload, target: &str, gravity: [f64; 3], t: f64, reactions: &[String], claimed: bool, kinematic: bool, held: &[(String, Vec<String>)]) -> R<Model> {
    let mut v = prepared(reload, target, t, held)?;
    let span = v.doc.t_span;
    let mut model = if kinematic { Model::compile_partial(&mut v, target, gravity, reactions, claimed)? } else { Model::compile(&mut v, target, gravity, reactions, claimed)? };
    model.span = span;
    model.twin = Some((reload.clone(), target.to_string(), Arc::default()));
    Ok(model)
}

pub(super) fn prepared(reload: &Reload, target: &str, t: f64, held: &[(String, Vec<String>)]) -> R<ModelView> {
    let doc = reload.with_coordinates(target)?;
    let span = doc.t_span;
    let mut v = view_at(doc, reload, target, t)?;
    supports_near(&mut v, target, held)?;
    estimates_apply(&mut v, target, span)?;
    Ok(v)
}

fn view_at(doc: Doc, reload: &Reload, target: &str, t: f64) -> R<ModelView> {
    if doc.assembly(target).is_none() {
        return Err(InkError::msg(format!("'{target}' is not a top-level assembly of the file: an effort is of the mechanism an assembly's instances pass arguments to")));
    }
    let (ctx, unsolved) = doc.ctx_at(&reload.overrides, t).map_err(InkError::msg)?;
    let mut view = ModelView::new(doc, ctx);
    view.overrides = reload.overrides.clone();
    view.unsolved = unsolved;
    Ok(view)
}

fn estimates_apply(v: &mut ModelView, target: &str, span: Option<(f64, f64)>) -> R<()> {
    let Some(span) = span else { return Ok(()) };
    let mut roots: Vec<NodeId> = Vec::new();
    for it in v.doc.items(target)? {
        for l in &it.links {
            roots.extend(l.at.r.iter().flatten().chain(&l.at.t));
            if let Some(j) = &l.joint {
                roots.push(j.drive);
                roots.extend(j.limits.iter().chain(&j.speed_limits).flat_map(|&(a, b)| [a, b]));
            }
        }
    }
    for e in v.doc.ext.iter().filter(|e| e.package == "dynamics") {
        roots.extend(v.doc.form_inputs(e));
    }
    roots.extend(v.doc.coords.iter().map(|c| c.value));
    v.doc.estimates_apply_over(&roots, &v.ctx.params, span).map_err(InkError::msg)
}

pub fn build_states(reload: &Reload, target: &str, gravity: [f64; 3]) -> R<Model> {
    states_model(reload.with_states(target)?, reload, target, gravity, false)
}

pub(super) fn states_model(doc: Doc, reload: &Reload, target: &str, gravity: [f64; 3], springs: bool) -> R<Model> {
    let span = doc.t_span;
    let mut v = view_at(doc, reload, target, 0.0)?;
    estimates_apply(&mut v, target, span)?;
    let mut model = if springs { Model::compile_springs(&mut v, target, gravity)? } else { Model::compile(&mut v, target, gravity, &[], false)? };
    model.span = span;
    Ok(model)
}
