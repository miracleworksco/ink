//! Gradient bounds: values with their partials and a Lipschitz bound, and the
//! derivative rules they share with rates over the scope.

use super::ops::{DEG, RAD, bin, select, un};
use super::round::{add_o, add_up, div_o, div_up, dot_o, mul_o, mul_up, norm, sqrt_up, sub_o, sum_up};
use super::{I, hull, mag, meet};
use crate::graph::{BinOp, UnOp};
use crate::tape::{FIRST, SECOND};

/// The partials are tight under rotations, the scalar `l` where min/max switch
/// branches (a rim between a face and a bore: the partials' hull has length
/// sqrt 2, the scalar 1). `lipschitz` takes the smaller.
#[derive(Clone, Copy, Debug)]
pub struct G {
    pub v: I,
    pub d: [I; 3],
    pub l: f64,
    /// For a sum of squares, sqrt of this bounds the gradient of sqrt(value) by
    /// Cauchy-Schwarz even where the value touches 0: exact distance fields' corners
    /// stay 1-Lipschitz.
    pub s2: Option<f64>,
    /// |sum u_i grad u_i| <= sigma_max |u|: exactly 1 for len2 and len3 of
    /// coordinates, rotated or not. Its diagonal bounds each partial alone.
    pub m: [[I; 3]; 3],
}

pub const NO_GRAM: [[I; 3]; 3] = [[I { lo: 0.0, hi: 0.0 }; 3]; 3];

/// For a positive semidefinite matrix: the smaller of Gershgorin and the trace.
fn gram_bound(m: &[[I; 3]; 3]) -> f64 {
    let gersh = (0..3).map(|i| sum_up((0..3).map(|j| if j == i { m[i][i].hi.max(0.0) } else { mag(m[i][j]) }))).fold(0.0, f64::max);
    let trace = sum_up((0..3).map(|i| m[i][i].hi.max(0.0)));
    gersh.min(trace)
}

/// A derivative's range meets these bounds (eval::Slopes), and a tie's mean
/// da/2 + db/2 halved in floats below 2^-1021 rounds by up to half the least
/// subnormal: an end that is not 0 moves out by the least subnormal.
fn tie_slack(h: I) -> I {
    let tiny = f64::from_bits(1);
    I::new(if h.lo == 0.0 { 0.0 } else { h.lo - tiny }, if h.hi == 0.0 { 0.0 } else { h.hi + tiny })
}

impl G {
    /// No sum of squares: the two need not be one.
    pub fn hull(&self, o: &G) -> G {
        G { v: hull(self.v, o.v), d: std::array::from_fn(|k| hull(self.d[k], o.d[k])), l: self.l.max(o.l), s2: None, m: NO_GRAM }
    }

    /// -0 is not 0, a NaN only its own bits.
    pub fn same_bits(&self, o: &G) -> bool {
        let i = |a: I, b: I| a.lo.to_bits() == b.lo.to_bits() && a.hi.to_bits() == b.hi.to_bits();
        i(self.v, o.v)
            && (0..3).all(|k| i(self.d[k], o.d[k]))
            && self.l.to_bits() == o.l.to_bits()
            && self.s2.map(f64::to_bits) == o.s2.map(f64::to_bits)
            && (self.s2.is_none() || (0..3).all(|k| (0..3).all(|j| i(self.m[k][j], o.m[k][j]))))
    }

    #[inline]
    pub fn constant(v: f64) -> G {
        G::constant_range(I::point(v))
    }
    #[inline]
    pub fn constant_range(v: I) -> G {
        // A constant c >= 0 is a trivial sum of squares: adding it only lowers the slope
        // of its square root.
        G { v, d: [I::point(0.0); 3], l: 0.0, s2: (v.lo >= 0.0).then_some(0.0), m: NO_GRAM }
    }
    #[inline]
    pub fn coordinate(v: I, axis: usize) -> G {
        G { v, d: std::array::from_fn(|k| I::point(if k == axis { 1.0 } else { 0.0 })), l: 1.0, s2: None, m: NO_GRAM }
    }
    #[inline]
    pub fn unbounded(v: I) -> G {
        G { v, d: [I::ENTIRE; 3], l: f64::INFINITY, s2: None, m: NO_GRAM }
    }
    /// Along an axis none of `args` varies along, a function of them is constant:
    /// its partial is exactly 0 (atan2 across its cut, of operands fixed in z).
    fn entire_d_only(args: &[&G]) -> [I; 3] {
        let flat = |k: usize| args.iter().all(|a| a.d[k].lo == 0.0 && a.d[k].hi == 0.0);
        std::array::from_fn(|k| if flat(k) { I::point(0.0) } else { I::ENTIRE })
    }
}

#[inline]
pub fn g_copy(src: &G, dst: &mut G) {
    dst.v = src.v;
    dst.d = src.d;
    dst.l = src.l;
    if src.s2.is_some_and(|x| x != 0.0) {
        dst.m = src.m;
    } else if dst.s2.is_some_and(|x| x != 0.0) {
        dst.m = NO_GRAM;
    }
    dst.s2 = src.s2;
}

#[inline]
pub fn g_set_plain(dst: &mut G, v: I, d: [I; 3], l: f64) {
    dst.v = v;
    dst.d = d;
    dst.l = l;
    if dst.s2.is_some_and(|x| x != 0.0) {
        dst.m = NO_GRAM;
    }
    dst.s2 = None;
}

#[inline]
pub fn g_set_const_range(dst: &mut G, v: I) {
    dst.v = v;
    dst.d = [I::point(0.0); 3];
    dst.l = 0.0;
    if dst.s2.is_some_and(|x| x != 0.0) {
        dst.m = NO_GRAM;
    }
    dst.s2 = (v.lo >= 0.0).then_some(0.0);
}

#[inline(always)]
fn add_d(a: I, b: I) -> I {
    if b.lo == 0.0 && b.hi == 0.0 {
        a
    } else if a.lo == 0.0 && a.hi == 0.0 {
        b
    } else {
        add_o(a, b)
    }
}

#[inline(always)]
fn scale_d(f: I, x: I) -> I {
    if (x.lo == 0.0 && x.hi == 0.0) || (f.lo == 0.0 && f.hi == 0.0) {
        I::point(0.0)
    } else if x.lo == 1.0 && x.hi == 1.0 {
        f
    } else if f.lo == 1.0 && f.hi == 1.0 {
        x
    } else if x.lo == -1.0 && x.hi == -1.0 {
        -f
    } else if f.lo == -1.0 && f.hi == -1.0 {
        -x
    } else {
        mul_o(f, x)
    }
}

pub fn g_un(op: UnOp, a: G) -> G {
    let mut out = G::constant(0.0);
    g_un_into(op, &a, &mut out);
    out
}

#[inline]
pub fn g_un_into(op: UnOp, a: &G, out: &mut G) {
    match op {
        UnOp::Neg => {
            let l = lipschitz(a);
            g_set_plain(out, -a.v, [-a.d[0], -a.d[1], -a.d[2]], if l.is_nan() { f64::INFINITY } else { l });
        }
        UnOp::Abs => {
            let v = un(UnOp::Abs, a.v);
            let d = if a.v.lo > 0.0 {
                a.d
            } else if a.v.hi < 0.0 {
                [-a.d[0], -a.d[1], -a.d[2]]
            } else if a.v.lo == 0.0 {
                a.d.map(|x| hull(x, I::point(0.0)))
            } else if a.v.hi == 0.0 {
                a.d.map(|x| hull(-x, I::point(0.0)))
            } else {
                a.d.map(|x| hull(x, -x))
            };
            let l = lipschitz(a);
            g_set_plain(out, v, d, if l.is_nan() { f64::INFINITY } else { l });
        }
        UnOp::Square => {
            let v = un(UnOp::Square, a.v);
            let la = lipschitz(a);
            let d = if la == 0.0 {
                [I::point(0.0); 3]
            } else {
                let f = mul_o(I::point(2.0), a.v);
                [scale_d(f, a.d[0]), scale_d(f, a.d[1]), scale_d(f, a.d[2])]
            };
            let l = if la == 0.0 { 0.0 } else { mul_up(2.0 * mag(a.v), la) };
            out.v = v;
            out.d = d;
            out.l = if l.is_nan() { f64::INFINITY } else { l };
            let s2 = mul_up(la, la);
            if s2 != 0.0 {
                out.m = sym(|i, j| if i == j { if a.d[i].lo == 0.0 && a.d[i].hi == 0.0 { I::point(0.0) } else { un(UnOp::Square, a.d[i]) } } else { scale_d(a.d[i], a.d[j]) });
            } else if out.s2.is_some_and(|x| x != 0.0) {
                out.m = NO_GRAM;
            }
            out.s2 = Some(s2);
        }
        _ => g_un_cold(op, a, out),
    }
}

#[inline(never)]
fn g_un_cold(op: UnOp, a: &G, out: &mut G) {
    let v = un(op, a.v);
    let d0 = d_un(op, a.v, v, a.d).unwrap_or_else(|| G::entire_d_only(&[a]));
    let la = lipschitz(a);
    if op == UnOp::Sqrt
        && let Some(s2) = a.s2
    {
        // |grad sqrt| <= sqrt(sum of the squared bounds), and <= sqrt(the Gram matrix's
        // largest eigenvalue).
        let l = sqrt_up(s2.min(gram_bound(&a.m)));
        let direct = if a.v.lo > 0.0 { mul_up(div_up(0.5, a.v.lo.sqrt().next_down()), la) } else { f64::INFINITY };
        // |sum u_i du_i/dx_k| / |u| <= sqrt(sum (du_i/dx_k)^2), the Gram diagonal
        // (bounded even where the sum is 0).
        let d = std::array::from_fn(|k| {
            let r = sqrt_up(a.m[k][k].hi.max(0.0));
            let x = d0[k];
            if s2 == 0.0 { I::point(0.0) } else { I::new(x.lo.max(-r), x.hi.min(r)) }
        });
        g_set_plain(out, v, d, l.min(direct));
        return;
    }
    let fac = match op {
        UnOp::Neg | UnOp::Abs => 1.0,
        UnOp::Sqrt => {
            if a.v.lo > 0.0 {
                div_up(0.5, a.v.lo.sqrt().next_down())
            } else {
                f64::INFINITY
            }
        }
        UnOp::Square => 2.0 * mag(a.v),
        UnOp::Exp => mag(v),
        UnOp::Ln => {
            if a.v.lo > 0.0 {
                div_up(1.0, a.v.lo)
            } else {
                f64::INFINITY
            }
        }
        UnOp::Sin | UnOp::Cos => 1.0,
        UnOp::Rad => RAD.hi,
        UnOp::Deg => DEG.hi,
        UnOp::Tan => add_up(1.0, mul_up(mag(v), mag(v))),
        UnOp::Floor => {
            if a.v.lo.floor() == a.v.hi.floor() {
                0.0
            } else {
                f64::INFINITY
            }
        }
    };
    let l = if fac == 0.0 { 0.0 } else { mul_up(fac, la) };
    g_set_plain(out, v, d0, if l.is_nan() { f64::INFINITY } else { l });
}

// The derivative rules, shared by gradient bounds and rates over the scope. None
// where unbounded (an infinite slope, or a jump): callers rely on None for
// continuity, as a mean value bound needs. Every step rounds outward.

pub fn d_un<const N: usize>(op: UnOp, a: I, v: I, da: [I; N]) -> Option<[I; N]> {
    let scale = |f: I| da.map(|x| scale_d(f, x));
    Some(match op {
        UnOp::Neg => da.map(|x| -x),
        // At 0 itself the derivative is 0 (the average of both sides).
        UnOp::Abs => {
            if a.lo > 0.0 {
                da
            } else if a.hi < 0.0 {
                da.map(|x| -x)
            } else if a.lo == 0.0 {
                da.map(|x| hull(x, I::point(0.0)))
            } else if a.hi == 0.0 {
                da.map(|x| hull(-x, I::point(0.0)))
            } else {
                da.map(|x| hull(x, -x))
            }
        }
        UnOp::Sqrt => {
            if a.lo <= 0.0 {
                return None;
            }
            scale(div_o(I::point(0.5), v))
        }
        UnOp::Square => scale(mul_o(I::point(2.0), a)),
        UnOp::Exp => scale(v),
        UnOp::Ln => {
            if a.lo <= 0.0 {
                return None;
            }
            scale(div_o(I::point(1.0), a))
        }
        UnOp::Sin => scale(un(UnOp::Cos, a)),
        UnOp::Cos => scale(-un(UnOp::Sin, a)),
        // Across a pole, 1 + tan^2 bounds the local slopes either side but cannot
        // justify a mean value or monotonicity proof.
        UnOp::Tan if !v.is_finite() => return None,
        UnOp::Tan => scale(add_o(I::point(1.0), un(UnOp::Square, v))),
        UnOp::Floor => {
            if a.lo.floor() == a.hi.floor() {
                [I::point(0.0); N]
            } else {
                return None;
            }
        }
        UnOp::Rad => scale(RAD),
        UnOp::Deg => scale(DEG),
    })
}

pub fn d_bin<const N: usize>(op: BinOp, a: I, b: I, v: I, choice: u8, da: [I; N], db: [I; N]) -> Option<[I; N]> {
    Some(match op {
        BinOp::Add => std::array::from_fn(|k| add_o(da[k], db[k])),
        BinOp::Sub => std::array::from_fn(|k| add_o(da[k], -db[k])),
        BinOp::Mul => std::array::from_fn(|k| add_o(mul_o(da[k], b), mul_o(a, db[k]))),
        BinOp::Div => {
            if b.contains_zero() {
                return None;
            }
            // As Graph::diff writes it, each float operation rounded outward. It loses that
            // b is one value in both terms; quotient_slope keeps it.
            let (fa, fb) = (div_o(I::point(1.0), b), div_o(div_o(a, b), b));
            std::array::from_fn(|k| {
                let r = add_o(mul_o(fa, da[k]), -mul_o(fb, db[k]));
                quotient_slope(da[k], mul_o(a, db[k]), fa).map_or(r, |q| meet(q, r))
            })
        }
        // min/max are continuous: an undecided choice has a derivative in the hull
        // (with room for the tie's mean, tie_slack).
        BinOp::Min | BinOp::Max => match choice {
            FIRST => da,
            SECOND => db,
            _ => std::array::from_fn(|k| tie_slack(hull(da[k], db[k]))),
        },
        BinOp::Atan2 => {
            if atan2_cut(a, b) {
                return None;
            }
            return d_atan2(a, b, da, db);
        }
        // w_a da + w_b db with weights in [0, 1]: where both sides are above 0, the
        // weights a / v and b / v; elsewhere either side's, as max.
        BinOp::Emax => match choice {
            FIRST => da,
            SECOND => db,
            _ if a.lo > 0.0 && b.lo > 0.0 && v.lo > 0.0 => {
                let unit = I::new(0.0, 1.0);
                let (wa, wb) = (meet(div_o(a, v), unit), meet(div_o(b, v), unit));
                std::array::from_fn(|k| add_o(mul_o(wa, da[k]), mul_o(wb, db[k])))
            }
            _ => {
                let w = I::new(0.0, 1.0);
                std::array::from_fn(|k| add_o(mul_o(w, da[k]), mul_o(w, db[k])))
            }
        },
        BinOp::Pow => {
            // Constant exponent: d a^n = n a^(n-1) da. Otherwise only for a > 0.
            if b.lo == b.hi && db.iter().all(|x| x.lo == 0.0 && x.hi == 0.0) {
                let n = b.lo;
                if a.lo <= 0.0 && n < 1.0 {
                    return None;
                }
                // n - 1 as a point where it is exact (two-sum error 0: whole exponents), else
                // rounded outward.
                let m = n - 1.0;
                let (bn, bm) = (m - n, m - (m - n));
                let m = if (n - bm) + (-1.0 - bn) == 0.0 { I::point(m) } else { sub_o(I::point(n), I::point(1.0)) };
                let (dv, _) = bin(BinOp::Pow, a, m);
                let f = mul_o(I::point(n), dv);
                da.map(|x| mul_o(f, x))
            } else if a.lo > 0.0 {
                let la = un(UnOp::Ln, a);
                std::array::from_fn(|k| mul_o(v, add_o(mul_o(db[k], la), mul_o(b, div_o(da[k], a)))))
            } else {
                return None;
            }
        }
    })
}

/// Exact outward-rounded range of `u / (u^2 + c)` over `u` and `c in v2` (where
/// `v2 >= 0` and `u^2 + c > 0` throughout). For fixed `u` the ratio is monotone in `c`,
/// so extrema occur at `v2.lo` or `v2.hi`; for fixed `c`, critical points in `u` are
/// `+-sqrt(c)` with values `+-1 / (2 sqrt(c))`.
fn coord_over_r2(u: I, v2: I, r2: I) -> I {
    let fallback = div_o(u, r2);
    if !(u.is_finite() && v2.is_finite() && r2.is_finite()) {
        return fallback;
    }
    let cs = if v2.lo == v2.hi { &[v2.lo][..] } else { &[v2.lo, v2.hi][..] };
    let us = if u.lo == u.hi { &[u.lo][..] } else { &[u.lo, u.hi][..] };
    let mut out: Option<I> = None;
    let mut push = |x: I| out = Some(out.map_or(x, |a| hull(a, x)));
    for &c in cs {
        let ci = I::point(c);
        for &uv in us {
            let ui = I::point(uv);
            push(div_o(ui, add_o(un(UnOp::Square, ui), ci)));
        }
        if c > 0.0 {
            let sc = un(UnOp::Sqrt, ci);
            if sc.lo <= u.hi && sc.hi >= u.lo {
                push(div_o(I::point(0.5), sc));
            }
            if -sc.hi <= u.hi && -sc.lo >= u.lo {
                push(-div_o(I::point(0.5), sc));
            }
        }
    }
    out.map_or(fallback, |o| meet(o, fallback))
}

/// None where r2 = x^2 + y^2 may be 0.
pub fn d_atan2<const N: usize>(y: I, x: I, dy: [I; N], dx: [I; N]) -> Option<[I; N]> {
    let (y2, x2) = (un(UnOp::Square, y), un(UnOp::Square, x));
    let r2 = add_o(y2, x2);
    if r2.lo <= 0.0 {
        return None;
    }
    let (fy, fx) = (coord_over_r2(x, y2, r2), -coord_over_r2(y, x2, r2));
    Some(std::array::from_fn(|k| add_o(mul_o(fy, dy[k]), mul_o(fx, dx[k]))))
}

/// The range of d s - c s^2 (the quotient rule in s = 1 / b, c = a db, b one
/// value in both terms), rounded outward. For fixed s it is affine in (d, c), so
/// its extremes are at the four corners; at each, a quadratic in s with extremes
/// at the ends of `s` or at d^2 / (4 c) where d - 2 c s = 0.
pub(super) fn quotient_slope(d: I, c: I, s: I) -> Option<I> {
    if !(d.is_finite() && c.is_finite() && s.is_finite()) {
        return None;
    }
    if d.lo == 0.0 && d.hi == 0.0 && c.lo == 0.0 && c.hi == 0.0 {
        return Some(I::point(0.0));
    }
    let p = I::point;
    let mut out: Option<I> = None;
    let mut push = |x: I| out = Some(out.map_or(x, |a| hull(a, x)));
    let ds = if d.lo == d.hi { &[d.lo][..] } else { &[d.lo, d.hi][..] };
    let cs = if c.lo == c.hi { &[c.lo][..] } else { &[c.lo, c.hi][..] };
    for &d in ds {
        for &c in cs {
            // Written so a part overflows only where the value does.
            let cs_val = |s: f64| mul_o(p(c), p(s));
            push(mul_o(p(s.lo), add_o(p(d), -cs_val(s.lo))));
            if s.lo != s.hi {
                push(mul_o(p(s.hi), add_o(p(d), -cs_val(s.hi))));
            }
            if c != 0.0 && s.lo != s.hi {
                let slope = |s: f64| add_o(p(d), -mul_o(p(2.0), cs_val(s)));
                let (g0, g1) = (slope(s.lo), slope(s.hi));
                if !(g0.lo > 0.0 && g1.lo > 0.0 || g0.hi < 0.0 && g1.hi < 0.0) {
                    push(mul_o(div_o(p(d), mul_o(p(4.0), p(c))), p(d)));
                }
            }
        }
    }
    // An overflow's inf - inf is ENTIRE (I::new): no bound.
    out
}

pub fn d_select<const N: usize>(choice: u8, same: bool, da: [I; N], db: [I; N]) -> Option<[I; N]> {
    match choice {
        FIRST => Some(da),
        SECOND => Some(db),
        _ if same => Some(da),
        _ => None,
    }
}

/// The highest derivative can jump across cell faces. Where the box may reach a
/// grid end the slope along it is 0, so 0 joins its bounds (else slopes along two
/// axes can cancel where one is really 0).
pub fn d_grid<const N: usize>(g: &crate::grid::GridData, m: u8, c: [I; 3], dc: [[I; N]; 3]) -> [I; N] {
    let slope: [I; 3] = std::array::from_fn(|a| {
        if let Some(m) = g.derivative(m, a) {
            let s = g.component_bound(c, m);
            if g.may_clamp(c[a], a) { hull(s, I::point(0.0)) } else { s }
        } else if g.crosses_face(c[a], a) {
            I::ENTIRE
        } else {
            I::point(0.0)
        }
    });
    std::array::from_fn(|k| (0..3).fold(I::point(0.0), |acc, a| add_o(acc, mul_o(slope[a], dc[a][k]))))
}

pub fn g_bin(op: BinOp, a: G, b: G) -> G {
    let mut out = G::constant(0.0);
    g_bin_into(op, &a, &b, &mut out);
    out
}

#[inline]
pub fn g_bin_into(op: BinOp, a: &G, b: &G, out: &mut G) {
    match op {
        BinOp::Add => {
            out.v = add_o(a.v, b.v);
            if b.l == 0.0 {
                out.d = a.d;
                let l = lipschitz(a);
                out.l = if l.is_nan() { f64::INFINITY } else { l };
            } else if a.l == 0.0 {
                out.d = b.d;
                let l = lipschitz(b);
                out.l = if l.is_nan() { f64::INFINITY } else { l };
            } else {
                out.d = [add_d(a.d[0], b.d[0]), add_d(a.d[1], b.d[1]), add_d(a.d[2], b.d[2])];
                let l = add_up(lipschitz(a), lipschitz(b));
                out.l = if l.is_nan() { f64::INFINITY } else { l };
            }
            if let Some((p, q)) = a.s2.zip(b.s2) {
                let s2 = add_up(p, q);
                if s2 != 0.0 {
                    if q == 0.0 {
                        out.m = a.m;
                    } else if p == 0.0 {
                        out.m = b.m;
                    } else {
                        out.m = sym(|i, j| add_d(a.m[i][j], b.m[i][j]));
                    }
                } else if out.s2.is_some_and(|x| x != 0.0) {
                    out.m = NO_GRAM;
                }
                out.s2 = Some(s2);
            } else {
                if out.s2.is_some_and(|x| x != 0.0) {
                    out.m = NO_GRAM;
                }
                out.s2 = None;
            }
        }
        BinOp::Sub => {
            let v = sub_o(a.v, b.v);
            let (d, l) = if b.l == 0.0 {
                (a.d, lipschitz(a))
            } else if a.l == 0.0 {
                ([-b.d[0], -b.d[1], -b.d[2]], lipschitz(b))
            } else {
                ([add_d(a.d[0], -b.d[0]), add_d(a.d[1], -b.d[1]), add_d(a.d[2], -b.d[2])], add_up(lipschitz(a), lipschitz(b)))
            };
            g_set_plain(out, v, d, if l.is_nan() { f64::INFINITY } else { l });
        }
        BinOp::Mul => {
            let v = mul_o(a.v, b.v);
            let (d, l) = if b.l == 0.0 {
                if a.l == 0.0 {
                    ([I::point(0.0); 3], if a.v.is_finite() && b.v.is_finite() { 0.0 } else { f64::INFINITY })
                } else {
                    ([scale_d(a.d[0], b.v), scale_d(a.d[1], b.v), scale_d(a.d[2], b.v)], mul_up(mag(b.v), lipschitz(a)))
                }
            } else if a.l == 0.0 {
                ([scale_d(a.v, b.d[0]), scale_d(a.v, b.d[1]), scale_d(a.v, b.d[2])], mul_up(mag(a.v), lipschitz(b)))
            } else {
                (
                    [add_d(scale_d(a.d[0], b.v), scale_d(a.v, b.d[0])), add_d(scale_d(a.d[1], b.v), scale_d(a.v, b.d[1])), add_d(scale_d(a.d[2], b.v), scale_d(a.v, b.d[2]))],
                    add_up(mul_up(mag(b.v), lipschitz(a)), mul_up(mag(a.v), lipschitz(b))),
                )
            };
            g_set_plain(out, v, d, if l.is_nan() { f64::INFINITY } else { l });
        }
        BinOp::Min => {
            let (v, d, l) = if a.v.hi < b.v.lo {
                (a.v, a.d, lipschitz(a))
            } else if b.v.hi < a.v.lo {
                (b.v, b.d, lipschitz(b))
            } else {
                (
                    I::new(a.v.lo.min(b.v.lo), a.v.hi.min(b.v.hi)),
                    [tie_slack(hull(a.d[0], b.d[0])), tie_slack(hull(a.d[1], b.d[1])), tie_slack(hull(a.d[2], b.d[2]))],
                    lipschitz(a).max(lipschitz(b)),
                )
            };
            g_set_plain(out, v, d, if l.is_nan() { f64::INFINITY } else { l });
        }
        BinOp::Max => {
            let (v, d, l) = if a.v.lo > b.v.hi {
                (a.v, a.d, lipschitz(a))
            } else if b.v.lo > a.v.hi {
                (b.v, b.d, lipschitz(b))
            } else {
                (
                    I::new(a.v.lo.max(b.v.lo), a.v.hi.max(b.v.hi)),
                    [tie_slack(hull(a.d[0], b.d[0])), tie_slack(hull(a.d[1], b.d[1])), tie_slack(hull(a.d[2], b.d[2]))],
                    lipschitz(a).max(lipschitz(b)),
                )
            };
            g_set_plain(out, v, d, if l.is_nan() { f64::INFINITY } else { l });
        }
        _ => g_bin_cold(op, a, b, out),
    }
}

#[inline(never)]
fn g_bin_cold(op: BinOp, a: &G, b: &G, out: &mut G) {
    let (v, choice) = bin(op, a.v, b.v);
    let d = d_bin(op, a.v, b.v, v, choice, a.d, b.d).unwrap_or_else(|| G::entire_d_only(&[a, b]));
    let l = match op {
        BinOp::Add | BinOp::Sub => add_up(lipschitz(a), lipschitz(b)),
        BinOp::Mul => add_up(mul_up(mag(b.v), lipschitz(a)), mul_up(mag(a.v), lipschitz(b))),
        BinOp::Div => {
            let bmin = if b.v.lo > 0.0 {
                b.v.lo
            } else if b.v.hi < 0.0 {
                -b.v.hi
            } else {
                0.0
            };
            if bmin > 0.0 {
                let cross = add_up(mul_up(mag(b.v), lipschitz(a)), mul_up(mag(a.v), lipschitz(b)));
                div_up(cross, (bmin * bmin).next_down().max(0.0))
            } else {
                f64::INFINITY
            }
        }
        // The point of the scalar: a switch between branches is no steeper than the
        // steeper branch.
        BinOp::Min | BinOp::Max => match choice {
            FIRST => lipschitz(a),
            SECOND => lipschitz(b),
            _ => lipschitz(a).max(lipschitz(b)),
        },
        BinOp::Atan2 => {
            let r2 = (un(UnOp::Square, a.v).lo + un(UnOp::Square, b.v).lo).next_down();
            if r2 > 0.0 && !atan2_cut(a.v, b.v) {
                let (la, lb) = (lipschitz(a), lipschitz(b));
                let cross = add_up(mul_up(mag(b.v), la), mul_up(mag(a.v), lb));
                let direct = div_up(cross, r2);
                // Cauchy-Schwarz: |b grad a - a grad b| / (a^2 + b^2) <= sqrt(la^2 + lb^2) / sqrt(a^2 + b^2).
                let cs = div_up(norm([la, lb, 0.0]), r2.sqrt().next_down());
                direct.min(cs)
            } else {
                f64::INFINITY
            }
        }
        BinOp::Pow => norm(d.map(mag)),
        // Where both are positive, |w_a grad a + w_b grad b| over unit weights: the Gram
        // matrix's largest eigenvalue (Gershgorin), or Cauchy-Schwarz.
        BinOp::Emax => match choice {
            FIRST => lipschitz(a),
            SECOND => lipschitz(b),
            _ if a.v.hi <= 0.0 || b.v.hi <= 0.0 => lipschitz(a).max(lipschitz(b)),
            _ => {
                let (la, lb) = (lipschitz(a), lipschitz(b));
                let (gaa, gbb, gab) = (dot_o(&a.d, &a.d).hi.min(mul_up(la, la)), dot_o(&b.d, &b.d).hi.min(mul_up(lb, lb)), mag(dot_o(&a.d, &b.d)));
                let round = sqrt_up(add_up(gaa.max(gbb), gab)).min(sqrt_up(add_up(mul_up(la, la), mul_up(lb, lb))));
                la.max(lb).max(round)
            }
        },
    };
    g_set_plain(out, v, d, if l.is_nan() { f64::INFINITY } else { l });
}

pub fn g_grid(g: &crate::grid::GridData, m: u8, c: [G; 3]) -> G {
    let mut out = G::constant(0.0);
    g_grid_into(g, m, [&c[0], &c[1], &c[2]], &mut out);
    out
}

pub fn g_grid_into(g: &crate::grid::GridData, m: u8, c: [&G; 3], out: &mut G) {
    let b = [c[0].v, c[1].v, c[2].v];
    let v = g.component_bound(b, m);
    let d = d_grid(g, m, b, [c[0].d, c[1].d, c[2].d]);
    let l = norm(d.map(mag));
    g_set_plain(out, v, d, if l.is_nan() { f64::INFINITY } else { l });
}

/// On the negative x axis itself it is +pi, the upper side's.
fn atan2_cut(y: I, x: I) -> bool {
    y.lo < 0.0 && y.hi >= 0.0 && x.lo < 0.0
}

pub fn g_select(c: G, a: G, b: G, same: bool) -> G {
    let mut out = G::constant(0.0);
    g_select_into(&c, &a, &b, same, &mut out);
    out
}

pub fn g_select_into(c: &G, a: &G, b: &G, same: bool, out: &mut G) {
    let (v, choice) = select(c.v, a.v, b.v);
    match choice {
        FIRST => {
            g_copy(a, out);
            out.v = v;
        }
        SECOND => {
            g_copy(b, out);
            out.v = v;
        }
        // Equal bounds do not mean equal values: min and max of the same arguments have
        // the same bounds.
        _ if same => {
            g_copy(a, out);
            out.v = v;
        }
        // A condition with partials exactly 0 takes one branch over the whole box, for
        // each moment and value: either's slope.
        _ if c.d.iter().all(|d| d.lo == 0.0 && d.hi == 0.0) => {
            g_set_plain(out, v, std::array::from_fn(|k| hull(a.d[k], b.d[k])), a.l.max(b.l));
        }
        _ => g_set_plain(out, v, G::entire_d_only(&[c, a, b]), f64::INFINITY),
    }
}

/// The value is 0; `l` is an outward-rounded bound on the largest singular
/// value of the Jacobian: the smaller of Frobenius and `sqrt_up(gram_bound)`
/// (just above 1 for rigid motions due to outward rounding).
pub fn g_frame_into(c: [&G; 3], out: &mut G) {
    let frobenius = norm(std::array::from_fn(|k| lipschitz(c[k])));
    let jjt = sym(|i, j| dot_o(&c[i].d, &c[j].d));
    let l = frobenius.min(sqrt_up(gram_bound(&jjt)));
    g_set_plain(out, I::point(0.0), [I::point(0.0); 3], if l.is_nan() { f64::INFINITY } else { l });
}

/// A k that is not positive promises nothing.
pub fn g_lipschitz_into(a: &G, k: &G, frame: &G, out: &mut G) {
    let promised = if k.v.lo > 0.0 { mul_up(k.v.hi, frame.l) } else { f64::INFINITY };
    g_copy(a, out);
    out.l = lipschitz(a).min(if promised.is_nan() { f64::INFINITY } else { promised });
}

fn sym(f: impl Fn(usize, usize) -> I) -> [[I; 3]; 3] {
    let (a, b, c) = (f(0, 1), f(0, 2), f(1, 2));
    [[f(0, 0), a, b], [a, f(1, 1), c], [b, c, f(2, 2)]]
}

/// The norm is at least the largest partial: a scalar (not 0, whose sign `min` may take
/// either way) no more than that is the smaller as it stands, with no norm to take.
#[inline]
pub fn lipschitz(g: &G) -> f64 {
    if g.l == 0.0 {
        return 0.0;
    }
    let m = g.d.map(mag);
    if g.l > 0.0 && g.l <= m[0].max(m[1]).max(m[2]) {
        return g.l;
    }
    norm(m).min(g.l)
}
