//! Each piece's form (a polynomial, plus a multiple of a quadric's root) as its step makes it
//! from its operands', its bound over the box, and which steps need a jet.

use super::super::Step;
use super::super::algebra::*;
use super::*;

impl TreeBuilder<'_> {
    #[inline]
    fn prange_deg(&self, p: &Poly, deg: u8) -> (f64, f64) {
        let (c, h) = (&self.c, &self.h);
        if deg == 0 {
            let v = p[0];
            let r = 1e-12 * v.abs() + 1e-300;
            return (v - r, v + r);
        }
        if deg == 1 {
            let v = p[0] + p[1] * c[0] + p[2] * c[1] + p[3] * c[2];
            let mut r = p[1].abs() * h[0] + p[2].abs() * h[1] + p[3].abs() * h[2];
            r = r * (1.0 + 1e-9) + 1e-12 * v.abs() + 1e-300;
            return (v - r, v + r);
        }
        let v = pval(p, c[0], c[1], c[2]);
        let gx = p[1] + 2.0 * p[4] * c[0] + p[7] * c[1] + p[8] * c[2];
        let gy = p[2] + 2.0 * p[5] * c[1] + p[7] * c[0] + p[9] * c[2];
        let gz = p[3] + 2.0 * p[6] * c[2] + p[8] * c[0] + p[9] * c[1];
        let mut r = gx.abs() * h[0]
            + gy.abs() * h[1]
            + gz.abs() * h[2]
            + p[4].abs() * h[0] * h[0]
            + p[5].abs() * h[1] * h[1]
            + p[6].abs() * h[2] * h[2]
            + p[7].abs() * h[0] * h[1]
            + p[8].abs() * h[0] * h[2]
            + p[9].abs() * h[1] * h[2];
        r = r * (1.0 + 1e-9) + 1e-12 * v.abs() + 1e-300;
        (v - r, v + r)
    }
    #[inline]
    fn prange(&self, p: &Poly) -> (f64, f64) {
        self.prange_deg(p, deg_of(p))
    }
    /// The bound of `p + k sqrt(q)` over the box (`p` of degree `deg`).
    #[inline]
    fn range_of(&self, p: &Poly, deg: u8, k: f64, q: &Poly) -> (f64, f64) {
        if k == 0.0 {
            return self.prange_deg(p, deg);
        }
        let (mut lo, mut hi) = if deg == 0 && p[0] == 0.0 { (0.0, 0.0) } else { self.prange_deg(p, deg) };
        let (ql, qh) = self.prange(q);
        let (sl, sh) = (smax(ql, 0.0).sqrt(), smax(qh, 0.0).sqrt());
        lo += if k > 0.0 { k * sl } else { k * sh };
        hi += if k > 0.0 { k * sh } else { k * sl };
        (lo, hi)
    }
    #[inline]
    pub(super) fn range(&self, f: &Form) -> (f64, f64) {
        self.range_of(&f.p, deg_of(&f.p), f.k, &f.q)
    }
    #[inline]
    pub(super) fn range_one(&self, o: &One) -> (f64, f64) {
        self.range_of(&o.p, o.deg, o.k, self.l.q_of(o))
    }
    pub(super) fn algebra_one_into(&mut self, x: &Step, k: i32, a: &One, b: &One, c3: &One, v: &mut One) -> bool {
        let mut ok = true;
        if x.op >= 5 && !matches!(x.op, 19 | 20 | 21 | 24) {
            let fixed = |o: &One, qs: &[Poly]| -> Option<f64> {
                if o.jet || o.bad || o.deg != 0 {
                    return None;
                }
                if o.k != 0.0 {
                    let q = &qs[o.q_idx as usize];
                    if !constant(q) {
                        return None;
                    }
                    let val = o.p[0] + o.k * q[0].sqrt();
                    return val.is_finite().then_some(val);
                }
                o.p[0].is_finite().then_some(o.p[0])
            };
            if let Some(av) = fixed(a, &self.l.qs) {
                let bv = if x.op < 15 { Some(0.0) } else { fixed(b, &self.l.qs) };
                if let Some(bv) = bv {
                    let r = numbers::<1>(x, k, &[av], &[bv], &[0.0], &[[0.0; 3]])[0];
                    if r.is_finite() {
                        v.p[0] = r;
                        return true;
                    }
                }
            }
        }
        if self.exact {
            match x.op {
                5..=8 if a.jet => {
                    v.jet = true;
                    v.bad = a.bad;
                    return true;
                }
                15..=18 if a.jet || b.jet => {
                    v.jet = true;
                    v.bad = a.bad || b.bad;
                    return true;
                }
                23 if k == 3 && (a.jet || b.jet) => {
                    v.jet = true;
                    v.bad = a.bad || b.bad;
                    return true;
                }
                9..=13 | 21 | 22 => return false,
                _ => {}
            }
        }
        match x.op {
            0 => v.p[0] = x.v,
            4 => {}
            1..=3 => {
                v.p[x.op as usize] = 1.0;
                v.deg = 1;
            }
            5 | 6 => {
                *v = *a;
                if x.op == 5 || k == 0 {
                    let (p, d) = times_deg(&a.p, a.deg, -1.0);
                    v.p = p;
                    v.deg = d;
                    v.k = -a.k;
                }
            }
            7 => {
                if k != 0 {
                    *v = *a;
                    if a.k != 0.0 {
                        ok = false;
                    } else {
                        let q_idx = self.l.push_q(a.p);
                        v.p = [0.0; 10];
                        v.deg = 0;
                        v.q_idx = q_idx;
                        v.k = 1.0;
                    }
                }
            }
            8 => {
                *v = *a;
                if a.k != 0.0 && a.deg == 0 && a.p[0] == 0.0 {
                    let q = *self.l.q_of(a);
                    let (p, d) = times_deg(&q, deg_of(&q), a.k * a.k);
                    v.p = p;
                    v.deg = d;
                    v.q_idx = NO_Q;
                    v.k = 0.0;
                } else if a.k != 0.0 {
                    ok = false;
                } else {
                    match square_poly_deg(&a.p, a.deg) {
                        Some((p, d)) => {
                            v.p = p;
                            v.deg = d;
                        }
                        None => ok = false,
                    }
                }
            }
            14 => v.p[0] = k as f64,
            15 | 16 => {
                let s = if x.op == 15 { 1.0 } else { -1.0 };
                if a.k != 0.0 && b.k != 0.0 && a.q_idx != b.q_idx && self.l.q_of(a) != self.l.q_of(b) {
                    ok = false;
                } else {
                    let (p, d) = add_deg(&a.p, a.deg, &b.p, b.deg, s);
                    v.p = p;
                    v.deg = d;
                    v.k = a.k + s * b.k;
                    v.q_idx = if v.k == 0.0 {
                        NO_Q
                    } else if a.k != 0.0 {
                        a.q_idx
                    } else {
                        b.q_idx
                    };
                }
                v.jet = a.jet || b.jet;
                v.bad = a.bad || b.bad;
            }
            17 => {
                if a.k != 0.0 && b.k != 0.0 {
                    ok = false;
                } else if a.k != 0.0 {
                    if b.deg != 0 {
                        ok = false;
                    } else {
                        let (p, d) = times_deg(&a.p, a.deg, b.p[0]);
                        v.p = p;
                        v.deg = d;
                        v.k = a.k * b.p[0];
                        v.q_idx = if v.k == 0.0 { NO_Q } else { a.q_idx };
                    }
                } else if b.k != 0.0 {
                    if a.deg != 0 {
                        ok = false;
                    } else {
                        let (p, d) = times_deg(&b.p, b.deg, a.p[0]);
                        v.p = p;
                        v.deg = d;
                        v.k = b.k * a.p[0];
                        v.q_idx = if v.k == 0.0 { NO_Q } else { b.q_idx };
                    }
                } else {
                    match mul_deg(&a.p, a.deg, &b.p, b.deg) {
                        Some((p, d)) => {
                            v.p = p;
                            v.deg = d;
                        }
                        None => ok = false,
                    }
                }
                v.jet = a.jet || b.jet;
                v.bad = a.bad || b.bad;
            }
            18 => {
                if b.k != 0.0 || b.deg != 0 || b.p[0] == 0.0 {
                    ok = false;
                } else {
                    let inv = 1.0 / b.p[0];
                    let (p, d) = times_deg(&a.p, a.deg, inv);
                    v.p = p;
                    v.deg = d;
                    v.k = a.k / b.p[0];
                    v.q_idx = if v.k == 0.0 { NO_Q } else { a.q_idx };
                }
                v.jet = a.jet || b.jet;
                v.bad = a.bad || b.bad;
            }
            19 | 20 => *v = if k == 0 { *a } else { *b },
            23 => {
                if k == 3 {
                    let sq = (a.k == 0.0 && b.k == 0.0).then(|| square_poly_deg(&a.p, a.deg).zip(square_poly_deg(&b.p, b.deg))).flatten();
                    match sq {
                        Some(((aa, _), (bb, _))) => {
                            let q_idx = self.l.push_q(add(aa, &bb, 1.0));
                            v.p = [0.0; 10];
                            v.deg = 0;
                            v.q_idx = q_idx;
                            v.k = 1.0;
                        }
                        None => ok = false,
                    }
                    v.jet = a.jet || b.jet;
                    v.bad = a.bad || b.bad;
                } else {
                    *v = if k == 1 || k == 4 { *a } else { *b };
                }
            }
            24 => *v = if k == 0 { *b } else { *c3 },
            _ => ok = false,
        }
        if v.k == 0.0 {
            v.q_idx = NO_Q;
        }
        if ok && v.k != 0.0 && v.deg > 1 {
            ok = false;
        }
        if ok && (!finite_deg(&v.p, v.deg) || !v.k.is_finite() || (v.k != 0.0 && !finite(self.l.q_of(v)))) {
            v.bad = true;
        }
        ok
    }
    pub(super) fn mono(&self, pp: &Pp, x: &Step, a: &Piece, b: &Piece) -> (i32, i32) {
        let sign = |p: &Piece| {
            if p.lo >= 0.0 {
                1
            } else if p.hi <= 0.0 {
                -1
            } else {
                0
            }
        };
        match x.op {
            5 => (-1, 0),
            7 => (if self.touches(pp, a) { 0 } else { 1 }, 0),
            8 => (sign(a), 0),
            9 | 14 => (1, 0),
            10 => ((a.lo > 0.0) as i32, 0),
            15 | 19 | 20 | 23 => (1, 1),
            16 => (1, -1),
            17 => (if x.a == x.b { sign(a) } else { sign(b) }, sign(a)),
            18 => {
                let ma = if b.lo > 0.0 {
                    1
                } else if b.hi < 0.0 {
                    -1
                } else {
                    0
                };
                (ma, if ma != 0 { -sign(a) } else { 0 })
            }
            _ => (0, 0),
        }
    }
    pub(super) fn bound(&self, x: &Step, k: i32, a: &Piece, b: &Piece, c3: &Piece, p: &mut Piece) {
        let inf = f64::INFINITY;
        let (mut lo, mut hi) = (-inf, inf);
        let sq = |l: f64, h: f64| -> (f64, f64) {
            (
                if l >= 0.0 {
                    l * l
                } else if h <= 0.0 {
                    h * h
                } else {
                    0.0
                },
                smax(l * l, h * h),
            )
        };
        let prod = |al: f64, ah: f64, bl: f64, bh: f64| -> (f64, f64) {
            let (mut lo, mut hi) = (inf, -inf);
            for mut w in [al * bl, al * bh, ah * bl, ah * bh] {
                if w.is_nan() {
                    w = 0.0;
                }
                lo = smin(lo, w);
                hi = smax(hi, w);
            }
            (lo, hi)
        };
        match x.op {
            0 => (lo, hi) = (x.v, x.v),
            1..=3 => {
                let i = x.op as usize - 1;
                (lo, hi) = (self.c[i] - self.h[i], self.c[i] + self.h[i]);
            }
            4 => (lo, hi) = (0.0, 0.0),
            5 => (lo, hi) = (-a.hi, -a.lo),
            6 => (lo, hi) = if k == 0 { (smax(-a.hi, 0.0), -a.lo) } else { (smax(a.lo, 0.0), a.hi) },
            7 => {
                (lo, hi) = if k == 0 { (0.0, 0.0) } else { (smax(a.lo, 0.0).sqrt(), smax(a.hi, 0.0).sqrt()) };
            }
            8 => (lo, hi) = sq(a.lo, a.hi),
            9 => (lo, hi) = (a.lo.exp(), a.hi.exp()),
            10 => {
                let l = |v: f64| if v > 0.0 { v.ln() } else { -inf };
                (lo, hi) = if k == 0 { (0.0, 0.0) } else { (l(a.lo), l(a.hi)) };
            }
            11 | 12 => (lo, hi) = (-1.0, 1.0),
            14 => (lo, hi) = (k as f64, k as f64),
            15 => (lo, hi) = (a.lo + b.lo, a.hi + b.hi),
            16 => (lo, hi) = (a.lo - b.hi, a.hi - b.lo),
            17 => (lo, hi) = if x.a == x.b { sq(a.lo, a.hi) } else { prod(a.lo, a.hi, b.lo, b.hi) },
            // (A divisor whose range holds 0 leaves the range unbounded: `_`.)
            18 if b.lo > 0.0 || b.hi < 0.0 => (lo, hi) = prod(a.lo, a.hi, 1.0 / b.hi, 1.0 / b.lo),
            19 => {
                let (w, o) = if k == 0 { (a, b) } else { (b, a) };
                (lo, hi) = (w.lo, smin(w.hi, o.hi));
            }
            20 => {
                let (w, o) = if k == 0 { (a, b) } else { (b, a) };
                (lo, hi) = (smax(w.lo, o.lo), w.hi);
            }
            21 => (lo, hi) = (-9.5, 9.5),
            22 if a.lo >= 0.0 => lo = 0.0,
            23 => {
                if k == 3 {
                    (lo, hi) = (smax(a.lo, 0.0).hypot(smax(b.lo, 0.0)), smax(a.hi, 0.0).hypot(smax(b.hi, 0.0)));
                } else if k < 3 {
                    let w = if k == 1 { a } else { b };
                    (lo, hi) = (smax(w.lo, 0.0), w.hi);
                } else {
                    let w = if k == 4 { a } else { b };
                    (lo, hi) = (smax(a.lo, b.lo), smin(w.hi, 0.0));
                }
            }
            24 => {
                let w = if k == 0 { b } else { c3 };
                (lo, hi) = (w.lo, w.hi);
            }
            _ => {}
        }
        // `prange` only tightens bounds for ops that combine algebraic polynomials (`Add`, `Sub`,
        // `Mul`, `Div`, `Square`, `Emax(k==3)`) or constant-folded transcendentals (`9..=13, 21, 22`).
        // Leaves (`Const`, `Var`, `Floor`), pass-throughs (`Neg`, `Abs`, `Min`, `Max`, `Select`),
        // and `Sqrt` already inherit tight bounds from operands.
        if !p.f.jet && !p.f.bad && !matches!(x.op, 0..=7 | 14 | 19 | 20 | 24) && (x.op != 23 || k == 3) {
            let (fl, fh) = self.range_one(&p.f);
            lo = smax(lo, fl);
            hi = smin(hi, fh);
        }
        p.lo = if lo.is_nan() { -inf } else { lo };
        p.hi = if hi.is_nan() { inf } else { hi };
    }
    /// Compute per-step mask `self.l.need_jet`: true only for steps that can ever become or feed
    /// a non-algebraic (jet) step or `atan2` branch decision. Pure-algebraic subtrees stay `false`
    /// so `piece()` skips `jet_step` with zero floating-point deviation from eager propagation.
    pub(super) fn mark_need_jet(&mut self) {
        let n = self.s.len();
        self.l.need_jet.clear();
        if self.exact {
            return;
        }
        // Track conservative algebraic class per step:
        // 0 = constant, 1 = affine, 2 = quadric (k == 0), 3 = affine + k*sqrt(quadric) (exact!),
        // 4 = may become jet.
        let mut cls = [0u8; 256];
        let mut cls_vec = Vec::new();
        let c: &mut [u8] = if n <= 256 {
            &mut cls[..n]
        } else {
            cls_vec.resize(n, 0);
            &mut cls_vec
        };
        let add_cls = |ca: u8, cb: u8| -> u8 {
            if ca == 0 {
                cb
            } else if cb == 0 {
                ca
            } else if ca <= 2 && cb <= 2 {
                ca.max(cb)
            } else if (ca == 3 && cb <= 1) || (cb == 3 && ca <= 1) {
                3
            } else {
                4
            }
        };
        let mut any_jet = false;
        for (i, x) in self.s.iter().enumerate() {
            let cl = match x.op {
                0 | 4 | 14 => 0,
                1..=3 => 1,
                5 | 6 => c[x.a as usize],
                7 => {
                    let ca = c[x.a as usize];
                    if ca == 0 {
                        0
                    } else if ca <= 2 {
                        // sqrt(poly) is exact Form { p: 0, q: poly, k: 1 }.
                        3
                    } else {
                        4
                    }
                }
                8 => {
                    let ca = c[x.a as usize];
                    if ca == 0 {
                        0
                    } else if ca == 1 {
                        2
                    } else {
                        4
                    }
                }
                15 | 16 => add_cls(c[x.a as usize], c[x.b as usize]),
                17 => {
                    let (ca, cb) = (c[x.a as usize], c[x.b as usize]);
                    if ca == 0 {
                        cb
                    } else if cb == 0 {
                        ca
                    } else if ca == 1 && cb == 1 {
                        2
                    } else {
                        4
                    }
                }
                18 => {
                    let (ca, cb) = (c[x.a as usize], c[x.b as usize]);
                    if cb == 0 { ca } else { 4 }
                }
                // `minmax` calls `less(a, b)` = `a - b`, which can form a jet only when `a - b` can.
                19 | 20 => add_cls(c[x.a as usize], c[x.b as usize]),
                // emax(a, b) takes sqrt(a^2 + b^2): exact Form (class 3) when a, b are <= affine,
                // else class 4 (`_`).
                23 if c[x.a as usize] <= 1 && c[x.b as usize] <= 1 => 3,
                24 => {
                    let (cb, cc) = (c[x.b as usize], c[x.c as usize]);
                    if cb == 3 && cc == 3 { 4 } else { cb.max(cc) }
                }
                _ => 4, // 9..=13 (exp/ln/sin/cos/tan), 21 (atan2), 22 (pow)
            };
            c[i] = cl;
            if cl == 4 {
                any_jet = true;
            }
        }
        if !any_jet {
            return;
        }
        // Any step with `cl == 4` (or operand of one) needs jets propagated to it.
        self.l.need_jet.resize(n, false);
        for i in (0..n).rev() {
            if c[i] == 4 {
                self.l.need_jet[i] = true;
            }
            if self.l.need_jet[i] {
                let x = self.s[i];
                if x.op >= 5 {
                    self.l.need_jet[x.a as usize] = true;
                }
                if x.op >= 15 {
                    self.l.need_jet[x.b as usize] = true;
                }
                if x.op == 24 {
                    self.l.need_jet[x.c as usize] = true;
                }
            }
        }
    }
}

#[test]
fn polar_samples_and_jet_agree_with_kernel_at_negative_zero() {
    let step = Step { op: 21, a: 0, b: 1, c: 0, v: 0.0 };
    let angle = crate::compiled::value_of(21, -0.0, -1.0, 0.0);
    for (k, expected) in [(1, angle), (2, angle - std::f64::consts::TAU)] {
        let (values, _) = numbers_axes(&step, k, (1, 0, 0), &[-0.0; 27], &[-1.0; 27], &[0.0; 27], &[[0.0; 3]; 27]);
        assert_eq!(values[0], expected);
        assert_eq!(numbers(&step, k, &[-0.0], &[-1.0], &[0.0], &[[0.0; 3]])[0], expected);
        assert_eq!(jet_step(&step, k, &jconst(-0.0), &jconst(-1.0), &jconst(0.0), &[0.0; 3])[0], expected);
    }
}

pub(super) fn numbers_axes<const N: usize>(x: &Step, k: i32, (ax_a, ax_b, ax_c): (u8, u8, u8), a: &[f64; N], b: &[f64; N], c3: &[f64; N], pt: &[[f64; 3]; N]) -> ([f64; N], u8) {
    let ax = match x.op {
        0 | 4 | 14 => 0,
        1..=3 => 1u8 << (x.op - 1),
        5 | 6 | 8 | 9 | 11 | 12 | 13 => ax_a,
        7 | 10 => {
            if k == 0 {
                0
            } else {
                ax_a
            }
        }
        15..=18 | 21 | 22 => ax_a | ax_b,
        19 | 20 => {
            if k == 0 {
                ax_a
            } else {
                ax_b
            }
        }
        23 => {
            if k == 3 {
                ax_a | ax_b
            } else if k == 1 || k == 4 {
                ax_a
            } else {
                ax_b
            }
        }
        24 => {
            if k == 0 {
                ax_b
            } else {
                ax_c
            }
        }
        _ => 0,
    };
    if ax == 0b111
        || matches!(x.op, 0..=4 | 6 | 14 | 19 | 20 | 24)
        || (ax != 0 && matches!(x.op, 5 | 8 | 15..=18))
        || (x.op == 23 && k != 3)
        || ((x.op == 7 || x.op == 10) && k == 0)
    {
        return (numbers(x, k, a, b, c3, pt), ax);
    }
    let mut out = [0.0; N];
    macro_rules! by_axes {
        (|$a:ident, $b:ident| $e:expr) => {
            fill_axes(ax, &mut out, |n| {
                let ($a, $b) = (a[n], b[n]);
                $e
            })
        };
    }
    match x.op {
        5 => by_axes!(|a, _b| -a),
        7 => by_axes!(|a, _b| a.sqrt()),
        8 => by_axes!(|a, _b| a * a),
        9 => by_axes!(|a, _b| a.exp()),
        10 => by_axes!(|a, _b| a.ln()),
        11 => by_axes!(|a, _b| a.sin()),
        12 => by_axes!(|a, _b| a.cos()),
        13 => by_axes!(|a, _b| a.tan()),
        15 => by_axes!(|a, b| a + b),
        16 => by_axes!(|a, b| a - b),
        17 => by_axes!(|a, b| a * b),
        18 => by_axes!(|a, b| if b != 0.0 { a / b } else { 0.0 }),
        21 => by_axes!(|a, b| polar_angle(x, k, a, b)),
        22 => by_axes!(|a, b| a.powf(b)),
        23 => by_axes!(|a, b| (a * a + b * b).sqrt()),
        _ => {}
    }
    (out, ax)
}

pub(super) fn numbers<const N: usize>(x: &Step, k: i32, a: &[f64; N], b: &[f64; N], c3: &[f64; N], pt: &[[f64; 3]; N]) -> [f64; N] {
    macro_rules! each {
        (|$a:ident, $b:ident| $e:expr) => {
            std::array::from_fn(|n| {
                let ($a, $b) = (a[n], b[n]);
                $e
            })
        };
    }
    match x.op {
        0 => [x.v; N],
        1..=3 => std::array::from_fn(|n| pt[n][x.op as usize - 1]),
        4 => [0.0; N],
        5 => each!(|a, _b| -a),
        6 if k == 0 => each!(|a, _b| -a),
        6 => *a,
        7 if k == 0 => [0.0; N],
        7 => each!(|a, _b| a.sqrt()),
        8 => each!(|a, _b| a * a),
        9 => each!(|a, _b| a.exp()),
        10 if k == 0 => [0.0; N],
        10 => each!(|a, _b| a.ln()),
        11 => each!(|a, _b| a.sin()),
        12 => each!(|a, _b| a.cos()),
        13 => each!(|a, _b| a.tan()),
        14 => [k as f64; N],
        15 => each!(|a, b| a + b),
        16 => each!(|a, b| a - b),
        17 => each!(|a, b| a * b),
        18 => each!(|a, b| if b != 0.0 { a / b } else { 0.0 }),
        19 | 20 if k == 0 => *a,
        19 | 20 => *b,
        21 => each!(|a, b| polar_angle(x, k, a, b)),
        22 => each!(|a, b| a.powf(b)),
        23 if k == 3 => each!(|a, b| (a * a + b * b).sqrt()),
        23 if k == 1 || k == 4 => *a,
        23 => *b,
        24 if k == 0 => *b,
        24 => *c3,
        _ => [0.0; N],
    }
}
