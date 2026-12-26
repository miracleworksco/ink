use crate::InkError;
use crate::load_reads::Rests;
use crate::{Doc, Given, Measured, Reach};
use ink_core::eval::Ctx;
use ink_core::graph::Var;
use ink_core::tape::Tape;
use ink_kernel::query::Bounds;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

mod aside;
mod basis;
mod body;
mod load;
mod measure;
mod prove;
mod reach;
mod spans;
#[cfg(test)]
mod tests;

pub use body::{COMPONENT_CELLS, COMPONENT_TRIANGLES, Components, Local, RIGID, STOPPED, UNSAMPLED};
use measure::{Ran, Worst};
use prove::Finding;
pub(crate) use prove::receive_before_stop;
pub(crate) use reach::ReachSearch;

/// Boxes over pieces of time, in order.
pub(crate) type Pieces = Vec<((f64, f64), (ink_core::V3, ink_core::V3))>;

#[derive(Clone, Debug, Default)]
pub struct ClaimScope {
    pub motion: Option<(f64, f64)>,
    pub by_file: bool,
    pub spans: Vec<(usize, (f64, f64))>,
}

pub struct ModelView {
    pub doc: Doc,
    pub ctx: Ctx,
    pub(crate) loaded_t: f64,
    pub path: Option<PathBuf>,
    pub overrides: Vec<(String, Given)>,
    pub motion: Option<(f64, f64)>,
    pub(crate) by_file: Option<f64>,
    answers: Answers,
    ahead: Option<((u32, Scope), Reach)>,
    finding: Option<Finding>,
    pub(crate) ahead_at: Vec<f64>,
    worst: HashMap<(&'static str, String), Worst>,
    over: HashMap<(&'static str, String, &'static str, Option<String>, crate::ext::RunBits), Arc<Vec<Measured>>>,
    pinned: Option<usize>,
    inputs: HashMap<u32, Vec<u32>>,
    pub unsolved: Vec<(usize, InkError)>,
    /// Targets the question asked now cannot read, each with why (`available`).
    pub refused: Vec<(String, InkError)>,
    timeless: HashMap<u32, bool>,
    ways: HashMap<(u32, Vec<u32>), Vec<Option<i8>>>,
    substs: HashMap<(u32, Vec<(Var, u32)>), u32>,
    lost: HashMap<(u32, Scope), Option<String>>,
    /// The numbers a solve works by (`Doc::numbers_on`), and which may have no result at some moment of a span.
    rests: HashMap<Rests, Arc<Rested>>,
    lacking: HashMap<(Rests, Scope), Result<Arc<Vec<u32>>, String>>,
    pub(crate) t_param: Option<u32>,
    pub upgrades: Vec<crate::motion::Upgrade>,
    /// Boxes placed fields are known to lie in, each over a piece of the motion (`known_reach`): set by
    /// a plan while it runs, for the params it boxed them at.
    pub(crate) known: HashMap<u32, Arc<Pieces>>,
    pub search_boxes: usize,
    /// The most any search may test, whatever it would be given (`give_boxes`): what a question asked on the side may cost.
    pub(crate) most_boxes: usize,
    pub(crate) plane: bool,
    /// Placed covers a search over a turn reads by their symmetry, set only while
    /// a claim is asked of them (`motion::covered`).
    pub(crate) covers: Vec<(u32, ink_core::symmetry::Symmetry)>,
    /// The name covers are placed under (`motion::covered`).
    pub(crate) cover_tag: Option<String>,
}

/// What `ModelView::held` took.
pub struct Held {
    ctx: Ctx,
    motion: Option<(f64, f64)>,
    unsolved: Vec<(usize, InkError)>,
    answers: Answers,
}

#[derive(Clone, Default)]
struct Answers {
    reaches: HashMap<(u32, Scope), Reach>,
    boxes: HashMap<(u32, Scope), Option<Bounds>>,
    tapes: HashMap<(u32, Scope), Arc<Tape>>,
    found: HashMap<(Found, Scope), Arc<dyn std::any::Any + Send + Sync>>,
    outcomes: HashMap<RanKey, Ran>,
}

type Found = (&'static str, u32, Vec<u32>, Option<u64>);

/// The numbers a solve works by: those that are the file's own, and those that another solve sets.
struct Rested {
    own: Vec<u32>,
    solved: Vec<u32>,
    /// What `own` reads (`ModelView::inputs_of`).
    reads: Vec<u32>,
}

type RanKey = ((&'static str, String), Scope);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Scope(Vec<u64>);

impl Scope {
    fn of(ctx: &Ctx, reads: &[u32]) -> Scope {
        let mut key = Vec::with_capacity(4 * reads.len());
        for &r in reads {
            key.push(r as u64);
            if r == u32::MAX {
                key.push(ctx.t.to_bits());
                match ctx.t_span {
                    Some((a, b)) => key.extend([1, a.to_bits(), b.to_bits()]),
                    None => key.push(0),
                }
                continue;
            }
            key.push(ctx.params.get(r as usize).map_or(u64::MAX, |x| x.to_bits()));
            match ctx.p_spans.iter().find(|s| s.k == r) {
                Some(s) => key.extend([1, s.span.0.to_bits(), s.span.1.to_bits(), s.band.0.to_bits(), s.band.1.to_bits(), s.derived as u64]),
                None => key.push(0),
            }
        }
        Scope(key)
    }
}

impl ModelView {
    /// Has a search test at most `boxes`, or `most_boxes` where that is less. What it was before, to be put back.
    pub(crate) fn give_boxes(&mut self, boxes: usize) -> usize {
        std::mem::replace(&mut self.search_boxes, boxes.min(self.most_boxes))
    }

    /// `f`, no search in it testing more than `most` boxes.
    pub(crate) fn with_most_boxes<T>(&mut self, most: usize, f: impl FnOnce(&mut ModelView) -> T) -> T {
        let before = (self.search_boxes, self.most_boxes);
        self.most_boxes = most.min(before.1);
        self.search_boxes = before.0.min(self.most_boxes);
        let out = f(self);
        (self.search_boxes, self.most_boxes) = before;
        out
    }

    pub fn new(mut doc: Doc, ctx: Ctx) -> ModelView {
        // The routes are set. Checks compile their own fields for the placed parts.
        doc.route_tapes = Default::default();
        doc.route_cells = Default::default();
        let overrides = doc.overrides.clone();
        ModelView {
            doc,
            loaded_t: ctx.t,
            ctx,
            path: None,
            overrides,
            motion: None,
            by_file: None,
            answers: Answers::default(),
            ahead: None,
            finding: None,
            ahead_at: Vec::new(),
            worst: HashMap::new(),
            over: HashMap::new(),
            pinned: None,
            inputs: HashMap::new(),
            unsolved: Vec::new(),
            refused: Vec::new(),
            timeless: HashMap::new(),
            ways: HashMap::new(),
            substs: HashMap::new(),
            lost: HashMap::new(),
            rests: HashMap::new(),
            lacking: HashMap::new(),
            t_param: None,
            upgrades: Vec::new(),
            known: HashMap::new(),
            search_boxes: ink_kernel::query::BOXES,
            most_boxes: ink_kernel::query::BOXES,
            plane: false,
            covers: Vec::new(),
            cover_tag: None,
        }
    }

    /// The view's moment, motion, scope and what it solved and found there, for `put_back`.
    pub fn held(&self) -> Held {
        Held { ctx: self.ctx.clone(), motion: self.motion, unsolved: self.unsolved.clone(), answers: self.answers.clone() }
    }

    /// Back to what `held` took, as it was: no solve or check runs again, so neither a deadline nor a check at the
    /// moment between can leave the view anywhere else.
    pub fn put_back(&mut self, h: Held) {
        (self.ctx, self.motion, self.unsolved, self.answers) = (h.ctx, h.motion, h.unsolved, h.answers);
        // A check can add the document's time parameter after this context was saved.
        if let Some(k) = self.t_param
            && self.ctx.params.len() <= k as usize
        {
            self.ctx.params.resize(k as usize + 1, f64::NAN);
            self.ctx.params[k as usize] = self.ctx.t;
        }
    }
}
