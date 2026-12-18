use super::emit::angle_scale;
use super::{Node, bin, bin_op, un_op};
use ink_core::{
    eval::Ctx,
    graph::{BinOp, UnOp, Var},
    interval::{self, I},
    tape::{BOTH, FIRST, Op, SECOND, Tape},
};
use std::borrow::Cow;

const F32_UNDERFLOW: f64 = f32::MIN_POSITIVE as f64;
const F32_OVERFLOW: f64 = f32::MAX as f64;
/// WGSL specifies `atan2(y, x)` accuracy only for `|y|, |x| <= 2^126`.
const WGSL_ATAN2_MAX: f64 = 8.507_059_173_023_462e37;
const UNKNOWN_BOUND: crate::repeat::Bound = (I::ENTIRE, f64::INFINITY);

pub(super) fn const_bound(v: f64) -> crate::repeat::Bound {
    if !v.is_finite() || v.abs() > F32_OVERFLOW {
        return UNKNOWN_BOUND;
    }
    let err = (v - (v as f32 as f64)).abs();
    // Subnormal f32 literals may flush to zero on GPU hardware.
    let ftz = if v != 0.0 && v.abs() < F32_UNDERFLOW { v.abs() } else { 0.0 };
    (I::point(v), err.max(ftz))
}

pub(super) fn coord_interval(lo: f64, hi: f64) -> Option<I> {
    let mut lo = lo.min(lo as f32 as f64);
    let mut hi = hi.max(hi as f32 as f64);
    // Include 0.0 whenever the interval contains subnormal f32 values that may flush to zero.
    if lo > 0.0 && lo < F32_UNDERFLOW {
        lo = 0.0;
    }
    if hi < 0.0 && hi > -F32_UNDERFLOW {
        hi = 0.0;
    }
    if lo.is_finite() && hi.is_finite() && lo <= hi && lo.abs().max(hi.abs()) < F32_OVERFLOW { Some(I::new(lo, hi)) } else { None }
}

fn time_bound(t_iv: I) -> crate::repeat::Bound {
    if t_iv.is_finite() {
        let m = t_iv.lo.abs().max(t_iv.hi.abs());
        if m < F32_OVERFLOW {
            return (t_iv, crate::repeat::ROUND * m + F32_UNDERFLOW);
        }
    }
    UNKNOWN_BOUND
}

pub(super) fn bound_arith(op: u8, a: crate::repeat::Bound, b: crate::repeat::Bound) -> crate::repeat::Bound {
    if !(a.0.is_finite() && a.1.is_finite()) {
        return UNKNOWN_BOUND;
    }
    if op >= 15 && !(b.0.is_finite() && b.1.is_finite()) {
        return UNKNOWN_BOUND;
    }
    if op == 21 {
        let ma = a.0.lo.abs().max(a.0.hi.abs()) + a.1;
        let mb = b.0.lo.abs().max(b.0.hi.abs()) + b.1;
        if !(ma <= WGSL_ATAN2_MAX && mb <= WGSL_ATAN2_MAX) {
            return UNKNOWN_BOUND;
        }
    }
    crate::repeat::bound(op, a, b)
}

fn select_is_second(vc: I, ec: f64) -> bool {
    vc.is_finite() && ec.is_finite() && (vc.lo - ec > 0.0 || (vc.lo >= 0.0 && ec == 0.0))
}

fn select_is_first(vc: I, ec: f64) -> bool {
    vc.is_finite() && ec.is_finite() && vc.hi + ec < 0.0
}

pub(super) struct CodeBounds {
    coords: [crate::repeat::Bound; 3],
    t_bound: crate::repeat::Bound,
    vals: Vec<crate::repeat::Bound>,
}

impl CodeBounds {
    pub(super) fn new(lo: [f64; 3], hi: [f64; 3], ctx: &Ctx) -> Self {
        let t_iv = ctx.t_span.map_or(I::point(ctx.t), |(a, b)| I::new(a, b));
        let coords = std::array::from_fn(|k| coord_interval(lo[k], hi[k]).map_or(UNKNOWN_BOUND, |iv| (iv, 0.0)));
        Self { coords, t_bound: time_bound(t_iv), vals: Vec::new() }
    }

    fn sync(&mut self, code: &[Node]) {
        while self.vals.len() < code.len() {
            let n = code[self.vals.len()];
            let b = match n.op {
                0 => const_bound(n.v),
                1..=3 => self.coords[n.op as usize - 1],
                4 => self.t_bound,
                5..=18 | 21..=23 => {
                    let a = self.vals[n.a];
                    let b = if n.op >= 15 { self.vals[n.b] } else { (I::point(0.0), 0.0) };
                    bound_arith(n.op, a, b)
                }
                19 | 20 => {
                    let (va, ea) = self.vals[n.a];
                    let (vb, eb) = self.vals[n.b];
                    if va.is_finite() && vb.is_finite() && ea.is_finite() && eb.is_finite() { (interval::bin(bin(n.op), va, vb).0, ea.max(eb)) } else { UNKNOWN_BOUND }
                }
                24 => {
                    let (vc, ec) = self.vals[n.a];
                    let (va, ea) = self.vals[n.b];
                    let (vb, eb) = self.vals[n.c];
                    if select_is_first(vc, ec) {
                        (va, ea)
                    } else if select_is_second(vc, ec) {
                        (vb, eb)
                    } else if va.is_finite() && vb.is_finite() && ea.is_finite() && eb.is_finite() {
                        (interval::hull(va, vb), ea.max(eb))
                    } else {
                        UNKNOWN_BOUND
                    }
                }
                _ => UNKNOWN_BOUND,
            };
            self.vals.push(b);
        }
    }

    pub(super) fn box_of(&mut self, code: &[Node], q: [usize; 3]) -> Option<[I; 3]> {
        self.sync(code);
        let mut out = [I::ENTIRE; 3];
        for k in 0..3 {
            let (iv, e) = self.vals[q[k]];
            if !iv.is_finite() || !e.is_finite() {
                return None;
            }
            out[k] = coord_interval(iv.lo - e, iv.hi + e)?;
        }
        Some(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn shifted_box(&mut self, code: &[Node], q_box: [I; 3], r: usize, v: usize, n: usize, g: [usize; 3], shifted: [usize; 3]) -> Option<[I; 3]> {
        self.sync(code);
        let direct = self.box_of(code, shifted);
        let (rv, re) = self.vals[r];
        let (vv, ve) = self.vals[v];
        let (nv, ne) = self.vals[n];
        // Only apply the unit-normal bound when `n = |g|` is strictly above f32 subnormal range
        // and `g` cannot overflow `g^2`, guaranteeing `|g[k] / n| <= 1 + 8*ROUND` in f32.
        let g_safe = nv.is_finite()
            && ne.is_finite()
            && nv.lo - ne > 1e-15
            && g.iter().all(|&gi| {
                let (iv, e) = self.vals[gi];
                iv.is_finite() && e.is_finite() && iv.lo.abs().max(iv.hi.abs()) + e < 1e18
            });
        let unit = if g_safe && rv.is_finite() && re.is_finite() && vv.is_finite() && ve.is_finite() {
            let dr = interval::sub_o(rv, vv);
            let mag_dr = dr.lo.abs().max(dr.hi.abs()) + re + ve;
            let pad = mag_dr * (1.0 + 8.0 * crate::repeat::ROUND) + 4.0 * F32_UNDERFLOW;
            // Also bound `mag_dr < 1e20` so `(r - v) / n` stays strictly below `f32::MAX` (`1e20 / 1e-15 = 1e35 < 3.4e38`).
            if mag_dr < 1e20 && pad.is_finite() {
                let mut out = [I::ENTIRE; 3];
                let mut ok = true;
                for k in 0..3 {
                    let qm = q_box[k].lo.abs().max(q_box[k].hi.abs());
                    let eps = pad + 8.0 * crate::repeat::ROUND * qm + 1e-6;
                    let Some(iv) = coord_interval(q_box[k].lo - eps, q_box[k].hi + eps) else {
                        ok = false;
                        break;
                    };
                    out[k] = iv;
                }
                ok.then_some(out)
            } else {
                None
            }
        } else {
            None
        };
        match (direct, unit) {
            (Some(a), Some(b)) => Some(std::array::from_fn(|k| {
                let m = interval::meet(a[k], b[k]);
                if m.lo <= m.hi { m } else { interval::hull(a[k], b[k]) }
            })),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
}

/// Prune `min`/`max`/`emax`/`select` branches in a `CornerReach` form only where the branch
/// choice holds strictly in BOTH the kernel's f64 arithmetic and the shader's WGSL f32 arithmetic.
pub(super) fn prune_form<'a>(form: &'a Tape, ctx: &Ctx, bx: Option<[I; 3]>) -> Cow<'a, Tape> {
    let Some(bx) = bx else { return Cow::Borrowed(form) };
    let coords: [crate::repeat::Bound; 3] = std::array::from_fn(|k| coord_interval(bx[k].lo, bx[k].hi).map_or(UNKNOWN_BOUND, |iv| (iv, 0.0)));
    let t_iv = ctx.t_span.map_or(I::point(ctx.t), |(a, b)| I::new(a, b));
    let tb = time_bound(t_iv);
    let mut vals: Vec<crate::repeat::Bound> = Vec::with_capacity(form.ssa.len());
    let mut ch = vec![BOTH; form.ssa.len()];
    let mut any = false;
    for (i, x) in form.ssa.iter().enumerate() {
        let v = match x.op {
            Op::Const(c) => const_bound(c),
            Op::Var(Var::X) => coords[0],
            Op::Var(Var::Y) => coords[1],
            Op::Var(Var::Z) => coords[2],
            Op::Var(Var::T) => tb,
            Op::Var(Var::Param(k)) => const_bound(ctx.params[k as usize]),
            Op::Un(o @ (UnOp::Rad | UnOp::Deg)) => bound_arith(17, vals[x.a as usize], const_bound(angle_scale(o))),
            Op::Un(o) => bound_arith(un_op(o), vals[x.a as usize], (I::point(0.0), 0.0)),
            Op::Bin(o @ (BinOp::Min | BinOp::Max | BinOp::Emax)) => {
                let (va, ea) = vals[x.a as usize];
                let (vb, eb) = vals[x.b as usize];
                if va.is_finite() && vb.is_finite() && ea.is_finite() && eb.is_finite() {
                    let (first, second) = match o {
                        BinOp::Min => (va.hi + ea < vb.lo - eb, vb.hi + eb < va.lo - ea),
                        BinOp::Max => (va.lo - ea > vb.hi + eb, vb.lo - eb > va.hi + ea),
                        BinOp::Emax => (vb.hi + eb < 0.0 && va.lo - ea > vb.hi + eb, va.hi + ea < 0.0 && vb.lo - eb > va.hi + ea),
                        _ => unreachable!(),
                    };
                    if first {
                        ch[i] = FIRST;
                        any = true;
                        (va, ea)
                    } else if second {
                        ch[i] = SECOND;
                        any = true;
                        (vb, eb)
                    } else if o == BinOp::Emax {
                        bound_arith(23, (va, ea), (vb, eb))
                    } else {
                        (interval::bin(o, va, vb).0, ea.max(eb))
                    }
                } else {
                    UNKNOWN_BOUND
                }
            }
            Op::Bin(o) => bound_arith(bin_op(o), vals[x.a as usize], vals[x.b as usize]),
            Op::Select => {
                let (vc, ec) = vals[x.a as usize];
                let (a, b) = (vals[x.b as usize], vals[x.c as usize]);
                if select_is_first(vc, ec) {
                    ch[i] = FIRST;
                    any = true;
                    a
                } else if select_is_second(vc, ec) {
                    ch[i] = SECOND;
                    any = true;
                    b
                } else if a.0.is_finite() && b.0.is_finite() && a.1.is_finite() && b.1.is_finite() {
                    (interval::hull(a.0, b.0), a.1.max(b.1))
                } else {
                    UNKNOWN_BOUND
                }
            }
            Op::Tag(_) | Op::Lipschitz | Op::Read | Op::Deriv(_) | Op::Real => vals[x.a as usize],
            Op::Within(_) => vals[x.c as usize],
            Op::Frame => (I::point(0.0), 0.0),
            Op::Grid(..) | Op::CornerReach(..) => UNKNOWN_BOUND,
        };
        vals.push(v);
    }
    if any { Cow::Owned(form.simplify(&ch)) } else { Cow::Borrowed(form) }
}
