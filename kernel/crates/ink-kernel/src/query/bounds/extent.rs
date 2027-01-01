use super::exterior::{Exterior, Undecided, certify_on, certify_reads};
use super::*;
use crate::query::proof::{worked, worked_len};
use crate::query::rotation;
use ink_core::eval::eval_interval_in;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Extent {
    Empty,
    Bounded(V3, V3),
    Unbounded,
    Stopped,
}

pub(super) const EXTENT_BUDGET: usize = 1 << 13;

const TB: f64 = 1_099_511_627_776.0;

pub const REACH: f64 = 1e9;

pub fn extent(tape: &Arc<Tape>, ctx: &Ctx, window: (V3, V3)) -> Extent {
    extent_with_limit(tape, ctx, window, Limit::current())
}

pub fn extent_with_limit(tape: &Arc<Tape>, ctx: &Ctx, window: (V3, V3), limit: Limit) -> Extent {
    let (key, ctx) = crate::cache::ask_region(crate::code(), "extent", &[tape], ctx, window, |_| {});
    crate::cache::answer_if(key, || extent_now(tape, &ctx, window, limit), |e| *e != Extent::Stopped)
}

pub(in crate::query) fn extent_now(tape: &Arc<Tape>, ctx: &Ctx, window: (V3, V3), limit: Limit) -> Extent {
    let mut found = Found::with(limit);
    let mut budget = EXTENT_BUDGET >> 10;
    while !limit.reached() {
        if let Some(e) = extent_within(tape, tape.len() - 1, ctx, window, budget, &mut found) {
            return if limit.reached() { Extent::Stopped } else { e };
        }
        if budget >= EXTENT_BUDGET {
            break;
        }
        budget *= 2;
    }
    if limit.reached() { Extent::Stopped } else { Extent::Unbounded }
}

pub(in crate::query) struct Found<'a> {
    limit: Limit<'a>,
    results: HashMap<Vec<usize>, Result<Extent, usize>>,
    searches: HashMap<Vec<usize>, Covers>,
    /// Each member of a union keeps its own walks, so the members are bounded side by side
    /// and a larger budget resumes each where it stopped.
    members: HashMap<usize, Found<'a>>,
}

impl Default for Found<'_> {
    fn default() -> Self {
        Self::with(Limit::current())
    }
}

impl<'a> Found<'a> {
    fn with(limit: Limit<'a>) -> Self {
        Self { limit, results: HashMap::new(), searches: HashMap::new(), members: HashMap::new() }
    }
}

fn extent_within(tape: &Arc<Tape>, i: usize, ctx: &Ctx, window: (V3, V3), budget: usize, found: &mut Found) -> Option<Extent> {
    use ink_core::graph::BinOp;
    use ink_core::tape::Op;
    if found.limit.reached() {
        return None;
    }
    let i = value_of(tape, i);
    match found.results.get([i].as_slice()) {
        Some(Ok(e)) => return Some(*e),
        Some(Err(b)) if *b >= budget => return None,
        _ => {}
    }
    let is = |i: usize, o: BinOp| matches!(tape.ssa[i].op, Op::Bin(x) if x == o);
    let e = match tape.ssa[i].op {
        Op::Bin(BinOp::Min) => {
            // A union's box is its members' boxes joined. Each member is a walk of its own,
            // read side by side and joined in member order: the same on any number of threads.
            let limit = found.limit;
            let mut each: Vec<(usize, Found)> = members(tape, i, BinOp::Min).into_iter().map(|m| (m, found.members.remove(&m).unwrap_or_else(|| Found::with(limit)))).collect();
            let es: Vec<Option<Extent>> = each.par_iter_mut().map(|(m, kept)| extent_within(tape, *m, ctx, window, budget, kept)).collect();
            found.members.extend(each);
            union(es.into_iter(), |e| e)
        }
        Op::Bin(BinOp::Max) => match members(tape, i, BinOp::Max)[..] {
            [m] => extent_within(tape, m, ctx, window, budget, found),
            ref ms => {
                let mut e = None;
                for &m in ms {
                    if found.limit.reached() {
                        return None;
                    }
                    e = extent_within(tape, m, ctx, window, budget, found).filter(|e| *e != Extent::Unbounded);
                    if e.is_some() {
                        break;
                    }
                }
                let bounded = |e: &Option<Extent>| matches!(e, Some(Extent::Bounded(..) | Extent::Empty));
                let split = |u: usize, found: &mut Found| {
                    let rest: Vec<usize> = ms.iter().copied().filter(|&m| m != u).collect();
                    let mut cones = Cones::new(tape);
                    let (all, with, mut read, mut each) = (cones.len(&[i]), cones.len(&rest) + 1, 0, Vec::new());
                    for m in members(tape, u, BinOp::Min) {
                        if found.limit.reached() {
                            return None;
                        }
                        let (s, e): (Vec<usize>, _) = (rest.iter().copied().chain([m]).collect(), extent_within(tape, m, ctx, window, budget, found));
                        if !bounded(&e) {
                            read += with + cones.len(&[m]);
                            if read > all {
                                return None;
                            }
                        }
                        each.push((s, e));
                    }
                    each.iter().any(|(_, e)| bounded(e)).then_some(each)
                };
                match e {
                    Some(e) => Some(e),
                    None => match ms.iter().rev().find(|&&m| is(m, BinOp::Min)).and_then(|&u| split(u, found)) {
                        Some(each) => {
                            let parts = union(each.into_iter(), |(s, alone)| match alone {
                                Some(e @ (Extent::Bounded(..) | Extent::Empty)) => Some(e),
                                _ => found_whole(tape, &s, ctx, window, budget, found),
                            });
                            // A member can become bounded while the whole's exterior is still being checked.
                            // Keep that proof going until the split yields a bound of its own.
                            if !bounded(&parts) && found.searches.get([i].as_slice()).is_some_and(|c| c.waiting.iter().any(Option::is_some)) {
                                found_whole(tape, &[i], ctx, window, budget, found)
                            } else {
                                parts
                            }
                        }
                        None => found_whole(tape, &[i], ctx, window, budget, found),
                    },
                }
            }
        },
        Op::Bin(BinOp::Sub) if budget == EXTENT_BUDGET => found.search(tape, &[i], ctx, window, budget).or_else(|| expanded_union(tape, i, ctx, window, found.limit)),
        _ => found.search(tape, &[i], ctx, window, budget),
    };
    found.results.insert(vec![i], e.ok_or(budget));
    e
}

/// A smooth union subtracts a correction that can read coordinates outside
/// a twist. If min(a, b) - d is negative and d <= h, then a - h or b - h
/// is negative. Each of those fields can be untwisted on its own.
fn expanded_union(t: &Tape, i: usize, ctx: &Ctx, window: (V3, V3), limit: Limit) -> Option<Extent> {
    use ink_core::eval::{eval_interval_clamped_while, eval_interval_rounded_while};
    use ink_core::graph::BinOp;
    use ink_core::tape::{Ins, Op};
    let sub = t.ssa[i];
    let m = t.ssa[value_of(t, sub.a as usize)];
    // The generated offsets are constants, so this fallback never splits them again.
    if !matches!(m.op, Op::Bin(BinOp::Min)) || t.fixed[sub.b as usize] || limit.reached() {
        return None;
    }
    let d = t.cone(sub.b as usize);
    let check = || if limit.reached() { Err(Stopped) } else { Ok(()) };
    let mut values = Vec::new();
    worked(&d);
    let exact = eval_interval_clamped_while(&d, ctx, [I::ENTIRE; 3], &[], &mut values, check).ok()??;
    worked(&d);
    let rounded = eval_interval_rounded_while(&d, ctx, [I::new(-f64::MAX, f64::MAX); 3], &[], &mut values, check).ok()??;
    if !exact.is_finite() || !rounded.is_finite() {
        return None;
    }
    let h = exact.hi.max(rounded.hi);
    union([m.a, m.b].into_iter(), |j| {
        check().ok()?;
        let part = t.cone(j as usize);
        let n = part.len() as u32;
        let shifted = part.appended(&[Ins { op: Op::Const(h), out: 0, a: 0, b: 0, c: 0 }, Ins { op: Op::Bin(BinOp::Sub), out: 0, a: n - 1, b: n, c: 0 }]);
        match extent_with_limit(&Arc::new(shifted), ctx, window, limit) {
            e @ (Extent::Empty | Extent::Bounded(..)) => Some(e),
            _ => None,
        }
    })
}

fn found_whole(tape: &Arc<Tape>, set: &[usize], ctx: &Ctx, window: (V3, V3), budget: usize, found: &mut Found) -> Option<Extent> {
    if found.limit.reached() {
        return None;
    }
    let mut key = set.to_vec();
    key.sort_unstable();
    key.push(usize::MAX);
    match found.results.get(&key) {
        Some(Ok(e)) => return Some(*e),
        Some(Err(b)) if *b >= budget => return None,
        _ => {}
    }
    let first = !found.results.contains_key(&key);
    let never = || crate::centred::centred_at_least(&[(&whole(tape, set), 0.0)], ctx, [I::ENTIRE; 3], 0.0);
    let e = found.search(tape, set, ctx, window, budget).or_else(|| (first && !found.limit.reached() && never()).then_some(Extent::Empty));
    found.results.insert(key, e.ok_or(budget));
    e
}

fn union<T>(items: impl Iterator<Item = T>, mut extent: impl FnMut(T) -> Option<Extent>) -> Option<Extent> {
    let mut u = Extent::Empty;
    for s in items {
        u = match (u, extent(s)?) {
            (_, Extent::Unbounded) => return Some(Extent::Unbounded),
            (Extent::Bounded(l0, h0), Extent::Bounded(l1, h1)) => {
                let (lo, hi) = ink_core::v3::box_union((l0, h0), (l1, h1));
                Extent::Bounded(lo, hi)
            }
            (Extent::Empty, e) => e,
            (e, _) => e,
        };
    }
    Some(u)
}

pub(super) struct Cones<'a> {
    tape: &'a Tape,
    mark: Vec<u32>,
    walks: u32,
}

impl<'a> Cones<'a> {
    pub(super) fn new(tape: &'a Tape) -> Self {
        Cones { tape, mark: vec![0; tape.len()], walks: 0 }
    }

    pub(super) fn len(&mut self, set: &[usize]) -> usize {
        self.walks += 1;
        let (mut stack, mut n) = (set.to_vec(), set.len() - 1);
        while let Some(j) = stack.pop() {
            if std::mem::replace(&mut self.mark[j], self.walks) != self.walks {
                n += 1;
                let (args, k) = self.tape.ssa[j].args();
                stack.extend(args[..k].iter().map(|&a| a as usize));
            }
        }
        n
    }
}

pub(super) fn whole(tape: &Arc<Tape>, set: &[usize]) -> Arc<Tape> {
    if set == [tape.len() - 1] { tape.clone() } else { Arc::new(tape.cone_max(set)) }
}

pub(super) fn value_of(tape: &Tape, mut i: usize) -> usize {
    use ink_core::tape::Op;
    while let Op::Tag(_) | Op::Lipschitz | Op::Deriv(..) | Op::Real = tape.ssa[i].op {
        i = tape.ssa[i].a as usize;
    }
    i
}

pub(super) fn members(tape: &Tape, i: usize, op: ink_core::graph::BinOp) -> Vec<usize> {
    use ink_core::tape::Op;
    let (mut out, mut stack, mut seen) = (Vec::new(), vec![i], vec![false; tape.ssa.len()]);
    while let Some(j) = stack.pop() {
        let j = value_of(tape, j);
        if std::mem::replace(&mut seen[j], true) {
            continue;
        }
        match tape.ssa[j].op {
            Op::Bin(o) if o == op => stack.extend([tape.ssa[j].b as usize, tape.ssa[j].a as usize]),
            _ => out.push(j),
        }
    }
    let mut cones = Cones::new(tape);
    out.sort_by_cached_key(|&m| (cones.len(&[m]), m));
    out
}

struct ExtentWalk<C> {
    stack: Vec<Spec<C>>,
    lo: V3,
    hi: V3,
    evals: usize,
    /// A cell split into itself. Its step is a function of the cell, so read again it splits into
    /// itself again: the walk never empties its stack, whatever the budget.
    endless: bool,
}

/// A walk's cell: a region and the tape read over it.
trait Same {
    /// The same region on the same tape, so the same step.
    fn same(&self, other: &Self) -> bool;
}

struct Spec<C> {
    cell: C,
    step: Option<Box<Step<C>>>,
}

enum Step<C> {
    Skip,
    Settled(usize),
    Join(usize, [I; 3]),
    Split(usize, Option<usize>, Vec<Spec<C>>),
}

const AHEAD_DEPTH: u32 = 2;

impl<C: Same + Send> ExtentWalk<C> {
    fn new(stack: Vec<C>) -> Self {
        Self { stack: stack.into_iter().map(|cell| Spec { cell, step: None }).collect(), lo: [f64::INFINITY; 3], hi: [f64::NEG_INFINITY; 3], evals: 0, endless: false }
    }

    /// Each step is a function of its cell, so the walk and where a budget stops it match on any thread count.
    fn walk(&mut self, budget: usize, limit: Limit, step: &(dyn Fn(&C) -> Step<C> + Sync)) -> Option<Extent> {
        // A finished walk already submitted its proposal, including one that failed certification.
        if self.stack.is_empty() || self.endless {
            return None;
        }
        // Each speculative worker explores a binary subtree. Keep the first
        // eight-cell probe serial and fan out as the caller grants more cells.
        let threads = rayon::current_num_threads().min(budget >> (AHEAD_DEPTH + 1));
        while !limit.reached() {
            let Some(mut x) = self.stack.pop() else { return Some(self.extent()) };
            if x.step.is_none() {
                if threads > 1 {
                    let mut picks: Vec<&mut Spec<C>> =
                        std::iter::once(&mut x).chain(self.stack.iter_mut().rev().take(4 * threads).filter(|s| s.step.is_none()).take(threads - 1)).collect();
                    picks.par_iter_mut().for_each(|s| ahead(s, AHEAD_DEPTH, limit, step));
                } else {
                    x.step = Some(Box::new(step(&x.cell)));
                }
            }
            if limit.reached() || x.step.is_none() {
                self.stack.push(x);
                return None;
            }
            match *x.step.take().expect("a step found") {
                Step::Skip => {}
                Step::Settled(n) => {
                    self.evals += 1;
                    worked_len(n);
                }
                Step::Join(n, b) => {
                    self.evals += 1;
                    worked_len(n);
                    self.join(b);
                }
                Step::Split(n, far, kids) => {
                    self.evals += 1;
                    worked_len(n);
                    // Halving runs out of floats: a sector doubled past the largest, a box between two
                    // neighbours. The half that is the cell again would be read for the rest of every budget.
                    if kids.iter().any(|k| k.cell.same(&x.cell)) {
                        self.endless = true;
                        return None;
                    }
                    if self.evals >= budget {
                        x.step = Some(Box::new(Step::Split(n, far, kids)));
                        self.stack.push(x);
                        self.evals -= 1;
                        return None;
                    }
                    if let Some(m) = far {
                        self.evals += 1;
                        worked_len(m);
                    }
                    self.stack.extend(kids);
                }
            }
        }
        None
    }

    fn join(&mut self, b: [I; 3]) {
        for k in 0..3 {
            self.lo[k] = self.lo[k].min(b[k].lo);
            self.hi[k] = self.hi[k].max(b[k].hi);
        }
    }

    fn extent(&self) -> Extent {
        if self.lo[0] > self.hi[0] { Extent::Empty } else { Extent::Bounded(self.lo, self.hi) }
    }
}

fn ahead<C: Send>(x: &mut Spec<C>, depth: u32, limit: Limit, step: &(dyn Fn(&C) -> Step<C> + Sync)) {
    if limit.reached() {
        return;
    }
    if x.step.is_none() {
        x.step = Some(Box::new(step(&x.cell)));
    }
    if depth > 0
        && let Some(Step::Split(_, _, kids)) = x.step.as_deref_mut()
    {
        kids.par_iter_mut().for_each(|k| ahead(k, depth - 1, limit, step));
    }
}

struct Covers {
    tape: Arc<Tape>,
    sectors: ExtentWalk<Sector>,
    boxes: ExtentWalk<CompactBox>,
    /// Each walk's proposal whose certification ran out of reads, read again with a larger budget's.
    /// Each walk's own: a proposal is its walk's one and only, so what is kept is of it.
    waiting: [Option<(Extent, Option<Exterior>)>; 2],
}

impl Found<'_> {
    pub(in crate::query) fn search(&mut self, tape: &Arc<Tape>, set: &[usize], ctx: &Ctx, window: (V3, V3), budget: usize) -> Option<Extent> {
        let limit = self.limit;
        if limit.reached() {
            return None;
        }
        let (covers, first) = match self.searches.get_mut(set) {
            Some(covers) => (covers, false),
            None => {
                let t = whole(tape, set);
                if reaches_far(&t, ctx, window, limit) {
                    return Some(Extent::Unbounded);
                }
                if limit.reached() {
                    return None;
                }
                let covers = self.searches.entry(set.to_vec()).or_insert_with(|| Covers::new(&t, ctx, window));
                (covers, true)
            }
        };
        // Try the cheap covers before asking a twist to bound its untwisted part.
        let (t, reads) = (&covers.tape, certify_reads(budget));
        let certify = |(e, mut kept), waiting: &mut Option<(Extent, Option<Exterior>)>| match certify_on(t, ctx, e, limit, reads, &mut kept) {
            Ok(e) => e,
            Err(Undecided) => {
                *waiting = Some((e, kept));
                None
            }
        };
        let [sectors, boxes] = &mut covers.waiting;
        let e = sectors
            .take()
            .or_else(|| extent_sectors(&mut covers.sectors, ctx, window, budget, limit).map(|e| (e, None)))
            .and_then(|e| certify(e, sectors))
            .or_else(|| boxes.take().or_else(|| extent_boxes(&mut covers.boxes, ctx, window, budget, limit).map(|e| (e, None))).and_then(|e| certify(e, boxes)))
            .or_else(|| if first && !limit.reached() { rotation::extent(t, ctx, window, limit) } else { None });
        if e.is_some() {
            self.searches.remove(set);
        }
        e
    }
}

/// Propose a world box for a twist to certify with its proven coordinate ranges.
pub(in crate::query) fn cover_proposal(tape: &Arc<Tape>, ctx: &Ctx, window: (V3, V3), limit: Limit) -> Option<Extent> {
    let mut covers = Covers::new(tape, ctx, window);
    extent_sectors(&mut covers.sectors, ctx, window, EXTENT_BUDGET, limit).or_else(|| extent_boxes(&mut covers.boxes, ctx, window, EXTENT_BUDGET, limit))
}

fn reaches_far(tape: &Tape, ctx: &Ctx, window: (V3, V3), limit: Limit) -> bool {
    let (c, r) = centre_radius(window);
    let mut slots = Vec::new();
    (0..27).filter(|&k| k != 13).take_while(|_| !limit.reached()).any(|k| {
        let d = [k % 3, k / 3 % 3, k / 9].map(|x| x as f64 - 1.0);
        let p: [I; 3] = std::array::from_fn(|a| I::point(c[a] + TB * r[a] * d[a]));
        worked(tape);
        eval_interval_in(tape, ctx, p, None, &mut slots).all_inside()
    })
}

/// r must not be 0 (the sectors would collapse onto c); both halved before the sum, which overflows near 1e308.
fn centre_radius(window: (V3, V3)) -> (V3, V3) {
    (std::array::from_fn(|k| 0.5 * window.0[k] + 0.5 * window.1[k]), std::array::from_fn(|k| (0.5 * window.1[k] - 0.5 * window.0[k]).max(f64::MIN_POSITIVE)))
}

#[derive(Clone)]
struct Sector {
    axis: usize,
    side: f64,
    v: [(f64, f64); 2],
    s: (f64, f64),
    tape: Arc<Tape>,
}

struct CompactBox {
    lo: V3,
    hi: V3,
    tape: Arc<Tape>,
}

impl Same for Sector {
    fn same(&self, o: &Self) -> bool {
        let bits = |x: (f64, f64)| (x.0.to_bits(), x.1.to_bits());
        (self.axis, self.side.to_bits(), self.v.map(bits), bits(self.s)) == (o.axis, o.side.to_bits(), o.v.map(bits), bits(o.s)) && Arc::ptr_eq(&self.tape, &o.tape)
    }
}

impl Same for CompactBox {
    fn same(&self, o: &Self) -> bool {
        (self.lo.map(f64::to_bits), self.hi.map(f64::to_bits)) == (o.lo.map(f64::to_bits), o.hi.map(f64::to_bits)) && Arc::ptr_eq(&self.tape, &o.tape)
    }
}

impl Covers {
    fn new(tape: &Arc<Tape>, ctx: &Ctx, window: (V3, V3)) -> Self {
        let (c, r) = centre_radius(window);
        let mut sectors = ExtentWalk::new(
            (0..6).map(|f| Sector { axis: f / 2, side: if f % 2 == 0 { -1.0 } else { 1.0 }, v: [(-1.0, 1.0); 2], s: (1.0, f64::INFINITY), tape: tape.clone() }).collect(),
        );
        let wbox = std::array::from_fn(|k| I::new((c[k] - r[k]).next_down(), (c[k] + r[k]).next_up()));
        if ink_core::eval::eval_interval_linear(tape, ctx, &ink_core::eval::Region::Box(wbox), None).may_be_inside() {
            sectors.join(wbox);
        }
        let boxes = ExtentWalk::new(vec![CompactBox { lo: [-1.0; 3], hi: [1.0; 3], tape: tape.clone() }]);
        Self { tape: tape.clone(), sectors, boxes, waiting: [None, None] }
    }
}

fn extent_sectors(cover: &mut ExtentWalk<Sector>, ctx: &Ctx, window: (V3, V3), budget: usize, limit: Limit) -> Option<Extent> {
    use ink_core::eval::{Region, eval_interval_linear};
    let (c, r) = centre_radius(window);
    let others = |axis: usize| -> [usize; 2] { [(axis + 1) % 3, (axis + 2) % 3] };
    let region = |x: &Sector| {
        let mut q = [I::point(0.0); 3];
        q[x.axis] = I::point(x.side);
        for (j, &k) in others(x.axis).iter().enumerate() {
            q[k] = I::new(x.v[j].0, x.v[j].1);
        }
        Region::Sector { c, r, q, s: I::new(x.s.0, x.s.1) }
    };
    let step = |x: &Sector| -> Step<Sector> {
        // Doubled past the largest float: no real point is that far.
        if x.s.0.is_infinite() {
            return Step::Skip;
        }
        let reg = region(x);
        let mut ch = vec![BOTH; x.tape.len()];
        let v = eval_interval_linear(&x.tape, ctx, &reg, Some(&mut ch));
        let n = x.tape.len();
        if v.none_inside() {
            return Step::Settled(n);
        }
        let far = x.s.1.is_infinite();
        let width = (x.v[0].1 - x.v[0].0).max(x.v[1].1 - x.v[1].0);
        let fine = if x.s.0 >= 2.0 { 0.5 } else { 0.125 };
        if !far && width <= fine && x.s.1 <= 2.0 * x.s.0 {
            return Step::Join(n, reg.bounds());
        }
        let sub = x.tape.narrowed(&ch);
        let kid = |f: &dyn Fn(&mut Sector)| {
            let mut y = Sector { tape: sub.clone(), ..x.clone() };
            f(&mut y);
            Spec { cell: y, step: None }
        };
        let checked = far && width > 1.0 / 64.0;
        let narrower = !far
            || checked && {
                let mut y = region(x);
                if let Region::Sector { s, .. } = &mut y {
                    *s = I::new(x.s.0.max((REACH + c[x.axis].abs()) / r[x.axis]), f64::INFINITY);
                }
                eval_interval_linear(&sub, ctx, &y, None).may_be_inside()
            };
        let kids = if narrower {
            let j = if x.v[0].1 - x.v[0].0 >= x.v[1].1 - x.v[1].0 { 0 } else { 1 };
            let m = 0.5 * (x.v[j].0 + x.v[j].1);
            vec![kid(&|y| y.v[j].1 = m), kid(&|y| y.v[j].0 = m)]
        } else {
            let m = 2.0 * x.s.0;
            vec![kid(&|y| y.s.1 = m), kid(&|y| y.s.0 = m)]
        };
        Step::Split(n, checked.then(|| sub.len()), kids)
    };
    cover.walk(budget, limit, &step)
}

/// x = c + r u / (1 - |u|): u = +-1/2 is the window's faces, u = +-1 infinity.
fn from_u(u: f64, c: f64, r: f64) -> f64 {
    if u >= 1.0 {
        f64::INFINITY
    } else if u <= -1.0 {
        f64::NEG_INFINITY
    } else if u == 0.5 {
        c + r
    } else if u == -0.5 {
        c - r
    } else {
        c + r * u / (1.0 - u.abs())
    }
}

fn extent_boxes(cover: &mut ExtentWalk<CompactBox>, ctx: &Ctx, window: (V3, V3), budget: usize, limit: Limit) -> Option<Extent> {
    use ink_core::eval::{Region, eval_interval_linear};
    let (c, r) = centre_radius(window);
    let step = |cell: &CompactBox| -> Step<CompactBox> {
        let b: [I; 3] = std::array::from_fn(|k| I::new(from_u(cell.lo[k], c[k], r[k]), from_u(cell.hi[k], c[k], r[k])));
        let mut ch = vec![BOTH; cell.tape.len()];
        let v = eval_interval_linear(&cell.tape, ctx, &Region::Box(b), Some(&mut ch));
        let n = cell.tape.len();
        if v.none_inside() || (0..3).any(|k| cell.lo[k] >= 1.0 || cell.hi[k] <= -1.0) {
            return Step::Settled(n);
        }
        let infinite: Vec<usize> = (0..3).filter(|&k| cell.lo[k] <= -1.0 || cell.hi[k] >= 1.0).collect();
        if infinite.is_empty() {
            return Step::Join(n, b);
        }
        let sub = cell.tape.narrowed(&ch);
        let width = |k: usize| (cell.hi[k] - cell.lo[k], infinite.contains(&k));
        let k = (0..3).max_by(|&i, &j| width(i).partial_cmp(&width(j)).unwrap()).unwrap();
        let m = 0.5 * (cell.lo[k] + cell.hi[k]);
        let (mut h1, mut l2) = (cell.hi, cell.lo);
        (h1[k], l2[k]) = (m, m);
        Step::Split(
            n,
            None,
            vec![Spec { cell: CompactBox { lo: cell.lo, hi: h1, tape: sub.clone() }, step: None }, Spec { cell: CompactBox { lo: l2, hi: cell.hi, tape: sub }, step: None }],
        )
    };
    cover.walk(budget, limit, &step)
}
