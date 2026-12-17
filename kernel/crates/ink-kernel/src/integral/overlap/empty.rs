use super::floor::floor_split_branches;
use super::narrow_on;
use ink_core::eval::{Ctx, eval_interval, eval_interval_cases_none_inside, eval_interval_derivative_cases, eval_interval_every_in, eval_point};
use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::interval::{I, add_o, div_o, mul_up, sub_o, un};
use ink_core::tape::{Op, Tape};
use std::sync::Arc;

/// True only when no SSA instruction in `tape` can evaluate to `NaN` at any point in `b`, and
/// every instruction uses only operations whose interval bounds soundly enclose point evaluation.
/// Under `ink-core`'s value rules (`scalar.rs`, `point.rs`), every arithmetic/transcendental op,
/// `Select`, and value wrapper maps non-NaN inputs to non-NaN outputs (including `±inf`, with
/// `defined` mapping `0/0`, `inf - inf`, `0 * inf`, `sin(inf)`, etc. to `0.0`).
/// Excludes `Grid` and `CornerReach` (nested sub-tapes / shifted-coordinate corner queries).
/// Rules out `NaN`-absorbing `f64::max`/`f64::min` and `defined(x - NaN) == 0.0` edge cases in
/// `strip_satisfied_conjuncts` and `floor_split_branches`.
pub(super) fn no_nan(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> bool {
    if !b.iter().all(|x| x.is_finite()) {
        return false;
    }
    for ins in &tape.ssa {
        let ok = match ins.op {
            Op::Const(v) => !v.is_nan(),
            Op::Var(Var::X | Var::Y | Var::Z) => true,
            Op::Var(Var::T) => !ctx.t.is_nan() && ctx.t_span.is_none_or(|(a, e)| a == e && a == ctx.t),
            Op::Var(Var::Param(p)) => ctx.params.get(p as usize).is_some_and(|&v| !v.is_nan() && ctx.p_spans.get(p).is_none_or(|(a, e)| a == e && a == v)),
            Op::Tag(_) | Op::Lipschitz | Op::Read | Op::Deriv(_) | Op::Real | Op::Within(_) | Op::Frame | Op::Select => true,
            Op::Un(UnOp::Neg | UnOp::Abs | UnOp::Sqrt | UnOp::Square | UnOp::Exp | UnOp::Ln | UnOp::Sin | UnOp::Cos | UnOp::Tan | UnOp::Floor | UnOp::Rad | UnOp::Deg) => true,
            Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Min | BinOp::Max | BinOp::Atan2 | BinOp::Pow | BinOp::Emax) => true,
            Op::Grid(_, _) | Op::CornerReach(_, _) => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Identify spatial axes that only enter `tape` through tiny affine coefficients (`<= 1e-4` of the
/// dominant axis sensitivity, e.g. a rotated 2D extrusion whose extrusion axis carries ~1e-7 CAD
/// rotation matrix noise after its end-caps have been narrowed away). Used solely to guide bisection
/// axis choice when `smear` is `NaN`; never affects soundness.
pub(in crate::integral) fn weak_axes(tape: &Tape) -> [bool; 3] {
    let n = tape.ssa.len();
    let mut sens: Vec<[f64; 3]> = vec![[0.0; 3]; n];
    let mut cval: Vec<Option<f64>> = vec![None; n];
    for (i, ins) in tape.ssa.iter().enumerate() {
        let (a, b, c) = (ins.a as usize, ins.b as usize, ins.c as usize);
        match ins.op {
            Op::Var(Var::X) => sens[i] = [1.0, 0.0, 0.0],
            Op::Var(Var::Y) => sens[i] = [0.0, 1.0, 0.0],
            Op::Var(Var::Z) => sens[i] = [0.0, 0.0, 1.0],
            Op::Const(v) => cval[i] = v.is_finite().then_some(v),
            Op::Tag(_) | Op::Lipschitz | Op::Real | Op::Un(UnOp::Neg) => {
                sens[i] = sens[a];
                cval[i] = cval[a].map(|v| if matches!(ins.op, Op::Un(UnOp::Neg)) { -v } else { v });
            }
            Op::Bin(BinOp::Add | BinOp::Sub) => {
                for k in 0..3 {
                    sens[i][k] = sens[a][k] + sens[b][k];
                }
                if let (Some(va), Some(vb)) = (cval[a], cval[b]) {
                    let v = if matches!(ins.op, Op::Bin(BinOp::Add)) { va + vb } else { va - vb };
                    cval[i] = v.is_finite().then_some(v);
                }
            }
            Op::Bin(BinOp::Mul) => {
                if let (Some(va), Some(vb)) = (cval[a], cval[b]) {
                    let v = va * vb;
                    cval[i] = v.is_finite().then_some(v);
                } else if let Some(va) = cval[a] {
                    for k in 0..3 {
                        sens[i][k] = va.abs() * sens[b][k];
                    }
                } else if let Some(vb) = cval[b] {
                    for k in 0..3 {
                        sens[i][k] = vb.abs() * sens[a][k];
                    }
                } else {
                    for k in 0..3 {
                        sens[i][k] = sens[a][k].max(sens[b][k]);
                    }
                }
            }
            Op::Bin(BinOp::Div) => {
                if let (Some(va), Some(vb)) = (cval[a], cval[b])
                    && vb != 0.0
                {
                    let v = va / vb;
                    cval[i] = v.is_finite().then_some(v);
                } else if let Some(vb) = cval[b]
                    && vb != 0.0
                {
                    let inv = 1.0 / vb.abs();
                    for k in 0..3 {
                        sens[i][k] = sens[a][k] * inv;
                    }
                } else {
                    for k in 0..3 {
                        sens[i][k] = sens[a][k].max(sens[b][k]);
                    }
                }
            }
            Op::Select => {
                for k in 0..3 {
                    sens[i][k] = sens[a][k].max(sens[b][k]).max(sens[c][k]);
                }
            }
            _ => {
                let (args, arity) = ins.args();
                for &arg in &args[..arity] {
                    let s = sens[arg as usize];
                    for k in 0..3 {
                        sens[i][k] = sens[i][k].max(s[k]);
                    }
                }
            }
        }
    }
    let root = sens[n - 1];
    let max_s = root.iter().copied().fold(0.0_f64, f64::max);
    if max_s > 0.0 && max_s.is_finite() { std::array::from_fn(|k| root[k] <= 1e-4 * max_s) } else { [false; 3] }
}

/// If `tape` has a top-level affine (or `|u| - c`) conjunct that is nearly aligned with a single
/// spatial axis `k` (e.g. an extrusion end-cap `|z - mid| - half <= 0` or slightly rounded-rotation
/// `x + 1e-7 y - x1 <= 0`) and crosses 0 strictly inside `b[k]`, return `(k, cut_lo, cut_hi)` such
/// that partitioning `b[k]` into `[lo, cut_lo]`, `[cut_lo, cut_hi]`, `[cut_hi, hi]` isolates the
/// crossing into a slab strictly narrower than `0.25 * (b[k].hi - b[k].lo)` while eliminating the
/// conjunct on the inside piece and pruning the outside piece in one step.
///
/// Because `[lo, cut_lo] U [cut_lo, cut_hi] U [cut_hi, hi]` is an exact disjoint partition of
/// `b[k]`, volume bounds remain unconditionally sound.
pub(in crate::integral) fn axis_plane_cut(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> Option<(usize, f64, f64)> {
    let conjs = flatten_conjuncts(tape, vec![(tape.len() - 1, true)]);
    let mut stack: Vec<usize> = Vec::new();
    let is_affine = |root_idx: usize, stack: &mut Vec<usize>| -> bool {
        stack.clear();
        stack.push(root_idx);
        let mut steps = 0usize;
        while let Some(j) = stack.pop() {
            steps += 1;
            if steps > 48 {
                return false;
            }
            let ins = tape.ssa[j];
            match ins.op {
                Op::Const(_) | Op::Var(_) => {}
                Op::Tag(_) | Op::Real | Op::Lipschitz | Op::Un(UnOp::Neg) => stack.push(ins.a as usize),
                Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div) => {
                    stack.push(ins.a as usize);
                    stack.push(ins.b as usize);
                }
                _ => return false,
            }
        }
        true
    };
    let try_halfspace = |ct: &Tape, offset: f64, negate: bool| -> Option<(usize, f64, f64, f64)> {
        // Represents `(if negate { -ct } else { ct }) + offset <= 0`.
        let g = ink_core::eval::eval_interval_grad(ct, ctx, b);
        let sign = |iv: I| if negate { un(UnOp::Neg, iv) } else { iv };
        let v = add_o(sign(g.v), I::point(offset));
        if !(v.lo < 0.0 && v.hi > 0.0) {
            return None;
        }
        let d = g.d.map(sign);
        if !d.iter().all(|x| x.is_finite()) {
            return None;
        }
        // Pick the dominant axis `k` with strictly nonzero slope.
        let k = (0..3).max_by(|&i, &j| d[i].lo.abs().max(d[i].hi.abs()).total_cmp(&d[j].lo.abs().max(d[j].hi.abs())))?;
        let dk = d[k];
        if dk.lo <= 0.0 && dk.hi >= 0.0 {
            return None;
        }
        let width = b[k].hi - b[k].lo;
        if !(width > 0.0 && width.is_finite()) {
            return None;
        }
        let c = b.map(|x| x.mid());
        let mut fc = add_o(sign(eval_interval(ct, ctx, c.map(I::point), None)), I::point(offset));
        if !fc.is_finite() {
            return None;
        }
        // Fold variation along the two orthogonal axes `j != k` into `fc` as an outward band.
        for j in 0..3 {
            if j == k {
                continue;
            }
            let rj = sub_o(I::point(b[j].hi), I::point(c[j])).hi.max(sub_o(I::point(c[j]), I::point(b[j].lo)).hi);
            let var_j = mul_up(d[j].lo.abs().max(d[j].hi.abs()), rj);
            fc = add_o(fc, I::new(-var_j, var_j));
        }
        let root = sub_o(I::point(c[k]), div_o(fc, dk));
        if !root.is_finite() {
            return None;
        }
        let cut_lo = root.lo.next_down().clamp(b[k].lo, b[k].hi);
        let cut_hi = root.hi.next_up().clamp(cut_lo, b[k].hi);
        if !(cut_hi - cut_lo <= 0.02 * width) {
            return None;
        }
        let mut low_box = b;
        low_box[k] = I::new(b[k].lo, cut_lo);
        let mut high_box = b;
        high_box[k] = I::new(cut_hi, b[k].hi);
        let (in_box, out_box) = if dk.lo > 0.0 { (low_box, high_box) } else { (high_box, low_box) };
        let out_frac = (out_box[k].hi - out_box[k].lo) / width;
        if !(out_frac >= 0.05) {
            return None;
        }
        let eval_hs = |bx: [I; 3]| add_o(sign(eval_interval(ct, ctx, bx, None)), I::point(offset));
        let in_ok = in_box[k].lo == in_box[k].hi || eval_hs(in_box).hi < 0.0;
        let out_ok = eval_hs(out_box).lo >= 0.0;
        (in_ok && out_ok).then_some((k, cut_lo, cut_hi, out_frac))
    };

    let mut best: Option<(usize, f64, f64, f64)> = None;
    let mut consider = |cand: Option<(usize, f64, f64, f64)>| {
        if let Some(c) = cand
            && best.is_none_or(|b| c.3 > b.3)
        {
            best = Some(c);
        }
    };

    for (idx, below) in conjs {
        if is_affine(idx, &mut stack) {
            let ct = tape.cone_terms(&[(idx, below)]);
            consider(try_halfspace(&ct, 0.0, false));
            continue;
        }
        // Unwrap `|u| - c <= 0` (`Sub(Abs(u), const)` or `Add(Abs(u), const)` with `below == true`):
        // equivalent to the conjunction `u - c <= 0` AND `-u - c <= 0`.
        if below {
            let ins = tape.ssa[idx];
            let abs_const = match (ins.op, tape.ssa[ins.a as usize].op, tape.ssa[ins.b as usize].op) {
                (Op::Bin(BinOp::Sub), Op::Un(UnOp::Abs), Op::Const(c)) => Some((tape.ssa[ins.a as usize].a as usize, -c)),
                (Op::Bin(BinOp::Add), Op::Un(UnOp::Abs), Op::Const(c)) => Some((tape.ssa[ins.a as usize].a as usize, c)),
                (Op::Bin(BinOp::Add), Op::Const(c), Op::Un(UnOp::Abs)) => Some((tape.ssa[ins.b as usize].a as usize, c)),
                _ => None,
            };
            if let Some((u, offset)) = abs_const
                && offset < 0.0
                && is_affine(u, &mut stack)
            {
                let ct = tape.cone_terms(&[(u, true)]);
                consider(try_halfspace(&ct, offset, false));
                consider(try_halfspace(&ct, offset, true));
            }
        }
    }
    best.map(|(k, lo, hi, _)| (k, lo, hi))
}

/// Stronger exact emptiness check for a box whose bounds are still open (`lo == 0`) at budget end.
/// Returns true only when `tape(x) >= 0` is proven for every `x` in `b`, so its overlap volume is 0.
pub(in crate::integral) fn proven_empty(tape: &Arc<Tape>, ctx: &Ctx, b: [I; 3]) -> bool {
    if crate::stop::reached() || !(eval_point(tape, ctx, b.map(|x| x.mid())) >= 0.0) {
        return false;
    }
    let Some(sub) = narrow_on(tape, ctx, b) else {
        return true;
    };
    if direct_empty(&sub, ctx, b) {
        return true;
    }
    if sub.ssa.iter().any(|x| matches!(x.op, Op::Un(UnOp::Floor)))
        && let Some(branches) = floor_split_branches(&sub, ctx, b, true)
        && branches.iter().all(|br| direct_empty(br, ctx, b) || branch_non_negative(br, ctx, b, 32))
    {
        return true;
    }
    branch_non_negative(&sub, ctx, b, 64)
}

/// Fast single-tape exact emptiness check (`tape(x) >= 0` everywhere on `b`), without decomposing
/// Boolean unions. Returns true only when `tape(x) >= 0` (and not NaN) is proven for every `x` in `b`.
pub(super) fn direct_empty(sub: &Tape, ctx: &Ctx, b: [I; 3]) -> bool {
    direct(sub, ctx, b) == Direct::Empty
}

/// What the direct provers say of a box: proven empty, proven to hold a point inside (so no bound over the box, and
/// no split of the tape, can ever prove it empty), or neither.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Direct {
    Empty,
    Inside,
    Open,
}

fn direct(sub: &Tape, ctx: &Ctx, b: [I; 3]) -> Direct {
    // A point of `b` proven inside: no bound over `b` is at least 0, so none is tried.
    if inside_at_a_sample(sub, ctx, b) {
        return Direct::Inside;
    }
    let empty = ink_core::sign::air(sub, ctx, b)
        || crate::centred::centred_at_least(&[(sub, 0.0)], ctx, b, 0.0)
        || sub.ssa.iter().any(|x| matches!(x.op, Op::Select | Op::Un(UnOp::Floor)))
            && (eval_interval_derivative_cases(sub, ctx, b).is_some_and(I::none_inside) || eval_interval_cases_none_inside(sub, ctx, b));
    if empty { Direct::Empty } else { Direct::Open }
}

/// Some sample of `b` is below 0, proven by bounds rounded outward at that point: a quarter
/// of the boxes a contact leaves open hold one, where every bound over the box must fail.
fn inside_at_a_sample(sub: &Tape, ctx: &Ctx, b: [I; 3]) -> bool {
    const TRIES: usize = 4;
    let pts = crate::query::box_samples(b, 4);
    let mut v = Vec::new();
    ink_core::eval::eval_points(sub, ctx, &pts, &mut v);
    let mut below: Vec<usize> = (0..pts.len()).filter(|&k| v[k] < 0.0).collect();
    below.sort_by(|&i, &j| v[i].total_cmp(&v[j]));
    below.into_iter().take(TRIES).any(|k| eval_interval(sub, ctx, pts[k].map(I::point), None).all_inside())
}

/// Drop top-level conjuncts strictly negative everywhere on `b`.
/// Requires `no_nan(tape, ctx, b)` so no retained term can evaluate to `NaN`
/// (which `f64::max`/`f64::min` would otherwise absorb into the dropped numeric operand).
/// On non-NaN extended reals `[-inf, +inf]`, `max(f(x), g(x)) < 0 <=> f(x) < 0` (and likewise for
/// `emax`, and dually `-min(a, b) < 0 <=> -b < 0` when `a > 0`), preserving `{x in b : tape(x) < 0}`
/// pointwise at every `x in b` while removing dead end-cap slabs and freeing dead spatial axes.
pub(in crate::integral) fn strip_satisfied_conjuncts(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> Option<Arc<Tape>> {
    let conjs = flatten_conjuncts(tape, vec![(tape.len() - 1, true)]);
    if conjs.len() <= 1 || !no_nan(tape, ctx, b) {
        return None;
    }
    // Every box of a search: its values over a buffer the thread keeps, emptied first.
    thread_local! {
        static OVER: std::cell::Cell<Vec<I>> = const { std::cell::Cell::new(Vec::new()) };
    }
    let mut over = OVER.with(std::cell::Cell::take);
    over.clear();
    eval_interval_every_in(tape, ctx, b, &mut over);
    let mut kept: Vec<(usize, bool)> = Vec::with_capacity(conjs.len());
    for &(idx, below) in &conjs {
        let iv = if below { over[idx] } else { un(UnOp::Neg, over[idx]) };
        if iv.hi < 0.0 && iv.lo.is_finite() {
            continue;
        }
        kept.push((idx, below));
    }
    OVER.with(|o| o.set(over));
    if kept.len() == conjs.len() || kept.is_empty() {
        return None;
    }
    Some(Arc::new(tape.cone_terms(&kept)))
}

/// Flatten conjunctions of `(idx, below)` terms representing `max_i (if below_i { +t_i } else { -t_i }) >= 0`:
/// - `Tag` / `Real` / `Lipschitz` are value-preserving wrappers.
/// - `Neg` flips `below`.
/// - `Max` / `Emax` with `below == true` flatten (since `emax(a, b) >= max(a, b)` and `max(>=0, NaN) >= 0`).
/// - `Min` with `below == false` flattens (since `-min(a, b) = max(-a, -b)`).
fn flatten_conjuncts(tape: &Tape, init: Vec<(usize, bool)>) -> Vec<(usize, bool)> {
    let mut stack = init;
    let mut out: Vec<(usize, bool)> = Vec::new();
    while let Some((i, below)) = stack.pop() {
        let ins = &tape.ssa[i];
        match (ins.op, below) {
            (Op::Tag(_) | Op::Real | Op::Lipschitz, _) => stack.push((ins.a as usize, below)),
            (Op::Un(UnOp::Neg), _) => stack.push((ins.a as usize, !below)),
            (Op::Bin(BinOp::Max | BinOp::Emax), true) | (Op::Bin(BinOp::Min), false) => {
                stack.push((ins.a as usize, below));
                stack.push((ins.b as usize, below));
            }
            _ => {
                if !out.contains(&(i, below)) {
                    out.push((i, below));
                }
            }
        }
    }
    out
}

/// Exact emptiness via Boolean union distribution: for `max(min(a, e), rest...) >= 0`, every point
/// is non-negative iff BOTH `max(a, rest...) >= 0` AND `max(e, rest...) >= 0` (and dually for
/// `-max(a, e)` / `-emax(a, e)`). Isolates each union child's Voronoi `Select`s into its own small
/// `cone_terms` tape so `eval_interval_cases` (which caps at 3 switch conditions) does not bail out
/// on multi-group assemblies.
///
/// Checks single-conjunct emptiness first (`O(|A| + |B|)`) before falling back to cross-conjunct
/// distribution (`O(|A| * |B|)`), which clears separated multi-body unions without blowing the split cap.
pub(super) fn branch_non_negative(tape: &Tape, ctx: &Ctx, b: [I; 3], max_splits: usize) -> bool {
    let root_terms = flatten_conjuncts(tape, vec![(tape.len() - 1, true)]);
    let is_splittable = |&(i, below): &(usize, bool)| matches!((tape.ssa[i].op, below), (Op::Bin(BinOp::Min), true) | (Op::Bin(BinOp::Max | BinOp::Emax), false));
    let check_work = |init: Vec<(usize, bool)>, budget: usize| -> bool {
        let mut work: Vec<Vec<(usize, bool)>> = vec![init];
        let mut steps = 0usize;
        while let Some(terms) = work.pop() {
            if crate::stop::reached() || steps >= budget {
                return false;
            }
            steps += 1;
            let leaf = Arc::new(tape.cone_terms(&terms));
            let Some(nar) = narrow_on(&leaf, ctx, b) else {
                continue;
            };
            match direct(&nar, ctx, b) {
                Direct::Empty => continue,
                // Below 0 at a point, a leaf has a half below 0 there however far it is split: never all proven.
                Direct::Inside => return false,
                Direct::Open => {}
            }
            let Some(pos) = terms.iter().position(is_splittable) else {
                return false;
            };
            let (idx, below) = terms[pos];
            let ins = &tape.ssa[idx];
            let mut left = terms.clone();
            left[pos] = (ins.a as usize, below);
            let mut right = terms;
            right[pos] = (ins.b as usize, below);
            work.push(flatten_conjuncts(tape, right));
            work.push(flatten_conjuncts(tape, left));
        }
        true
    };
    if root_terms.len() > 1 {
        for &term in &root_terms {
            if is_splittable(&term) && check_work(vec![term], max_splits) {
                return true;
            }
        }
    }
    if !root_terms.iter().any(is_splittable) {
        return false;
    }
    check_work(root_terms, max_splits)
}
