//! A pair's threads read in a frame about their own axis, whatever frame the pair is asked in: a nut on a screw
//! tilted in its assembly, or placed by a turn whose floats are not quite one.
//!
//! A promised field `f` (`lipschitz k f`, k a constant) is a function `phi` of its frame's coordinates
//! `P(x) = M x + t`, and `phi` moves by at most `k` times as far as they do (the promise, of every two points of
//! the frame). Where `P` is within `e` of coordinates `P'` throughout the box, `phi(P')` is within `k e` of `f`
//! there: `phi(P') - k e` is at most `f` and `phi(P') + k e` at least. With `P'` a turn about z and a move along
//! it, of a point `w = Q (x - o)` that an exact rotation `Q` and a move take `x` to, each such `phi(P')` is a field
//! about one axis, which `overlap/screw.rs` bounds in a section. No volume changes under `Q`.

use ink_core::eval::{Ctx, promise_valid};
use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::interval::{I, add_o, div_o, mag, mul_o, mul_up, norm, sub_o, un};
use ink_core::tape::{Ins, Op, Tape};

/// One real `g . x + c` of the point `x`: bounds of its `g` and `c`.
type Affine = ([I; 3], I);

/// Each instruction that is a sum of constants' multiples of x, y and z, as one. A rotation's sine and cosine
/// (`Within`) are spatial constants too, though not fixed floats. Keep their full bounds, including through
/// negation and products, rounding each term outward.
fn affine(tape: &Tape, over: &[I]) -> Vec<Option<Affine>> {
    let zero = I::point(0.0);
    let axis = |k: usize| -> Affine { (std::array::from_fn(|j| I::point((j == k) as u8 as f64)), zero) };
    let mut out: Vec<Option<Affine>> = Vec::with_capacity(tape.ssa.len());
    for (i, ins) in tape.ssa.iter().enumerate() {
        let (a, b) = (ins.a as usize, ins.b as usize);
        let scaled = |factor: Option<Affine>, f: Option<Affine>| {
            let (g, k) = factor?;
            let (v, c) = f?;
            (g == [zero; 3]).then(|| (v.map(|x| mul_o(x, k)), mul_o(c, k)))
        };
        let sum = |x: Option<Affine>, y: Option<Affine>, op: fn(I, I) -> I| x.zip(y).map(|(x, y)| (std::array::from_fn(|k| op(x.0[k], y.0[k])), op(x.1, y.1)));
        let v = if tape.fixed[i] || matches!(ins.op, Op::Within(_)) {
            Some(([zero; 3], over[i]))
        } else {
            match ins.op {
                Op::Var(Var::X) => Some(axis(0)),
                Op::Var(Var::Y) => Some(axis(1)),
                Op::Var(Var::Z) => Some(axis(2)),
                Op::Tag(_) | Op::Real => out[a],
                Op::Un(UnOp::Neg) => out[a].map(|f| (f.0.map(|g| -g), -f.1)),
                Op::Bin(BinOp::Add) => sum(out[a], out[b], add_o),
                Op::Bin(BinOp::Sub) => sum(out[a], out[b], sub_o),
                Op::Bin(BinOp::Mul) => scaled(out[a], out[b]).or_else(|| scaled(out[b], out[a])),
                _ => None,
            }
        };
        out.push(v.filter(|f| f.1.is_finite() && f.0.iter().all(|g| g.is_finite())));
    }
    out
}

fn dot(x: &[I; 3], y: &[I; 3]) -> I {
    (0..3).fold(I::point(0.0), |acc, k| add_o(acc, mul_o(x[k], y[k])))
}

/// The rows of a rotation whose third is along `m[0] x m[1]`: the first two rows of `m` made unit and square to
/// each other in turn (Gram-Schmidt), and their cross product. Each bound holds the exact row, which is of the
/// exact rows of `m`; `None` where a row may be nothing long.
fn rotation(m: &[[I; 3]; 2]) -> Option<[[I; 3]; 3]> {
    let unit = |v: [I; 3]| {
        let n = un(UnOp::Sqrt, dot(&v, &v));
        (n.lo > 0.0 && n.hi.is_finite()).then(|| v.map(|x| div_o(x, n)))
    };
    let q0 = unit(m[0])?;
    let along = dot(&m[1], &q0);
    let q1 = unit(std::array::from_fn(|k| sub_o(m[1][k], mul_o(along, q0[k]))))?;
    let cross = |i: usize, j: usize| sub_o(mul_o(q0[i], q1[j]), mul_o(q0[j], q1[i]));
    Some([q0, q1, [cross(1, 2), cross(2, 0), cross(0, 1)]])
}

/// A part of the tape read about the axis: `lower` is at most the instruction `at` and `upper` at least, wherever
/// the box's points are taken.
pub(in crate::integral) struct Leaf {
    /// The instruction, in the tape asked of.
    pub at: usize,
    /// A promise's field at the coordinates about the axis: what `Turned::classed` is asked of, whether it turns
    /// with a screw. `None` for a height along the axis, which is asked nothing.
    pub about: Option<u32>,
    pub lower: u32,
    pub upper: u32,
}

/// A tape's parts about one axis, on the half-plane a section is taken in. Of a point `w` at a distance `r` from
/// the axis, an angle `t` about it and a height `w2`, with `L` the threads' lead, the bounds read x as `r`, y as
/// `w2` and z as `w2 - L t / (2 pi)`: a field that turns with the thread is the same wherever that last is, and
/// one that is round about the axis reads the height.
pub(in crate::integral) struct Turned {
    /// The tape asked of, then each leaf's bounds.
    pub tape: Tape,
    /// `tape` as it is asked whether a leaf's field is about the axis: each promise's field at its coordinates
    /// about it, reading x, y and z as `w`, once with its height `w`'s z (a thread's) and once with it a value
    /// held still, the time (a round's: one that turns with every screw then is the same at every angle).
    pub classed: Tape,
    /// A promise's leaves come the round one first.
    pub leaves: Vec<Leaf>,
    /// A box holding every `w` the box asked of is taken to.
    pub region: [I; 3],
    /// The rotation's rows and the point taken to the origin: `w = q (x - o)`.
    #[cfg(test)]
    pub frame: ([[I; 3]; 3], [f64; 3]),
}

/// `sub`'s promised fields about the axis of its first that reads an angle (a thread), for the points of `region`;
/// `over` is each instruction's values over it. `None` where there is no such field.
///
/// The axis is where that field's first two coordinates are 0, so the rotation `Q` (`rotation`) has its third row
/// along it, and `w = Q (x - o)` for a point `o` near it (any point serves: what it is off by is in the bounds).
/// Then a leaf's coordinates are `P = N w + n`, with `N = M Q^T` and `n = M o + t` bounded outward, and those
/// about the axis are `P' = (a w0 + b w1, s (a w1 - b w0), s w2 + h)` for floats `a`, `b`, `h` and a sign `s`
/// read off the middle of `N` and `n`: a turn (by a scale) about z, and a move along it. `|P - P'|` over the box
/// is at most `e`, the length of the rows' greatest `|(N - A) w + (n - (0, 0, h))|`, rounded up.
///
/// A leaf is a promise whose constant is a constant over 0, which holds as computed (`promise_valid`), whose
/// frame is three such sums of x, y and z, and whose field reads the point through its frame alone: `phi` is then
/// the field with the frame's coordinates in place of what computes them, and the promise is of every two points
/// (IR.md: the slope in the field's own x, y, z is at most k). Whether a leaf turns with the thread is not asked
/// here: its field about the axis is one of the tape's instructions, which `ink_core::screw` classes.
///
/// A height is a sum `g . x + c` that runs along the axis: in `w` it is `G . w + C` (`G = Q g`, `C = g . o + c`,
/// bounded outward), within `d` of `G2' w2 + C'` for the floats in the middle of `G2` and `C`, where `d` is the
/// greatest `|G0 w0 + G1 w1 + (G2 - G2') w2 + (C - C')|` over the box. It is one where that says more than a
/// constant would: `d` under half of what `G2' w2` spans. An end cap, a seat or a shoulder is cut by one.
pub(super) fn about_axis(sub: &Tape, ctx: &Ctx, over: &[I], region: [I; 3]) -> Option<Turned> {
    let n = sub.ssa.len();
    let forms = affine(sub, over);
    let mut angle = vec![false; n];
    for (i, ins) in sub.ssa.iter().enumerate() {
        let (args, k) = ins.args();
        angle[i] = matches!(ins.op, Op::Bin(BinOp::Atan2)) || args[..k].iter().any(|&a| angle[a as usize]);
    }
    let frame_of = |i: usize| -> Option<[usize; 3]> {
        let ins = sub.ssa[i];
        // Of a promise alone: another instruction's third operand need be no instruction (a read's is its form).
        if !matches!(ins.op, Op::Lipschitz) {
            return None;
        }
        let (k, fr) = (ins.b as usize, sub.ssa[ins.c as usize]);
        let ok = matches!(fr.op, Op::Frame) && sub.fixed[k] && over[k].lo > 0.0 && over[k].hi.is_finite() && promise_valid(sub, ctx, i, [I::ENTIRE; 3]);
        let at = [fr.a as usize, fr.b as usize, fr.c as usize];
        if !ok {
            return None;
        }
        // The replacement must recover the promised function everywhere, including outside
        // this box. A singular frame need not do so: a fixed coordinate can share a slot
        // with an unrelated constant in the function. An affine bijection reaches every
        // input, so agreement on its image establishes agreement everywhere.
        let [a, b, c] = [forms[at[0]]?.0, forms[at[1]]?.0, forms[at[2]]?.0];
        let minor = |j: usize, k: usize| sub_o(mul_o(b[j], c[k]), mul_o(b[k], c[j]));
        let det = dot(&a, &[minor(1, 2), minor(2, 0), minor(0, 1)]);
        (det.is_finite() && !det.contains(0.0)).then_some(at)
    };
    let first = (0..n).find(|&i| angle[i] && frame_of(i).is_some())?;
    let m = frame_of(first)?.map(|j| forms[j].expect("a frame of sums"));
    let q = rotation(&[m[0].0, m[1].0])?;
    // Near the axis: the point this frame takes to its origin, were the frame the rotation.
    let o: [f64; 3] = std::array::from_fn(|k| -(0..3).map(|r| q[r][k].mid() * m[r].1.mid()).sum::<f64>());
    if !o.iter().all(|x| x.is_finite()) {
        return None;
    }
    let from_o: [I; 3] = std::array::from_fn(|k| sub_o(region[k], I::point(o[k])));
    let w: [I; 3] = std::array::from_fn(|j| dot(&q[j], &from_o));
    if !w.iter().all(|x| x.is_finite()) {
        return None;
    }

    let base = n as u32;
    let mut more: Vec<Ins> = Vec::new();
    let push = |more: &mut Vec<Ins>, op: Op, a: u32, b: u32, c: u32| -> u32 {
        let out = base + more.len() as u32;
        more.push(Ins { op, out, a, b, c });
        out
    };
    let var = |more: &mut Vec<Ins>, v: Var| push(more, Op::Var(v), 0, 0, 0);
    let vars = [var(&mut more, Var::X), var(&mut more, Var::Y), var(&mut more, Var::Z)];
    let height = var(&mut more, Var::Y);
    let mut leaves = Vec::new();
    let span = sub_o(I::point(w[2].hi), I::point(w[2].lo)).hi;
    for (i, form) in forms.iter().enumerate() {
        let Some(&(g, c)) = form.as_ref().filter(|_| !sub.fixed[i]) else { continue };
        let along: [I; 3] = std::array::from_fn(|j| dot(&g, &q[j]));
        let moved = add_o(dot(&g, &o.map(I::point)), c);
        let (rise, at) = (along[2].mid(), moved.mid());
        let off = mag(add_o(add_o(mul_o(along[0], w[0]), mul_o(along[1], w[1])), add_o(mul_o(sub_o(along[2], I::point(rise)), w[2]), sub_o(moved, I::point(at)))));
        if !(rise.is_finite() && at.is_finite() && 2.0 * off < rise.abs() * span) {
            continue;
        }
        let mut ideal = height;
        if rise != 1.0 {
            let k = push(&mut more, Op::Const(rise), 0, 0, 0);
            ideal = push(&mut more, Op::Bin(BinOp::Mul), k, ideal, 0);
        }
        if at != 0.0 {
            let k = push(&mut more, Op::Const(at), 0, 0, 0);
            ideal = push(&mut more, Op::Bin(BinOp::Add), ideal, k, 0);
        }
        let k = push(&mut more, Op::Const(off), 0, 0, 0);
        let (lower, upper) = if off == 0.0 { (ideal, ideal) } else { (push(&mut more, Op::Bin(BinOp::Sub), ideal, k, 0), push(&mut more, Op::Bin(BinOp::Add), ideal, k, 0)) };
        leaves.push(Leaf { at: i, about: None, lower, upper });
    }
    let mut map: Vec<u32> = (0..base).collect();
    let mut inside = vec![false; n];
    for i in 0..n {
        let Some(at) = frame_of(i) else { continue };
        let f = at.map(|j| forms[j].expect("a frame of sums"));
        let turn: [[I; 3]; 3] = std::array::from_fn(|r| std::array::from_fn(|j| dot(&f[r].0, &q[j])));
        let moved: [I; 3] = std::array::from_fn(|r| add_o(dot(&f[r].0, &o.map(I::point)), f[r].1));
        let (a, b, h) = (turn[0][0].mid(), turn[0][1].mid(), moved[2].mid());
        let s = if turn[2][2].mid() < 0.0 { -1.0 } else { 1.0 };
        let about = [[a, b, 0.0], [-s * b, s * a, 0.0], [0.0, 0.0, s]];
        let off: [f64; 3] = std::array::from_fn(|r| {
            let row = (0..3).fold(sub_o(moved[r], I::point(if r == 2 { h } else { 0.0 })), |acc, j| add_o(acc, mul_o(sub_o(turn[r][j], I::point(about[r][j])), w[j])));
            mag(row)
        });
        let shift = mul_up(over[sub.ssa[i].b as usize].hi, norm(off));
        if !(shift.is_finite() && a.is_finite() && b.is_finite() && h.is_finite() && (a != 0.0 || b != 0.0)) {
            continue;
        }
        // The coordinates about the axis, a term of nothing left out and a factor of one not written.
        let term = |more: &mut Vec<Ins>, c: f64, v: u32| -> Option<u32> {
            (c != 0.0).then(|| {
                if c == 1.0 {
                    v
                } else {
                    let k = push(more, Op::Const(c), 0, 0, 0);
                    push(more, Op::Bin(BinOp::Mul), k, v, 0)
                }
            })
        };
        let both = |more: &mut Vec<Ins>, x: Option<u32>, y: Option<u32>| match (x, y) {
            (Some(x), Some(y)) => push(more, Op::Bin(BinOp::Add), x, y, 0),
            (x, y) => x.or(y).expect("a or b is not 0"),
        };
        let (tx, ty) = (term(&mut more, about[0][0], vars[0]), term(&mut more, about[0][1], vars[1]));
        let x = both(&mut more, tx, ty);
        let (tx, ty) = (term(&mut more, about[1][0], vars[0]), term(&mut more, about[1][1], vars[1]));
        let y = both(&mut more, tx, ty);
        // The field with these in its frame's place: each instruction between it and its frame, again.
        let value = sub.ssa[i].a as usize;
        let mut stack = vec![value];
        let mut cone: Vec<usize> = Vec::new();
        let mut pure = true;
        while let Some(j) = stack.pop() {
            if at.contains(&j) || std::mem::replace(&mut inside[j], true) {
                continue;
            }
            cone.push(j);
            let ins = sub.ssa[j];
            pure &= !matches!(ins.op, Op::Var(Var::X | Var::Y | Var::Z) | Op::Grid(..) | Op::Read | Op::Deriv(_) | Op::Within(_) | Op::CornerReach(..));
            let (args, k) = ins.args();
            stack.extend(args[..k].iter().map(|&a| a as usize));
        }
        cone.sort_unstable();
        // Round about the axis, its height read as one; then turning with a thread, its height the section's z.
        for up in [height, vars[2]].into_iter().filter(|_| pure) {
            let mut z = if s < 0.0 { push(&mut more, Op::Un(UnOp::Neg), up, 0, 0) } else { up };
            if h != 0.0 {
                let k = push(&mut more, Op::Const(h), 0, 0, 0);
                z = push(&mut more, Op::Bin(BinOp::Add), z, k, 0);
            }
            for (&j, to) in at.iter().zip([x, y, z]) {
                map[j] = to;
            }
            for &j in &cone {
                let ins = sub.ssa[j];
                let (args, k) = ins.args();
                map[j] = if args[..k].iter().any(|&a| map[a as usize] != a) {
                    push(&mut more, ins.op, map[ins.a as usize], if k > 1 { map[ins.b as usize] } else { 0 }, if k > 2 { map[ins.c as usize] } else { 0 })
                } else {
                    j as u32
                };
            }
            let fr = push(&mut more, Op::Frame, x, y, z);
            let about = push(&mut more, Op::Lipschitz, map[value], sub.ssa[i].b, fr);
            let k = push(&mut more, Op::Const(shift), 0, 0, 0);
            let (lower, upper) = if shift == 0.0 { (about, about) } else { (push(&mut more, Op::Bin(BinOp::Sub), about, k, 0), push(&mut more, Op::Bin(BinOp::Add), about, k, 0)) };
            leaves.push(Leaf { at: i, about: Some(about), lower, upper });
        }
        for &j in cone.iter().chain(&at) {
            (map[j], inside[j]) = (j as u32, false);
        }
    }
    // Asked with the height a value held still; read with it y, on the half-plane where the fields' own y is 0.
    let mut classed = more.clone();
    classed[(height - base) as usize].op = Op::Var(Var::T);
    more[(vars[1] - base) as usize].op = Op::Const(0.0);
    Some(Turned {
        tape: sub.appended(&more),
        classed: sub.appended(&classed),
        leaves,
        region: w,
        #[cfg(test)]
        frame: (q, o),
    })
}

#[test]
fn frame_scales_keep_both_bounds_and_must_be_constant_in_space() {
    let mut g = ink_core::graph::Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let k = g.within(0.4, 0.6, 0.5, 1);
    let neg = g.neg(k);
    let (linear, curved) = (g.mul(neg, x), g.mul(x, y));
    let check = |root| {
        let tape = Tape::new(&g, root);
        let over = ink_core::eval::eval_interval_every(&tape, &Ctx::new(0.0, vec![]), [I::point(1.0); 3]);
        affine(&tape, &over).pop().unwrap()
    };
    let (v, _) = check(linear).unwrap();
    assert!(v[0].contains(-0.6) && v[0].contains(-0.4));
    assert!(check(curved).is_none());
}
