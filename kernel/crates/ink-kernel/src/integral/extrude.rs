use super::{N_MOMENTS, Until, about};
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::interval::{I, add_o, bin, div_o, hull, mul_o, sub_o, un};
use ink_core::tape::{Op, Tape};

const MAX_SLABS: usize = 32;

/// Analytic 1D integral scale factors `(I_0/h, I_1/h, I_2/h)` mapping a thin interior slice
/// `w in [a, b]` (thickness `h = b - a`) to its exact slab `[z0, z1]` about `orig_about[axis]`.
#[derive(Clone, Copy, Debug)]
pub(super) struct SlabScale {
    pub axis: usize,
    pub s0: I,
    pub s1: I,
    pub s2: I,
}

impl SlabScale {
    #[inline]
    fn mapping(&self, moments: bool, n: usize, j: usize) -> (usize, I) {
        if !moments || n < N_MOMENTS {
            return (j, self.s0);
        }
        let k = self.axis;
        match j {
            0 => (0, self.s0),
            1..=3 => {
                if j - 1 == k {
                    (0, self.s1)
                } else {
                    (j, self.s0)
                }
            }
            4..=6 => {
                if j - 4 == k {
                    (0, self.s2)
                } else {
                    (j, self.s0)
                }
            }
            7 => match k {
                0 => (2, self.s1),
                1 => (1, self.s1),
                _ => (7, self.s0),
            },
            8 => match k {
                1 => (3, self.s1),
                2 => (2, self.s1),
                _ => (8, self.s0),
            },
            9 => match k {
                2 => (1, self.s1),
                0 => (3, self.s1),
                _ => (9, self.s0),
            },
            _ => (j, self.s0),
        }
    }

    /// Scales a box's `share` (layout `[est[0..n], lo[0..n], hi[0..n]]`) from the thin 2D slice
    /// into its exact 3D contribution (volume and all 10 moments about `orig_about`).
    pub(super) fn scale_share(&self, moments: bool, n: usize, share: &[f64]) -> Vec<f64> {
        let mut out = vec![0.0; 3 * n];
        for j in 0..n {
            let (src, sc) = self.mapping(moments, n, j);
            let w = mul_o(sc, I::new(share[n + src], share[2 * n + src]));
            out[n + j] = w.lo;
            out[2 * n + j] = w.hi;
            out[j] = (sc.mid() * share[src]).clamp(w.lo, w.hi);
        }
        out
    }

    /// Scales an estimate vector `[0..n]` from `surface_and_finer` into 3D units.
    pub(super) fn scale_est(&self, moments: bool, est: &[f64]) -> Vec<f64> {
        let n = est.len();
        let mut out = vec![0.0; n];
        for j in 0..n {
            let (src, sc) = self.mapping(moments, n, j);
            out[j] = sc.mid() * est[src];
        }
        out
    }
}

/// One layer of a piecewise 2D x 1D extrusion partition along `axis`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Slab {
    pub lo: V3,
    pub hi: V3,
    /// `Some(sc)` for a proven-constant-cross-section thin slice; `None` for an unscaled 3D sliver.
    pub scale: Option<SlabScale>,
}

/// Exact piecewise 2D x 1D extrusion factorization of a shape along one coordinate axis:
///   [lo_k, hi_k] is partitioned into disjoint slabs (each either a proven constant-cross-section
///   layer integrated on a thin interior slice `[a_m, b_m]` and scaled analytically, or a tiny
///   interval-breakpoint sliver integrated directly in 3D).
#[derive(Clone, Debug)]
pub(super) struct ExtrudePlan {
    pub axis: usize,
    pub orig_about: V3,
    pub slabs: Vec<Slab>,
}

#[inline]
fn neg_i(a: I) -> I {
    I::new(-a.hi, -a.lo)
}

#[derive(Clone, Copy)]
enum LeafEnds {
    None,
    One(I),
    Two(I, I),
}

#[inline]
fn lin_end(a: I, b: I) -> Option<I> {
    if !a.is_finite() || !b.is_finite() || !(a.lo > 0.0 || a.hi < 0.0) {
        return None;
    }
    let z = div_o(neg_i(b), a);
    z.is_finite().then_some(z)
}

#[inline]
fn abs_sub_ends(a: I, b: I, r: I) -> Option<(I, I)> {
    if !a.is_finite() || !b.is_finite() || !r.is_finite() || r.lo <= 0.0 {
        return None;
    }
    let (ap, bp) = if a.lo > 0.0 {
        (a, b)
    } else if a.hi < 0.0 {
        (neg_i(a), neg_i(b))
    } else {
        return None;
    };
    let z0 = div_o(sub_o(neg_i(r), bp), ap);
    let z1 = div_o(sub_o(r, bp), ap);
    (z0.is_finite() && z1.is_finite()).then_some((z0, z1))
}

#[inline]
fn sq_sub_ends(a: I, b: I, r: I) -> Option<(I, I)> {
    if !a.is_finite() || !b.is_finite() || !r.is_finite() || r.lo <= 0.0 {
        return None;
    }
    let sr = un(UnOp::Sqrt, r);
    if !sr.is_finite() || sr.lo <= 0.0 {
        return None;
    }
    let (ap, bp) = if a.lo > 0.0 {
        (a, b)
    } else if a.hi < 0.0 {
        (neg_i(a), neg_i(b))
    } else {
        return None;
    };
    let z0 = div_o(sub_o(neg_i(sr), bp), ap);
    let z1 = div_o(sub_o(sr, bp), ap);
    (z0.is_finite() && z1.is_finite()).then_some((z0, z1))
}

/// Returns the sorted, non-overlapping merged breakpoint intervals inside `[lo_k, hi_k]`
/// if `shape` has piecewise-constant sign along `axis` on every open interval between them.
fn classify_axis_piecewise(shape: &Tape, axis: usize, dep: &[u8], cval: &[Option<I>], lo_k: f64, hi_k: f64) -> Option<Vec<I>> {
    let n = shape.len();
    let bit = 1u8 << axis;
    let mut lin: Vec<Option<(I, I)>> = vec![None; n];
    let mut abs_lin: Vec<Option<(I, I)>> = vec![None; n];
    let mut sq_lin: Vec<Option<(I, I)>> = vec![None; n];
    let mut is_pcs = vec![false; n];
    let mut leaf = vec![LeafEnds::None; n];

    for (i, ins) in shape.ssa.iter().enumerate() {
        let d = dep[i];
        if (d & 8) != 0 {
            continue;
        }
        if (d & bit) == 0 {
            is_pcs[i] = true;
            if let Some(c) = cval[i] {
                lin[i] = Some((I::point(0.0), c));
            }
            continue;
        }
        match ins.op {
            Op::Var(v) if v.axis() == Some(axis) => {
                lin[i] = Some((I::point(1.0), I::point(0.0)));
                is_pcs[i] = true;
                leaf[i] = LeafEnds::One(I::point(0.0));
            }
            Op::Tag(_) | Op::Real | Op::Lipschitz | Op::Read | Op::Deriv(_) => {
                let a = ins.a as usize;
                lin[i] = lin[a];
                abs_lin[i] = abs_lin[a];
                sq_lin[i] = sq_lin[a];
                is_pcs[i] = is_pcs[a];
            }
            Op::Un(op) => {
                let a = ins.a as usize;
                match op {
                    UnOp::Neg => {
                        if let Some((sa, sb)) = lin[a] {
                            let (na, nb) = (neg_i(sa), neg_i(sb));
                            lin[i] = Some((na, nb));
                            if let Some(z) = lin_end(na, nb) {
                                is_pcs[i] = true;
                                leaf[i] = LeafEnds::One(z);
                            }
                        } else {
                            is_pcs[i] = is_pcs[a];
                        }
                    }
                    UnOp::Abs => {
                        if let Some((sa, sb)) = lin[a] {
                            abs_lin[i] = Some((sa, sb));
                        }
                    }
                    UnOp::Square => {
                        if let Some((sa, sb)) = lin[a].or(abs_lin[a]) {
                            sq_lin[i] = Some((sa, sb));
                        }
                    }
                    _ => {}
                }
            }
            Op::Bin(op) => {
                let (ia, ib) = (ins.a as usize, ins.b as usize);
                match op {
                    BinOp::Add => {
                        if let (Some((a1, b1)), Some((a2, b2))) = (lin[ia], lin[ib]) {
                            let (sa, sb) = (add_o(a1, a2), add_o(b1, b2));
                            lin[i] = Some((sa, sb));
                            if let Some(z) = lin_end(sa, sb) {
                                is_pcs[i] = true;
                                leaf[i] = LeafEnds::One(z);
                            }
                        } else if let (Some((sa, sb)), Some(c)) = (abs_lin[ia], cval[ib]) {
                            if let Some((z0, z1)) = abs_sub_ends(sa, sb, neg_i(c)) {
                                is_pcs[i] = true;
                                leaf[i] = LeafEnds::Two(z0, z1);
                            }
                        } else if let (Some(c), Some((sa, sb))) = (cval[ia], abs_lin[ib]) {
                            if let Some((z0, z1)) = abs_sub_ends(sa, sb, neg_i(c)) {
                                is_pcs[i] = true;
                                leaf[i] = LeafEnds::Two(z0, z1);
                            }
                        } else if let (Some((sa, sb)), Some(c)) = (sq_lin[ia], cval[ib]) {
                            if let Some((z0, z1)) = sq_sub_ends(sa, sb, neg_i(c)) {
                                is_pcs[i] = true;
                                leaf[i] = LeafEnds::Two(z0, z1);
                            }
                        } else if let (Some(c), Some((sa, sb))) = (cval[ia], sq_lin[ib])
                            && let Some((z0, z1)) = sq_sub_ends(sa, sb, neg_i(c))
                        {
                            is_pcs[i] = true;
                            leaf[i] = LeafEnds::Two(z0, z1);
                        }
                    }
                    BinOp::Sub => {
                        if let (Some((a1, b1)), Some((a2, b2))) = (lin[ia], lin[ib]) {
                            let (sa, sb) = (sub_o(a1, a2), sub_o(b1, b2));
                            lin[i] = Some((sa, sb));
                            if let Some(z) = lin_end(sa, sb) {
                                is_pcs[i] = true;
                                leaf[i] = LeafEnds::One(z);
                            }
                        } else if let (Some((sa, sb)), Some(r)) = (abs_lin[ia], cval[ib]) {
                            if let Some((z0, z1)) = abs_sub_ends(sa, sb, r) {
                                is_pcs[i] = true;
                                leaf[i] = LeafEnds::Two(z0, z1);
                            }
                        } else if let (Some(r), Some((sa, sb))) = (cval[ia], abs_lin[ib]) {
                            if let Some((z0, z1)) = abs_sub_ends(sa, sb, r) {
                                is_pcs[i] = true;
                                leaf[i] = LeafEnds::Two(z0, z1);
                            }
                        } else if let (Some((sa, sb)), Some(r)) = (sq_lin[ia], cval[ib]) {
                            if let Some((z0, z1)) = sq_sub_ends(sa, sb, r) {
                                is_pcs[i] = true;
                                leaf[i] = LeafEnds::Two(z0, z1);
                            }
                        } else if let (Some(r), Some((sa, sb))) = (cval[ia], sq_lin[ib])
                            && let Some((z0, z1)) = sq_sub_ends(sa, sb, r)
                        {
                            is_pcs[i] = true;
                            leaf[i] = LeafEnds::Two(z0, z1);
                        }
                    }
                    BinOp::Mul => {
                        let scaled = match (cval[ia], cval[ib]) {
                            (Some(c), None) if c.is_finite() => Some((c, ib)),
                            (None, Some(c)) if c.is_finite() => Some((c, ia)),
                            _ => None,
                        };
                        if let Some((c, v)) = scaled {
                            if let Some((sa, sb)) = lin[v] {
                                let (na, nb) = (mul_o(c, sa), mul_o(c, sb));
                                lin[i] = Some((na, nb));
                                if let Some(z) = lin_end(na, nb) {
                                    is_pcs[i] = true;
                                    leaf[i] = LeafEnds::One(z);
                                }
                            } else if let Some((sa, sb)) = abs_lin[v] {
                                if c.lo > 0.0 {
                                    abs_lin[i] = Some((mul_o(c, sa), mul_o(c, sb)));
                                }
                            } else if c.lo > 0.0 || c.hi < 0.0 {
                                is_pcs[i] = is_pcs[v];
                            }
                        }
                    }
                    BinOp::Div => {
                        if let Some(c) = cval[ib]
                            && c.is_finite()
                            && (c.lo > 0.0 || c.hi < 0.0)
                        {
                            if let Some((sa, sb)) = lin[ia] {
                                let (na, nb) = (div_o(sa, c), div_o(sb, c));
                                lin[i] = Some((na, nb));
                                if let Some(z) = lin_end(na, nb) {
                                    is_pcs[i] = true;
                                    leaf[i] = LeafEnds::One(z);
                                }
                            } else if let Some((sa, sb)) = abs_lin[ia] {
                                if c.lo > 0.0 {
                                    abs_lin[i] = Some((div_o(sa, c), div_o(sb, c)));
                                }
                            } else {
                                is_pcs[i] = is_pcs[ia];
                            }
                        }
                    }
                    BinOp::Max | BinOp::Emax | BinOp::Min => {
                        is_pcs[i] = is_pcs[ia] && is_pcs[ib];
                    }
                    _ => {}
                }
            }
            Op::Select => {
                let (ic, ia, ib) = (ins.a as usize, ins.b as usize, ins.c as usize);
                if let Some(cv) = cval[ic] {
                    let chosen = if cv.hi < 0.0 {
                        Some(ia)
                    } else if cv.lo >= 0.0 {
                        Some(ib)
                    } else {
                        None
                    };
                    if let Some(u) = chosen {
                        lin[i] = lin[u];
                        abs_lin[i] = abs_lin[u];
                        sq_lin[i] = sq_lin[u];
                        is_pcs[i] = is_pcs[u];
                    }
                } else {
                    is_pcs[i] = is_pcs[ic] && is_pcs[ia] && is_pcs[ib];
                }
            }
            _ => {}
        }
    }

    if !is_pcs[n - 1] {
        return None;
    }

    // Collect breakpoints reachable from root.
    let mut visited = vec![false; n];
    let mut stack = vec![n - 1];
    let mut raw: Vec<I> = Vec::new();
    let push_bp = |raw: &mut Vec<I>, z: I| {
        if z.hi > lo_k && z.lo < hi_k {
            raw.push(I::new(z.lo.max(lo_k), z.hi.min(hi_k)));
        }
    };
    while let Some(i) = stack.pop() {
        if visited[i] || (dep[i] & bit) == 0 {
            continue;
        }
        visited[i] = true;
        match leaf[i] {
            LeafEnds::One(z) => {
                push_bp(&mut raw, z);
                continue;
            }
            LeafEnds::Two(z0, z1) => {
                push_bp(&mut raw, z0);
                push_bp(&mut raw, z1);
                continue;
            }
            LeafEnds::None => {}
        }
        let ins = shape.ssa[i];
        match ins.op {
            Op::Tag(_) | Op::Real | Op::Lipschitz | Op::Read | Op::Deriv(_) | Op::Un(UnOp::Neg) => stack.push(ins.a as usize),
            Op::Bin(BinOp::Max | BinOp::Emax | BinOp::Min) => {
                stack.push(ins.a as usize);
                stack.push(ins.b as usize);
            }
            Op::Bin(BinOp::Mul) => {
                let (ia, ib) = (ins.a as usize, ins.b as usize);
                if cval[ia].is_some() {
                    stack.push(ib);
                } else {
                    stack.push(ia);
                }
            }
            Op::Bin(BinOp::Div) => stack.push(ins.a as usize),
            Op::Select => {
                let (ic, ia, ib) = (ins.a as usize, ins.b as usize, ins.c as usize);
                if let Some(cv) = cval[ic] {
                    if cv.hi < 0.0 {
                        stack.push(ia);
                    } else {
                        stack.push(ib);
                    }
                } else {
                    stack.push(ic);
                    stack.push(ia);
                    stack.push(ib);
                }
            }
            _ => return None,
        }
    }

    raw.push(I::point(lo_k));
    raw.push(I::point(hi_k));
    raw.sort_unstable_by(|a, b| a.lo.total_cmp(&b.lo));
    let mut merged: Vec<I> = Vec::with_capacity(raw.len());
    for iv in raw {
        if let Some(last) = merged.last_mut()
            && iv.lo <= last.hi
        {
            *last = hull(*last, iv);
        } else {
            merged.push(iv);
        }
    }
    if merged.len() > MAX_SLABS {
        return None;
    }
    Some(merged)
}

fn build_plan(axis: usize, merged: &[I], lo: V3, hi: V3) -> Option<ExtrudePlan> {
    let other_min = (0..3).filter(|&a| a != axis).map(|a| hi[a] - lo[a]).fold(f64::INFINITY, f64::min);
    if !(other_min > 0.0 && other_min.is_finite()) {
        return None;
    }
    let orig_about = about(lo, hi);
    let ck = I::point(orig_about[axis]);
    let mut slabs: Vec<Slab> = Vec::with_capacity(merged.len() * 2);
    let mut any_extruded = false;

    for (idx, &iv) in merged.iter().enumerate() {
        // Non-point breakpoint interval -> tiny 3D sliver box (sound for any transition inside [iv.lo, iv.hi]).
        if iv.lo < iv.hi {
            let mut slo = lo;
            let mut shi = hi;
            slo[axis] = iv.lo;
            shi[axis] = iv.hi;
            slabs.push(Slab { lo: slo, hi: shi, scale: None });
        }
        // Open constant-cross-section layer between merged[idx].hi and merged[idx + 1].lo.
        let Some(&next) = merged.get(idx + 1) else {
            break;
        };
        let (z0, z1) = (iv.hi, next.lo);
        if !(z0 < z1) {
            continue;
        }
        let span = z1 - z0;
        if !(span > 0.0 && span.is_finite()) {
            return None;
        }
        let mid = 0.5 * z0 + 0.5 * z1;
        let target = (span * 1e-3).min(other_min * 1e-3).max(span * 1e-9);
        let sub_h = 2.0_f64.powi(target.log2().floor() as i32).min(0.25 * span);
        let a = mid - 0.5 * sub_h;
        let b = mid + 0.5 * sub_h;
        if !(a > z0 && b < z1 && b > a && (b - a).is_finite()) {
            // Layer too thin to place a strictly interior thin slice -> keep as normal 3D slab.
            let mut slo = lo;
            let mut shi = hi;
            slo[axis] = z0;
            shi[axis] = z1;
            slabs.push(Slab { lo: slo, hi: shi, scale: None });
            continue;
        }
        let h = sub_o(I::point(b), I::point(a));
        if !(h.lo > 0.0 && h.is_finite()) {
            return None;
        }
        let (z0_i, z1_i) = (I::point(z0), I::point(z1));
        let u0 = sub_o(z0_i, ck);
        let u1 = sub_o(z1_i, ck);
        let i0 = sub_o(z1_i, z0_i);
        let i0 = I::new(i0.lo.max(0.0), i0.hi);
        let sum_u = add_o(u0, u1);
        let i1 = mul_o(mul_o(I::point(0.5), i0), sum_u);
        let i2 = div_o(mul_o(i0, add_o(mul_o(I::point(0.25), un(UnOp::Square, i0)), mul_o(I::point(0.75), un(UnOp::Square, sum_u)))), I::point(3.0));
        let i2 = I::new(i2.lo.max(0.0), i2.hi);
        let s0 = div_o(i0, h);
        let s1 = div_o(i1, h);
        let s2 = div_o(i2, h);
        if !(s0.is_finite() && s1.is_finite() && s2.is_finite() && s0.lo > 0.0 && s2.lo >= 0.0) {
            return None;
        }
        let mut slo = lo;
        let mut shi = hi;
        slo[axis] = a;
        shi[axis] = b;
        slabs.push(Slab { lo: slo, hi: shi, scale: Some(SlabScale { axis, s0, s1, s2 }) });
        any_extruded = true;
    }

    if !any_extruded || slabs.len() > MAX_SLABS * 2 || slabs.len() >= u8::MAX as usize {
        return None;
    }
    Some(ExtrudePlan { axis, orig_about, slabs })
}

impl ExtrudePlan {
    pub(super) fn detect(shape: &Tape, gs: &[Option<&Tape>], ctx: &Ctx, lo: V3, hi: V3, until: Until) -> Option<Self> {
        if crate::stop::reached() || !gs.iter().all(Option::is_none) || !matches!(until, Until::Accuracy(a) | Until::Moments(a) if a >= 1e-6) {
            return None;
        }
        let n = shape.len();
        if n == 0 {
            return None;
        }
        let mut dep = vec![0u8; n];
        let mut cval: Vec<Option<I>> = vec![None; n];
        for (i, ins) in shape.ssa.iter().enumerate() {
            match ins.op {
                Op::Const(v) => {
                    if v.is_finite() {
                        cval[i] = Some(I::point(v));
                    } else {
                        dep[i] = 8;
                    }
                }
                Op::Var(Var::X) => dep[i] = 1,
                Op::Var(Var::Y) => dep[i] = 2,
                Op::Var(Var::Z) => dep[i] = 4,
                Op::Var(Var::T) => {
                    if ctx.t.is_finite() {
                        cval[i] = Some(I::point(ctx.t));
                    } else {
                        dep[i] = 8;
                    }
                }
                Op::Var(Var::Param(p)) => {
                    if let Some(&v) = ctx.params.get(p as usize)
                        && v.is_finite()
                    {
                        cval[i] = Some(I::point(v));
                    } else {
                        dep[i] = 8;
                    }
                }
                Op::Tag(_) | Op::Real | Op::Lipschitz | Op::Read | Op::Deriv(_) => {
                    let a = ins.a as usize;
                    dep[i] = dep[a];
                    cval[i] = cval[a];
                }
                Op::Un(op) => {
                    let a = ins.a as usize;
                    dep[i] = dep[a];
                    if dep[i] == 0
                        && let Some(va) = cval[a]
                    {
                        let r = un(op, va);
                        if r.is_finite() {
                            cval[i] = Some(r);
                        }
                    }
                }
                Op::Bin(op) => {
                    let (ia, ib) = (ins.a as usize, ins.b as usize);
                    dep[i] = dep[ia] | dep[ib];
                    if dep[i] == 0
                        && let (Some(va), Some(vb)) = (cval[ia], cval[ib])
                    {
                        let (r, _) = bin(op, va, vb);
                        if r.is_finite() {
                            cval[i] = Some(r);
                        }
                    }
                }
                Op::Select => {
                    let (ic, ia, ib) = (ins.a as usize, ins.b as usize, ins.c as usize);
                    if let Some(vc) = cval[ic] {
                        if vc.hi < 0.0 {
                            dep[i] = dep[ia];
                            cval[i] = cval[ia];
                        } else if vc.lo >= 0.0 {
                            dep[i] = dep[ib];
                            cval[i] = cval[ib];
                        } else {
                            dep[i] = dep[ia] | dep[ib];
                        }
                    } else {
                        dep[i] = dep[ic] | dep[ia] | dep[ib];
                    }
                }
                Op::Grid(..) => {
                    let (ia, ib, ic) = (ins.a as usize, ins.b as usize, ins.c as usize);
                    dep[i] = dep[ia] | dep[ib] | dep[ic];
                }
                Op::Frame => {
                    dep[i] = dep[ins.a as usize] | dep[ins.b as usize] | dep[ins.c as usize];
                }
                Op::CornerReach(fa, fb) => {
                    let frame = shape.ssa[ins.b as usize];
                    let form_axes = |f: &Tape| -> u8 {
                        let mut m = 0u8;
                        for fi in &f.ssa {
                            match fi.op {
                                Op::Var(Var::X) => m |= 1,
                                Op::Var(Var::Y) => m |= 2,
                                Op::Var(Var::Z) => m |= 4,
                                Op::Within(_) | Op::CornerReach(..) => m |= 8,
                                _ => {}
                            }
                        }
                        m
                    };
                    let used = form_axes(&shape.forms[fa as usize]) | form_axes(&shape.forms[fb as usize]);
                    let mut d = dep[ins.a as usize] | dep[ins.c as usize] | (used & 8);
                    if (used & 1) != 0 {
                        d |= dep[frame.a as usize];
                    }
                    if (used & 2) != 0 {
                        d |= dep[frame.b as usize];
                    }
                    if (used & 4) != 0 {
                        d |= dep[frame.c as usize];
                    }
                    dep[i] = d;
                }
                Op::Within(_) => {
                    dep[i] = 8;
                }
            }
        }
        let root_dep = dep[n - 1];
        if (root_dep & 8) != 0 || (root_dep & 7).count_ones() <= 1 {
            return None;
        }

        let mut best: Option<(ExtrudePlan, usize, f64)> = None;
        for k in [2usize, 1, 0] {
            let Some(merged) = classify_axis_piecewise(shape, k, &dep, &cval, lo[k], hi[k]) else {
                continue;
            };
            let Some(plan) = build_plan(k, &merged, lo, hi) else {
                continue;
            };
            let n_slabs = plan.slabs.len();
            let extent = hi[k] - lo[k];
            let better = match &best {
                None => true,
                Some((_, best_n, best_ext)) => n_slabs < *best_n || (n_slabs == *best_n && extent > *best_ext),
            };
            if better {
                best = Some((plan, n_slabs, extent));
            }
        }
        best.map(|(p, _, _)| p)
    }
}
