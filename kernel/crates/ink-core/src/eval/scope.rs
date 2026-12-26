use super::context::{Ctx, Inputs, MAX_INPUTS, rated};
use super::fork::{Fork, Gap, PAIRED, forked_live};
use super::gradient::Slopes;
use super::join;
use super::promise::Frames;
use super::range::eval_interval;
use crate::graph::Var;
use crate::interval::{self, I};
use crate::tape::{Ins, Op, Tape};

mod run;
#[cfg(test)]
mod tests;

/// Where a param is read twice (a box placed at a / 2), plain bounds blur the
/// value by its whole band; here by its rate, exactly 0 for that face.
pub fn eval_interval_scope(tape: &Tape, ctx: &Ctx, b: [I; 3], choices: Option<&mut [u8]>) -> I {
    let inputs = Inputs::of([tape], ctx);
    if inputs.is_empty() {
        return eval_interval(tape, ctx, b, choices);
    }
    scope_run_out(tape, ctx, &inputs, b, choices, true).0
}

/// The same by one run, which costs the tape's length: over a jump its rates say nothing and the plain bound holds. For a
/// search that halves the scope, where the runs of nested forks double apiece.
pub fn eval_interval_scope_once(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> I {
    scope_run_out(tape, ctx, &Inputs::of([tape], ctx), b, None, false).0
}

/// Halving an input at least halves its share, so a search halves the largest.
pub fn eval_interval_scope_blur(tape: &Tape, ctx: &Ctx, b: [I; 3], choices: Option<&mut [u8]>) -> (I, Vec<(Var, f64)>) {
    let (v, blur, _) = eval_interval_scope_blur_jump(tape, ctx, b, choices);
    (v, blur)
}

/// The blur includes the jump. Only a zero jump in every input pass permits treating the blur as a rate times a width.
pub fn eval_interval_scope_blur_jump(tape: &Tape, ctx: &Ctx, b: [I; 3], mut choices: Option<&mut [u8]>) -> (I, Vec<(Var, f64)>, f64) {
    let read = Inputs::read([tape], ctx);
    if read.is_empty() {
        return (eval_interval(tape, ctx, b, choices), Vec::new(), 0.0);
    }
    let (mut v, mut blur, mut jump) = (I::ENTIRE, Vec::with_capacity(read.len()), 0.0f64);
    for inputs in read.passes() {
        let (sv, sd, sj) = scope_run_out(tape, ctx, &inputs, b, choices.take(), true);
        let hw = inputs.half_widths(ctx);
        v = interval::meet(v, sv);
        jump = jump.max(sj);
        let axes = inputs.t.then_some(Var::T).into_iter().chain(inputs.params.iter().map(|&k| Var::Param(k)));
        blur.extend(axes.enumerate().map(|(j, x)| {
            let r = interval::mag(sd[j]);
            (x, interval::add_up(if r == 0.0 { 0.0 } else { interval::mul_up(r, hw[j]) }, sj))
        }));
    }
    (v, blur, jump)
}

pub fn eval_interval_rates(tape: &Tape, ctx: &Ctx, b: [I; 3], inputs: &Inputs) -> (I, Vec<I>) {
    let (v, d, j) = eval_interval_rates_jump(tape, ctx, b, inputs);
    (v, if j > 0.0 { vec![I::ENTIRE; d.len()] } else { d })
}

/// False includes unproved cases.
pub fn continuous_in_time(tape: &Tape, ctx: &Ctx, _b: [I; 3], span: (f64, f64)) -> bool {
    join::time_continuity(tape, ctx, span).is_ok()
}

/// Whether the value, of no x, y or z, is continuous in t over `ctx.t_span` at every value of the ranged params. `moves`:
/// the params that move with t, each continuously. `joined`: the tag of a condition its select's branches were shown to
/// meet at. False includes unproved cases.
pub fn unbroken_in_time(tape: &Tape, ctx: &Ctx, moves: &[u32], joined: Option<u32>) -> bool {
    join::unbroken(tape, ctx, moves, joined)
}

pub fn eval_interval_rates_jump(tape: &Tape, ctx: &Ctx, b: [I; 3], inputs: &Inputs) -> (I, Vec<I>, f64) {
    assert!(inputs.len() <= MAX_INPUTS, "at most MAX_INPUTS rates at once");
    if inputs.is_empty() {
        return (eval_interval(tape, ctx, b, None), Vec::new(), 0.0);
    }
    let (v, d, j) = scope_run_out(tape, ctx, inputs, b, None, true);
    (v, d[..inputs.len()].to_vec(), j)
}

/// One run, every jump bounded across, costs the tape's length, where nested
/// forks double apiece: rates are unbounded where only a fork bounds them.
pub fn eval_interval_rates_across(tape: &Tape, ctx: &Ctx, b: [I; 3], inputs: &Inputs) -> (I, Vec<I>) {
    assert!(inputs.len() <= MAX_INPUTS, "at most MAX_INPUTS rates at once");
    let (v, d, j) = scope_run_out(tape, ctx, inputs, b, None, false);
    let n = inputs.len();
    (v, if j > 0.0 { vec![I::ENTIRE; n] } else { d[..n].to_vec() })
}

/// Each value's bound is also the mean value form in the inputs u: its bound at
/// their centre c plus, per input, its rate over the whole scope (a convex box, so
/// it holds on the segment from c) times (u_j - c_j), met with its plain bound.
/// Rates are unbounded wherever the value may jump or its slope is infinite, as
/// the mean value theorem needs. A jump straddled once forks; where the inputs
/// move its seam the value may jump by the sides' difference there, carried like
/// a rate along one more input (Scoped::j).
pub fn eval_interval_scope_every(tape: &Tape, ctx: &Ctx, inputs: &Inputs, b: [I; 3], rates: bool) -> Scoped {
    match inputs.len() {
        0 | 1 => scope_run_n::<1>(tape, ctx, inputs, b, rates),
        2 => scope_run_n::<2>(tape, ctx, inputs, b, rates),
        3 | 4 => scope_run_n::<4>(tape, ctx, inputs, b, rates),
        _ => scope_run_n::<MAX_INPUTS>(tape, ctx, inputs, b, rates),
    }
}

/// `eval_interval_every`, each value met with its mean value form over the scope: a long formula of
/// t that takes near things from each other keeps what they share, where plain bounds lose it.
pub fn eval_interval_by_rates(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> Vec<I> {
    let inputs = Inputs::of([tape], ctx);
    if inputs.is_empty() { super::eval_interval_every(tape, ctx, b) } else { eval_interval_scope_every(tape, ctx, &inputs, b, false).v }
}

fn scope_run_out(tape: &Tape, ctx: &Ctx, inputs: &Inputs, b: [I; 3], choices: Option<&mut [u8]>, fork: bool) -> (I, [I; MAX_INPUTS], f64) {
    match inputs.len() {
        0 | 1 => scope_run_out_n::<1>(tape, ctx, inputs, b, choices, fork),
        2 => scope_run_out_n::<2>(tape, ctx, inputs, b, choices, fork),
        3 | 4 => scope_run_out_n::<4>(tape, ctx, inputs, b, choices, fork),
        _ => scope_run_out_n::<MAX_INPUTS>(tape, ctx, inputs, b, choices, fork),
    }
}

struct ScopeScratch<const N: usize> {
    v: Vec<I>,
    m: Vec<I>,
    d: Vec<Option<[I; N]>>,
    j: Vec<f64>,
    own: Vec<u8>,
}

impl<const N: usize> Default for ScopeScratch<N> {
    fn default() -> Self {
        Self { v: Vec::new(), m: Vec::new(), d: Vec::new(), j: Vec::new(), own: Vec::new() }
    }
}

/// One thread's scratch per rate count, kept between runs.
trait ScopePool<const N: usize> {
    fn pool() -> &'static std::thread::LocalKey<std::cell::Cell<ScopeScratch<N>>>;

    fn take() -> ScopeScratch<N> {
        Self::pool().try_with(std::cell::Cell::take).unwrap_or_default()
    }

    fn put(s: ScopeScratch<N>) {
        if s.d.capacity() * std::mem::size_of::<Option<[I; N]>>() <= 4 << 20 && s.own.capacity() <= 4 << 20 {
            let _ = Self::pool().try_with(|c| c.set(s));
        }
    }
}

macro_rules! impl_scope_pool {
    ($n:expr) => {
        impl ScopePool<$n> for [I; $n] {
            fn pool() -> &'static std::thread::LocalKey<std::cell::Cell<ScopeScratch<$n>>> {
                thread_local! {
                    static POOL: std::cell::Cell<ScopeScratch<$n>> = std::cell::Cell::new(ScopeScratch::default());
                }
                &POOL
            }
        }
    };
}

impl_scope_pool!(1);
impl_scope_pool!(2);
impl_scope_pool!(4);
impl_scope_pool!(MAX_INPUTS);

fn scope_run_out_n<const N: usize>(tape: &Tape, ctx: &Ctx, inputs: &Inputs, b: [I; 3], choices: Option<&mut [u8]>, fork: bool) -> (I, [I; MAX_INPUTS], f64)
where
    [I; N]: ScopePool<N>,
{
    let (code, n) = (&tape.code[..], tape.nslots);
    let zero = I::point(0.0);
    let mut sc = <[I; N]>::take();
    sc.v.clear();
    sc.v.resize(n, zero);
    sc.m.clear();
    sc.m.resize(n, zero);
    sc.d.clear();
    sc.d.resize(n, None);
    sc.j.clear();
    sc.j.resize(n, 0.0);
    let mut own = std::mem::take(&mut sc.own);
    let ch: &mut [u8] = match choices {
        Some(c) => c,
        None => {
            own.clear();
            own.resize(code.len(), crate::tape::BOTH);
            &mut own
        }
    };
    let mut run = Scope::<N>::new(tape, code, ctx, inputs, b, (sc.v, sc.m, sc.d, sc.j), false);
    if fork {
        forked_live(tape, &mut run, Some(ch));
    } else {
        (0..code.len()).for_each(|i| _ = run.step(i, Some(ch), None));
    }
    let o = tape.out_slot();
    let k = inputs.len();
    let v_out = run.v[o];
    let j_out = run.j[o];
    let mut d_out = [zero; MAX_INPUTS];
    if let Some(dr) = run.d[o] {
        d_out[..k].copy_from_slice(&dr[..k]);
    }
    <[I; N]>::put(ScopeScratch { v: run.v, m: run.m, d: run.d, j: run.j, own });
    (v_out, d_out, j_out)
}

/// The value moves from the centre by at most its rates times how far each input
/// moves, plus its jump `j`.
pub struct Scoped {
    pub v: Vec<I>,
    pub m: Vec<I>,
    pub d: Vec<I>,
    pub j: Vec<f64>,
}

impl Scoped {
    /// ENTIRE where it may jump: rates bound each side's slope, not a jump between.
    pub fn rate(&self, o: usize, n: usize, k: usize) -> I {
        if self.j[o] > 0.0 { I::ENTIRE } else { self.d[o * n + k] }
    }
}

fn chained<const N: usize>(tape: &Tape, ctx: &Ctx, inputs: &Inputs) -> Vec<(u32, I, [I; N])> {
    let mut out = Vec::new();
    let mut done: Vec<*const ()> = Vec::new();
    for ins in &tape.ssa {
        let Op::Var(Var::Param(k)) = ins.op else { continue };
        let Some(d) = ctx.p_spans.chained(k).filter(|d| d.owns().iter().all(|&u| inputs.axis(Var::Param(u)).is_none())) else { continue };
        let id = std::sync::Arc::as_ptr(d) as *const ();
        if done.contains(&id) {
            continue;
        }
        done.push(id);
        let Some(axes) = d.reads().iter().map(|&r| inputs.axis(Var::Param(r))).collect::<Option<Vec<usize>>>() else { continue };
        let Some(bounds) = rated(d.as_ref(), ctx) else { continue };
        for (&u, (m, rates)) in d.owns().iter().zip(bounds) {
            let mut du = [I::point(0.0); N];
            for (&a, r) in axes.iter().zip(rates) {
                du[a] = r;
            }
            out.push((u, m, du));
        }
    }
    out
}

fn scope_run_n<const N: usize>(tape: &Tape, ctx: &Ctx, inputs: &Inputs, b: [I; 3], rates: bool) -> Scoped {
    let n = tape.ssa.len();
    let zero = I::point(0.0);
    let mut run = Scope::<N>::new(tape, &tape.ssa, ctx, inputs, b, (vec![zero; n], vec![zero; n], vec![None; n], vec![0.0; n]), true);
    let mut choices = vec![crate::tape::BOTH; n];
    forked_live(tape, &mut run, Some(&mut choices));
    let k = inputs.len();
    let mut flat = Vec::with_capacity(if rates { n * k } else { 0 });
    if rates {
        for x in &run.d {
            flat.extend_from_slice(&x.unwrap_or([zero; N])[..k]);
        }
    }
    Scoped { v: run.v, m: run.m, d: flat, j: run.j }
}

struct Pair<'a> {
    i: usize,
    r: usize,
    moving: bool,
    second: bool,
    first: Vec<Option<I>>,
    /// Where one jumps at the seam, the derivative has the jump's impulse.
    impulse: Vec<usize>,
    seam: Option<f64>,
    same: Option<super::seam::SameRef<'a>>,
    gap: Gap,
}

impl Pair<'_> {
    fn record_first(&mut self, i: usize, v: I) {
        let f = &mut self.first[i - self.i];
        *f = Some(f.map_or(v, |f| interval::hull(f, v)));
    }
}

struct Scope<'a, const N: usize> {
    tape: &'a Tape,
    code: &'a [Ins],
    ctx: &'a Ctx,
    /// Ranged params that are not inputs stay ranged: the centre's value must hold
    /// for every value of them.
    mid: Ctx,
    inputs: &'a Inputs,
    hw: [f64; MAX_INPUTS],
    b: [I; 3],
    v: Vec<I>,
    m: Vec<I>,
    d: Vec<Option<[I; N]>>,
    j: Vec<f64>,
    g: Vec<[Option<Gap>; PAIRED]>,
    pairs: Vec<Pair<'a>>,
    slopes: Option<Slopes>,
    every: bool,
    fv: Frames,
    next_gap: Option<(Gap, bool)>,
    fm: Frames,
    chain: Vec<(u32, I, [I; N])>,
}

impl<'a, const N: usize> Scope<'a, N> {
    /// Over slots `(v, m, d, j)`, one per value.
    fn new(tape: &'a Tape, code: &'a [Ins], ctx: &'a Ctx, inputs: &'a Inputs, b: [I; 3], (v, m, d, j): ScopeSlots<N>, every: bool) -> Self {
        let n = v.len();
        let (mid, hw) = (inputs.centre(ctx), inputs.half_widths(ctx));
        let (g, pairs, slopes) = (Vec::new(), Vec::new(), Slopes::of(tape, n));
        let (fv, next_gap, fm, chain) = (Frames::default(), None, Frames::default(), chained(tape, ctx, inputs));
        Scope { tape, code, ctx, mid, inputs, hw, b, v, m, d, j, g, pairs, slopes, every, fv, next_gap, fm, chain }
    }
}

type ScopeSlots<const N: usize> = (Vec<I>, Vec<I>, Vec<Option<[I; N]>>, Vec<f64>);
