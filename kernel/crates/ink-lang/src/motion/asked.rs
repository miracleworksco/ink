use super::*;

#[derive(Clone, Debug)]
pub struct Stepped {
    pub motion: Motion,
    pub bound: bool,
    pub ranged: bool,
    pub rigid: bool,
    pub step: Option<f64>,
    pub basis: Option<String>,
    /// `Steps::strays` of the steps it was asked at.
    pub strays: Vec<String>,
    pub left: Option<String>,
    pub left_answer: Option<Box<Check>>,
    pub between: Option<String>,
}

impl Stepped {
    pub fn unsettled(&self) -> Option<String> {
        let m = &self.motion;
        if self.between.is_none() && self.basis.is_some() && m.status == ink_kernel::ranged::Status::Unknown {
            let mut gaps: Vec<(f64, f64)> = m.unchecked.iter().chain(&m.loose).copied().collect();
            gaps.sort_by(|a, b| a.0.total_cmp(&b.0));
            return not_followed(&model_gap(&self.strays), &gaps);
        }
        let between = self.between.as_ref()?;
        Some(match (self.left_answer.as_ref().is_some_and(|a| a.note == Some(claims::AT_ONE_VALUE)), &self.left) {
            (true, _) => format!(
                "{between}. A contact found at one moment says nothing of the next, so no step between them is shown: claim what can hold at every moment (a clearance, an overlap, disjoint, a value), or ask it at rest with why the motion can't change it"
            ),
            (false, Some(left)) => format!("{between}. There, {left}"),
            (false, None) => between.clone(),
        })
    }
    pub(super) fn of(motion: Motion, bound: bool, step: Option<f64>) -> Stepped {
        Stepped { motion, bound, ranged: false, rigid: false, step, basis: None, strays: Vec::new(), left: None, left_answer: None, between: None }
    }
    pub(crate) fn rigid(motion: Motion) -> Stepped {
        Stepped { rigid: true, ..Stepped::of(motion, true, None) }
    }
}

/// Whether it holds at every moment it was asked of, not at some looked at: an estimate where a shape it reads is one.
pub(super) fn holds_throughout(c: &Check) -> bool {
    c.status == Status::Holds && (c.accuracy.is_some() || c.inexact.any() && c.motion.as_ref().is_none_or(|m| m.ranged || m.rigid))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ProvenBox {
    pub(crate) field: u32,
    pub(crate) span: (f64, f64),
    pub(crate) region: (V3, V3),
}

#[derive(Clone)]
pub struct Search {
    pub(super) tape: std::sync::Arc<Tape>,
    pub(super) except: Option<ink_kernel::query::Except>,
    pub(super) ctx: Ctx,
    pub(super) region: (V3, V3),
    pub(super) reach_pending: Option<(std::sync::Arc<Tape>, (V3, V3))>,
    pub(super) opts: ink_kernel::ranged::ProofOptions,
    /// Whether it ends at a moment they may meet at (`Found::meets`), for that to be asked before the rest is searched.
    pub(super) meets: bool,
}

/// What is left to ask of a claim answered for now.
pub struct Upgrade {
    pub start: Box<dyn FnOnce(&mut ModelView) -> Result<Check, InkError> + Send>,
}

pub struct Found {
    pub proof: Option<ink_kernel::ranged::Proof>,
    pub whole: Option<bool>,
    /// A moment to ask at, and no proof of anything: nothing else was searched. Only where `Search::meets`.
    pub meets: Option<f64>,
}

impl Found {
    pub fn disproven(&self) -> bool {
        self.proof.as_ref().is_some_and(|p| p.disproven())
    }
}

impl Search {
    pub fn key(&self) -> Option<u128> {
        let region = self.reach_pending.as_ref().map_or(self.region, |(_, w)| *w);
        ink_kernel::ranged::prove_key(&self.tape, self.except.as_ref(), &self.ctx, region.0, region.1, &self.opts)
    }

    pub fn run(&self) -> Found {
        use ink_kernel::ranged::{Swept, over_stretches};
        let pending = self.reach_pending.as_ref();
        if pending.is_some() || self.meets {
            let window = pending.map_or(self.region, |p| p.1);
            match over_stretches(&self.tape, self.except.as_ref(), &self.ctx, window, pending.is_some(), &self.opts) {
                Swept::Clear(proof) => return Found { proof: Some(proof), whole: pending.map(|_| true), meets: None },
                Swept::Meets(t) if self.meets => return Found { proof: None, whole: Some(false), meets: Some(t) },
                _ => {}
            }
        }
        if let Some((rt, window)) = pending {
            let r = crate::reach_of(rt, *window, &self.ctx);
            if r.stopped {
                return Found { proof: None, whole: Some(false), meets: None };
            }
            let tape = ink_kernel::query::focus(&self.tape, &self.ctx, r.lo, r.hi);
            let except = self.except.as_ref().map(|e| ink_kernel::query::Except { a: ink_kernel::query::focus(&e.a, &self.ctx, r.lo, r.hi), b: e.b.clone() });
            let proof = ink_kernel::ranged::prove_except(&tape, except.as_ref(), &self.ctx, r.lo, r.hi, &self.opts);
            return Found { proof: Some(proof), whole: Some(r.whole), meets: None };
        }
        let proof = ink_kernel::ranged::prove_except(&self.tape, self.except.as_ref(), &self.ctx, self.region.0, self.region.1, &self.opts);
        Found { proof: Some(proof), whole: None, meets: None }
    }

    #[cfg(test)]
    pub(crate) fn region(&self) -> (V3, V3) {
        self.region
    }
}

pub enum Asked<T> {
    Done(T),
    Wait(Search, Box<dyn FnOnce(&mut ModelView, Found) -> Result<Asked<T>, InkError>>),
}

impl<T: 'static> Asked<T> {
    pub fn wait(mut self, v: &mut ModelView) -> Result<T, InkError> {
        loop {
            match self {
                Asked::Done(x) => return Ok(x),
                Asked::Wait(s, then) => self = then(v, s.run())?,
            }
        }
    }

    pub fn then<U: 'static>(self, v: &mut ModelView, f: impl FnOnce(&mut ModelView, T) -> Result<Asked<U>, InkError> + 'static) -> Result<Asked<U>, InkError> {
        match self {
            Asked::Done(x) => f(v, x),
            Asked::Wait(s, then) => Ok(Asked::Wait(s, Box::new(move |v, found| then(v, found)?.then(v, f)))),
        }
    }
}
