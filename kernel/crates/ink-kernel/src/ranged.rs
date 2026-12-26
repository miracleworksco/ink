use crate::query::{self, Verdict};
use crate::scope::{self, At};
use crate::search;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_interval_cases, eval_interval_scope, eval_point, span_mid};
use ink_core::graph::Fingerprint;
use ink_core::interval::I;
use ink_core::tape::Tape;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProofOptions {
    pub res: Option<f64>,
    pub finest: f64,
    pub depth: u32,
    pub tol: f64,
    pub boxes: usize,
}

impl ProofOptions {
    pub fn fingerprint(&self, fp: &mut Fingerprint) {
        let ProofOptions { res, finest, depth, tol, boxes } = *self;
        fp.f64(res.unwrap_or(-1.0)).word(res.is_some() as u64).f64(finest).word(depth as u64).f64(tol).word(boxes as u64);
    }

    pub fn floor(&self) -> f64 {
        if self.tol > 0.0 { (0.5 * self.tol).max(self.finest) } else { self.finest }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Status {
    Proven,
    Disproven,
    Unknown,
}

pub use crate::query::Proof;

impl Proof {
    pub fn status(&self) -> Status {
        match self.verdict {
            Verdict::Proven => Status::Proven,
            Verdict::Disproven { .. } => Status::Disproven,
            Verdict::Unknown { .. } => Status::Unknown,
        }
    }

    pub fn stopped(&self) -> bool {
        matches!(self.verdict, Verdict::Unknown { ended: query::Ended::Stopped, .. })
    }

    pub fn disproven(&self) -> bool {
        matches!(self.verdict, Verdict::Disproven { .. })
    }

    pub fn exact(&self) -> bool {
        matches!(self.verdict, Verdict::Proven) && self.exact
    }
}

pub fn prove(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, opts: &ProofOptions) -> Proof {
    prove_except(tape, None, ctx, lo, hi, opts)
}

pub fn prove_except(tape: &Arc<Tape>, except: Option<&query::Except>, ctx: &Ctx, lo: V3, hi: V3, opts: &ProofOptions) -> Proof {
    let tapes = asked(tape, except);
    let (key, projected) = crate::cache::ask_region(crate::code(), "prove", &tapes, ctx, (lo, hi), |fp| opts.fingerprint(fp));
    let p = crate::cache::answer_if(key, || prove_now(tape, except, &projected, lo, hi, opts, None).expect("a search with no probe answers"), |p| !p.stopped());
    Proof { verdict: query::at_moment(p.verdict, ctx, &[tape]), ..p }
}

/// The answer `prove` gives (with `opts.boxes`), when a search of at most `probe` boxes reaches it: `None` where
/// the probe's budget, not the search's own course, would end it. A budget only ever ends a search sooner, so a
/// probe that ends on its own has run the rounds `opts.boxes` runs, to the same answer. That answer is read from
/// and kept in `prove`'s own cache (a kept `Proof` reads back as `Some`); that there is none is kept by the probe.
pub fn prove_unlimited_within(tape: &Arc<Tape>, except: Option<&query::Except>, ctx: &Ctx, lo: V3, hi: V3, opts: &ProofOptions, probe: usize) -> Option<Proof> {
    let (none, _) = crate::cache::ask_region(crate::code(), "prove unlimited within", &asked(tape, except), ctx, (lo, hi), |fp| {
        opts.fingerprint(fp);
        fp.word(probe as u64);
    });
    let (key, projected) = crate::cache::ask_region(crate::code(), "prove", &asked(tape, except), ctx, (lo, hi), |fp| opts.fingerprint(fp));
    let p = crate::cache::answer_if(
        key,
        || {
            if crate::cache::stored_answer::<()>(none).is_some() {
                return None;
            }
            let p = prove_now(tape, except, &projected, lo, hi, opts, Some(probe));
            if p.is_none() && !crate::stop::reached() {
                crate::cache::answer(none, || ());
            }
            p
        },
        |p: &Option<Proof>| p.as_ref().is_some_and(|p| !p.stopped()),
    );
    p.map(|p| Proof { verdict: query::at_moment(p.verdict, ctx, &[tape]), ..p })
}

fn asked<'a>(tape: &'a Tape, except: Option<&'a query::Except>) -> Vec<&'a Tape> {
    std::iter::once(tape).chain(except.into_iter().flat_map(|e| [&*e.a, &*e.b])).collect()
}

pub fn prove_key(tape: &Tape, except: Option<&query::Except>, ctx: &Ctx, lo: V3, hi: V3, opts: &ProofOptions) -> Option<u128> {
    crate::cache::ask_region(crate::code(), "prove", &asked(tape, except), ctx, (lo, hi), |fp| opts.fingerprint(fp)).0
}

/// None where a `probe` is given and is spent first.
fn prove_now(tape: &Arc<Tape>, except: Option<&query::Except>, ctx: &Ctx, lo: V3, hi: V3, opts: &ProofOptions, probe: Option<usize>) -> Option<Proof> {
    let tape = &query::focus(tape, ctx, lo, hi);
    let e = except.map(|e| query::Except { a: query::focus(&e.a, ctx, lo, hi), b: query::focus(&e.b, ctx, lo, hi) });
    // Slices take as long as they take: a probe leaves what is asked in them to the whole search.
    if let Some(of) = sliced(tape, e.as_ref(), ctx) {
        if probe.is_some() {
            return None;
        }
        if let Some(p) = prove_by_slices(tape, e.as_ref(), of, ctx, lo, hi, opts) {
            return Some(p);
        }
    }
    match probe {
        Some(probe) => query::prove_empty_unlimited_within(tape, e.as_ref(), ctx, lo, hi, opts.res, opts.floor(), opts.tol, probe.min(opts.boxes)),
        None => Some(query::prove_empty_within(tape, e.as_ref(), ctx, lo, hi, opts.res, opts.floor(), opts.tol, opts.boxes)),
    }
}

/// Steps in t past which a shape is mostly its own motion: a routed cable that follows a part is ten thousand.
const LONG_IN_TIME: usize = 2000;

/// What a shape asked in slices (`prove_by_slices`) is sliced along: the one param ranged, or t (None). `None` where it is
/// asked whole.
fn sliced(tape: &Tape, except: Option<&query::Except>, ctx: &Ctx) -> Option<Option<(u32, (f64, f64))>> {
    use ink_core::tape::Op;
    let param = match ctx.p_spans.iter().collect::<Vec<_>>()[..] {
        [] => None,
        [p] if !p.derived && ctx.t_span.is_none() => Some((p.k, p.span)),
        _ => return None,
    };
    let steps = |t: &Tape| (0..t.ssa.len()).filter(|&i| t.axes_read(i) == 0 && !matches!(t.ssa[i].op, Op::Const(_) | Op::Frame)).count();
    (asked(tape, except).iter().map(|t| steps(t)).max()? > LONG_IN_TIME).then_some(param)
}

/// Proof over a motion a slice of it at a time, for a shape whose formulas of t are long: each slice works them out
/// once (`Tape::held_in`, all they take over it), and is then a search of space alone, where the search of space and
/// time together asks them all again in every box. A slice left open is halved, thrice at most; at one moment there
/// is one. The motion is t, or the one param ranged. `None` where that proves nothing: only a proof is taken from
/// it, as what a slice holds is more than the shape at any moment.
fn prove_by_slices(tape: &Arc<Tape>, except: Option<&query::Except>, param: Option<(u32, (f64, f64))>, ctx: &Ctx, lo: V3, hi: V3, opts: &ProofOptions) -> Option<Proof> {
    use ink_core::graph::Var;
    use ink_core::tape::Op;
    use rayon::prelude::*;
    let (a, b) = param.map(|p| p.1).or(ctx.t_span).unwrap_or((ctx.t, ctx.t));
    let limit = crate::stop::Limit::current();
    let boxes = opts.boxes.min(1 << 14);
    let slice = |&(a, b): &(f64, f64)| -> Option<Proof> {
        let over = match param {
            Some((k, _)) => ctx.with_param(k, (a, b)),
            None if ctx.t_span.is_some() => Ctx { t: span_mid((a, b)), t_span: Some((a, b)), ..ctx.clone() },
            None => ctx.clone(),
        };
        let held = |t: &Tape| {
            let h = Arc::new(t.held_in(&over));
            (!h.ssa.iter().any(|i| matches!(i.op, Op::Var(Var::T | Var::Param(_))))).then_some(h)
        };
        let e = match except {
            Some(e) => Some(query::Except { a: held(&e.a)?, b: held(&e.b)? }),
            None => None,
        };
        let still = Ctx::new(over.t, over.params.clone());
        let p = query::prove_empty_within(&held(tape)?, e.as_ref(), &still, lo, hi, opts.res, opts.floor(), opts.tol, boxes);
        p.exact().then_some(p)
    };
    let parts = if a < b { 16 } else { 1 };
    let end = |k: usize| if k == parts { b } else { a + (b - a) * k as f64 / parts as f64 };
    let mut open: Vec<(f64, f64)> = (0..parts).map(|k| (end(k), end(k + 1))).collect();
    let mut res = f64::INFINITY;
    for round in 0..4 {
        let found: Vec<Option<Proof>> = open.par_iter().map(slice).collect();
        let left = found.iter().filter(|p| p.is_none()).count();
        res = found.iter().flatten().fold(res, |r, p| r.min(p.res));
        if left == 0 {
            return Some(Proof { verdict: Verdict::Proven, res, tol: opts.tol, exact: true, loose: Vec::new(), deepest: None });
        }
        // All of them open at two widths, narrower ones would be too.
        if limit.reached() || parts == 1 || (left == open.len() && round > 0) {
            return None;
        }
        open = (open.into_iter().zip(&found))
            .filter(|(_, p)| p.is_none())
            .flat_map(|((a, b), _)| {
                let m = span_mid((a, b));
                [(a, m), (m, b)]
            })
            .collect();
    }
    None
}

ink_core::saved! {
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
    Lt,
    Le,
    Gt,
    Ge,
}
}

impl Cmp {
    pub fn holds(self, v: f64, bound: f64) -> bool {
        match self {
            Cmp::Lt => v < bound,
            Cmp::Le => v <= bound,
            Cmp::Gt => v > bound,
            Cmp::Ge => v >= bound,
        }
    }

    pub fn holds_on(self, iv: I, bound: f64) -> bool {
        match self {
            Cmp::Lt => iv.hi < bound,
            Cmp::Le => iv.hi <= bound,
            Cmp::Gt => iv.lo > bound,
            Cmp::Ge => iv.lo >= bound,
        }
    }

    pub fn fails_on(self, iv: I, bound: f64) -> bool {
        match self {
            Cmp::Lt => iv.lo >= bound,
            Cmp::Le => iv.lo > bound,
            Cmp::Gt => iv.hi <= bound,
            Cmp::Ge => iv.hi < bound,
        }
    }
}

/// Holds where the value moved `tol` toward holding compares so; enclosures move outward, so both answers are sound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Comparison {
    pub cmp: Cmp,
    pub bound: f64,
    pub tol: f64,
}

impl Comparison {
    pub fn exact(cmp: Cmp, bound: f64) -> Comparison {
        Comparison { cmp, bound, tol: 0.0 }
    }

    fn eased(self, iv: I) -> I {
        if self.tol == 0.0 {
            return iv;
        }
        let by = match self.cmp {
            Cmp::Lt | Cmp::Le => -self.tol,
            Cmp::Gt | Cmp::Ge => self.tol,
        };
        ink_core::interval::add_o(iv, I::point(by))
    }

    pub fn holds_on(self, iv: I) -> bool {
        self.cmp.holds_on(self.eased(iv), self.bound)
    }

    pub fn fails_on(self, iv: I) -> bool {
        self.cmp.fails_on(self.eased(iv), self.bound)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ValueSpan {
    pub status: Status,
    pub range: (f64, f64),
    pub witness: Option<(At, f64)>,
    pub witness_bounds: Option<I>,
    pub pieces: usize,
    pub ended: Option<query::Ended>,
    pub hunt: Option<search::Hunt>,
    pub halvings: u32,
    /// Where its floats miss the bound and its numbers as written meet it, and the value those floats give: the
    /// claim sits on its limit there, no violation and no proof. Set by who reads the numbers as written.
    pub on_limit: Option<(At, f64)>,
}

/// A proof over a scope, as it is kept: what `value_span` reports of one, and no more. Only a proof is
/// kept: a failure is found again at its witness, and an answer the time limit cut short is no answer.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct KeptSpan {
    range: (f64, f64),
    pieces: usize,
    halvings: u32,
}

impl ValueSpan {
    /// A proof over the whole scope: no witness, nothing left undecided.
    pub fn proven(range: (f64, f64), pieces: usize, halvings: u32) -> ValueSpan {
        ValueSpan { status: Status::Proven, range, witness: None, witness_bounds: None, pieces, ended: None, hunt: None, halvings, on_limit: None }
    }
}

/// Whether the comparison holds of the tape's value at `at` over every moment and ranged param of the
/// scope. A proof is kept by what it was asked of: the tape (the value as it is written, its drives and
/// constants), the scope it reads (t's span, each ranged param's span and band, each fixed param's
/// number), the comparison with its bound and tolerance, the search's options, and the program. A change
/// to any is another question, searched again; so is an answer that was no proof. The key is of the
/// scope the tape reads (`Ctx::project`); the search runs in the scope as given, which differs from it
/// only in params the tape does not read.
pub fn value_span(tape: &Tape, ctx: &Ctx, at: V3, c: Comparison, opts: &ProofOptions) -> ValueSpan {
    let (key, _) = crate::cache::ask_region(crate::code(), "value span", &[tape], ctx, (at, at), |fp| {
        fp.word(c.cmp as u64).f64(c.bound).f64(c.tol);
        opts.fingerprint(fp);
    });
    let mut searched = None;
    let kept = crate::cache::answer_if(
        key,
        || {
            let r = value_span_now(tape, ctx, at, c, opts);
            let kept = (r.status == Status::Proven).then_some(KeptSpan { range: r.range, pieces: r.pieces, halvings: r.halvings });
            searched = Some(r);
            kept
        },
        Option::is_some,
    );
    match (searched, kept) {
        (Some(r), _) => r,
        (None, Some(k)) => ValueSpan::proven(k.range, k.pieces, k.halvings),
        (None, None) => value_span_now(tape, ctx, at, c, opts),
    }
}

fn tape_has_cases(tape: &Tape) -> bool {
    use ink_core::graph::UnOp;
    use ink_core::tape::Op;
    let mut stack: Vec<&Tape> = vec![tape];
    while let Some(t) = stack.pop() {
        if t.ssa.iter().any(|i| matches!(i.op, Op::Select | Op::Un(UnOp::Floor))) {
            return true;
        }
        stack.extend(t.forms.iter().map(|f| f.as_ref()));
    }
    false
}

#[derive(Clone, Copy)]
enum Axis1D {
    T,
    Param { k: u32, band: (f64, f64) },
}

/// Fast lock-free parallel 1D subdivision when only one scalar axis (`t` or one non-derived
/// ranged param with no derivations) is spanned. Uses the exact same `span_mid` binary splits,
/// `eval_interval_scope` / `eval_interval_cases`, and midpoint witness check as `Search<ValueOver>`,
/// avoiding per-cell `Ctx` clones, tape scans, redundant smears, and `Mutex` contention.
fn value_span_1d(tape: &Tape, ctx: &Ctx, at: V3, c: Comparison, splits: u32, has_cases: bool, axis: Axis1D) -> Option<ValueSpan> {
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (t0, t1) = match axis {
        Axis1D::T => ctx.t_span.filter(|s| s.0 < s.1)?,
        Axis1D::Param { k, .. } => ctx.p_spans.get(k).filter(|s| s.0 < s.1)?,
    };
    let origin = at.map(I::point);

    let can_split = |lo: f64, hi: f64| -> Option<f64> {
        let mid = span_mid((lo, hi));
        let ok = match axis {
            Axis1D::T => lo < mid && mid < hi,
            Axis1D::Param { band, .. } => scope::can_halve((lo, hi), band, splits),
        };
        ok.then_some(mid)
    };

    // Quick root check: most simple requirements settle in 1 evaluation.
    let iv0 = eval_interval_scope(tape, ctx, origin, None);
    let b0 = if c.holds_on(iv0) || (!has_cases && iv0.is_finite()) { iv0 } else { eval_interval_cases(tape, ctx, origin) };
    if c.holds_on(b0) {
        return Some(ValueSpan::proven((b0.lo, b0.hi), 1, splits));
    }
    let mid0 = span_mid((t0, t1));
    let mut c_mid = ctx.param_mids();
    match axis {
        Axis1D::T => {
            c_mid.t = mid0;
            c_mid.t_span = None;
        }
        Axis1D::Param { k, .. } => c_mid.set_param_span_in_place(k, (mid0, mid0)),
    }
    let there0 = eval_interval(tape, &c_mid, origin, None);
    if c.fails_on(there0) {
        let v = eval_point(tape, &c_mid, at).max(there0.lo).min(there0.hi);
        return Some(ValueSpan {
            status: Status::Disproven,
            range: (iv0.lo, iv0.hi),
            witness: Some((At::of(&c_mid), v)),
            witness_bounds: Some(there0),
            pieces: 1,
            ended: None,
            hunt: None,
            halvings: splits,
            on_limit: None,
        });
    }
    can_split(t0, t1)?;

    // Partition [t0, t1] via exact `span_mid` binary splits into enough chunks to saturate all cores.
    let on_runner = crate::runners::here();
    let workers = if on_runner { crate::runners::count() } else { rayon::current_num_threads() };
    let target_chunks = (workers * 8).clamp(8, 256).next_power_of_two();
    let mut chunks = vec![(t0, t1)];
    while chunks.len() < target_chunks {
        let mut next = Vec::with_capacity(chunks.len() * 2);
        let mut split_any = false;
        for (lo, hi) in chunks {
            if let Some(m) = can_split(lo, hi) {
                next.push((lo, m));
                next.push((m, hi));
                split_any = true;
            } else {
                next.push((lo, hi));
            }
        }
        chunks = next;
        if !split_any {
            break;
        }
    }

    enum ChunkOutcome {
        Proven(I, usize),
        Found((At, f64, I), usize),
        Fallback,
        Stopped,
        /// Cut short by an earlier chunk's outcome, which is the one reported.
        Skipped,
    }

    // The answer is the first chunk's, in order, that does not prove: a chunk never stops for a
    // later one, so which witness (or fallback) is reported never depends on the threads' timing.
    let cut = AtomicUsize::new(usize::MAX);
    let decided = |i: usize| {
        cut.fetch_min(i, Ordering::Relaxed);
    };
    let run_chunk = |i: usize, clo: f64, chi: f64| -> ChunkOutcome {
        let mut local_ctx = ctx.clone();
        let mut stack: Vec<(f64, f64)> = Vec::with_capacity(64);
        stack.push((clo, chi));
        let mut hull: Option<I> = None;
        let mut pieces = 0usize;
        while let Some((lo, hi)) = stack.pop() {
            if (pieces & 63) == 0 {
                if cut.load(Ordering::Relaxed) < i {
                    return ChunkOutcome::Skipped;
                }
                if crate::stop::reached() {
                    decided(i);
                    return ChunkOutcome::Stopped;
                }
            }
            pieces += 1;
            let mid = span_mid((lo, hi));
            match axis {
                Axis1D::T => {
                    local_ctx.t = mid;
                    local_ctx.t_span = Some((lo, hi));
                }
                Axis1D::Param { k, .. } => local_ctx.set_param_span_in_place(k, (lo, hi)),
            }
            let iv = eval_interval_scope(tape, &local_ctx, origin, None);
            let bound = if c.holds_on(iv) || (!has_cases && iv.is_finite()) { iv } else { eval_interval_cases(tape, &local_ctx, origin) };
            if c.holds_on(bound) {
                hull = Some(hull.map_or(bound, |prev| ink_core::interval::hull(prev, bound)));
                continue;
            }
            match axis {
                Axis1D::T => local_ctx.t_span = None,
                Axis1D::Param { k, .. } => local_ctx.set_param_span_in_place(k, (mid, mid)),
            }
            let there = eval_interval(tape, &local_ctx, origin, None);
            if c.fails_on(there) {
                // The piece's centre, as `scope::middle` gives it: every other ranged param at its mid.
                let witness_ctx = if local_ctx.p_spans.is_empty() { local_ctx } else { local_ctx.param_mids() };
                let v = eval_point(tape, &witness_ctx, at).max(there.lo).min(there.hi);
                decided(i);
                return ChunkOutcome::Found((At::of(&witness_ctx), v, there), pieces);
            }
            if !iv.is_finite() || can_split(lo, hi).is_none() {
                decided(i);
                return ChunkOutcome::Fallback;
            }
            stack.push((mid, hi));
            stack.push((lo, mid));
        }
        ChunkOutcome::Proven(hull.expect("chunk settled at least one piece"), pieces)
    };
    let results: Vec<ChunkOutcome> = if on_runner {
        let indexed: Vec<(usize, (f64, f64))> = chunks.into_iter().enumerate().collect();
        crate::runners::each(&indexed, |&(i, (clo, chi))| run_chunk(i, clo, chi))
    } else {
        chunks.par_iter().enumerate().map(|(i, &(clo, chi))| run_chunk(i, clo, chi)).collect()
    };

    let mut pieces = 1usize; // root piece
    let mut hull: Option<I> = None;
    let mut first = None;
    for r in results {
        match r {
            ChunkOutcome::Proven(h, n) => {
                pieces += n;
                hull = Some(hull.map_or(h, |prev| ink_core::interval::hull(prev, h)));
            }
            ChunkOutcome::Skipped => unreachable!("a chunk is skipped only after an earlier one decided"),
            other => {
                first = Some(other);
                break;
            }
        }
    }
    let unknown = |pieces| ValueSpan {
        status: Status::Unknown,
        range: (iv0.lo, iv0.hi),
        witness: None,
        witness_bounds: None,
        pieces,
        ended: Some(crate::query::Ended::Stopped),
        hunt: None,
        halvings: splits,
        on_limit: None,
    };
    match first {
        Some(ChunkOutcome::Found((w_at, w_v, w_b), n)) => Some(ValueSpan {
            status: Status::Disproven,
            range: (iv0.lo, iv0.hi),
            witness: Some((w_at, w_v)),
            witness_bounds: Some(w_b),
            pieces: pieces + n,
            ended: None,
            hunt: None,
            halvings: splits,
            on_limit: None,
        }),
        Some(ChunkOutcome::Stopped) => Some(unknown(pieces)),
        Some(_) => None,
        None if crate::stop::reached() => Some(unknown(pieces)),
        None => {
            let iv = hull.expect("a proof settled at least one piece");
            Some(ValueSpan::proven((iv.lo, iv.hi), pieces, splits))
        }
    }
}

fn value_span_now(tape: &Tape, ctx: &Ctx, at: V3, c: Comparison, opts: &ProofOptions) -> ValueSpan {
    assert!(!ctx.p_spans.is_empty() || ctx.t_span.is_some(), "a scope beyond space");
    let splits = 4 * opts.depth;
    let spans_t = scope::spans_t(tape, ctx);
    let read_params = scope::read_params(tape, ctx);
    let has_cases = tape_has_cases(tape);
    let fast_axis = if spans_t && read_params.is_empty() {
        Some(Axis1D::T)
    } else if !spans_t && read_params.len() == 1 && !ctx.p_spans.has_derivations() {
        ctx.p_spans.iter().find(|s| s.k == read_params[0] && !s.derived).map(|s| Axis1D::Param { k: s.k, band: s.band })
    } else {
        None
    };
    if let Some(axis) = fast_axis
        && let Some(ans) = value_span_1d(tape, ctx, at, c, splits, has_cases, axis)
    {
        return ans;
    }
    let (root, clock) = clock_only(ctx);
    let q = ValueOver { tape, at, c, splits, spans_t, read_params, has_cases, clock, proven: Mutex::new(None) };
    let p = search::Precision { finest: 0.0, splits: q.splits, maps: false, closing: false };
    let mut s = search::Search::new(&q, vec![search::Node { b: at.map(I::point), ctx: Arc::new(root), state: () }], p);
    let mut outcome = s.finish(&q, usize::MAX);
    if matches!(&outcome, search::Outcome::Unknown(u) if !u.stopped()) {
        s.hunt();
        outcome = s.finish(&q, opts.boxes);
    }
    // Only a complete proof covers the scope with settled pieces. A witness
    // or an unfinished search still needs the enclosure of the whole scope.
    let iv = if matches!(outcome, search::Outcome::Proven) {
        q.proven.into_inner().unwrap().expect("a proof settled at least one piece")
    } else {
        eval_interval_scope(tape, ctx, at.map(I::point), None)
    };
    let (range, pieces) = ((iv.lo, iv.hi), s.tested());
    let (status, witness, ended, hunt) = match outcome {
        search::Outcome::Proven => (Status::Proven, None, None, None),
        search::Outcome::Found(w) => (Status::Disproven, Some(w), None, None),
        search::Outcome::Unknown(u) => (Status::Unknown, None, Some(u.ended), u.hunt),
    };
    let witness_bounds = witness.as_ref().map(|w| w.2);
    let witness = witness.map(|(at, v, _)| (at, v));
    ValueSpan { status, range, witness, witness_bounds, pieces, ended, hunt, halvings: q.splits, on_limit: None }
}

/// The best-first search can have many distinct intervals open at once. When
/// only one input varies, queue just that input as parameter zero. Evaluate
/// in the original numbering, including all fixed inputs and witness keys.
fn clock_only(ctx: &Ctx) -> (Ctx, Option<(&Ctx, u32)>) {
    let mut spans = ctx.p_spans.iter();
    if let Some(s) = spans.next()
        && spans.next().is_none()
        && !ctx.p_spans.has_derivations()
        && ctx.params.len() > 1
    {
        let mut p_spans = ink_core::eval::ParamSpans::new([(0, s.band)]);
        p_spans.set_span(0, s.span);
        let root = Ctx { params: vec![ctx.params[s.k as usize]], p_spans, t: ctx.t, t_span: ctx.t_span };
        return (root, Some((ctx, s.k)));
    }
    (ctx.clone(), None)
}

struct ValueOver<'a> {
    clock: Option<(&'a Ctx, u32)>,
    tape: &'a Tape,
    at: V3,
    c: Comparison,
    splits: u32,
    spans_t: bool,
    read_params: Vec<u32>,
    has_cases: bool,
    proven: Mutex<Option<I>>,
}

impl search::Question for ValueOver<'_> {
    type State = ();
    type Witness = (At, f64, I);

    fn test(&self, n: &search::Node<()>) -> search::Test<(), (At, f64, I)> {
        let (mut piece, origin) = (&*n.ctx, n.b);
        let mut full;
        if let Some((base, k)) = self.clock {
            full = base.clone();
            full.t = piece.t;
            full.t_span = piece.t_span;

            full.params[k as usize] = piece.params[0];
            full.p_spans.set_span(k, piece.p_spans.get(0).unwrap());
            piece = &full;
        }
        let iv = eval_interval_scope(self.tape, piece, origin, None);
        let bound = if self.c.holds_on(iv) || (!self.has_cases && iv.is_finite()) { iv } else { eval_interval_cases(self.tape, piece, origin) };
        if self.c.holds_on(bound) {
            let mut proven = self.proven.lock().unwrap();
            *proven = Some(proven.map_or(bound, |prev| ink_core::interval::hull(prev, bound)));
            return search::Test::Settled;
        }
        let spans_t = self.spans_t && piece.t_span.is_some_and(|s| s.0 < s.1);
        let centre = scope::middle(piece, spans_t);
        let there = eval_interval(self.tape, &centre, origin, None);
        if self.c.fails_on(there) {
            let v = eval_point(self.tape, &centre, self.at).max(there.lo).min(there.hi);
            return search::Test::Found((At::of(&centre), v, there));
        }
        let halvable_params = scope::halvable(&self.read_params, piece, self.splits);
        let t_halvable = piece.t_span.filter(|s| spans_t && s.0 < span_mid(*s) && span_mid(*s) < s.1);
        let axes = usize::from(t_halvable.is_some()) + halvable_params.len();
        let (t, params): (_, Vec<_>) = if axes <= 1 {
            (if t_halvable.is_some() { 1.0 } else { 0.0 }, halvable_params.into_iter().map(|k| (k, 1.0)).collect())
        } else {
            let t = match t_halvable {
                Some(s) => {
                    let v = eval_interval_scope(self.tape, &Ctx { t: span_mid(s), t_span: None, ..piece.clone() }, origin, None);
                    ((iv.hi - iv.lo) - (v.hi - v.lo)).max(f64::MIN_POSITIVE)
                }
                None => 0.0,
            };
            let params = halvable_params
                .into_iter()
                .map(|k| {
                    let m = span_mid(piece.p_spans.get(k).expect("a ranged param"));
                    let v = eval_interval_scope(self.tape, &piece.with_param(k, (m, m)), origin, None);
                    (k, ((iv.hi - iv.lo) - (v.hi - v.lo)).max(f64::MIN_POSITIVE))
                })
                .collect();
            (t, params)
        };
        // Follow an unbounded piece to the pole before subdividing finite
        // neighbours. At machine precision the proof can stop and the
        // witness hunt still visits the other pieces.
        let bound = if iv.is_finite() { 0.0 } else { f64::NEG_INFINITY };
        let params = if self.clock.is_some() { params.into_iter().map(|(_, weight)| (0, weight)).collect() } else { params };
        search::Test::Open { bound, smear: search::Smear { t, params, ..Default::default() }, state: () }
    }

    fn seek(&self, _: &search::Node<()>) -> Option<(At, f64, I)> {
        None
    }
}

#[test]
fn queued_intervals_keep_one_value_and_witnesses_keep_the_original_parameter() {
    use ink_core::graph::{Graph, Var};
    let k = 8192;
    let mut ctx = Ctx::new(0., vec![0.; k as usize + 1]);
    ctx.params[0] = 4.;
    ctx.params[k as usize] = 0.5;
    ctx.p_spans = ink_core::eval::ParamSpans::new([(k, (-2., 2.))]);
    ctx.p_spans.set_span(k, (0., 1.));
    let (root, clock) = clock_only(&ctx);
    assert_eq!(root.params, [0.5]);
    assert_eq!(root.p_spans.iter().next().unwrap().band, (-2., 2.));
    let mut g = Graph::new();
    let (a, b) = (g.var(Var::Param(0)), g.var(Var::Param(k)));
    let sum = g.add(a, b);
    let tape = Tape::new(&g, sum);
    let q = ValueOver {
        tape: &tape,
        at: [0.; 3],
        c: Comparison::exact(Cmp::Le, 4.6),
        splits: 8,
        spans_t: false,
        read_params: vec![k],
        has_cases: false,
        clock,
        proven: Mutex::new(None),
    };
    let node = search::Node { b: [I::point(0.); 3], ctx: Arc::new(root), state: () };
    let mut s = search::Search::new(&q, vec![node], search::Precision::holds(0.));
    let search::Outcome::Found((at, value, _)) = s.finish(&q, 32) else { panic!("the upper half fails") };
    assert_eq!(at.params, [(k, 0.75)]);
    assert_eq!(value, 4.75);

    // The first split is now in time. Reading the original span again
    // would keep testing its midpoint and miss the upper half's witness.
    let mut moving = ctx.clone();
    moving.t_span = Some((0., 2.));
    moving.t = 1.;
    let (root, clock) = clock_only(&moving);
    let t = g.var(Var::T);
    let total = g.add(sum, t);
    let tape = Tape::new(&g, total);
    let q = ValueOver { tape: &tape, spans_t: true, clock, c: Comparison::exact(Cmp::Le, 5.9), ..q };
    let node = search::Node { b: [I::point(0.); 3], ctx: Arc::new(root), state: () };
    let mut s = search::Search::new(&q, vec![node], search::Precision::holds(0.));
    let search::Outcome::Found((at, value, _)) = s.finish(&q, 32) else { panic!("the later half fails") };
    assert_eq!(at.t, 1.5);
    assert_eq!(at.params, [(k, 0.5)]);
    assert_eq!(value, 6.);
}
