//! Deterministic best-first interval branch and bound (Hansen, Kearfott): lowest bound first, ties to the
//! smaller box; outcomes are taken in order, so the answer is a function of the question, not of the threads.

mod split;

use self::split::halve;
use crate::query::Ended;
use crate::scope;
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::interval::I;
use rayon::prelude::*;
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::{Arc, Mutex};

pub const BATCH: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Axis {
    Space(usize),
    Param(u32),
    T,
}

pub struct Node<S> {
    pub b: [I; 3],
    pub ctx: Arc<Ctx>,
    pub state: S,
}

#[derive(Clone, Debug, Default)]
pub struct Smear {
    pub space: [f64; 3],
    pub params: Vec<(u32, f64)>,
    pub t: f64,
    pub still: [bool; 3],
}

impl Smear {
    /// A share that is not a number is as large as any: none is weighed as one.
    fn weighed(mut self) -> Smear {
        let shares = self.space.iter_mut().chain(self.params.iter_mut().map(|p| &mut p.1)).chain([&mut self.t]);
        shares.filter(|v| v.is_nan()).for_each(|v| *v = f64::INFINITY);
        self
    }
}

pub enum Test<S, W> {
    Settled,
    Found(W),
    Open { bound: f64, smear: Smear, state: S },
}

pub trait Question: Sync {
    type State: Clone + Send + Sync;
    type Witness: Send + Sync;
    fn test(&self, n: &Node<Self::State>) -> Test<Self::State, Self::Witness>;
    fn seek(&self, n: &Node<Self::State>) -> Option<Self::Witness>;
}

#[derive(Clone, Copy, Debug)]
pub struct Precision {
    pub finest: f64,
    pub splits: u32,
    pub maps: bool,
    pub closing: bool,
}

impl Precision {
    pub fn holds(finest: f64) -> Precision {
        Precision { finest, splits: scope::PARAM_SPLITS, maps: false, closing: true }
    }
}

pub enum Outcome<W> {
    Proven,
    Found(W),
    Unknown(Undecided),
}

#[derive(Clone, Debug)]
pub struct Undecided {
    pub bound: f64,
    pub cells: usize,
    pub volume: f64,
    pub cell: Option<[V3; 2]>,
    pub ended: Ended,
    pub hunt: Option<Hunt>,
}

impl Undecided {
    pub fn stopped(&self) -> bool {
        self.ended == Ended::Stopped || self.hunt.is_some_and(|h| h.stopped == HuntEnd::Time)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Hunt {
    pub cells: usize,
    pub stopped: HuntEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HuntEnd {
    Cap,
    Budget,
    Time,
    Stuck,
}

struct Open<S> {
    node: Node<S>,
    depth: usize,
    bound: f64,
    axis: Option<Axis>,
    with: [bool; 3],
    volume: f64,
    hunted: bool,
    seq: u64,
}

impl<S> Open<S> {
    fn first(&self, o: &Self) -> Ordering {
        match self.hunted {
            false => self.bound.total_cmp(&o.bound).then(self.volume.total_cmp(&o.volume)),
            true => o.volume.total_cmp(&self.volume).then(self.bound.total_cmp(&o.bound)),
        }
        .then(self.seq.cmp(&o.seq))
    }
}

impl<S> PartialEq for Open<S> {
    fn eq(&self, o: &Self) -> bool {
        self.seq == o.seq
    }
}

impl<S> Eq for Open<S> {}

impl<S> PartialOrd for Open<S> {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl<S> Ord for Open<S> {
    fn cmp(&self, o: &Self) -> Ordering {
        o.first(self)
    }
}

type Placed<S, W> = (usize, f64, Test<Open<S>, W>);

pub struct Search<S, W> {
    p: Precision,
    open: BinaryHeap<Open<S>>,
    aside: Vec<Open<S>>,
    made: u64,
    tested: usize,
    volume: f64,
    res: f64,
    t_band: Option<(f64, f64)>,
    done: Option<Outcome<W>>,
    depths: Vec<Depth>,
    hunting: Option<(usize, Ended)>,
    unproven: Ended,
    /// Ended, at least once, by the budget the caller gave it rather than by its own course.
    limited: bool,
    /// Asked only whether it ends within its budget: one the budget ends seeks no witness.
    probing: bool,
}

#[derive(Clone, Default)]
struct Depth {
    tested: u64,
    open: u64,
    halved: u64,
    halves: u64,
    waiting: u64,
}

type Seek<'a, S, W> = Option<&'a (dyn Fn(&Node<S>) -> Option<W> + Sync)>;

impl<S: Clone + Send + Sync, W: Send + Sync> Search<S, W> {
    pub fn new<Q: Question<State = S, Witness = W>>(q: &Q, roots: Vec<Node<S>>, p: Precision) -> Self {
        let mut s = Search::of(&roots, p);
        let taken: Vec<_> = roots
            .into_par_iter()
            .map(|n| {
                let t = q.test(&n);
                s.place(0, n, t)
            })
            .collect();
        let seek = |n: &Node<S>| q.seek(n);
        s.done = s.take(taken, Some(&seek));
        s
    }

    pub fn start(roots: Vec<(Node<S>, Test<S, W>)>, p: Precision) -> Self {
        let mut s = Search::of(&roots.iter().map(|(n, _)| n).collect::<Vec<_>>(), p);
        let taken: Vec<_> = roots.into_par_iter().map(|(n, t)| s.place(0, n, t)).collect();
        s.done = s.take(taken, None);
        s
    }

    fn of<N: std::borrow::Borrow<Node<S>>>(roots: &[N], p: Precision) -> Self {
        let t_band = roots.iter().filter_map(|n| n.borrow().ctx.t_span).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
        Search {
            p,
            open: BinaryHeap::new(),
            aside: Vec::new(),
            made: 0,
            tested: 0,
            volume: 0.0,
            res: f64::INFINITY,
            t_band,
            done: None,
            depths: Vec::new(),
            hunting: None,
            unproven: Ended::Limit,
            limited: false,
            probing: false,
        }
    }

    pub fn tested(&self) -> usize {
        self.tested
    }

    /// Whether the budget ended it: if not, any larger budget runs the same rounds to the same end.
    pub fn limited(&self) -> bool {
        self.limited
    }

    /// Asked only for an answer reached within the budget: what the budget ends is not looked into further.
    pub fn probing(&mut self) {
        self.probing = true;
    }

    fn sought(&self) -> usize {
        self.hunting.map_or(0, |(from, _)| self.tested - from)
    }

    pub fn volume(&self) -> f64 {
        self.volume
    }

    pub fn left(&self) -> impl Iterator<Item = &Node<S>> {
        self.open.iter().chain(&self.aside).map(|o| &o.node)
    }

    pub fn res(&self) -> f64 {
        self.res
    }

    pub fn round<Q: Question<State = S, Witness = W>>(&mut self, q: &Q, limit: usize) -> Option<Outcome<W>> {
        let seek = |n: &Node<S>| q.seek(n);
        let mut batch = match self.begin(limit, BATCH, Some(&seek), crate::stop::reached) {
            Ok(b) => b,
            Err(o) => return Some(o),
        };
        let halves = self.halves(&batch, true);
        batch.truncate(1);
        let s = &*self;
        let test = |(depth, n): (usize, Node<S>)| {
            let t = q.test(&n);
            s.place(depth, n, t)
        };
        let (taken, found) = match crate::runners::here() {
            true => {
                let cells: Vec<Mutex<Option<(usize, Node<S>)>>> = halves.into_iter().map(|h| Mutex::new(Some(h))).collect();
                let share = cells.len().div_ceil(crate::runners::count()).max(1);
                let jobs: Vec<Option<&[Mutex<Option<(usize, Node<S>)>>]>> = std::iter::once(None).chain(cells.chunks(share).map(Some)).collect();
                let (taken, found): (Vec<Vec<_>>, Vec<Option<W>>) = crate::runners::each(&jobs, |j| match j {
                    None => (Vec::new(), q.seek(&batch[0].node)),
                    Some(c) => (c.iter().map(|h| test(h.lock().unwrap().take().expect("a half, tested once"))).collect(), None),
                })
                .into_iter()
                .unzip();
                (taken.into_iter().flatten().collect(), found.into_iter().flatten().next())
            }
            false => rayon::join(|| halves.into_par_iter().map(&test).collect::<Vec<_>>(), || q.seek(&batch[0].node)),
        };
        if let Some(w) = found {
            if let Some(o) = self.take(taken, None) {
                self.done = Some(o);
            }
            return Some(Outcome::Found(w));
        }
        self.take(taken, Some(&seek))
    }

    pub fn settle_from(&mut self, bound: f64) {
        self.done = self.done.take().filter(|o| matches!(o, Outcome::Found(_)));
        let open = std::mem::take(&mut self.open).into_vec();
        for o in open {
            if o.bound >= bound {
                self.volume -= o.volume;
                self.depths[o.depth].waiting -= 1;
            } else {
                self.open.push(o);
            }
        }
        self.aside.retain(|o| o.bound < bound);
    }

    pub fn hunt(&mut self) {
        if self.hunting.is_some() {
            return;
        }
        self.hunting = Some((self.tested, self.unproven));
        let open = std::mem::take(&mut self.open).into_vec();
        self.open = open.into_iter().map(|o| Open { hunted: true, ..o }).collect();
    }

    pub fn finish<Q: Question<State = S, Witness = W>>(&mut self, q: &Q, limit: usize) -> Outcome<W> {
        loop {
            if let Some(o) = self.round(q, limit) {
                return o;
            }
        }
    }

    pub(crate) fn serially_with_limit(&mut self, limit: usize, most: usize, deadline: crate::stop::Limit, mut test: impl FnMut(&Node<S>) -> Test<S, W>) -> Outcome<W> {
        loop {
            let tested = |nodes: &[Node<S>]| {
                let mut tests = Vec::with_capacity(nodes.len());
                for n in nodes {
                    tests.push(test(n));
                    if matches!(tests.last(), Some(Test::Found(_))) {
                        break;
                    }
                }
                tests
            };
            if let Some(o) = self.round_by_until(limit, most, || deadline.reached(), tested) {
                return o;
            }
        }
    }

    pub fn round_by(&mut self, limit: usize, most: usize, test: impl FnOnce(&[Node<S>]) -> Vec<Test<S, W>>) -> Option<Outcome<W>> {
        self.round_by_until(limit, most, crate::stop::reached, test)
    }

    fn round_by_until(&mut self, limit: usize, most: usize, stopped: impl FnOnce() -> bool, test: impl FnOnce(&[Node<S>]) -> Vec<Test<S, W>>) -> Option<Outcome<W>> {
        let batch = match self.begin(limit, most.max(1), None, stopped) {
            Ok(b) => b,
            Err(o) => return Some(o),
        };
        let (depths, nodes): (Vec<usize>, Vec<Node<S>>) = self.halves(&batch, batch.len() > 8).into_iter().unzip();
        let tests = test(&nodes);
        assert!(tests.len() == nodes.len() || matches!(tests.last(), Some(Test::Found(_))), "a test for each box up to a witness");
        let s = &*self;
        let taken: Vec<_> = if batch.len() <= 8 {
            depths.into_iter().zip(nodes).zip(tests).map(|((depth, n), t)| s.place(depth, n, t)).collect()
        } else {
            depths.into_par_iter().zip(nodes).zip(tests).map(|((depth, n), t)| s.place(depth, n, t)).collect()
        };
        self.take(taken, None)
    }

    fn begin(&mut self, limit: usize, most: usize, seek: Seek<S, W>, stopped: impl FnOnce() -> bool) -> Result<Vec<Open<S>>, Outcome<W>> {
        if let Some(o) = self.done.take() {
            return Err(o);
        }
        if let Some(stuck) = self.aside.iter().filter(|_| !self.p.maps && self.hunting.is_none()).map(|o| o.seq).min() {
            return Err(self.end(Ended::Finest, Some(stuck), seek));
        }
        if self.open.is_empty() {
            return Err(match self.aside.is_empty() {
                true => Outcome::Proven,
                false => Outcome::Unknown(self.undecided(Ended::Finest, None)),
            });
        }
        if stopped() {
            return Err(Outcome::Unknown(self.undecided(Ended::Stopped, None)));
        }
        // A hunt's own cap does not read the budget; the rest does, each so a larger budget ends no sooner.
        let capped = self.hunting.is_some_and(|(from, _)| self.tested - from >= from);
        let over = self.tested >= limit
            || (self.hunting.is_none() && (self.forecast() > 4.0 * limit as f64 || (self.p.closing && 8 * self.tested >= limit && self.forecast() > 2.0 * limit as f64)));
        if over || capped {
            self.limited |= over;
            let seek = seek.filter(|_| !(over && self.probing));
            return Err(self.end(Ended::Limit, None, seek));
        }
        let batch: Vec<Open<S>> = (0..most.min(self.open.len())).filter_map(|_| self.open.pop()).collect();
        self.volume -= batch.iter().map(|o| o.volume).sum::<f64>();
        Ok(batch)
    }

    fn halves(&mut self, batch: &[Open<S>], parallel: bool) -> Vec<(usize, Node<S>)> {
        let halve_all = |o: &Open<S>| {
            let depth = o.depth + 1;
            halve(o).into_iter().map(move |n| (depth, n))
        };
        let halves: Vec<(usize, Node<S>)> = if parallel { batch.par_iter().flat_map_iter(halve_all).collect() } else { batch.iter().flat_map(halve_all).collect() };
        for o in batch {
            let d = &mut self.depths[o.depth];
            (d.waiting, d.halved) = (d.waiting - 1, d.halved + 1);
        }
        for &(depth, _) in &halves {
            self.depths[depth - 1].halves += 1;
        }
        halves
    }

    fn place(&self, depth: usize, n: Node<S>, t: Test<S, W>) -> Placed<S, W> {
        let side = (0..3).map(|k| n.b[k].hi - n.b[k].lo).filter(|w| w.is_finite()).fold(f64::INFINITY, f64::min);
        let t = match t {
            Test::Settled => Test::Settled,
            Test::Found(w) => Test::Found(w),
            Test::Open { bound, smear, state } => {
                let (node, smear) = (Node { state, ..n }, smear.weighed());
                let axis = self.axis(&node, &smear);
                let with = self.together(&node, &smear, axis);
                let volume = self.volume_of(&node);
                let bound = if bound.is_nan() { f64::NEG_INFINITY } else { bound };
                Test::Open { bound, smear, state: Open { node, depth, bound, axis, with, volume, hunted: self.hunting.is_some(), seq: 0 } }
            }
        };
        (depth, side, t)
    }

    fn take(&mut self, taken: Vec<Placed<S, W>>, seek: Seek<S, W>) -> Option<Outcome<W>> {
        self.tested += taken.len();
        let mut stuck = None;
        for (depth, side, t) in taken {
            self.res = self.res.min(side);
            if self.depths.len() <= depth {
                self.depths.resize(depth + 1, Depth::default());
            }
            self.depths[depth].tested += 1;
            match t {
                Test::Settled => {}
                Test::Found(w) => return Some(Outcome::Found(w)),
                Test::Open { state: mut o, .. } => {
                    o.seq = self.made;
                    self.made += 1;
                    if o.axis.is_none() {
                        if !self.p.maps && self.hunting.is_none() && stuck.is_none() {
                            stuck = Some(o.seq);
                        }
                        self.aside.push(o);
                        continue;
                    }
                    let d = &mut self.depths[depth];
                    (d.open, d.waiting) = (d.open + 1, d.waiting + 1);
                    self.volume += o.volume;
                    self.open.push(o);
                }
            }
        }
        stuck.map(|s| self.end(Ended::Finest, Some(s), seek))
    }

    pub fn forecast(&self) -> f64 {
        self.tested as f64 + self.ahead()
    }

    /// Knuth's estimate of a search tree's size, by depth.
    fn ahead(&self) -> f64 {
        let (mut below, mut total) = (0.0, 0.0);
        for d in (0..self.depths.len()).rev() {
            let x = &self.depths[d];
            let open = self.depths.get(d + 1).filter(|y| y.tested > 0).map_or(0.0, |y| y.open as f64 / y.tested as f64);
            let halves = if x.halved > 0 { x.halves as f64 / x.halved as f64 } else { 0.0 };
            below = halves * (1.0 + open * below);
            total += x.waiting as f64 * below;
        }
        total
    }

    fn end(&mut self, ended: Ended, stuck: Option<u64>, seek: Seek<S, W>) -> Outcome<W> {
        if let Some(seek) = seek {
            let mut first: Vec<&Open<S>> = self.open.iter().chain(self.aside.iter().filter(|o| Some(o.seq) == stuck)).collect();
            first.sort_unstable_by(|x, y| (Some(x.seq) != stuck).cmp(&(Some(y.seq) != stuck)).then(x.first(y)));
            first.truncate(BATCH);
            if let Some(w) = first.par_iter().map(|o| seek(&o.node)).collect::<Vec<_>>().into_iter().flatten().next() {
                return Outcome::Found(w);
            }
        }
        Outcome::Unknown(self.undecided(ended, stuck))
    }

    fn undecided(&mut self, ended: Ended, stuck: Option<u64>) -> Undecided {
        let (ended, hunt) = match self.hunting {
            Some((from, why)) => {
                let stopped = match ended {
                    Ended::Stopped => HuntEnd::Time,
                    Ended::Finest => HuntEnd::Stuck,
                    Ended::Limit if self.sought() >= from => HuntEnd::Cap,
                    Ended::Limit => HuntEnd::Budget,
                };
                (why, Some(Hunt { cells: self.sought(), stopped }))
            }
            None => (ended, None),
        };
        self.unproven = ended;
        let left = || self.open.iter().chain(&self.aside);
        let stuck = stuck.or(self.hunting.and(self.aside.first().map(|o| o.seq)));
        let cell = left().find(|o| Some(o.seq) == stuck).or(self.open.peek()).or(self.aside.first()).map(|o| [o.node.b.map(|x| x.lo), o.node.b.map(|x| x.hi)]);
        let bound = left().map(|o| o.bound).fold(f64::INFINITY, f64::min);
        Undecided { bound, cells: self.open.len() + self.aside.len(), volume: left().map(|o| o.node.b.iter().map(|x| x.hi - x.lo).product::<f64>()).sum(), cell, ended, hunt }
    }

    fn volume_of(&self, n: &Node<S>) -> f64 {
        let width = |(a, b): (f64, f64)| Some(b - a).filter(|w| w.is_finite() && *w > 0.0);
        let share = |s: (f64, f64), whole: Option<(f64, f64)>| width(s).map_or(1.0, |w| w / whole.and_then(width).unwrap_or(1.0));
        let space = n.b.iter().map(|x| share((x.lo, x.hi), None));
        let params = n.ctx.p_spans.iter().filter(|s| !s.derived).map(|s| share(s.span, Some(s.band)));
        space.chain(params).chain(n.ctx.t_span.map(|s| share(s, self.t_band))).product()
    }
}

#[cfg(test)]
mod tests;
