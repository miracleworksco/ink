use super::bounds::{bounds_brief, bounds_quick, max_extent};
use super::cover::Cover;
use super::proof::{Confirm, Ended, Verdict, in_span};
use crate::scope::At;
use crate::search;
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::interval::I;
use ink_core::tape::{BOTH, Tape};
use std::collections::HashMap;
use std::sync::Arc;

mod depth;
mod helix;
mod question;
mod section;
mod smear;

use depth::deepen;
pub(super) use smear::{reach, seams, shares_of};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Proof {
    pub verdict: Verdict,
    pub res: f64,
    pub tol: f64,
    pub exact: bool,
    pub loose: Vec<Loose>,
    /// The deepest point the walk from the witness reached, if deeper than it, and how deep: the field there.
    #[serde(default)]
    pub deepest: Option<(V3, f64)>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Loose {
    pub cell: [V3; 2],
    pub params: Vec<(u32, (f64, f64))>,
    pub t: Option<(f64, f64)>,
}

impl Loose {
    fn of(b: [I; 3], ctx: &Ctx) -> Loose {
        Loose { cell: [b.map(|x| x.lo), b.map(|x| x.hi)], ..Loose::over(ctx) }
    }

    /// A cell yet to be said, over all `ctx` ranges.
    pub(crate) fn over(ctx: &Ctx) -> Loose {
        let params = ctx.p_spans.iter().filter(|s| !s.derived).map(|s| (s.k, s.span)).collect();
        Loose { cell: [[0.0; 3]; 2], params, t: ctx.t_span }
    }

    pub fn scope(&self, ctx: &Ctx) -> Ctx {
        let mut c = self.params.iter().fold(ctx.clone(), |c, &(k, span)| c.with_param(k, span));
        if self.t.is_some() {
            c.t_span = self.t;
        }
        c.into_scope()
    }
}

pub const LOOSE: usize = 64;

pub fn prove_empty(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, res: Option<f64>, floor: f64, tol: f64) -> Proof {
    empty_now(tape, None, ctx, lo, hi, res, floor, tol).0
}

pub fn prove_empty_within(tape: &Arc<Tape>, except: Option<&Except>, ctx: &Ctx, lo: V3, hi: V3, res: Option<f64>, floor: f64, tol: f64, boxes: usize) -> Proof {
    empty_within(tape, except, ctx, lo, hi, res, floor, tol, boxes, Start::Full).0
}

/// `prove_empty_within`, or `None` where its search would end on `boxes` rather than its own course: an answer
/// given is the one the whole budget ([`BOXES`]) gives.
#[allow(clippy::too_many_arguments)]
pub fn prove_empty_unlimited_within(tape: &Arc<Tape>, except: Option<&Except>, ctx: &Ctx, lo: V3, hi: V3, res: Option<f64>, floor: f64, tol: f64, boxes: usize) -> Option<Proof> {
    let (proof, _, limited) = empty_within(tape, except, ctx, lo, hi, res, floor, tol, boxes, Start::Probe(BOXES));
    (!limited).then_some(proof)
}

/// h = max(a, -b); h = 0 is such a point only where a < 0 (b reads 0 there, which is not inside b).
#[derive(Clone)]
pub struct Except {
    pub a: Arc<Tape>,
    pub b: Arc<Tape>,
}

pub fn prove_empty_except(tape: &Arc<Tape>, except: &Except, ctx: &Ctx, lo: V3, hi: V3, res: Option<f64>, floor: f64, tol: f64) -> Proof {
    empty_now(tape, Some(except), ctx, lo, hi, res, floor, tol).0
}

pub(super) fn empty_now(tape: &Arc<Tape>, except: Option<&Except>, ctx: &Ctx, lo: V3, hi: V3, res: Option<f64>, floor: f64, tol: f64) -> (Proof, usize) {
    let (proof, tested, _) = empty_within(tape, except, ctx, lo, hi, res, floor, tol, BOXES, Start::Full);
    (proof, tested)
}

/// A probe must use its parent search's bounds even if the probe itself can read only a few boxes.
/// A caller that just limits the number of cells in a regular search still gets the regular bounds.
enum Start {
    Full,
    Budgeted,
    Probe(usize),
}

pub(crate) fn prove_budgeted(tape: &Arc<Tape>, except: Option<&Except>, ctx: &Ctx, lo: V3, hi: V3, opts: &crate::ranged::ProofOptions, probe: Option<usize>) -> Option<Proof> {
    let boxes = probe.map_or(opts.boxes, |n| n.min(opts.boxes));
    let start = if probe.is_some() { Start::Probe(opts.boxes) } else { Start::Budgeted };
    let (proof, _, limited) = empty_within(tape, except, ctx, lo, hi, opts.res, opts.floor(), opts.tol, boxes, start);
    (probe.is_none() || !limited).then_some(proof)
}

/// The proof, the boxes tested, and whether the budget (`boxes`) ended the search. A `probe` asks only for an
/// answer reached within the budget: once the budget ends the search, what it gives is no answer.
#[allow(clippy::too_many_arguments)]
fn empty_within(tape: &Arc<Tape>, except: Option<&Except>, ctx: &Ctx, lo: V3, hi: V3, res: Option<f64>, floor: f64, tol: f64, boxes: usize, start: Start) -> (Proof, usize, bool) {
    assert!(floor > 0.0, "an emptiness search needs a positive floor to stop at");
    let limit = crate::stop::Limit::current();
    let ctx = Arc::new(in_span(ctx));
    let proven = Proof { verdict: Verdict::Proven, res: max_extent(lo, hi) / 32.0, tol, exact: true, loose: Vec::new(), deepest: None };
    let held = except.map_or(tape, |e| &e.a);
    let (whole, probe) = match start {
        Start::Full => (BOXES, false),
        Start::Budgeted => (boxes, false),
        Start::Probe(n) => (n, true),
    };
    let brief = whole <= BRIEF;
    let Some((blo, bhi, _)) = bounds_brief(held, &ctx, lo, hi, whole) else { return (proven, 0, false) };
    let (first, floor) = first_cells(max_extent(blo, bhi), res, floor);
    let Some((blo, bhi, _)) = bounds_brief(held, &ctx, blo, bhi, whole) else { return (proven, 0, false) };
    let unknown = |res, ended| {
        let verdict = Verdict::Unknown { cells: 1, volume: f64::INFINITY, ended, cell: None, attained: None, hunt: None };
        (Proof { verdict, res, tol, exact: false, loose: Vec::new(), deepest: None }, 0, false)
    };
    let mut finest = first;
    if !finest.is_finite() {
        return unknown(finest, Ended::Limit);
    }
    while finest > floor {
        finest *= 0.5;
    }
    let Some(root) = lattice(blo, bhi, finest) else { return unknown(finest, Ended::Limit) };
    let empty = |finest: f64| Empty { brief, ..Empty::new(tol, (blo, bhi), (lo, hi), &ctx, tape, finest) };
    let q = empty(finest);
    let mut tested = 0;
    if except.is_none() && helix::holds(tape, &ctx, q.region, limit, boxes.min(section::SECTION_BOXES), &mut tested).is_some() {
        return (Proof { res: first, ..proven }, tested, false);
    }
    // Search::new evaluates its roots before finish checks the budget. A spent
    // probe must not get a second, potentially less exact answer from that root.
    if limit.reached() {
        return (unknown(finest, Ended::Stopped).0, tested, false);
    }
    let boxes = boxes - tested;
    if boxes == 0 {
        return (unknown(finest, Ended::Limit).0, tested, true);
    }
    let state = (Kept::of(tape), Kept::of(tape), except.map(|e| (Kept::of(&e.a), Kept::of(&e.b))));
    let mut roots = vec![search::Node { b: root, ctx: ctx.clone(), state }];
    if except.is_none()
        && let Some((k, pieces)) = fold_pieces(tape, &ctx, q.region)
    {
        if pieces > boxes {
            return (unknown(finest, Ended::Limit).0, tested, true);
        }
        while roots.len() < pieces {
            if limit.reached() {
                return (unknown(finest, Ended::Stopped).0, tested, false);
            }
            roots = roots
                .into_iter()
                .flat_map(|n| {
                    let (a, b) = crate::scope::halves(&n.ctx, k);
                    [a, b].map(|mut c| {
                        c.p_spans.narrow(k, c.p_spans.get(k).unwrap());
                        search::Node { b: root, ctx: Arc::new(c), state: n.state.clone() }
                    })
                })
                .collect();
        }
    }
    let (mut searched, mut s) = empty_run(&q, roots, finest, boxes, probe);
    if s.limited() && probe {
        return (searched, s.tested() + tested, true);
    }
    // A few cells left open at the finest size say where the grid fell, not what the parts do: those alone are halved on.
    let mut finer = finest;
    let mut unfinished = None;
    for _ in 0..FINER {
        let Verdict::Unknown { cells: 1..=FEW, ended: Ended::Finest, .. } = searched.verdict else { break };
        let used = tested + s.tested();
        if tol <= 0.0 {
            break;
        }
        // Where the budget or the time ends it, that is what the answer says.
        if limit.reached() || used >= boxes {
            unfinished = Some(if used >= boxes { Ended::Limit } else { Ended::Stopped });
            break;
        }
        finer *= 0.5;
        let near = empty(finer);
        let left: Vec<search::Node<Pieces>> = s.left().map(|n| search::Node { b: n.b, ctx: n.ctx.clone(), state: n.state.clone() }).collect();
        let (mut next, t) = empty_run(&near, left, finer, boxes - used, probe);
        let stopped = matches!(next.verdict, Verdict::Unknown { ended: Ended::Stopped, .. });
        if t.limited() || stopped {
            tested += t.tested();
            unfinished = Some(if t.limited() { Ended::Limit } else { Ended::Stopped });
            break;
        }
        next.loose.splice(0..0, std::mem::take(&mut searched.loose));
        next.loose.truncate(LOOSE);
        next.exact &= searched.exact;
        tested = used;
        (searched, s) = (next, t);
    }
    if let (Some(by), Verdict::Unknown { ended, .. }) = (unfinished, &mut searched.verdict) {
        *ended = by;
    }
    if let Verdict::Disproven { witness, t, value, params } = &searched.verdict {
        let (mut at, mut deepest) = (*witness, *value);
        deepen(tape, &ctx, (*t, params), &q, &mut at, &mut deepest, &|| limit.reached());
        searched.deepest = (deepest < *value).then_some((at, deepest));
    }
    let sections: usize = q.sections.lock().unwrap().values().flatten().map(|x| x.tested).sum();
    (searched, s.tested() + tested + sections, s.limited() || unfinished == Some(Ended::Limit))
}

/// A folded profile sweeping many pitches through one point loses its phase
/// across the whole spatial search. Estimate that sweep at the region centre
/// only to choose the first splits. Each closed piece gets the ordinary local
/// precision, all of them in one search with one budget.
fn fold_pieces(tape: &Tape, ctx: &Ctx, region: [I; 3]) -> Option<(u32, usize)> {
    use ink_core::graph::UnOp;
    use ink_core::tape::Op;

    let [k] = crate::scope::splittable(tape, ctx, crate::scope::PARAM_SPLITS)[..] else { return None };
    let mut folds = tape.ssa.iter().filter(|i| matches!(i.op, Op::Un(UnOp::Floor))).peekable();
    folds.peek()?;
    let values = ink_core::eval::eval_interval_every(tape, ctx, region.map(|r| I::point(r.mid())));
    // After a full turn the angular range is saturated: one fold's width
    // says nothing about how many times the point went around. Leave those
    // sweeps to the searches that recompute spatial bounds on shorter spans.
    if tape.ssa.iter().any(|i| {
        matches!(i.op, Op::Un(UnOp::Sin | UnOp::Cos)) && {
            let angle = values[i.a as usize];
            angle.hi - angle.lo >= std::f64::consts::TAU
        }
    }) {
        return None;
    }
    let width = folds.map(|i| values[i.a as usize]).filter(|v| v.is_finite()).map(|v| v.hi - v.lo).fold(0.0, f64::max);
    (width > 1.0).then(|| (k, (width.ceil().min(search::BATCH as f64) as usize).next_power_of_two()))
}

/// Cover the parameter box by closed pieces. A midpoint search only proposes a
/// witness. Its entire accuracy cube must be strictly inside over the piece.
/// False means no proof, including if a limit stopped the search.
pub fn overlaps_everywhere(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, witness: V3, opts: &crate::ranged::ProofOptions, stop: &dyn Fn() -> bool) -> bool {
    use crate::scope;
    use ink_core::eval::{eval_interval, eval_interval_scope_blur};

    let cube = |p: V3| if opts.tol == 0.0 { p.map(I::point) } else { super::proof::grow_box(p.map(I::point), opts.tol) };
    let mut todo = vec![(ctx.clone(), witness)];
    let mut boxes = opts.boxes;
    let read = scope::read_params(tape, ctx);
    let scale = max_extent(lo, hi);
    // Keep the parameter work bounded independently of the spatial searches,
    // which share one box budget across the whole cover.
    const PIECES: usize = 4096;
    for _ in 0..PIECES {
        if stop() {
            return false;
        }
        let Some((piece, seed)) = todo.pop() else { return true };
        if boxes == 0 {
            return false;
        }
        boxes -= 1;
        if eval_interval(tape, &piece, cube(seed), None).all_inside() {
            continue;
        }
        let mid = piece.param_mids();
        let mut at = seed;
        if !eval_interval(tape, &mid, cube(seed), None).all_inside() {
            if boxes == 0 {
                return false;
            }
            let focused = super::focus(tape, &mid, lo, hi);
            let (proof, tested, _) = empty_within(&focused, None, &mid, lo, hi, opts.res, opts.floor(), opts.tol, boxes, Start::Probe(BOXES));
            let Verdict::Disproven { witness, .. } = proof.verdict else { return false };
            if tested > boxes || stop() {
                return false;
            }
            boxes -= tested;
            at = witness;
        }
        // A first collision can be shallow. Walk toward a smaller upper bound
        // over the whole piece before deciding which parameter to split.
        let upper = |p: V3| {
            if (0..3).all(|k| lo[k] <= p[k] && p[k] <= hi[k]) { eval_interval(tape, &piece, cube(p), None).hi } else { f64::INFINITY }
        };
        let mut worst = upper(at);
        depth::walk(tape, &mid, scale, &mut at, &mut worst, 0.0, upper, stop);
        if stop() {
            return false;
        }
        if worst < 0.0 {
            continue;
        }
        let (r, blur) = eval_interval_scope_blur(tape, &piece, cube(at), None);
        if r.all_inside() {
            continue;
        }
        let (shares, _) = super::proof::scope_shares(&piece, &[(&blur, 1.0)]);
        let share = |k| super::proof::share(&shares, k);
        let Some(k) = scope::halvable(&read, &piece, opts.depth)
            .into_iter()
            .max_by(|&i, &j| share(i).total_cmp(&share(j)).then_with(|| scope::halvings(&piece, j).total_cmp(&scope::halvings(&piece, i))))
        else {
            return false;
        };
        let (a, b) = scope::halves(&piece, k);
        todo.extend([(a, at), (b, at)]);
    }
    false
}

fn empty_run(q: &Empty, roots: Vec<search::Node<Pieces>>, finest: f64, boxes: usize, probe: bool) -> (Proof, search::Search<Pieces, Witness>) {
    // A side up to half as wide again is at the finest cells (its ends rounded).
    let mut s = search::Search::new(q, roots, search::Precision::holds(1.5 * finest));
    if probe {
        s.probing();
    }
    let mut outcome = s.finish(q, boxes);
    let mut attained = None;
    let given_up = |s: &search::Search<Pieces, Witness>| {
        let verdict = Verdict::Unknown { cells: 0, volume: f64::INFINITY, ended: Ended::Limit, cell: None, attained: None, hunt: None };
        (probe && s.limited()).then(|| Proof { verdict, res: finest, tol: q.tol, exact: false, loose: Vec::new(), deepest: None })
    };
    if let Some(p) = given_up(&s) {
        return (p, s);
    }
    if let search::Outcome::Unknown(u) = &outcome
        && !u.stopped()
    {
        // Only whether the depth is within the tolerance is read here (past it, a hunt follows and the depth
        // is read again after it), so the depth is read only until it is past.
        let a = if q.tol > 0.0 { q.attained(&s.left().collect::<Vec<_>>(), q.tol) } else { f64::INFINITY };
        if a <= q.tol {
            attained = Some(a);
        } else {
            s.hunt();
            outcome = s.finish(q, boxes);
            if let Some(p) = given_up(&s) {
                return (p, s);
            }
        }
    }
    let res = finest * (s.res() / finest).log2().round().exp2();
    let loose: Vec<Loose> = q.loose.lock().unwrap().iter().map(|c| c.1.clone()).collect();
    let verdict = match outcome {
        search::Outcome::Proven => Verdict::Proven,
        search::Outcome::Found((witness, at, value)) => Verdict::Disproven { witness, t: at.t, value, params: at.params },
        search::Outcome::Unknown(u) => {
            let left: Vec<&search::Node<Pieces>> = s.left().collect();
            // (How deep what a brief search left may be takes many times as long to read as the search took: it is read only until
            // it is past the tolerance, and not told.)
            let brief = q.brief && q.tol > 0.0;
            let attained = attained.or_else(|| (!u.stopped()).then(|| q.attained(&left, if brief { q.tol } else { f64::INFINITY })));
            let attained = attained.filter(|&a| !brief || a <= q.tol);
            if attained.is_some_and(|a| q.tol > 0.0 && a <= q.tol) {
                let loose = left.iter().filter_map(|n| Some(Loose::of(q.clip(n.b)?, &n.ctx))).take(LOOSE).collect();
                return (Proof { verdict: Verdict::Proven, res, tol: q.tol, exact: false, loose, deepest: None }, s);
            }
            let volume = left.iter().filter_map(|n| q.clip(n.b)).map(|b| b.iter().map(|x| x.hi - x.lo).product::<f64>()).sum();
            let cell = u.cell.and_then(|[a, b]| q.clip(std::array::from_fn(|k| I::new(a[k], b[k])))).map(|b| [b.map(|x| x.lo), b.map(|x| x.hi)]);
            Verdict::Unknown { cells: u.cells, volume, ended: u.ended, cell, attained, hunt: u.hunt }
        }
    };
    (Proof { verdict, res, tol: q.tol, exact: loose.is_empty(), loose, deepest: None }, s)
}

pub(super) fn lattice(lo: V3, hi: V3, h: f64) -> Option<[I; 3]> {
    let mut side = h;
    for _ in 0..=62 {
        let ends: V3 = std::array::from_fn(|k| lo[k] + side);
        if !(0..3).all(|k| lo[k].is_finite() && ends[k].is_finite()) {
            return None;
        }
        if (0..3).all(|k| ends[k] >= hi[k]) {
            return Some(std::array::from_fn(|k| I::new(lo[k], ends[k])));
        }
        side *= 2.0;
    }
    None
}

pub const BOXES: usize = 1 << 22;

/// A search of no more is brief ([`Empty::brief`]).
const BRIEF: usize = BOXES / 16;

/// How often the cells left open at the finest size are halved once more, and how many at most.
const FINER: usize = 4;
const FEW: usize = 1 << 10;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Allowed {
    Exact,
    Loose,
    No,
}

const DEEP_TRIES: usize = 4;

pub(super) type Witness = (V3, At, f64);

pub(super) type Pieces = (Kept, Kept, Option<(Kept, Kept)>);

/// A tape of the search's, and of one cut down for a box the room it takes ([`crate::memory::Held`]); or, where there was no
/// room for it, how it is cut down again each time it is read. Either way it is the same tape.
#[derive(Clone)]
pub(super) struct Kept(Arc<As>);

enum As {
    Here { tape: Arc<Tape>, _room: Option<crate::memory::Held> },
    Cut { from: Kept, ctx: Arc<Ctx>, b: [I; 3] },
}

/// Room for a tape of so many bytes, where there is any.
pub(super) type Room = fn(usize) -> Option<crate::memory::Held>;

impl Kept {
    pub(super) fn of(t: &Arc<Tape>) -> Kept {
        Kept(Arc::new(As::Here { tape: t.clone(), _room: None }))
    }

    /// `t`: `from`, which is what this one reads as, cut down by its choices over `b` in `ctx`.
    pub(super) fn cut(&self, from: &Arc<Tape>, t: &Arc<Tape>, ctx: &Arc<Ctx>, b: [I; 3], room: Room) -> Kept {
        if Arc::ptr_eq(from, t) {
            return self.clone();
        }
        Kept(Arc::new(match room(t.bytes()) {
            Some(held) => As::Here { tape: t.clone(), _room: Some(held) },
            None => As::Cut { from: self.clone(), ctx: ctx.clone(), b },
        }))
    }

    pub(super) fn tape(&self) -> Arc<Tape> {
        match &*self.0 {
            As::Here { tape, .. } => tape.clone(),
            As::Cut { from, ctx, b } => {
                let from = from.tape();
                let mut ch = vec![BOTH; from.len()];
                ink_core::eval::eval_interval(&from, ctx, *b, Some(&mut ch));
                from.narrowed(&ch)
            }
        }
    }
}

/// Open boxes tie at bound 0 and the smaller goes first: depth first, as interval solvers (IBEX,
/// RealPaver) prove a set empty, its memory as its depth.
pub(super) struct Empty {
    pub(super) tol: f64,
    pub(super) region: [I; 3],
    pub(super) asked: [I; 3],
    pub(super) loose: std::sync::Mutex<Vec<(f64, Loose)>>,
    pub(super) t_band: Option<(f64, f64)>,
    pub(super) read: [bool; 3],
    pub(super) finest: f64,
    pub(super) sections: std::sync::Mutex<HashMap<String, Vec<Section>>>,
    pub(super) room: Room,
    /// Asked by so little that no more is read than settles it ([`empty_run`]).
    pub(super) brief: bool,
}

pub(super) struct Section {
    ctx: Arc<Ctx>,
    r: I,
    held: bool,
    tested: usize,
}

impl Empty {
    fn new(tol: f64, (blo, bhi): (V3, V3), (lo, hi): (V3, V3), ctx: &Ctx, tape: &Tape, finest: f64) -> Self {
        Self {
            tol,
            region: std::array::from_fn(|k| I::new(blo[k], bhi[k])),
            asked: std::array::from_fn(|k| I::new(lo[k], hi[k])),
            loose: Default::default(),
            t_band: ctx.t_span,
            read: tape.space_read(),
            finest,
            sections: Default::default(),
            room: crate::memory::Held::new,
            brief: false,
        }
    }

    fn cube_fits(&self, b: [I; 3], c: V3) -> bool {
        (0..3).all(|k| c[k] - b[k].lo >= self.tol && b[k].hi - c[k] >= self.tol)
    }

    fn cube_in_region(&self, p: V3) -> Option<[I; 3]> {
        let cube: [I; 3] = std::array::from_fn(|k| I::new((p[k] - self.tol).next_down(), (p[k] + self.tol).next_up()));
        (0..3).all(|k| self.region[k].lo <= cube[k].lo && cube[k].hi <= self.region[k].hi).then_some(cube)
    }

    fn keep_loose(&self, lo: f64, b: [I; 3], ctx: &Ctx) {
        let key = |c: &(f64, Loose)| -> Vec<f64> {
            let [l, h] = c.1.cell;
            let scope = c.1.t.iter().chain(c.1.params.iter().map(|p| &p.1)).flat_map(|s| [s.0, s.1]);
            [c.0, l[0], l[1], l[2], h[0], h[1], h[2]].into_iter().chain(scope).collect()
        };
        let cell = (lo, Loose::of(b, ctx));
        let new = key(&cell);
        let mut kept = self.loose.lock().unwrap();
        let at = kept.partition_point(|c| key(c).iter().zip(&new).map(|(x, y)| x.total_cmp(y)).find(|o| o.is_ne()).is_none_or(|o| o.is_lt()));
        if at < LOOSE {
            kept.insert(at, cell);
            kept.truncate(LOOSE);
        }
    }

    fn t_halvings(&self, ctx: &Ctx) -> f64 {
        let w = |s: Option<(f64, f64)>| s.map_or(1.0, |(a, b)| b - a);
        (w(self.t_band) / w(ctx.t_span)).log2()
    }

    fn clip(&self, b: [I; 3]) -> Option<[I; 3]> {
        super::proof::intersect_boxes(b, self.region)
    }

    fn grown(&self, b: [I; 3]) -> [I; 3] {
        self.cover().grown(b)
    }

    fn deep(&self, sub: &Tape, wide: &Tape, confirm: &mut Confirm, p: V3) -> bool {
        if self.tol == 0.0 {
            return confirm.below(sub, p, 0.0);
        }
        self.cube_in_region(p).is_some_and(|cube| confirm.inside(wide, cube))
    }

    fn cover(&self) -> Cover {
        Cover { tol: self.tol, region: self.region, asked: self.asked, sign: 1.0, read: self.read, still: self.read.map(|r| !r) }
    }
}

fn first_cells(extent: f64, res: Option<f64>, floor: f64) -> (f64, f64) {
    let floor = res.map_or(floor, |r| r.min(floor));
    let mut h = extent / 32.0;
    if floor > 0.0 && h > floor {
        h = floor * (h / floor).log2().ceil().exp2();
    }
    if let Some(r) = res {
        while 2.0 * h <= r {
            h *= 2.0;
        }
    }
    (h, floor)
}
