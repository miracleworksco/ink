//! HC4 contraction of `shape <= 0` over a box, and the sub-expressions the material fields share with the shape.

use crate::eval::Ctx;
use crate::tape::Tape;
use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::interval::{self, I, add_o, mul_o, sub_o};
use ink_core::tape::{self, BOTH, Op};
use ink_core::{V3, eval};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ExprKey {
    Const(u64),
    Var(Var),
    Un(UnOp, u32),
    Bin(BinOp, u32, u32),
    Select(u32, u32, u32),
}

fn expr_id(ins: &tape::Ins, ids: &[Option<u32>], table: &mut HashMap<ExprKey, u32>, next: &mut u32) -> Option<u32> {
    let key = match ins.op {
        Op::Const(v) if !v.is_nan() => ExprKey::Const(if v == 0.0 { 0 } else { v.to_bits() }),
        Op::Var(v) => ExprKey::Var(v),
        Op::Tag(_) | Op::Real | Op::Lipschitz | Op::Deriv(_) | Op::Read => return ids[ins.a as usize],
        Op::Un(op) => ExprKey::Un(op, ids[ins.a as usize]?),
        Op::Bin(op) => {
            let (mut a, mut b) = (ids[ins.a as usize]?, ids[ins.b as usize]?);
            if matches!(op, BinOp::Add | BinOp::Mul | BinOp::Min | BinOp::Max | BinOp::Emax) && a > b {
                std::mem::swap(&mut a, &mut b);
            }
            ExprKey::Bin(op, a, b)
        }
        Op::Select => ExprKey::Select(ids[ins.a as usize]?, ids[ins.b as usize]?, ids[ins.c as usize]?),
        _ => return None,
    };
    Some(*table.entry(key).or_insert_with(|| {
        let id = *next;
        *next += 1;
        id
    }))
}

pub(super) fn shared_with_shape(shape: &Tape, props: &[&Tape]) -> Vec<Vec<(usize, usize)>> {
    if props.is_empty() {
        return Vec::new();
    }
    let mut table: HashMap<ExprKey, u32> = HashMap::new();
    let mut next = 0u32;
    let mut s_ids: Vec<Option<u32>> = Vec::with_capacity(shape.ssa.len());
    let mut shape_of: HashMap<u32, usize> = HashMap::new();
    for (i, ins) in shape.ssa.iter().enumerate() {
        let id = expr_id(ins, &s_ids, &mut table, &mut next);
        s_ids.push(id);
        if let Some(id) = id
            && !matches!(ins.op, Op::Const(_))
        {
            shape_of.entry(id).or_insert(i);
        }
    }
    props
        .iter()
        .map(|prop| {
            let mut p_ids: Vec<Option<u32>> = Vec::with_capacity(prop.ssa.len());
            let mut match_of: Vec<Option<usize>> = Vec::with_capacity(prop.ssa.len());
            for ins in &prop.ssa {
                let id = expr_id(ins, &p_ids, &mut table, &mut next);
                p_ids.push(id);
                match_of.push(id.filter(|_| !matches!(ins.op, Op::Const(_))).and_then(|id| shape_of.get(&id).copied()));
            }
            // Only the shared frontier (read by an unshared op or the output) is clamped,
            // avoiding O(|tape| * |clamps|) work.
            let mut needed = vec![false; prop.ssa.len()];
            if let Some(last) = needed.last_mut() {
                *last = true;
            }
            for (i, ins) in prop.ssa.iter().enumerate() {
                if match_of[i].is_none() {
                    let (args, n) = ins.args();
                    for &a in &args[..n] {
                        needed[a as usize] = true;
                    }
                }
            }
            match_of.into_iter().enumerate().filter_map(|(pi, si)| needed[pi].then_some(si).flatten().map(|si| (si, pi))).collect()
        })
        .collect()
}

#[inline]
fn tighten(slot: &mut interval::I, bound: interval::I) -> bool {
    if slot.lo.is_nan() || slot.hi.is_nan() || bound.lo.is_nan() || bound.hi.is_nan() {
        return true;
    }
    let lo = slot.lo.max(bound.lo);
    let hi = slot.hi.min(bound.hi);
    if lo > hi {
        return false;
    }
    *slot = interval::I { lo, hi };
    true
}

/// 1 ulp each side covers every real whose round-to-nearest lands in `r`, including underflow to
/// 0 and overflow to infinity.
#[inline]
fn widen_ulp(r: interval::I) -> interval::I {
    interval::I::new(r.lo.next_down(), r.hi.next_up())
}

/// HC4 backward propagation of `shape <= 0` over `vals` (indexed by `ssa`): sound under IEEE-754,
/// never excludes a solid point; `false` only when proven all air.
pub(super) fn contract_solid(ssa: &[tape::Ins], vals: &mut [interval::I]) -> bool {
    let Some(last) = vals.last_mut() else { return true };
    if !tighten(last, interval::I::new(f64::NEG_INFINITY, 0.0)) {
        return false;
    }
    let root = |r: interval::I| {
        let m = interval::un(UnOp::Sqrt, interval::I::point(r.hi.next_up())).hi;
        interval::I::new(-m, m)
    };
    let off_zero = |v: interval::I| v.lo > 0.0 || v.hi < 0.0;
    for i in (0..ssa.len()).rev() {
        let r = vals[i];
        if r.lo.is_nan() || r.hi.is_nan() {
            continue;
        }
        let ins = &ssa[i];
        let (a, b) = (ins.a as usize, ins.b as usize);
        let ok = match ins.op {
            Op::Tag(_) | Op::Real | Op::Lipschitz | Op::Deriv(_) | Op::Read => tighten(&mut vals[a], r),
            Op::Un(UnOp::Neg) => tighten(&mut vals[a], interval::I::new(-r.hi, -r.lo)),
            Op::Un(UnOp::Abs) => r.hi >= 0.0 && tighten(&mut vals[a], interval::I::new(-r.hi, r.hi)),
            Op::Un(UnOp::Square) => r.hi >= 0.0 && tighten(&mut vals[a], root(r)),
            Op::Bin(BinOp::Mul) if a == b => r.hi >= 0.0 && tighten(&mut vals[a], root(r)),
            Op::Un(UnOp::Sqrt) => {
                // Ink's sqrt(x) is sqrt(max(x, 0)): every x <= 0 maps to 0.
                let lo = if r.lo > 0.0 {
                    let d = r.lo.next_down();
                    interval::mul_o(interval::I::point(d), interval::I::point(d)).lo
                } else {
                    f64::NEG_INFINITY
                };
                let hi = if r.hi == 0.0 {
                    0.0
                } else {
                    let u = r.hi.next_up();
                    interval::mul_o(interval::I::point(u), interval::I::point(u)).hi
                };
                r.hi >= 0.0 && tighten(&mut vals[a], interval::I::new(lo, hi))
            }
            Op::Bin(BinOp::Min) => {
                let (va, vb) = (vals[a], vals[b]);
                let mut ok = tighten(&mut vals[a], interval::I::new(r.lo, f64::INFINITY)) && tighten(&mut vals[b], interval::I::new(r.lo, f64::INFINITY));
                if ok && va.lo > r.hi {
                    ok = tighten(&mut vals[b], r);
                }
                if ok && vb.lo > r.hi {
                    ok = tighten(&mut vals[a], r);
                }
                ok
            }
            Op::Bin(BinOp::Max) => {
                let (va, vb) = (vals[a], vals[b]);
                let mut ok = tighten(&mut vals[a], interval::I::new(f64::NEG_INFINITY, r.hi)) && tighten(&mut vals[b], interval::I::new(f64::NEG_INFINITY, r.hi));
                if ok && va.hi < r.lo {
                    ok = tighten(&mut vals[b], r);
                }
                if ok && vb.hi < r.lo {
                    ok = tighten(&mut vals[a], r);
                }
                ok
            }
            Op::Bin(BinOp::Emax) => {
                // At r.hi <= 0, emax(x, y) <= r.hi implies x, y <= r.hi exactly; above 0 allow
                // libm::hypot's 4-ulp error.
                let hi = if r.hi <= 0.0 { r.hi } else { (0..4).fold(r.hi, |x, _| x.next_up()) };
                tighten(&mut vals[a], interval::I::new(f64::NEG_INFINITY, hi)) && tighten(&mut vals[b], interval::I::new(f64::NEG_INFINITY, hi))
            }
            Op::Bin(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul)) => {
                let (va, vb) = (vals[a], vals[b]);
                let rw = widen_ulp(r);
                !(va.is_finite() && vb.is_finite())
                    || match op {
                        BinOp::Add => tighten(&mut vals[a], interval::sub_o(rw, vb)) && tighten(&mut vals[b], interval::sub_o(rw, va)),
                        BinOp::Sub => tighten(&mut vals[a], interval::add_o(rw, vb)) && tighten(&mut vals[b], interval::sub_o(va, rw)),
                        _ => (!off_zero(vb) || tighten(&mut vals[a], interval::div_o(rw, vb))) && (!off_zero(va) || tighten(&mut vals[b], interval::div_o(rw, va))),
                    }
            }
            _ => true,
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Enclose a plane as a*x + b*y + c*z + d. Include each instruction's
/// rounding in d so cancellation across different tapes remains sound.
fn planes(tape: &Tape, ranges: &[interval::I]) -> Vec<Option<[interval::I; 4]>> {
    use interval::{I, add_o, mul_o, sub_o};
    let mut forms: Vec<Option<[I; 4]>> = Vec::with_capacity(ranges.len());
    for (ins, &r) in tape.ssa.iter().zip(ranges) {
        let form = || {
            let (a, b) = (ins.a as usize, ins.b as usize);
            let mut p = [I::point(0.0); 4];
            match ins.op {
                Op::Const(v) => p[3] = I::point(v),
                Op::Var(v) => p[v.axis()?] = I::point(1.0),
                Op::Un(UnOp::Neg) => p = forms[a]?.map(|v| -v),
                Op::Bin(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul)) => {
                    let (u, v) = (forms[a]?, forms[b]?);
                    p = match op {
                        BinOp::Add => std::array::from_fn(|j| add_o(u[j], v[j])),
                        BinOp::Sub => std::array::from_fn(|j| sub_o(u[j], v[j])),
                        _ if matches!(tape.ssa[a].op, Op::Const(_)) => v.map(|x| mul_o(u[3], x)),
                        _ if matches!(tape.ssa[b].op, Op::Const(_)) => u.map(|x| mul_o(v[3], x)),
                        _ => return None,
                    };
                    let m = r.lo.abs().max(r.hi.abs());
                    let err = m.next_up() - m;
                    p[3] = add_o(p[3], I::new(-err, err));
                }
                _ => return None,
            }
            p.iter().all(|v| v.is_finite()).then_some(p)
        };
        forms.push(if r.is_finite() { form() } else { None });
    }
    forms
}

/// For a material switch p and a contracted shape plane s, bound
/// p = k*s + (p - k*s). Any finite k works. Cancelling one coordinate
/// leaves a constant (apart from rounding) when the planes are parallel.
pub(super) fn clamp_switches(
    shape: &Tape,
    orig: &[interval::I],
    solid: &[interval::I],
    prop: &Tape,
    values: &[interval::I],
    b: [interval::I; 3],
    clamps: &mut Vec<(usize, interval::I)>,
) {
    use interval::{I, add_o, mul_o, sub_o};
    let mut switches = prop.ssa.iter().filter(|i| matches!(i.op, Op::Select)).map(|i| i.a as usize).filter(|&i| values[i].lo < 0.0 && values[i].hi >= 0.0).peekable();
    if switches.peek().is_none() {
        return;
    }
    let props = planes(prop, values);
    let faces = planes(shape, orig)
        .into_iter()
        .enumerate()
        .filter_map(|(j, face)| {
            let s = face?;
            if !(solid[j].lo > orig[j].lo || solid[j].hi < orig[j].hi) {
                return None;
            }
            let axis = (0..3).max_by(|&a, &b| s[a].mid().abs().total_cmp(&s[b].mid().abs()))?;
            Some((s, solid[j], axis))
        })
        .collect::<Vec<_>>();
    for i in switches {
        let Some(p) = props[i] else { continue };
        for &(s, range, axis) in &faces {
            let scale = p[axis].mid() / s[axis].mid();
            if !scale.is_finite() || scale == 0.0 {
                continue;
            }
            let k = I::point(scale);
            let diff = |a: usize| sub_o(p[a], mul_o(k, s[a]));
            let residual = (0..3).fold(diff(3), |r, a| add_o(r, mul_o(diff(a), b[a])));
            let bound = add_o(mul_o(k, range), residual);
            if bound.is_finite() && (bound.hi < 0.0 || bound.lo > 0.0) {
                clamps.push((i, bound));
                break;
            }
        }
    }
}

/// Cached first-order shape constraints over one box `b`, built lazily only when shared-SSA HC4
/// contraction leaves a material property varying.
pub(super) struct ShapeLinear {
    mid: V3,
    constraints: Vec<usize>,
    grads: Vec<interval::G>,
    mid_vals: Vec<I>,
}

/// Collects SSA nodes `i` of `shape` that must satisfy `f_i(x) <= 0` for every solid point
/// (`shape(x) <= 0`) in `b`, keeping only active boundary constraints (`lo <= 0 < hi`).
fn active_shape_constraints(ssa: &[tape::Ins], vals: &[I]) -> Vec<usize> {
    let Some(root) = ssa.len().checked_sub(1) else { return Vec::new() };
    let mut out = Vec::new();
    let mut stack = vec![root];
    let mut seen = vec![false; ssa.len()];
    while let Some(i) = stack.pop() {
        if std::mem::replace(&mut seen[i], true) || out.len() >= 16 {
            continue;
        }
        let v = vals[i];
        if !(v.lo <= 0.0 && v.hi > 0.0) {
            continue;
        }
        let ins = &ssa[i];
        let (a, b) = (ins.a as usize, ins.b as usize);
        match ins.op {
            Op::Tag(_) | Op::Real | Op::Lipschitz | Op::Deriv(_) | Op::Read => stack.push(a),
            Op::Bin(BinOp::Max | BinOp::Emax) => {
                stack.push(a);
                stack.push(b);
            }
            Op::Bin(BinOp::Min) => {
                if vals[a].lo > 0.0 {
                    stack.push(b);
                } else if vals[b].lo > 0.0 {
                    stack.push(a);
                } else {
                    out.push(i);
                }
            }
            _ => out.push(i),
        }
    }
    out
}

/// Solves non-negative multipliers `lam[m] >= 0` minimizing `|target - sum_m lam[m] * gs[m]|^2`
/// by projected coordinate descent. Any non-negative multipliers yield a sound bound; this only
/// chooses tight ones.
fn fit_nonneg(target: V3, gs: &[V3]) -> Vec<f64> {
    let mut lam = vec![0.0f64; gs.len()];
    let mut rem = target;
    let norms: Vec<f64> = gs.iter().map(|g| g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).collect();
    for _ in 0..3 {
        for (m, (g, &n2)) in gs.iter().zip(&norms).enumerate() {
            if !(n2 > 0.0 && n2.is_finite()) {
                continue;
            }
            let dot = rem[0] * g[0] + rem[1] * g[1] + rem[2] * g[2];
            let next = (lam[m] + dot / n2).max(0.0);
            if !next.is_finite() {
                continue;
            }
            let d = next - lam[m];
            if d != 0.0 {
                for a in 0..3 {
                    rem[a] -= d * g[a];
                }
                lam[m] = next;
            }
        }
    }
    lam
}

/// Proves the sign of `Op::Select` conditions in `prop` over `{x in b : shape(x) <= 0}` using
/// outward-rounded Lagrange-multiplier centred forms:
/// - for any `lam_m >= 0`, `cond(x) <= cond(x) - sum_m lam_m f_m(x)` wherever every `f_m(x) <= 0`;
/// - for any `mu_m >= 0`, `cond(x) >= cond(x) + sum_m mu_m f_m(x)` wherever every `f_m(x) <= 0`.
///
/// Requires `continuous` + `bounded` + finite interval gradients on every used node so the mean
/// value theorem holds rigorously over `b`. Appends proven sign clamps to `clamps` and returns
/// whether any clamp was added.
pub(super) fn lagrange_select_clamps(
    shape: &Tape,
    s_orig: &[I],
    prop: &Tape,
    p_vals: &[I],
    ctx: &Ctx,
    b: [I; 3],
    cache: &mut Option<Option<ShapeLinear>>,
    clamps: &mut Vec<(usize, I)>,
) -> bool {
    if !b.iter().all(|iv| iv.is_finite()) {
        return false;
    }
    let mut conds: Vec<usize> = Vec::new();
    for ins in &prop.ssa {
        if matches!(ins.op, Op::Select) {
            let ci = ins.a as usize;
            let v = p_vals[ci];
            if v.lo < 0.0 && v.hi >= 0.0 && v.is_finite() && !conds.contains(&ci) {
                conds.push(ci);
            }
        }
    }
    if conds.is_empty() {
        return false;
    }
    let sl = cache.get_or_insert_with(|| {
        let raw = active_shape_constraints(&shape.ssa, s_orig);
        if raw.is_empty() {
            return None;
        }
        let mid: V3 = std::array::from_fn(|a| b[a].mid());
        let mut mid_vals = Vec::new();
        eval::eval_interval_clamped(shape, ctx, mid.map(I::point), &[], &mut mid_vals)?;
        let grads = eval::eval_interval_grad_every(shape, ctx, b);
        let every = vec![BOTH; shape.ssa.len()];
        let constraints: Vec<usize> = raw
            .into_iter()
            .filter(|&si| mid_vals[si].is_finite() && grads[si].d.iter().all(|d| d.is_finite()) && shape.continuous(si, &every) && shape.bounded(si, &|j| grads[j].v))
            .collect();
        if constraints.is_empty() {
            return None;
        }
        Some(ShapeLinear { mid, constraints, grads, mid_vals })
    });
    let Some(sl) = sl.as_ref() else {
        return false;
    };
    let mut p_mid = Vec::new();
    if eval::eval_interval_clamped(prop, ctx, sl.mid.map(I::point), &[], &mut p_mid).is_none() {
        return false;
    }
    let p_grads = eval::eval_interval_grad_every(prop, ctx, b);
    let p_every = vec![BOTH; prop.ssa.len()];
    let gs_mid: Vec<V3> = sl.constraints.iter().map(|&si| sl.grads[si].d.map(|d| d.mid())).collect();
    let dx: [I; 3] = std::array::from_fn(|a| sub_o(b[a], I::point(sl.mid[a])));
    let mut added = false;
    for ci in conds {
        if !(p_mid[ci].is_finite() && p_grads[ci].d.iter().all(|d| d.is_finite()) && prop.continuous(ci, &p_every) && prop.bounded(ci, &|j| p_grads[j].v)) {
            continue;
        }
        let gc_mid: V3 = p_grads[ci].d.map(|d| d.mid());
        // Upper bound: cond(x) <= cond(x) - sum_m lam_m f_m(x) < 0 (forces Select FIRST branch).
        let lam = fit_nonneg(gc_mid, &gs_mid);
        if lam.iter().any(|&w| w > 0.0) {
            let mut bound = p_mid[ci];
            let mut g_rem = p_grads[ci].d;
            for (&si, &w) in sl.constraints.iter().zip(&lam) {
                if w > 0.0 && w.is_finite() {
                    let kw = I::point(w);
                    bound = sub_o(bound, mul_o(kw, sl.mid_vals[si]));
                    for a in 0..3 {
                        g_rem[a] = sub_o(g_rem[a], mul_o(kw, sl.grads[si].d[a]));
                    }
                }
            }
            for a in 0..3 {
                bound = add_o(bound, mul_o(g_rem[a], dx[a]));
            }
            if bound.hi < 0.0 && bound.hi.is_finite() {
                clamps.push((ci, I::new(f64::NEG_INFINITY, bound.hi)));
                added = true;
                continue;
            }
        }
        // Lower bound: cond(x) >= cond(x) + sum_m mu_m f_m(x) > 0 (forces Select SECOND branch).
        let mu = fit_nonneg([-gc_mid[0], -gc_mid[1], -gc_mid[2]], &gs_mid);
        if mu.iter().any(|&w| w > 0.0) {
            let mut bound = p_mid[ci];
            let mut g_rem = p_grads[ci].d;
            for (&si, &w) in sl.constraints.iter().zip(&mu) {
                if w > 0.0 && w.is_finite() {
                    let kw = I::point(w);
                    bound = add_o(bound, mul_o(kw, sl.mid_vals[si]));
                    for a in 0..3 {
                        g_rem[a] = add_o(g_rem[a], mul_o(kw, sl.grads[si].d[a]));
                    }
                }
            }
            for a in 0..3 {
                bound = add_o(bound, mul_o(g_rem[a], dx[a]));
            }
            if bound.lo > 0.0 && bound.lo.is_finite() {
                clamps.push((ci, I::new(bound.lo, f64::INFINITY)));
                added = true;
            }
        }
    }
    added
}

#[test]
fn a_switch_at_the_solid_corner_cannot_be_clamped_to_the_air_side() {
    use ink_core::graph::Graph;
    let ctx = Ctx::new(0.0, vec![]);
    let b = [I::new(-1.0, 1.0); 3];
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let (a, c) = (g.constant(0.1), g.constant(0.2));
    let (dx, dy) = (g.sub(x, a), g.sub(y, c));
    let f = g.max(dx, dy);
    let shape = Tape::new(&g, f);
    let mut orig = Vec::new();
    eval::eval_interval_clamped(&shape, &ctx, b, &[], &mut orig).unwrap();
    let mut cache = None;
    // At (0.1, 0.2), the exact sum of the binary inputs is greater than 0.3.
    let sum = g.add(x, y);
    for (level, expect) in [(0.3, false), (0.31, true)] {
        let k = g.constant(level);
        let cond = g.sub(sum, k);
        let root = g.select(cond, a, c);
        let prop = Tape::new(&g, root);
        let mut vals = Vec::new();
        eval::eval_interval_clamped(&prop, &ctx, b, &[], &mut vals).unwrap();
        assert_eq!(lagrange_select_clamps(&shape, &orig, &prop, &vals, &ctx, b, &mut cache, &mut vec![]), expect);
    }
}
