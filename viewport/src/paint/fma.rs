use crate::compiled::{Step, plain};
use crate::repeat::bound;
use ink_core::interval::{self, I};

#[target_feature(enable = "fma")]
pub(super) unsafe fn eval_prune_fma(code: &[Step], lo: [f32; 3], hi: [f32; 3], v: &mut Vec<I>, err: &mut Vec<f64>, rep: &mut Vec<u32>) {
    const TINY: f64 = f64::MIN_POSITIVE * (1u64 << 54) as f64;
    const ROUND: f64 = crate::repeat::ROUND;
    const UNDERFLOW: f64 = f32::MIN_POSITIVE as f64;
    const OVERFLOW: f64 = f32::MAX as f64;
    #[inline(always)]
    fn mag(i: I) -> f64 {
        i.lo.abs().max(i.hi.abs())
    }
    #[inline(always)]
    #[allow(clippy::neg_cmp_op_on_partial_ord)]
    fn down(r: f64, e: f64) -> f64 {
        let bits = r.to_bits();
        let abs = bits & 0x7fff_ffff_ffff_ffff;
        if abs.wrapping_sub(1) < 0x7fef_ffff_ffff_ffff {
            let step = u64::from(!(e >= 0.0));
            let next = if (bits as i64) >= 0 { bits.wrapping_sub(step) } else { bits.wrapping_add(step) };
            f64::from_bits(next)
        } else {
            std::hint::select_unpredictable(e >= 0.0, r, r.next_down())
        }
    }
    #[inline(always)]
    #[allow(clippy::neg_cmp_op_on_partial_ord)]
    fn up(r: f64, e: f64) -> f64 {
        let bits = r.to_bits();
        let abs = bits & 0x7fff_ffff_ffff_ffff;
        if abs.wrapping_sub(1) < 0x7fef_ffff_ffff_ffff {
            let step = u64::from(!(e <= 0.0));
            let next = if (bits as i64) >= 0 { bits.wrapping_add(step) } else { bits.wrapping_sub(step) };
            f64::from_bits(next)
        } else {
            std::hint::select_unpredictable(e <= 0.0, r, r.next_up())
        }
    }
    #[inline(always)]
    fn sum_err(x: f64, y: f64) -> (f64, f64) {
        let s = x + y;
        let v = s - x;
        (s, (x - (s - v)) + (y - v))
    }
    #[inline(always)]
    fn add_o(a: I, b: I) -> I {
        let ((lo, el), (hi, eh)) = (sum_err(a.lo, b.lo), sum_err(a.hi, b.hi));
        I::new(down(lo, el), up(hi, eh))
    }
    #[inline(always)]
    fn prod_err_nz(x: f64, y: f64) -> (f64, f64) {
        let p = x * y;
        (p, if p.abs() >= TINY { x.mul_add(y, -p) } else { f64::NAN })
    }
    #[inline(always)]
    fn prod_err(x: f64, y: f64) -> (f64, f64) {
        if x == 0.0 || y == 0.0 { (0.0, 0.0) } else { prod_err_nz(x, y) }
    }
    #[inline(always)]
    fn mul_o(a: I, b: I) -> I {
        if a.lo == a.hi || b.lo == b.hi {
            let (c, r) = if a.lo == a.hi { (a.lo, b) } else { (b.lo, a) };
            if c == 0.0 {
                return I::point(0.0);
            }
            if c == 1.0 {
                return r;
            }
            let (x, y) = if c > 0.0 { (r.lo, r.hi) } else { (r.hi, r.lo) };
            let ((p, ep), (q, eq)) = (prod_err(c, x), prod_err(c, y));
            return I::new(down(p, ep), up(q, eq));
        }
        let (s, r) = if a.lo >= 0.0 || a.hi <= 0.0 { (a, b) } else { (b, a) };
        if s.lo >= 0.0 {
            let (p, ep) = prod_err(if r.lo < 0.0 { s.hi } else { s.lo }, r.lo);
            let (q, eq) = prod_err(if r.hi < 0.0 { s.lo } else { s.hi }, r.hi);
            return I::new(down(p, ep), up(q, eq));
        }
        if s.hi <= 0.0 {
            let (p, ep) = prod_err(if r.hi < 0.0 { s.hi } else { s.lo }, r.hi);
            let (q, eq) = prod_err(if r.lo < 0.0 { s.lo } else { s.hi }, r.lo);
            return I::new(down(p, ep), up(q, eq));
        }
        if !(a.lo < 0.0 && a.hi > 0.0 && b.lo < 0.0 && b.hi > 0.0) {
            return I::ENTIRE;
        }
        let (p0, e0) = prod_err_nz(a.lo, b.hi);
        let (p1, e1) = prod_err_nz(a.hi, b.lo);
        let (p2, e2) = prod_err_nz(a.lo, b.lo);
        let (p3, e3) = prod_err_nz(a.hi, b.hi);
        I::new(down(p0, e0).min(down(p1, e1)), up(p2, e2).max(up(p3, e3)))
    }
    #[inline(always)]
    fn quot_err(x: f64, y: f64) -> (f64, f64) {
        if x == 0.0 {
            return (x / y, 0.0);
        }
        let q = x / y;
        let ok = x.abs() >= TINY && q.abs() >= f64::MIN_POSITIVE && q.is_finite() && y.is_finite();
        (q, if ok { (-q).mul_add(y, x) * y.signum() } else { f64::NAN })
    }
    #[inline(always)]
    fn div_o(a: I, b: I) -> I {
        if b.lo == 0.0 && b.hi == 0.0 {
            return I::point(0.0);
        }
        if b.lo <= 0.0 && b.hi >= 0.0 {
            return I::ENTIRE;
        }
        let (a, b) = if b.hi < 0.0 { (I::new(-a.hi, -a.lo), I::new(-b.hi, -b.lo)) } else { (a, b) };
        let (lo, el) = quot_err(a.lo, if a.lo >= 0.0 { b.hi } else { b.lo });
        let (hi, eh) = quot_err(a.hi, if a.hi >= 0.0 { b.lo } else { b.hi });
        I::new(down(lo, el), up(hi, eh))
    }
    #[inline(always)]
    fn sqrt_o(a: I) -> I {
        let root = |x: f64| {
            let r = x.max(0.0).sqrt();
            (
                r,
                if x == 0.0 {
                    0.0
                } else if x >= TINY && x.is_finite() {
                    (-r).mul_add(r, x)
                } else {
                    f64::NAN
                },
            )
        };
        let ((lo, el), (hi, eh)) = (root(a.lo), root(a.hi));
        I::new(down(lo, el).max(0.0), up(hi, eh))
    }
    #[inline(always)]
    fn square_o(a: I) -> I {
        let m = if a.lo >= 0.0 {
            a
        } else if a.hi <= 0.0 {
            I::new(-a.hi, -a.lo)
        } else {
            I::new(0.0, (-a.lo).max(a.hi))
        };
        let ((lo, el), (hi, eh)) = (prod_err(m.lo, m.lo), prod_err(m.hi, m.hi));
        I::new(down(lo, el).max(0.0), up(hi, eh))
    }
    #[inline(always)]
    fn cap_err(r: I, e: f64) -> f64 {
        if e.is_nan() || (mag(r) + e).partial_cmp(&OVERFLOW) != Some(std::cmp::Ordering::Less) { f64::INFINITY } else { e }
    }
    let bx = [I::new(lo[0] as f64, hi[0] as f64), I::new(lo[1] as f64, hi[1] as f64), I::new(lo[2] as f64, hi[2] as f64)];
    let n = code.len();
    v.resize(n, I::point(0.0));
    err.resize(n, 0.0);
    rep.clear();
    rep.extend(0..n as u32);
    for (k, s) in code.iter().enumerate() {
        let (a, b, c) = (s.a as usize, s.b as usize, s.c as usize);
        let (r, e, take) = match s.op {
            0 => (I::point(plain(s.v) as f64), 0.0, None),
            1 => (bx[0], 0.0, None),
            2 => (bx[1], 0.0, None),
            3 => (bx[2], 0.0, None),
            5 => {
                let va = v[a];
                let r = I::new(-va.hi, -va.lo);
                (r, cap_err(r, err[a]), None)
            }
            6 => {
                let va = v[a];
                let r = if va.lo >= 0.0 {
                    va
                } else if va.hi <= 0.0 {
                    I::new(-va.hi, -va.lo)
                } else {
                    I::new(0.0, (-va.lo).max(va.hi))
                };
                (r, cap_err(r, err[a]), None)
            }
            7 => {
                let (va, ea) = (v[a], err[a]);
                let r = sqrt_o(va);
                let l = va.lo - ea;
                let e = if l > 0.0 { ea / (2.0 * l.sqrt()) } else { f64::INFINITY };
                (r, cap_err(r, e.min(ea.sqrt()) + ROUND * mag(r) + UNDERFLOW), None)
            }
            8 => {
                let (va, ea) = (v[a], err[a]);
                let r = square_o(va);
                (r, cap_err(r, ea * (2.0 * mag(va) + ea) + ROUND * mag(r) + UNDERFLOW), None)
            }
            15 => {
                let r = add_o(v[a], v[b]);
                (r, cap_err(r, err[a] + err[b] + ROUND * mag(r) + UNDERFLOW), None)
            }
            16 => {
                let vb = v[b];
                let r = add_o(v[a], I::new(-vb.hi, -vb.lo));
                (r, cap_err(r, err[a] + err[b] + ROUND * mag(r) + UNDERFLOW), None)
            }
            17 => {
                let (va, ea, vb, eb) = (v[a], err[a], v[b], err[b]);
                let r = mul_o(va, vb);
                (r, cap_err(r, ea * mag(vb) + eb * mag(va) + ea * eb + ROUND * mag(r) + UNDERFLOW), None)
            }
            18 => {
                let (va, ea, vb, eb) = (v[a], err[a], v[b], err[b]);
                let r = div_o(va, vb);
                let low = if vb.lo > 0.0 { vb.lo - eb } else { -vb.hi - eb };
                let e = if low > 0.0 { (ea + mag(r) * eb) / low } else { f64::INFINITY };
                (r, cap_err(r, e + ROUND * mag(r) + UNDERFLOW), None)
            }
            19 => {
                let (va, vb, ea, eb) = (v[a], v[b], err[a], err[b]);
                let take = if va.hi + ea <= vb.lo - eb {
                    Some(a)
                } else if vb.hi + eb <= va.lo - ea {
                    Some(b)
                } else {
                    None
                };
                (I::new(va.lo.min(vb.lo), va.hi.min(vb.hi)), ea.max(eb), take)
            }
            20 => {
                let (va, vb, ea, eb) = (v[a], v[b], err[a], err[b]);
                let take = if va.lo - ea >= vb.hi + eb {
                    Some(a)
                } else if vb.lo - eb >= va.hi + ea {
                    Some(b)
                } else {
                    None
                };
                (I::new(va.lo.max(vb.lo), va.hi.max(vb.hi)), ea.max(eb), take)
            }
            24 => {
                let (x, y) = (code[rep[b] as usize], code[rep[c] as usize]);
                let alike = rep[b] == rep[c] || x.op == 0 && y.op == 0 && plain(x.v).to_bits() == plain(y.v).to_bits();
                let take = if alike || v[a].hi + err[a] < 0.0 {
                    Some(b)
                } else if v[a].lo - err[a] >= 0.0 {
                    Some(c)
                } else {
                    None
                };
                let q = code[a];
                let r = match (q.op == 16).then(|| (rep[q.a as usize], rep[q.b as usize])) {
                    Some(d) if d == (rep[b], rep[c]) => I::new(v[b].lo.min(v[c].lo), v[b].hi.min(v[c].hi)),
                    Some(d) if d == (rep[c], rep[b]) => I::new(v[b].lo.max(v[c].lo), v[b].hi.max(v[c].hi)),
                    _ => interval::select(I::new(v[a].lo - err[a], v[a].hi + err[a]), v[b], v[c]).0,
                };
                (r, err[b].max(err[c]), take)
            }
            9..=14 | 21..=23 => {
                let (r, e) = bound(s.op as u8, (v[a], err[a]), if s.op < 15 { (v[a], err[a]) } else { (v[b], err[b]) });
                (r, e, None)
            }
            _ => (I::ENTIRE, f64::INFINITY, None),
        };
        match take {
            Some(j) => {
                rep[k] = rep[j];
                v[k] = v[j];
                err[k] = err[j];
            }
            None => {
                v[k] = r;
                err[k] = if e.is_nan() { f64::INFINITY } else { e };
            }
        }
    }
}
