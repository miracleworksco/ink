//! Values with their gradients: lanes of forward-mode slopes (`eval_grads`), and
//! duals along chosen directions (`eval_dual`).

#[cfg(test)]
use super::{CALLED, GRAD_INSTRUCTIONS};
use super::{L, Scratch, corner_lanes};
use crate::V3;
use crate::eval::context::Ctx;
use crate::eval::corner::corner_reach_point;
use crate::graph::{BinOp, UnOp, Var, dbin, defined, dun, dwave};
use crate::tape::{Op, Tape};

/// `eval_grads(tape, ctx, &[p])[0]` without its allocations.
pub fn eval_grad(tape: &Tape, ctx: &Ctx, p: V3) -> [f64; 4] {
    let mut out = [[0.0; 4]];
    grad_batches::<1, false, false>(tape, ctx, &[p], &[], None, &mut out);
    out[0]
}

pub fn eval_grads(tape: &Tape, ctx: &Ctx, pts: &[V3]) -> Vec<[f64; 4]> {
    match pts.len() {
        1 => grads_in::<1>(tape, ctx, pts),
        0 | 2..=8 => grads_in::<8>(tape, ctx, pts),
        9..=16 => grads_in::<16>(tape, ctx, pts),
        17..=32 => grads_in::<32>(tape, ctx, pts),
        _ => grads_in::<L>(tape, ctx, pts),
    }
}

/// Record results before their slots are reused. Indices must be distinct,
/// increasing and in range.
pub fn eval_grads_at(tape: &Tape, ctx: &Ctx, pts: &[V3], instructions: &[usize]) -> Vec<Vec<[f64; 4]>> {
    assert!(instructions.windows(2).all(|w| w[0] < w[1]) && instructions.last().is_none_or(|&i| i < tape.len()));
    if instructions.is_empty() {
        return Vec::new();
    }
    if instructions == [tape.len() - 1] {
        return vec![eval_grads(tape, ctx, pts)];
    }
    let mut flat = Vec::new();
    eval_grads_at_live_in(tape, ctx, pts, instructions, None, &mut flat);
    let m = pts.len();
    (0..instructions.len()).map(|r| flat[r * m..(r + 1) * m].to_vec()).collect()
}

/// Flat-buffer counterpart of [`eval_grads_at`] that optionally skips dead instructions
/// under `picked = Some((choices, live))` and writes row `r`, point `p` at `out[r * pts.len() + p]`.
pub fn eval_grads_at_live_in(tape: &Tape, ctx: &Ctx, pts: &[V3], instructions: &[usize], picked: Option<(&[u8], &[bool])>, out: &mut Vec<[f64; 4]>) {
    assert!(instructions.windows(2).all(|w| w[0] < w[1]) && instructions.last().is_none_or(|&i| i < tape.len()));
    if let Some((_, live)) = picked {
        assert!(instructions.iter().all(|&i| live[i]), "eval_grads_at_live_in instruction must be live");
    }
    out.clear();
    if instructions.is_empty() || pts.is_empty() {
        return;
    }
    out.resize(instructions.len() * pts.len(), [0.0; 4]);
    let single = instructions == [tape.len() - 1];
    match (pts.len(), single, picked.is_some()) {
        (1, true, false) => grad_batches::<1, false, false>(tape, ctx, pts, &[], None, out),
        (1, true, true) => grad_batches::<1, false, true>(tape, ctx, pts, &[], picked, out),
        (1, false, false) => grad_batches::<1, true, false>(tape, ctx, pts, instructions, None, out),
        (1, false, true) => grad_batches::<1, true, true>(tape, ctx, pts, instructions, picked, out),
        (2..=8, true, false) => grad_batches::<8, false, false>(tape, ctx, pts, &[], None, out),
        (2..=8, true, true) => grad_batches::<8, false, true>(tape, ctx, pts, &[], picked, out),
        (2..=8, false, false) => grad_batches::<8, true, false>(tape, ctx, pts, instructions, None, out),
        (2..=8, false, true) => grad_batches::<8, true, true>(tape, ctx, pts, instructions, picked, out),
        (9..=16, true, false) => grad_batches::<16, false, false>(tape, ctx, pts, &[], None, out),
        (9..=16, true, true) => grad_batches::<16, false, true>(tape, ctx, pts, &[], picked, out),
        (17..=32, true, false) => grad_batches::<32, false, false>(tape, ctx, pts, &[], None, out),
        (17..=32, true, true) => grad_batches::<32, false, true>(tape, ctx, pts, &[], picked, out),
        (_, true, false) => grad_batches::<L, false, false>(tape, ctx, pts, &[], None, out),
        (_, true, true) => grad_batches::<L, false, true>(tape, ctx, pts, &[], picked, out),
        (_, false, false) => grad_batches::<L, true, false>(tape, ctx, pts, instructions, None, out),
        (_, false, true) => grad_batches::<L, true, true>(tape, ctx, pts, instructions, picked, out),
    }
}

fn grads_in<const N: usize>(tape: &Tape, ctx: &Ctx, pts: &[V3]) -> Vec<[f64; 4]>
where
    [[f64; N]; 4]: Scratch,
{
    let mut out = vec![[0.0; 4]; pts.len()];
    if !pts.is_empty() {
        grad_batches::<N, false, false>(tape, ctx, pts, &[], None, &mut out);
    }
    out
}

fn grad_batches<const N: usize, const PICK: bool, const LIVE: bool>(
    tape: &Tape,
    ctx: &Ctx,
    pts: &[V3],
    instructions: &[usize],
    picked: Option<(&[u8], &[bool])>,
    out: &mut [[f64; 4]],
) where
    [[f64; N]; 4]: Scratch,
{
    let mut s = <[[f64; N]; 4]>::take(tape.nslots + WAVES_KEPT);
    let end = if PICK { instructions[instructions.len() - 1] + 1 } else { tape.len() };
    let npts = pts.len();
    // The library's sin and cos of an operand (the instruction computing it), kept
    // for the batch past the tape's slots: each is the other's slope, so a sine and
    // a cosine of one operand (a rotation, a gyroid) call the library twice between
    // them, not four times. The first few: the search is by scanning.
    let (mut waves, past) = ([0u32; WAVES_KEPT], tape.nslots);
    for (ci, chunk) in pts.chunks(N).enumerate() {
        let base = ci * N;
        // As `run_lanes` has it: library calls and grid reads at these lanes alone.
        let n = chunk.len();
        let mut kept = 0;
        #[cfg(test)]
        GRAD_INSTRUCTIONS.with(|work| work.set(work.get() + end));
        let mut next = 0;
        for (i, ins) in tape.code[..end].iter().enumerate() {
            let o = ins.out as usize;
            if LIVE && let Some((ch, live)) = picked {
                if !live[i] {
                    continue;
                }
                // `code`'s arguments are slots, not `ssa`'s instruction indices (`Tape::pick`).
                let src = match (ins.op, ch[i]) {
                    (Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax), crate::tape::FIRST) => Some(ins.a),
                    (Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax), crate::tape::SECOND) => Some(ins.b),
                    (Op::Select, crate::tape::FIRST) => Some(ins.b),
                    (Op::Select, crate::tape::SECOND) => Some(ins.c),
                    _ => None,
                };
                if let Some(a) = src {
                    s[o] = s[a as usize];
                    if PICK && instructions.get(next) == Some(&i) {
                        store(&s[o], &mut out[next * npts + base..][..chunk.len()]);
                        next += 1;
                    }
                    continue;
                }
            }
            match ins.op {
                Op::Const(v) => s[o] = [[v; N], [0.0; N], [0.0; N], [0.0; N]],
                Op::Var(v @ (Var::X | Var::Y | Var::Z)) => {
                    let axis = match v {
                        Var::X => 0,
                        Var::Y => 1,
                        _ => 2,
                    };
                    let r = &mut s[o];
                    *r = [[0.0; N]; 4];
                    for (k, p) in chunk.iter().enumerate() {
                        r[0][k] = p[axis];
                    }
                    r[axis + 1] = [1.0; N];
                }
                Op::Var(Var::T) => s[o] = [[ctx.t; N], [0.0; N], [0.0; N], [0.0; N]],
                Op::Var(Var::Param(p)) => s[o] = [[ctx.params[p as usize]; N], [0.0; N], [0.0; N], [0.0; N]],
                Op::Un(op) => {
                    let a = ins.a as usize;
                    // Dispatch before the lane loop: a match in each lane kept it scalar.
                    match op {
                        UnOp::Neg => grad_lanes1(&mut s, o, a, |x| [-x[0], neg0(x[1]), neg0(x[2]), neg0(x[3])]),
                        UnOp::Abs => grad_lanes1(&mut s, o, a, |x| {
                            let v = x[0];
                            if v > 0.0 {
                                [v, pos0(x[1]), pos0(x[2]), pos0(x[3])]
                            } else if v < 0.0 {
                                [-v, neg0(x[1]), neg0(x[2]), neg0(x[3])]
                            } else {
                                [0.0, 0.0, 0.0, 0.0]
                            }
                        }),
                        UnOp::Floor => grad_lanes1(&mut s, o, a, |x| [x[0].floor(), 0.0, 0.0, 0.0]),
                        UnOp::Square => grad_lanes1(&mut s, o, a, |x| {
                            let v = x[0];
                            let fa = 2.0 * v;
                            [v * v, mul0(fa, x[1]), mul0(fa, x[2]), mul0(fa, x[3])]
                        }),
                        UnOp::Sqrt => grad_lanes1(&mut s, o, a, |x| {
                            let v = x[0].max(0.0).sqrt();
                            if v > 0.0 {
                                let fa = 0.5 / v;
                                [v, mul0(fa, x[1]), mul0(fa, x[2]), mul0(fa, x[3])]
                            } else {
                                [v, 0.0, 0.0, 0.0]
                            }
                        }),
                        UnOp::Rad => grad_lanes1(&mut s, o, a, |x| {
                            const K: f64 = std::f64::consts::PI / 180.0;
                            [x[0] * K, mul0(K, x[1]), mul0(K, x[2]), mul0(K, x[3])]
                        }),
                        UnOp::Deg => grad_lanes1(&mut s, o, a, |x| {
                            const K: f64 = 180.0 / std::f64::consts::PI;
                            [x[0] * K, mul0(K, x[1]), mul0(K, x[2]), mul0(K, x[3])]
                        }),
                        UnOp::Sin | UnOp::Cos => {
                            let of = tape.ssa[i].a;
                            let w = match waves[..kept].iter().position(|&w| w == of) {
                                Some(j) => [s[past + j][0], s[past + j][1]],
                                None => {
                                    #[cfg(test)]
                                    CALLED.with(|c| c.set(c.get() + n));
                                    let (x, mut w) = (&s[a][0], [[0.0; N]; 2]);
                                    for k in 0..n {
                                        w[0][k] = libm::sin(x[k]);
                                        w[1][k] = libm::cos(x[k]);
                                    }
                                    if kept < WAVES_KEPT {
                                        (s[past + kept][0], s[past + kept][1], waves[kept]) = (w[0], w[1], of);
                                        kept += 1;
                                    }
                                    w
                                }
                            };
                            called_grad(&mut s, o, n, [a; 3], |k, x| {
                                let (v, fa) = dwave(op == UnOp::Sin, w[0][k], w[1][k]);
                                [v, mul0(fa, x[0][1]), mul0(fa, x[0][2]), mul0(fa, x[0][3])]
                            });
                        }
                        _ => called_grad(&mut s, o, n, [a; 3], |_, x| {
                            #[cfg(test)]
                            CALLED.with(|c| c.set(c.get() + 1));
                            let (v, fa) = dun(op, x[0][0]);
                            [v, mul0(fa, x[0][1]), mul0(fa, x[0][2]), mul0(fa, x[0][3])]
                        }),
                    }
                }
                Op::Bin(op) => {
                    let (a, b) = (ins.a as usize, ins.b as usize);
                    // Dispatch before the lane loop so its arithmetic vectorizes.
                    match op {
                        BinOp::Add => grad_lanes2(&mut s, o, a, b, |x, y| [defined(x[0] + y[0]), defined(x[1] + y[1]), defined(x[2] + y[2]), defined(x[3] + y[3])]),
                        BinOp::Sub => grad_lanes2(&mut s, o, a, b, |x, y| [defined(x[0] - y[0]), defined(x[1] - y[1]), defined(x[2] - y[2]), defined(x[3] - y[3])]),
                        BinOp::Mul => grad_lanes2(&mut s, o, a, b, |x, y| {
                            [
                                defined(x[0] * y[0]),
                                defined(mul0(y[0], x[1]) + mul0(x[0], y[1])),
                                defined(mul0(y[0], x[2]) + mul0(x[0], y[2])),
                                defined(mul0(y[0], x[3]) + mul0(x[0], y[3])),
                            ]
                        }),
                        BinOp::Div => grad_lanes2(&mut s, o, a, b, |x, y| {
                            let (v, fa, fb) = dbin(BinOp::Div, x[0], y[0]);
                            [v, defined(mul0(fa, x[1]) + mul0(fb, y[1])), defined(mul0(fa, x[2]) + mul0(fb, y[2])), defined(mul0(fa, x[3]) + mul0(fb, y[3]))]
                        }),
                        BinOp::Min => grad_lanes2(&mut s, o, a, b, |x, y| {
                            if x[0] < y[0] {
                                [x[0], pos0(x[1]), pos0(x[2]), pos0(x[3])]
                            } else if y[0] < x[0] {
                                [y[0], pos0(y[1]), pos0(y[2]), pos0(y[3])]
                            } else {
                                [x[0], defined(mul0(0.5, x[1]) + mul0(0.5, y[1])), defined(mul0(0.5, x[2]) + mul0(0.5, y[2])), defined(mul0(0.5, x[3]) + mul0(0.5, y[3]))]
                            }
                        }),
                        BinOp::Max => grad_lanes2(&mut s, o, a, b, |x, y| {
                            if x[0] > y[0] {
                                [x[0], pos0(x[1]), pos0(x[2]), pos0(x[3])]
                            } else if y[0] > x[0] {
                                [y[0], pos0(y[1]), pos0(y[2]), pos0(y[3])]
                            } else {
                                [x[0], defined(mul0(0.5, x[1]) + mul0(0.5, y[1])), defined(mul0(0.5, x[2]) + mul0(0.5, y[2])), defined(mul0(0.5, x[3]) + mul0(0.5, y[3]))]
                            }
                        }),
                        _ => called_grad(&mut s, o, n, [a, b, b], |_, x| {
                            #[cfg(test)]
                            CALLED.with(|c| c.set(c.get() + 1));
                            let (v, fa, fb) = dbin(op, x[0][0], x[1][0]);
                            let d = |j: usize| defined(mul0(fa, x[0][j]) + mul0(fb, x[1][j]));
                            [v, d(1), d(2), d(3)]
                        }),
                    }
                }
                Op::Select => grad_lanes(&mut s, o, [ins.a as usize, ins.b as usize, ins.c as usize], |x| if x[0][0] < 0.0 { x[1] } else { x[2] }),
                Op::Read => {
                    let f = &tape.code[tape.ssa[i].b as usize];
                    let (cx, cy, cz) = (s[f.a as usize], s[f.b as usize], s[f.c as usize]);
                    let at: Vec<V3> = (0..chunk.len()).map(|k| [cx[0][k], cy[0][k], cz[0][k]]).collect();
                    let gr = eval_grads(&tape.forms[ins.c as usize], ctx, &at);
                    let v = s[ins.a as usize][0];
                    let r = &mut s[o];
                    r[0] = v;
                    for (k, gr) in gr.iter().enumerate() {
                        for j in 1..4 {
                            r[j][k] = chain([gr[1], gr[2], gr[3]], [cx[j][k], cy[j][k], cz[j][k]]);
                        }
                    }
                }
                Op::Tag(_) | Op::Lipschitz | Op::Deriv(_) | Op::Real => s[o] = s[ins.a as usize],
                Op::Within(_) => s[o] = [s[ins.c as usize][0], [0.0; N], [0.0; N], [0.0; N]],
                Op::Frame => s[o] = [[0.0; N]; 4],
                Op::Grid(gi, m) => {
                    let (cx, cy, cz) = (s[ins.a as usize], s[ins.b as usize], s[ins.c as usize]);
                    let g = &tape.grids[gi as usize];
                    let r = &mut s[o];
                    for k in 0..n {
                        let (v, gr) = g.component_grad([cx[0][k], cy[0][k], cz[0][k]], m);
                        r[0][k] = v;
                        for j in 1..4 {
                            r[j][k] = chain(gr, [cx[j][k], cy[j][k], cz[j][k]]);
                        }
                    }
                }
                Op::CornerReach(fa, fb) => {
                    let rv = s[ins.a as usize][0];
                    let gv = s[ins.c as usize][0];
                    let f = &tape.code[tape.ssa[i].b as usize];
                    let (cx, cy, cz) = (s[f.a as usize][0], s[f.b as usize][0], s[f.c as usize][0]);
                    let (ta, tb) = (&tape.forms[fa as usize], &tape.forms[fb as usize]);
                    s[o] = [corner_lanes(ta, tb, ctx, chunk.len(), &rv, &gv, [&cx, &cy, &cz]), [0.0; N], [0.0; N], [0.0; N]];
                }
            }
            if PICK && instructions.get(next) == Some(&i) {
                store(&s[o], &mut out[next * npts + base..][..chunk.len()]);
                next += 1;
            }
        }
        if !PICK {
            store(&s[tape.out_slot()], &mut out[base..][..chunk.len()]);
        }
    }
    <[[f64; N]; 4]>::put(s);
}

const WAVES_KEPT: usize = 16;

/// `grad_lanes` for a library call, at the `n` lanes that hold points alone: `f`
/// has the lane and its operands. A lane is read before it is written, so an
/// output may reuse an operand's slot.
#[inline(always)]
fn called_grad<const N: usize>(s: &mut [[[f64; N]; 4]], o: usize, n: usize, args: [usize; 3], f: impl Fn(usize, [[f64; 4]; 3]) -> [f64; 4]) {
    for k in 0..n {
        let r = f(k, args.map(|a| [s[a][0][k], s[a][1][k], s[a][2][k], s[a][3][k]]));
        (0..4).for_each(|j| s[o][j][k] = r[j]);
    }
}

/// A slot's lanes (value and gradient) as one row per point.
fn store<const N: usize>(r: &[[f64; N]; 4], dst: &mut [[f64; 4]]) {
    for (k, d) in dst.iter_mut().enumerate() {
        *d = [r[0][k], r[1][k], r[2][k], r[3][k]];
    }
}

#[inline(always)]
fn pos0(d: f64) -> f64 {
    if d == 0.0 { 0.0 } else { d }
}

#[inline(always)]
fn neg0(d: f64) -> f64 {
    if d == 0.0 { 0.0 } else { -d }
}

#[inline(always)]
fn grad_lanes1<const N: usize>(s: &mut [[[f64; N]; 4]], o: usize, a: usize, f: impl Fn([f64; 4]) -> [f64; 4]) {
    if a == o {
        let out = &mut s[o];
        for k in 0..N {
            let r = f([out[0][k], out[1][k], out[2][k], out[3][k]]);
            out[0][k] = r[0];
            out[1][k] = r[1];
            out[2][k] = r[2];
            out[3][k] = r[3];
        }
        return;
    }
    let (below, rest) = s.split_at_mut(o);
    let (out, above) = rest.split_first_mut().unwrap();
    let xa = if a < o { &below[a] } else { &above[a - o - 1] };
    for k in 0..N {
        let r = f([xa[0][k], xa[1][k], xa[2][k], xa[3][k]]);
        out[0][k] = r[0];
        out[1][k] = r[1];
        out[2][k] = r[2];
        out[3][k] = r[3];
    }
}

#[inline(always)]
fn grad_lanes2<const N: usize>(s: &mut [[[f64; N]; 4]], o: usize, a: usize, b: usize, f: impl Fn([f64; 4], [f64; 4]) -> [f64; 4]) {
    if a == o || b == o {
        let xa = s[a];
        let xb = s[b];
        let out = &mut s[o];
        for k in 0..N {
            let r = f([xa[0][k], xa[1][k], xa[2][k], xa[3][k]], [xb[0][k], xb[1][k], xb[2][k], xb[3][k]]);
            out[0][k] = r[0];
            out[1][k] = r[1];
            out[2][k] = r[2];
            out[3][k] = r[3];
        }
        return;
    }
    let (below, rest) = s.split_at_mut(o);
    let (out, above) = rest.split_first_mut().unwrap();
    let xa = if a < o { &below[a] } else { &above[a - o - 1] };
    let xb = if b < o { &below[b] } else { &above[b - o - 1] };
    for k in 0..N {
        let r = f([xa[0][k], xa[1][k], xa[2][k], xa[3][k]], [xb[0][k], xb[1][k], xb[2][k], xb[3][k]]);
        out[0][k] = r[0];
        out[1][k] = r[1];
        out[2][k] = r[2];
        out[3][k] = r[3];
    }
}

/// Written lane by lane through a shared slot, operands were copied out and read
/// back wider than written, which stalled (half of grads_in's time on the Falcon
/// swerve check).
#[inline(always)]
fn grad_lanes<const N: usize>(s: &mut [[[f64; N]; 4]], o: usize, args: [usize; 3], f: impl Fn([[f64; 4]; 3]) -> [f64; 4]) {
    let lane = |x: &[[f64; N]; 4], k: usize| [x[0][k], x[1][k], x[2][k], x[3][k]];
    if args.contains(&o) {
        let x = args.map(|a| &s[a]);
        let mut out = [[0.0; N]; 4];
        for k in 0..N {
            let r = f([lane(x[0], k), lane(x[1], k), lane(x[2], k)]);
            (0..4).for_each(|j| out[j][k] = r[j]);
        }
        s[o] = out;
        return;
    }
    let (below, rest) = s.split_at_mut(o);
    let (out, above) = rest.split_first_mut().unwrap();
    let x = args.map(|a| if a < o { &below[a] } else { &above[a - o - 1] });
    for k in 0..N {
        let r = f([lane(x[0], k), lane(x[1], k), lane(x[2], k)]);
        (0..4).for_each(|j| out[j][k] = r[j]);
    }
}

/// 0 * inf = 0: a zero partial means no dependence, as the value rules have it.
#[inline]
fn mul0(f: f64, d: f64) -> f64 {
    if f == 0.0 || d == 0.0 { 0.0 } else { f * d }
}

/// Summed in order under the value rules, as Graph::diff writes it.
#[inline]
fn chain(f: V3, d: V3) -> f64 {
    defined(defined(mul0(f[0], d[0]) + mul0(f[1], d[1])) + mul0(f[2], d[2]))
}

/// `[f, d/dx, d/dy, d/dz, d/dt, d/dparam0, ...]`.
pub fn eval_dual(tape: &Tape, ctx: &Ctx, p: V3) -> Vec<f64> {
    let dirs: Vec<usize> = (0..4 + ctx.params.len()).collect();
    dual_along(tape, ctx, p, &dirs)
}

/// `[f, d/dx, d/dy, d/dz, d/dt, d/d(params[0]), ...]`: eval_dual's, to the bit
/// (each partial is computed from its own direction alone), without the
/// directions of the params not asked for. A param the tape does not read
/// (`Tape::params_read`) has a rate of 0 everywhere: a robot's 1,155 targets
/// each read a few of its 2,492 params.
pub fn eval_dual_params(tape: &Tape, ctx: &Ctx, p: V3, params: &[u32]) -> Vec<f64> {
    let dirs: Vec<usize> = (0..4).chain(params.iter().map(|&k| 4 + k as usize)).collect();
    dual_along(tape, ctx, p, &dirs)
}

/// Each partial is computed from its own direction alone, so these are
/// eval_dual's to the bit.
pub fn eval_dual_ranged(tape: &Tape, ctx: &Ctx, p: V3) -> Vec<f64> {
    let mut ks = ctx.p_spans.along();
    ks.retain(|&k| (k as usize) < ctx.params.len());
    let dirs: Vec<usize> = ks.iter().map(|&k| 4 + k as usize).collect();
    let d = dual_along(tape, ctx, p, &dirs);
    let mut out = vec![0.0; 5 + ctx.params.len()];
    out[0] = d[0];
    for (j, &dir) in dirs.iter().enumerate() {
        out[1 + dir] = d[1 + j];
    }
    out
}

/// `dirs`: 0..3 x y z, 3 t, 4 + i param i; distinct.
fn dual_along(tape: &Tape, ctx: &Ctx, p: V3, dirs: &[usize]) -> Vec<f64> {
    let w = dirs.len() + 1;
    let mut col = vec![0usize; 4 + ctx.params.len()];
    for (j, &dir) in dirs.iter().enumerate() {
        col[dir] = 1 + j;
    }
    let (mut s, mut r) = (vec![0.0f64; tape.nslots * w], vec![0.0; w]);
    for (i, ins) in tape.code.iter().enumerate() {
        let o = ins.out as usize * w;
        r.fill(0.0);
        match ins.op {
            Op::Const(v) => r[0] = v,
            Op::Var(v) => {
                let (val, dir) = match v {
                    Var::X => (p[0], 0),
                    Var::Y => (p[1], 1),
                    Var::Z => (p[2], 2),
                    Var::T => (ctx.t, 3),
                    Var::Param(i) => (ctx.params[i as usize], 4 + i as usize),
                };
                r[0] = val;
                if col[dir] != 0 {
                    r[col[dir]] = 1.0;
                }
            }
            Op::Un(op) => {
                let a = &s[ins.a as usize * w..][..w];
                let (v, fa) = dun(op, a[0]);
                r[0] = v;
                for j in 1..w {
                    r[j] = mul0(fa, a[j]);
                }
            }
            Op::Bin(op) => {
                let a = &s[ins.a as usize * w..][..w];
                let b = &s[ins.b as usize * w..][..w];
                let (v, fa, fb) = dbin(op, a[0], b[0]);
                r[0] = v;
                for j in 1..w {
                    r[j] = defined(mul0(fa, a[j]) + mul0(fb, b[j]));
                }
            }
            Op::Select => {
                let c = s[ins.a as usize * w];
                let src = if c < 0.0 { ins.b } else { ins.c } as usize * w;
                r.copy_from_slice(&s[src..src + w]);
            }
            Op::Read => {
                let f = &tape.code[tape.ssa[i].b as usize];
                let (a, b, c) = (&s[f.a as usize * w..][..w], &s[f.b as usize * w..][..w], &s[f.c as usize * w..][..w]);
                let gr = eval_grad(&tape.forms[ins.c as usize], ctx, [a[0], b[0], c[0]]);
                r[0] = s[ins.a as usize * w];
                for j in 1..w {
                    r[j] = chain([gr[1], gr[2], gr[3]], [a[j], b[j], c[j]]);
                }
            }
            Op::Tag(_) | Op::Lipschitz | Op::Deriv(_) | Op::Real => r.copy_from_slice(&s[ins.a as usize * w..][..w]),
            Op::Within(_) => r[0] = s[ins.c as usize * w],
            Op::Frame => {}
            Op::Grid(gi, m) => {
                let (a, b, c) = (&s[ins.a as usize * w..][..w], &s[ins.b as usize * w..][..w], &s[ins.c as usize * w..][..w]);
                let (v, gr) = tape.grids[gi as usize].component_grad([a[0], b[0], c[0]], m);
                r[0] = v;
                for j in 1..w {
                    r[j] = chain(gr, [a[j], b[j], c[j]]);
                }
            }
            Op::CornerReach(fa, fb) => {
                let gv = s[ins.c as usize * w];
                if gv < 0.0 {
                    let f = &tape.code[tape.ssa[i].b as usize];
                    let q = [s[f.a as usize * w], s[f.b as usize * w], s[f.c as usize * w]];
                    r[0] = corner_reach_point(&tape.forms[fa as usize], &tape.forms[fb as usize], ctx, s[ins.a as usize * w], q);
                }
            }
        }
        s[o..o + w].copy_from_slice(&r);
    }
    let o = tape.out_slot() * w;
    s[o..o + w].to_vec()
}
