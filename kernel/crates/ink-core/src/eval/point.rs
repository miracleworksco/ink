mod grad;

use super::context::Ctx;
use super::corner::{corner_reach_point, corner_reach_points};
use crate::V3;
use crate::graph::{BinOp, UnOp, Var, bin_f64, defined, div_f64, un_f64};
use crate::tape::{Op, Tape};
pub use grad::{eval_dual, eval_dual_params, eval_dual_ranged, eval_grad, eval_grads, eval_grads_at, eval_grads_at_live_in};

/// 8 AVX-512 vectors of f64.
pub const L: usize = 64;

pub fn eval_points(tape: &Tape, ctx: &Ctx, pts: &[V3], out: &mut Vec<f64>) {
    eval_points_guarded(tape, ctx, pts, out, &[]);
}

/// As `eval_points`, with NaN for a lane whose operand error could change
/// a select's branch or a floor's integer (see `Tape::sample_rounding`).
pub fn eval_points_guarded(tape: &Tape, ctx: &Ctx, pts: &[V3], out: &mut Vec<f64>, guards: &[f64]) {
    match pts.len() {
        1 => points_in::<1>(tape, ctx, pts, out, guards),
        0 | 2..=8 => points_in::<8>(tape, ctx, pts, out, guards),
        9..=16 => points_in::<16>(tape, ctx, pts, out, guards),
        17..=32 => points_in::<32>(tape, ctx, pts, out, guards),
        _ => points_in::<L>(tape, ctx, pts, out, guards),
    }
}

fn points_in<const N: usize>(tape: &Tape, ctx: &Ctx, pts: &[V3], out: &mut Vec<f64>, guards: &[f64])
where
    [f64; N]: Scratch,
{
    out.clear();
    out.reserve(pts.len());
    batches::<N>(tape, ctx, pts, guards, |s, n, uncertain| {
        let values = &s[tape.out_slot()][..n];
        if !guards.is_empty() {
            out.extend(values.iter().zip(uncertain).map(|(&v, u)| if u { f64::NAN } else { v }));
        } else {
            out.extend_from_slice(values);
        }
    });
}

/// `run_lanes` over `pts`, `N` at a time: `each` reads a batch's slots, its
/// point count and the lanes `guards` left uncertain.
#[inline(always)]
fn batches<const N: usize>(tape: &Tape, ctx: &Ctx, pts: &[V3], guards: &[f64], mut each: impl FnMut(&[[f64; N]], usize, [bool; N]))
where
    [f64; N]: Scratch,
{
    let mut s = <[f64; N]>::take(tape.nslots);
    let (mut x, mut y, mut z) = ([0.0; N], [0.0; N], [0.0; N]);
    for chunk in pts.chunks(N) {
        for k in 0..N {
            let p = chunk.get(k).copied().unwrap_or([0.0; 3]);
            x[k] = p[0];
            y[k] = p[1];
            z[k] = p[2];
        }
        let t = [ctx.t; N];
        let mut uncertain = [false; N];
        let check = (!guards.is_empty()).then_some((guards, &mut uncertain));
        run_lanes::<N, false>(tape, ctx, chunk.len(), &x, &y, &z, &t, &mut s, check);
        each(&s, chunk.len(), uncertain);
    }
    <[f64; N]>::put(s);
}

/// Each output of a tape of several (`Tape::many`) at each point, a point's together: `out[p * k + j]`, `k` its
/// outputs. The tape is run once for all.
pub fn eval_points_many(tape: &Tape, ctx: &Ctx, pts: &[V3], out: &mut Vec<f64>) {
    match pts.len() {
        1 => many_in::<1>(tape, ctx, pts, out),
        ..=8 => many_in::<8>(tape, ctx, pts, out),
        _ => many_in::<L>(tape, ctx, pts, out),
    }
}

fn many_in<const N: usize>(tape: &Tape, ctx: &Ctx, pts: &[V3], out: &mut Vec<f64>)
where
    [f64; N]: Scratch,
{
    let outputs = tape.outputs();
    out.clear();
    out.reserve(pts.len() * outputs.len());
    batches::<N>(tape, ctx, pts, &[], |s, n, _| {
        for k in 0..n {
            out.extend(outputs.iter().map(|&o| s[o][k]));
        }
    });
}

/// Each output of a multi-output tape (`Tape::many`) at a fixed point `p` across many moments
/// `ts`: `out[m * k + j]`, `k` its outputs. Runs `N`-wide SIMD lanes across `ts` in one pass.
pub fn eval_times_many(tape: &Tape, ctx: &Ctx, p: V3, ts: &[f64], out: &mut Vec<f64>) {
    match ts.len() {
        1 => times_many_in::<1>(tape, ctx, p, ts, out),
        0 | 2..=8 => times_many_in::<8>(tape, ctx, p, ts, out),
        9..=16 => times_many_in::<16>(tape, ctx, p, ts, out),
        17..=32 => times_many_in::<32>(tape, ctx, p, ts, out),
        _ => times_many_in::<L>(tape, ctx, p, ts, out),
    }
}

fn times_many_in<const N: usize>(tape: &Tape, ctx: &Ctx, p: V3, ts: &[f64], out: &mut Vec<f64>)
where
    [f64; N]: Scratch,
{
    let outputs = tape.outputs();
    out.clear();
    out.reserve(ts.len() * outputs.len());
    let mut s = <[f64; N]>::take(tape.nslots);
    let (x, y, z) = ([p[0]; N], [p[1]; N], [p[2]; N]);
    let mut t = [0.0; N];
    for chunk in ts.chunks(N) {
        let pad = chunk[0];
        for k in 0..N {
            t[k] = chunk.get(k).copied().unwrap_or(pad);
        }
        run_lanes::<N, true>(tape, ctx, chunk.len(), &x, &y, &z, &t, &mut s, None);
        for k in 0..chunk.len() {
            out.extend(outputs.iter().map(|&o| s[o][k]));
        }
    }
    <[f64; N]>::put(s);
}

/// `eval_points_many` across threads.
pub fn eval_points_many_par(tape: &Tape, ctx: &Ctx, pts: &[V3]) -> Vec<f64> {
    use rayon::prelude::*;
    pts.par_chunks(4096)
        .flat_map_iter(|c| {
            let mut out = Vec::new();
            eval_points_many(tape, ctx, c, &mut out);
            out
        })
        .collect()
}

pub fn eval_points_par(tape: &Tape, ctx: &Ctx, pts: &[V3]) -> Vec<f64> {
    use rayon::prelude::*;
    pts.par_chunks(4096)
        .flat_map_iter(|c| {
            let mut out = Vec::with_capacity(c.len());
            eval_points(tape, ctx, c, &mut out);
            out
        })
        .collect()
}

pub fn eval_point(tape: &Tape, ctx: &Ctx, p: V3) -> f64 {
    if tape.nslots <= 64 {
        let mut s = [0.0f64; 64];
        run_scalar(tape, ctx, p, &mut s[..tape.nslots]);
        return s[tape.out_slot()];
    }
    thread_local! {
        static SCALAR_SLOTS: std::cell::Cell<Vec<f64>> = const { std::cell::Cell::new(Vec::new()) };
    }
    let mut s = SCALAR_SLOTS.with(std::cell::Cell::take);
    if s.len() < tape.nslots {
        s.resize(tape.nslots, 0.0);
    }
    run_scalar(tape, ctx, p, &mut s[..tape.nslots]);
    let v = s[tape.out_slot()];
    if s.capacity() <= 65536 {
        SCALAR_SLOTS.with(|c| c.set(s));
    }
    v
}

#[inline(never)]
fn run_scalar(tape: &Tape, ctx: &Ctx, p: V3, s: &mut [f64]) {
    let (px, py, pz, pt) = (p[0], p[1], p[2], ctx.t);
    for (i, ins) in tape.code.iter().enumerate() {
        let o = ins.out as usize;
        s[o] = match ins.op {
            Op::Const(v) => v,
            Op::Var(Var::X) => px,
            Op::Var(Var::Y) => py,
            Op::Var(Var::Z) => pz,
            Op::Var(Var::T) => pt,
            Op::Var(Var::Param(k)) => ctx.params[k as usize],
            Op::Un(op) => {
                let x = s[ins.a as usize];
                match op {
                    UnOp::Neg => -x,
                    UnOp::Abs => x.abs(),
                    UnOp::Sqrt => x.max(0.0).sqrt(),
                    UnOp::Square => x * x,
                    UnOp::Floor => x.floor(),
                    _ => un_f64(op, x),
                }
            }
            Op::Bin(op) => {
                let (a, b) = (s[ins.a as usize], s[ins.b as usize]);
                match op {
                    BinOp::Add => defined(a + b),
                    BinOp::Sub => defined(a - b),
                    BinOp::Mul => defined(a * b),
                    BinOp::Div => div_f64(a, b),
                    BinOp::Min => a.min(b),
                    BinOp::Max => a.max(b),
                    _ => bin_f64(op, a, b),
                }
            }
            Op::Select => {
                if s[ins.a as usize] < 0.0 {
                    s[ins.b as usize]
                } else {
                    s[ins.c as usize]
                }
            }
            Op::Tag(_) | Op::Lipschitz | Op::Read | Op::Deriv(_) | Op::Real => s[ins.a as usize],
            Op::Within(_) => s[ins.c as usize],
            Op::Frame => 0.0,
            Op::Grid(gi, m) => tape.grids[gi as usize].component([s[ins.a as usize], s[ins.b as usize], s[ins.c as usize]], m),
            Op::CornerReach(fa, fb) => {
                let gv = s[ins.c as usize];
                if gv < 0.0 {
                    let f = &tape.code[tape.ssa[i].b as usize];
                    corner_reach_point(&tape.forms[fa as usize], &tape.forms[fb as usize], ctx, s[ins.a as usize], [s[f.a as usize], s[f.b as usize], s[f.c as usize]])
                } else {
                    0.0
                }
            }
        };
    }
}

/// `n` of the lanes hold points. The rest pad the batch: arithmetic runs on them
/// too (whole lanes vectorize), a library call or a grid read does not.
#[allow(clippy::too_many_arguments)]
fn run_lanes<const N: usize, const VARYING_T: bool>(
    tape: &Tape,
    ctx: &Ctx,
    n: usize,
    x: &[f64; N],
    y: &[f64; N],
    z: &[f64; N],
    t: &[f64; N],
    s: &mut [[f64; N]],
    mut check: Option<(&[f64], &mut [bool; N])>,
) {
    for (i, ins) in tape.code.iter().enumerate() {
        let o = ins.out as usize;
        match ins.op {
            Op::Const(v) => s[o] = [v; N],
            Op::Var(Var::X) => s[o] = *x,
            Op::Var(Var::Y) => s[o] = *y,
            Op::Var(Var::Z) => s[o] = *z,
            Op::Var(Var::T) => s[o] = if VARYING_T { *t } else { [ctx.t; N] },
            Op::Var(Var::Param(p)) => s[o] = [ctx.params[p as usize]; N],
            Op::Un(op) => {
                let a = ins.a as usize;
                match op {
                    UnOp::Neg => lanes1(s, o, a, |x| -x),
                    UnOp::Abs => lanes1(s, o, a, f64::abs),
                    UnOp::Sqrt => lanes1(s, o, a, |x| x.max(0.0).sqrt()),
                    UnOp::Square => lanes1(s, o, a, |x| x * x),
                    UnOp::Floor => {
                        if let Some((guards, uncertain)) = &mut check
                            && guards[i] > 0.0
                        {
                            for (unknown, &v) in uncertain.iter_mut().zip(&s[a]) {
                                let e = guards[i];
                                *unknown |= (v - e).next_down().floor() != (v + e).next_up().floor();
                            }
                        }
                        lanes1(s, o, a, f64::floor);
                    }
                    UnOp::Rad => lanes1(s, o, a, |x| un_f64(UnOp::Rad, x)),
                    UnOp::Deg => lanes1(s, o, a, |x| un_f64(UnOp::Deg, x)),
                    _ => called(s, o, n, [a; 3], |x| un_f64(op, x[0])),
                }
            }
            Op::Bin(op) => {
                let (a, b) = (ins.a as usize, ins.b as usize);
                match op {
                    BinOp::Add => lanes2(s, o, a, b, |x, y| defined(x + y)),
                    BinOp::Sub => lanes2(s, o, a, b, |x, y| defined(x - y)),
                    BinOp::Mul => lanes2(s, o, a, b, |x, y| defined(x * y)),
                    BinOp::Div => lanes2(s, o, a, b, div_f64),
                    BinOp::Min => lanes2(s, o, a, b, f64::min),
                    BinOp::Max => lanes2(s, o, a, b, f64::max),
                    _ => called(s, o, n, [a, b, b], |x| bin_f64(op, x[0], x[1])),
                }
            }
            Op::Select => {
                if let Some((guards, uncertain)) = &mut check
                    && guards[i] > 0.0
                {
                    for (unknown, c) in uncertain.iter_mut().zip(&s[ins.a as usize]) {
                        *unknown |= !(c.abs() > guards[i]);
                    }
                }
                lanes(s, o, [ins.a as usize, ins.b as usize, ins.c as usize], |x| if x[0] < 0.0 { x[1] } else { x[2] });
            }
            Op::Tag(_) | Op::Lipschitz | Op::Read | Op::Deriv(_) | Op::Real => s[o] = s[ins.a as usize],
            Op::Within(_) => s[o] = s[ins.c as usize],
            Op::Frame => s[o] = [0.0; N],
            Op::Grid(gi, m) => {
                let (x, y, z) = (s[ins.a as usize], s[ins.b as usize], s[ins.c as usize]);
                let g = &tape.grids[gi as usize];
                let r = &mut s[o];
                (0..n).for_each(|k| r[k] = g.component([x[k], y[k], z[k]], m));
            }
            Op::CornerReach(fa, fb) => {
                let rv = s[ins.a as usize];
                let gv = s[ins.c as usize];
                let f = &tape.code[tape.ssa[i].b as usize];
                let (cx, cy, cz) = (s[f.a as usize], s[f.b as usize], s[f.c as usize]);
                let (ta, tb) = (&tape.forms[fa as usize], &tape.forms[fb as usize]);
                if VARYING_T {
                    let mut out = [0.0; N];
                    let mut lane_ctx = ctx.clone();
                    for k in 0..n {
                        if gv[k] < 0.0 {
                            lane_ctx.t = t[k];
                            out[k] = corner_reach_point(ta, tb, &lane_ctx, rv[k], [cx[k], cy[k], cz[k]]);
                        }
                    }
                    s[o] = out;
                } else {
                    s[o] = corner_lanes(ta, tb, ctx, n, &rv, &gv, [&cx, &cy, &cz]);
                }
            }
        }
    }
}

fn corner_lanes<const N: usize>(ta: &Tape, tb: &Tape, ctx: &Ctx, n: usize, r: &[f64; N], guard: &[f64; N], q: [&[f64; N]; 3]) -> [f64; N] {
    let mut out = [0.0; N];
    let lanes: Vec<usize> = (0..n).filter(|&k| guard[k] < 0.0).collect();
    if !lanes.is_empty() {
        let at: Vec<V3> = lanes.iter().map(|&k| q.map(|c| c[k])).collect();
        let rs: Vec<f64> = lanes.iter().map(|&k| r[k]).collect();
        for (&k, v) in lanes.iter().zip(corner_reach_points(ta, tb, ctx, &rs, &at)) {
            out[k] = v;
        }
    }
    out
}

/// `lanes` for a library call, at the `n` lanes that hold points alone. A lane is
/// read before it is written, so an output may reuse an operand's slot.
#[inline(always)]
fn called<const N: usize>(s: &mut [[f64; N]], o: usize, n: usize, args: [usize; 3], f: impl Fn([f64; 3]) -> f64) {
    #[cfg(test)]
    CALLED.with(|c| c.set(c.get() + n));
    for k in 0..n {
        s[o][k] = f([s[args[0]][k], s[args[1]][k], s[args[2]][k]]);
    }
}

#[inline(always)]
fn lanes1<const N: usize>(s: &mut [[f64; N]], o: usize, a: usize, f: impl Fn(f64) -> f64) {
    if N == 1 {
        s[o][0] = f(s[a][0]);
        return;
    }
    if a == o {
        let r = &mut s[o];
        for k in 0..N {
            r[k] = f(r[k]);
        }
        return;
    }
    let (below, rest) = s.split_at_mut(o);
    let (r, above) = rest.split_first_mut().unwrap();
    let xa = if a < o { &below[a] } else { &above[a - o - 1] };
    for k in 0..N {
        r[k] = f(xa[k]);
    }
}

#[inline(always)]
fn lanes2<const N: usize>(s: &mut [[f64; N]], o: usize, a: usize, b: usize, f: impl Fn(f64, f64) -> f64) {
    if N == 1 {
        s[o][0] = f(s[a][0], s[b][0]);
        return;
    }
    if a == o || b == o {
        let (xa, xb) = (&s[a], &s[b]);
        let mut r = [0.0; N];
        for k in 0..N {
            r[k] = f(xa[k], xb[k]);
        }
        s[o] = r;
        return;
    }
    let (below, rest) = s.split_at_mut(o);
    let (r, above) = rest.split_first_mut().unwrap();
    let xa = if a < o { &below[a] } else { &above[a - o - 1] };
    let xb = if b < o { &below[b] } else { &above[b - o - 1] };
    for k in 0..N {
        r[k] = f(xa[k], xb[k]);
    }
}

/// Read in place: copying L lanes per operand cost more than the arithmetic. An
/// output reusing an operand's slot is computed whole first, then stored.
#[inline(always)]
fn lanes<const N: usize>(s: &mut [[f64; N]], o: usize, args: [usize; 3], f: impl Fn([f64; 3]) -> f64) {
    if N == 1 {
        s[o][0] = f([s[args[0]][0], s[args[1]][0], s[args[2]][0]]);
        return;
    }
    if args.contains(&o) {
        let x = args.map(|a| &s[a]);
        let mut r = [0.0; N];
        for k in 0..N {
            r[k] = f([x[0][k], x[1][k], x[2][k]]);
        }
        s[o] = r;
        return;
    }
    let (below, rest) = s.split_at_mut(o);
    let (r, above) = rest.split_first_mut().unwrap();
    let at = |a: usize| if a < o { &below[a] } else { &above[a - o - 1] };
    let x = args.map(at);
    for k in 0..N {
        r[k] = f([x[0][k], x[1][k], x[2][k]]);
    }
}

#[cfg(test)]
thread_local! { pub(super) static GRAD_INSTRUCTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

// Lanes a library function was called at (a wave's sine and cosine count once).
#[cfg(test)]
thread_local! { pub(super) static CALLED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// A slot vector kept per thread between evaluations, so a call allocates
/// nothing. Every slot is written before it is read (the tape is in order), so
/// what a taken buffer held before does not matter. A nested evaluation (a form a
/// read evaluates) takes an empty one and allocates its own.
trait Scratch: Copy + Sized + 'static {
    const ZERO: Self;
    fn tls() -> &'static std::thread::LocalKey<std::cell::Cell<Vec<Self>>>;
    fn take(nslots: usize) -> Vec<Self> {
        let mut s = Self::tls().with(std::cell::Cell::take);
        if s.len() < nslots {
            s.resize(nslots, Self::ZERO);
        }
        s
    }
    fn put(buf: Vec<Self>) {
        if buf.capacity() * size_of::<Self>() <= 4 << 20 {
            Self::tls().with(|cell| cell.set(buf));
        }
    }
}

macro_rules! scratch {
    ($($t:ty = $zero:expr),*) => {$(
        impl Scratch for $t {
            const ZERO: Self = $zero;
            fn tls() -> &'static std::thread::LocalKey<std::cell::Cell<Vec<Self>>> {
                thread_local! {
                    static SLOTS: std::cell::Cell<Vec<$t>> = const { std::cell::Cell::new(Vec::new()) };
                }
                &SLOTS
            }
        }
    )*};
}

scratch!([f64; 1] = [0.0; 1], [f64; 8] = [0.0; 8], [f64; 16] = [0.0; 16], [f64; 32] = [0.0; 32], [f64; 64] = [0.0; 64]);
scratch!([[f64; 1]; 4] = [[0.0; 1]; 4], [[f64; 8]; 4] = [[0.0; 8]; 4], [[f64; 16]; 4] = [[0.0; 16]; 4], [[f64; 32]; 4] = [[0.0; 32]; 4], [[f64; 64]; 4] = [[0.0; 64]; 4]);
