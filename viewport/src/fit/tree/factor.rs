//! A piece known as a product of others (`factor`): its sign their signs' parity, and a sine's
//! or cosine's by the waves its argument spans, where its own form is too rough to decide.

use super::super::Step;
use super::super::algebra::{Form, affine, c_int, combine, constant, finite, smax, smin};
use super::*;
use std::f64::consts::PI;

impl TreeBuilder<'_> {
    fn fac_id(&mut self, idx: u32, is_x: bool, inv: bool) -> i32 {
        if let Some(n) = self.l.facs.iter().position(|f| f.idx == idx && f.is_x == is_x && f.inv == inv) {
            return n as i32;
        }
        self.l.facs.push(Fac { idx, is_x, inv });
        self.l.facs.len() as i32 - 1
    }
    /// Fill only the used prefix. Most pieces supply a single factor.
    #[inline]
    pub(super) fn factors_into(&mut self, q: &Piece, r: R, buf: &mut [i32]) -> Option<(f64, usize)> {
        if !q.own {
            let s = self.l.facs_of(q);
            let n = s.len();
            if n > buf.len() {
                return None;
            }
            buf[..n].copy_from_slice(s);
            return Some((q.coef, n));
        }
        if r == NO_PIECE {
            return None;
        }
        // Assign the ID even on overflow. Later products expand in ID order.
        let id = self.fac_id(r, false, false);
        *buf.first_mut()? = id;
        Some((1.0, 1))
    }
    fn expand(&self, pp: &Pp, coef: f64, ids: &[i32]) -> Option<Form> {
        let mut out = Form::number(coef);
        for &id in ids {
            let f = self.l.facs[id as usize];
            let q = if f.is_x { &self.l.x[f.idx as usize] } else { pp.get(f.idx) };
            if f.inv || q.f.jet || q.f.bad {
                return None;
            }
            let qf = self.l.form_of(&q.f);
            out = combine(&out, &qf, 17)?;
        }
        (finite(&out.p) && finite(&out.q) && (out.k == 0.0 || affine(&out.p))).then_some(out)
    }
    /// Cap factor multiset length so deep chains of squares/multiplies cannot grow `p.fac`
    /// exponentially (2^d); returning early leaves `p.own = true`, the existing sound fallback.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn factor(&mut self, pp: &Pp, x: &Step, k: i32, a: &Piece, ar: R, b: &Piece, br: R, p: &mut Piece) {
        const MAX_FACTORS: usize = 64;
        p.own = true;
        p.fac_off = 0;
        p.fac_len = 0;
        if !p.f.jet && !p.f.bad && p.f.k == 0.0 && p.f.deg == 0 {
            p.own = false;
            p.coef = p.f.p[0];
            return;
        }
        if !p.f.jet {
            return;
        }
        let mut fa = [0; MAX_FACTORS];
        match x.op {
            5 | 6 => {
                let Some((ca, na)) = self.factors_into(a, ar, &mut fa) else { return };
                p.coef = if x.op == 5 || k == 0 { -ca } else { ca };
                (p.fac_off, p.fac_len) = self.l.push_facs(&fa[..na]);
            }
            8 => {
                let Some((ca, na)) = self.factors_into(a, ar, &mut fa) else { return };
                if na * 2 > MAX_FACTORS {
                    return;
                }
                p.coef = ca * ca;
                fa.copy_within(0..na, na);
                (p.fac_off, p.fac_len) = self.l.push_facs(&fa[..na * 2]);
            }
            17 | 18 => {
                let Some((ca, na)) = self.factors_into(a, ar, &mut fa) else { return };
                let Some((mut cb, nb)) = self.factors_into(b, br, &mut fa[na..]) else { return };
                if x.op == 18 {
                    if cb == 0.0 {
                        return;
                    }
                    cb = 1.0 / cb;
                    for id in &mut fa[na..na + nb] {
                        let f = self.l.facs[*id as usize];
                        *id = self.fac_id(f.idx, f.is_x, !f.inv);
                    }
                }
                p.coef = ca * cb;
                (p.fac_off, p.fac_len) = self.l.push_facs(&fa[..na + nb]);
            }
            15 | 16 => {
                if a.own && b.own && ar != br {
                    return;
                }
                let Some((ca, na)) = self.factors_into(a, ar, &mut fa) else { return };
                let mut fb = [0; MAX_FACTORS];
                let Some((cb, nb)) = self.factors_into(b, br, &mut fb) else { return };
                fa[..na].sort_unstable();
                fb[..nb].sort_unstable();
                let mut both = [0i32; MAX_FACTORS];
                let mut nb_both = 0usize;
                let (mut i, mut j) = (0, 0);
                while i < na && j < nb {
                    if fa[i] < fb[j] {
                        i += 1;
                    } else if fb[j] < fa[i] {
                        j += 1;
                    } else {
                        both[nb_both] = fa[i];
                        nb_both += 1;
                        i += 1;
                        j += 1;
                    }
                }
                if nb_both == 0 {
                    return;
                }
                let diff = |src: &[i32], rem: &[i32]| -> ([i32; MAX_FACTORS], usize) {
                    let (mut out, mut no, mut k) = ([0i32; MAX_FACTORS], 0usize, 0usize);
                    for &v in src {
                        if k < rem.len() && rem[k] == v {
                            k += 1;
                        } else {
                            out[no] = v;
                            no += 1;
                        }
                    }
                    (out, no)
                };
                let (ra, nra) = diff(&fa[..na], &both[..nb_both]);
                let (rb, nrb) = diff(&fb[..nb], &both[..nb_both]);
                let Some(aa) = self.expand(pp, ca, &ra[..nra]) else { return };
                let Some(bb) = self.expand(pp, cb, &rb[..nrb]) else { return };
                let Some(s) = combine(&aa, &bb, x.op) else { return };
                if s.k != 0.0 && !affine(&s.p) {
                    return;
                }
                if s.k == 0.0 && constant(&s.p) {
                    p.coef = s.p[0];
                } else {
                    if nb_both >= MAX_FACTORS {
                        return;
                    }
                    let mut r = Piece { f: self.l.one_from_form(s), ..Default::default() };
                    (r.lo, r.hi) = self.range_one(&r.f);
                    self.l.x.push(r);
                    let id = self.fac_id(self.l.x.len() as u32 - 1, true, false);
                    both[nb_both] = id;
                    nb_both += 1;
                    p.coef = 1.0;
                }
                (p.fac_off, p.fac_len) = self.l.push_facs(&both[..nb_both]);
            }
            _ => return,
        }
        p.own = false;
    }
    pub(super) fn wave(&mut self, pp: &Pp, p: &Piece) -> i32 {
        let a = pp.get(p.via_idx);
        let Some((lo, hi)) = self.spread(pp, a, 8.0 * PI) else { return 0 };
        let shift = if p.via_op == 12 { PI / 2.0 } else { 0.0 };
        let n0 = c_int(((lo - shift) / PI).ceil());
        let n1 = c_int(((hi - shift) / PI).floor());
        let under = shift + n0 as f64 * PI - PI / 2.0;
        let w = if p.via_op == 12 { under.cos() } else { under.sin() };
        let mut acc = ((w < 0.0) != p.via_flip) as i32;
        let mut n = n0;
        while n <= n1 && !self.failed {
            let t = self.neg_of(pp, a, shift + n as f64 * PI);
            let t = self.mk(5, t, 0);
            acc = self.xor(acc, t);
            n += 1;
        }
        if self.failed { 0 } else { acc }
    }
    /// The values `a` takes over the box, its misfit allowed for, where they span less than
    /// `most`; else the build fails.
    pub(super) fn spread(&mut self, pp: &Pp, a: &Piece, most: f64) -> Option<(f64, f64)> {
        if a.f.bad {
            self.fail(1);
            return None;
        }
        if a.f.jet {
            self.by_jet();
            if self.failed {
                return None;
            }
        }
        let off = if a.f.jet { 2.0 * self.misfit(pp, a) } else { 0.0 };
        let (lo, hi) = self.range_one(&a.f);
        let (lo, hi) = (smax(lo - off, a.lo), smin(hi + off, a.hi));
        if !(hi - lo < most) {
            self.fail(if off > 1.0 { 4 } else { 3 });
            return None;
        }
        Some((lo, hi))
    }
    fn xor(&mut self, acc: i32, t: i32) -> i32 {
        let na = self.mk(5, acc, 0);
        let right = self.mk(3, na, t);
        let nt = self.mk(5, t, 0);
        let left = self.mk(3, acc, nt);
        self.mk(4, left, right)
    }
    pub(super) fn parity(&mut self, pp: &Pp, p: &Piece) -> i32 {
        if p.coef.is_nan() || p.coef == 0.0 {
            return 0;
        }
        let mut keys: Vec<(bool, u32)> = self
            .l
            .facs_of(p)
            .iter()
            .map(|&id| {
                let f = self.l.facs[id as usize];
                (!f.is_x, f.idx)
            })
            .collect();
        keys.sort_unstable();
        let mut acc = (p.coef < 0.0) as i32;
        let mut n = 0;
        while n < keys.len() && !self.failed {
            let mut m = n;
            while m < keys.len() && keys[m] == keys[n] {
                m += 1;
            }
            if (m - n) & 1 == 1 {
                let (not_x, idx) = keys[n];
                let t = if !not_x {
                    let q = self.l.x[idx as usize].clone();
                    self.neg_of(pp, &q, 0.0)
                } else {
                    self.neg_of(pp, pp.get(idx), 0.0)
                };
                acc = self.xor(acc, t);
            }
            n = m;
        }
        if self.failed { 0 } else { acc }
    }
}
