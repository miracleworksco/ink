//! A step's pieces: its operands' combined, a piece for each branch a kink can take, and each
//! with the decisions it is made under.

use super::super::Step;
use super::super::algebra::*;
use super::*;

impl TreeBuilder<'_> {
    /// Push `d` plus `e` inserted in sorted kink order into `self.l.decs`; `None` if `e` clashes.
    #[inline]
    fn push_dec_with(&mut self, d: &[Dec], e: Dec) -> Option<(u32, u32)> {
        let mut i = 0;
        while i < d.len() && d[i].kink < e.kink {
            i += 1;
        }
        if i < d.len() && d[i].kink == e.kink {
            return (d[i].branch == e.branch).then(|| self.l.push_decs(d));
        }
        let off = self.l.decs.len() as u32;
        self.l.decs.extend_from_slice(&d[..i]);
        self.l.decs.push(e);
        self.l.decs.extend_from_slice(&d[i..]);
        Some((off, d.len() as u32 + 1))
    }
    #[allow(clippy::too_many_arguments)]
    fn piece(
        &mut self,
        pp: &Pp,
        cur: &mut Vec<Piece>,
        i: usize,
        k: i32,
        d: &[Dec],
        node: i32,
        decided: bool,
        (a, ar): (&Piece, R),
        (b, br): (&Piece, R),
        (c3, cr): (&Piece, R),
        kink: i32,
    ) {
        if node == 0 || self.failed {
            return;
        }
        let x = self.s[i];
        let (d_off, d_len) = if decided {
            self.l.push_decs(d)
        } else {
            let kk = if kink < 0 { i as i32 } else { self.s.len() as i32 + kink };
            let Some(span) = self.push_dec_with(d, Dec::new(kk, k, node)) else { return };
            span
        };
        cur.push(Piece { d_off, d_len, ..Default::default() });
        let p = cur.last_mut().unwrap();
        p.step_idx = i as u32;
        p.ek = k;
        p.ea = if x.op >= 5 { ar } else { NO_PIECE };
        p.eb = if x.op >= 15 { br } else { NO_PIECE };
        p.ec = if x.op == 24 { cr } else { NO_PIECE };
        // Only propagate 2-jets for steps marked `need_jet` (exact bit-identical jets where any
        // non-algebraic or sqrt-containing op can consume them; skipped on pure-algebraic trees).
        let jet = self.needs_jet(i);
        self.form_into(&x, k, (a, b, c3), jet, true, p);
        self.bound(&x, k, a, b, c3, p);
        if !self.exact {
            if x.op == 24 {
                p.own = b.own;
                p.coef = b.coef;
                p.fac_off = b.fac_off;
                p.fac_len = b.fac_len;
                if b.own
                    && p.f.jet
                    && let Some((coef, fac, nf)) = self.factors_buf(b, br)
                {
                    p.coef = coef;
                    (p.fac_off, p.fac_len) = self.l.push_facs(&fac[..nf]);
                    p.own = false;
                }
            } else if p.f.jet {
                self.factor(pp, &x, k, a, ar, b, br, p);
            } else if !p.f.bad && p.f.k == 0.0 && p.f.deg == 0 {
                p.own = false;
                p.coef = p.f.p[0];
            }
        }
        if (x.op == 11 || x.op == 12 || (x.op == 7 && k == 1)) && p.f.jet {
            if ar != NO_PIECE {
                p.via_op = x.op;
                p.via_idx = ar;
            }
        } else if x.op == 5 && a.via_op != 0 {
            p.via_op = a.via_op;
            p.via_idx = a.via_idx;
            p.via_flip = !a.via_flip;
        } else if x.op == 24 && b.via_op != 0 {
            p.via_op = b.via_op;
            p.via_idx = b.via_idx;
            p.via_flip = b.via_flip;
        }
        if cur.len() > 48 {
            self.fail(3);
        }
    }
    /// The step's form over its operands' (`algebra_one_into`); where it has none, exact, an
    /// unknown jet, else its 2-jet at `pt_ei` made global. Its jet kept where `jet` asks (its
    /// constant's where `fold` and the form is one).
    #[inline]
    fn form_into(&mut self, x: &Step, k: i32, (a, b, c3): (&Piece, &Piece, &Piece), jet: bool, fold: bool, p: &mut Piece) {
        if self.algebra_one_into(x, k, &a.f, &b.f, &c3.f, &mut p.f) {
            if jet {
                let j = if fold && !p.f.jet && !p.f.bad && p.f.k == 0.0 && p.f.deg == 0 {
                    jconst(p.f.p[0])
                } else {
                    jet_step(x, k, self.l.jet_of(a), self.l.jet_of(b), self.l.jet_of(c3), &self.pt_ei)
                };
                p.j_idx = self.l.push_jet(j);
            }
        } else if self.exact {
            p.f = One { jet: true, ..Default::default() };
        } else {
            let j = jet_step(x, k, self.l.jet_of(a), self.l.jet_of(b), self.l.jet_of(c3), &self.pt_ei);
            let gp = to_global(&j, &self.pt_ei);
            let gd = deg_of(&gp);
            p.f = One { p: gp, k: 0.0, q_idx: NO_Q, deg: gd, jet: true, bad: !finite(&j) };
            p.j_idx = self.l.push_jet(j);
        }
    }
    /// Step `i` feeds a jet (`mark_need_jet`).
    #[inline(always)]
    fn needs_jet(&self, i: usize) -> bool {
        !self.l.need_jet.is_empty() && self.l.need_jet[i]
    }
    pub(super) fn below(&mut self, pp: &Pp, a: R, b: R) -> i32 {
        let d = self.less(pp, a, b);
        self.neg_of(pp, &d, 0.0)
    }
    fn less(&mut self, pp: &Pp, ar: R, br: R) -> Piece {
        let (a, b) = (pp.get(ar), pp.get(br));
        let sub = Step { op: 16, ..Default::default() };
        let mut d = Piece { step_idx: STEP_SUB, ea: ar, eb: br, ..Default::default() };
        d.lo = a.lo - b.hi;
        d.hi = a.hi - b.lo;
        if d.lo.is_nan() {
            d.lo = f64::NEG_INFINITY;
        }
        if d.hi.is_nan() {
            d.hi = f64::INFINITY;
        }
        let jet = !self.l.need_jet.is_empty() && (a.j_idx != u32::MAX || b.j_idx != u32::MAX);
        self.form_into(&sub, 0, (a, b, a), jet, false, &mut d);
        d
    }
    pub(super) fn touches(&self, pp: &Pp, a: &Piece) -> bool {
        if self.exact || !(a.lo >= 0.0) || !a.f.jet || a.f.bad || !(self.l.jet_of(a)[0] > 0.0) {
            return false;
        }
        let (lo, _) = self.range_one(&a.f);
        lo - 2.0 * self.misfit(pp, a) <= 0.0
    }
    fn fold(&mut self, pp: &Pp, cur: &mut Vec<Piece>, i: usize, d: &[Dec], a: &Piece) -> bool {
        let rj = jsqrt(self.l.jet_of(a));
        if !finite(&rj) {
            return false;
        }
        let mut r = Piece { j_idx: self.l.push_jet(rj), ..Piece::default() };
        r.f.p = to_global(&rj, &self.pt_ei);
        r.f.deg = deg_of(&r.f.p);
        r.f.jet = true;
        let Some(input) = self.outer_samples(pp, a) else { return false };
        let values = {
            let pt = self.l.pt.borrow();
            std::array::from_fn(|n| {
                let [x, y, z] = pt[n];
                let radius = smax(input[n], 0.0).sqrt();
                if pval(&r.f.p, x, y, z) < 0.0 { -radius } else { radius }
            })
        };
        self.keep_outer(&r, values);
        let slope = (rj[1] * rj[1] + rj[2] * rj[2] + rj[3] * rj[3]).sqrt();
        if !(self.misfit(pp, &r) <= self.tol * smax(slope, 1e-12)) {
            return false;
        }
        self.by_jet();
        let rf = self.l.form_of(&r.f);
        let t = self.neg(&rf);
        for k in 0..2 {
            let node = if k != 0 { self.mk(5, t, 0) } else { t };
            if node == 0 {
                continue;
            }
            let mut p = r.clone();
            let (d_off, d_len) = if t >= 2 { self.push_dec_with(d, Dec::new(i as i32, k, node)).unwrap_or_else(|| self.l.push_decs(d)) } else { self.l.push_decs(d) };
            (p.d_off, p.d_len) = (d_off, d_len);
            if k == 0 {
                p.j_idx = self.l.push_jet(times(rj, -1.0));
                p.f.p = times(r.f.p, -1.0);
                self.keep_outer(&p, values.map(|v| -v));
            }
            p.lo = 0.0;
            p.hi = smax(a.hi, 0.0).sqrt();
            cur.push(p);
        }
        true
    }
    fn order(&mut self, pp: &Pp, ar: R, br: R) -> i32 {
        let (a, b) = (pp.get(ar), pp.get(br));
        if a.hi <= b.lo {
            return 1;
        }
        if b.hi < a.lo {
            return 0;
        }
        let df = self.less(pp, ar, br);
        // (Unknown: an exact tree keeps both, and fails where the two are told apart, `below`.)
        if df.f.bad || (self.exact && df.f.jet) {
            return -1;
        }
        let off = if df.f.jet { 2.0 * self.misfit(pp, &df) } else { 0.0 };
        let (lo, hi) = self.range_one(&df.f);
        let r = if hi + off < 0.0 {
            1
        } else if lo - off > 0.0 {
            0
        } else {
            -1
        };
        if df.f.jet && r >= 0 {
            self.by_jet();
        }
        r
    }
    fn minmax(&mut self, pp: &Pp, cur: &mut Vec<Piece>, i: usize) {
        if self.failed {
            return;
        }
        let x = self.s[i];
        let is_min = x.op == 19;
        let mut made: [Vec<Piece>; 2] = [std::mem::take(&mut self.l.made0), std::mem::take(&mut self.l.made1)];
        made[0].clear();
        made[1].clear();
        let mut lost_n = [0usize; 2];
        for side in 0..2 {
            let (sn, on) = if side != 0 { (x.b, x.a) } else { (x.a, x.b) };
            let (s_off, s_len) = pp.span(sn as usize);
            let (o_off, o_len) = pp.span(on as usize);
            for n in 0..s_len {
                let me = s_off + n;
                let piece = pp.get(me);
                let (mut met, mut lost) = (false, true);
                for m in 0..o_len {
                    let them = o_off + m;
                    let o = pp.get(them);
                    if piece.d_len > 0 && o.d_len > 0 && Self::apart(self.l.decs_of(piece), self.l.decs_of(o), false) {
                        continue;
                    }
                    met = true;
                    let u = if lost { if side != 0 { self.order(pp, me, them) } else { self.order(pp, them, me) } } else { -1 };
                    lost = lost && u >= 0 && ((side == 0) == if is_min { u == 1 } else { u == 0 });
                }
                if !met {
                    continue;
                }
                let mut q = piece.clone();
                let mut e = Dec::new(i as i32, side as i32, 1);
                e.free = true;
                e.any = is_min;
                e.na = x.a as i32;
                e.nb = x.b as i32;
                e.own_idx = me;
                e.lost = lost;
                lost_n[side] += lost as usize;
                let (po, pl) = (piece.d_off as usize, piece.d_len as usize);
                // Insert `e` in sorted kink order into `self.l.decs` without mutating `piece`'s slice.
                let mut pos = 0;
                while pos < pl && self.l.decs[po + pos].kink < e.kink {
                    pos += 1;
                }
                if pos < pl && self.l.decs[po + pos].kink == e.kink {
                    // Already present (same branch check not needed in minmax, kink is current step `i`).
                } else {
                    let off = self.l.decs.len() as u32;
                    self.l.decs.reserve(pl + 1);
                    self.l.decs.extend_from_within(po..po + pos);
                    self.l.decs.push(e);
                    self.l.decs.extend_from_within(po + pos..po + pl);
                    (q.d_off, q.d_len) = (off, pl as u32 + 1);
                }
                made[side].push(q);
            }
        }
        for side in 0..2 {
            let alone = !made[1 - side].is_empty() && lost_n[1 - side] == made[1 - side].len() && lost_n[side] == 0;
            if alone {
                for mut q in std::mem::take(&mut made[side]) {
                    let (qo, ql) = (q.d_off as usize, q.d_len as usize);
                    if let Some(pos) = (0..ql).find(|&k| self.l.decs[qo + k].kink == i as i32) {
                        if ql == 1 {
                            (q.d_off, q.d_len) = (0, 0);
                        } else {
                            let off = self.l.decs.len() as u32;
                            self.l.decs.reserve(ql - 1);
                            self.l.decs.extend_from_within(qo..qo + pos);
                            self.l.decs.extend_from_within(qo + pos + 1..qo + ql);
                            (q.d_off, q.d_len) = (off, ql as u32 - 1);
                        }
                    }
                    cur.push(q);
                }
                let [m0, m1] = made;
                self.l.made0 = m0;
                self.l.made1 = m1;
                return;
            }
        }
        for side in &mut made {
            cur.append(side);
        }
        let [m0, m1] = made;
        self.l.made0 = m0;
        self.l.made1 = m1;
        if cur.len() > 48 {
            self.fail(3);
        }
    }
    fn pieces(&mut self, pp: &Pp, cur: &mut Vec<Piece>, i: usize) {
        let x = self.s[i];
        if x.op == 19 || x.op == 20 {
            return self.minmax(pp, cur, i);
        }
        let none = Piece::default();
        let one = std::slice::from_ref(&none);
        let (aa, a_off) = if x.op >= 5 { (pp.slice(x.a as usize), pp.span(x.a as usize).0) } else { (one, NO_PIECE) };
        let (ba, b_off) = if x.op >= 15 && x.op != 24 { (pp.slice(x.b as usize), pp.span(x.b as usize).0) } else { (one, NO_PIECE) };
        let rf = |off: u32, n: usize| if off == NO_PIECE { NO_PIECE } else { off + n as u32 };
        let (mut d, mut da, mut db) = (std::mem::take(&mut self.l.d), std::mem::take(&mut self.l.da), std::mem::take(&mut self.l.db));
        for (ai, a) in aa.iter().enumerate() {
            let ar = rf(a_off, ai);
            for (bi, b) in ba.iter().enumerate() {
                if self.failed {
                    (self.l.d, self.l.da, self.l.db) = (d, da, db);
                    return;
                }
                let br = rf(b_off, bi);
                if a.d_len == 0 && b.d_len == 0 {
                    d.clear();
                } else {
                    let (ma, mb) = self.mono(pp, &x, a, b);
                    if self.failed || !self.carry(pp, a.d_off, a.d_len, ma, &mut da) || !self.carry(pp, b.d_off, b.d_len, mb, &mut db) || !self.join(pp, &da, &db, &mut d) {
                        continue;
                    }
                }
                let (pa, pb) = ((a, ar), (b, br));
                match x.op {
                    6 | 7 | 10 => {
                        if x.op == 7 && self.touches(pp, a) && self.fold(pp, cur, i, &d, a) {
                            continue;
                        }
                        let t = self.neg_of(pp, a, 0.0);
                        self.piece(pp, cur, i, 0, &d, t, t < 2, pa, pb, pa, x.a as i32);
                        let nt = self.mk(5, t, 0);
                        self.piece(pp, cur, i, 1, &d, nt, t < 2, pa, pb, pa, x.a as i32);
                    }
                    14 => {
                        let Some((lo, hi)) = self.spread(pp, a, 8.0) else { continue };
                        let mut n = c_int(lo.floor());
                        while n <= c_int(hi.floor()) && !self.failed {
                            let above = self.neg_of(pp, a, n as f64 + 1.0);
                            let below = self.neg_of(pp, a, n as f64);
                            let nb = self.mk(5, below, 0);
                            let t = self.mk(3, nb, above);
                            self.piece(pp, cur, i, n, &d, t, t < 2, pa, pb, pa, -1);
                            n += 1;
                        }
                    }
                    21 => {
                        let zb = {
                            let n = self.neg_of(pp, b, 0.0);
                            !(n == 1 || self.pos_of(pp, b) == 1)
                        };
                        if zb {
                            let n = self.neg_of(pp, a, 0.0);
                            let za = !(n == 1 || self.pos_of(pp, a) == 1);
                            if za {
                                self.fail(4);
                                continue;
                            }
                        }
                        let bn = self.neg_of(pp, b, 0.0);
                        let an = if bn != 0 { self.neg_of(pp, a, 0.0) } else { 0 };
                        if bn == 0 || an < 2 {
                            // (Exact, a piece keeps no jet: its value is its form's.)
                            let at = |p: &Piece| {
                                let eval = |pt: [f64; 3]| {
                                    let mut v = pval_deg(&p.f.p, p.f.deg, pt[0], pt[1], pt[2]);
                                    if p.f.k != 0.0 {
                                        v += p.f.k * smax(pval(self.l.q_of(&p.f), pt[0], pt[1], pt[2]), 0.0).sqrt();
                                    }
                                    v
                                };
                                if self.exact {
                                    eval(self.c)
                                } else if p.f.jet {
                                    self.l.jet_of(p)[0]
                                } else {
                                    eval(self.pt_ei)
                                }
                            };
                            self.piece(pp, cur, i, branch(&x, at(a), at(b)), &d, 1, true, pa, pb, pa, -1);
                            continue;
                        }
                        let low = self.mk(3, bn, an);
                        let nl = self.mk(5, low, 0);
                        self.piece(pp, cur, i, 1, &d, nl, false, pa, pb, pa, -1);
                        self.piece(pp, cur, i, 2, &d, low, false, pa, pb, pa, -1);
                    }
                    23 => {
                        let an = self.neg_of(pp, a, 0.0);
                        let bn = self.neg_of(pp, b, 0.0);
                        let nan_ = self.mk(5, an, 0);
                        let k1 = self.mk(3, nan_, bn);
                        let nbn = self.mk(5, bn, 0);
                        let k2 = self.mk(3, an, nbn);
                        let k3 = self.mk(3, nan_, nbn);
                        let nn = self.mk(3, an, bn);
                        let t = if nn != 0 { self.below(pp, ar, br) } else { 0 };
                        let nt = self.mk(5, t, 0);
                        let k4 = self.mk(3, nn, nt);
                        let k5 = self.mk(3, nn, t);
                        let sure = [k1, k2, k3, k4, k5].contains(&1);
                        for (k, node) in [k1, k2, k3, k4, k5].into_iter().enumerate() {
                            self.piece(pp, cur, i, k as i32 + 1, &d, node, sure, pa, pb, pa, -1);
                        }
                    }
                    24 => {
                        let t = self.neg_of(pp, a, 0.0);
                        let mut e = std::mem::take(&mut self.l.sel_e);
                        let mut wd = std::mem::take(&mut self.l.sel_wd);
                        for k in 0..2 {
                            let node = if k != 0 { self.mk(5, t, 0) } else { t };
                            if node == 0 {
                                continue;
                            }
                            let side = if k != 0 { x.c } else { x.b };
                            let (w_off, _) = pp.span(side as usize);
                            for (wi, w) in pp.slice(side as usize).iter().enumerate() {
                                let ok = if d.is_empty() && w.d_len == 0 {
                                    e.clear();
                                    true
                                } else {
                                    wd.clear();
                                    wd.extend_from_slice(self.l.decs_of(w));
                                    self.join(pp, &d, &wd, &mut e)
                                };
                                if ok {
                                    let pw = (w, w_off + wi as u32);
                                    self.piece(pp, cur, i, k, &e, node, t < 2, pa, pw, pw, x.a as i32);
                                }
                            }
                            if self.failed {
                                break;
                            }
                        }
                        self.l.sel_e = e;
                        self.l.sel_wd = wd;
                    }
                    _ => self.piece(pp, cur, i, 0, &d, 1, true, pa, pb, pa, -1),
                }
            }
        }
        (self.l.d, self.l.da, self.l.db) = (d, da, db);
    }
    /// Fast path for single-piece, zero-decision algebraic steps (`Neg`, decided `Abs`/`Sqrt`,
    /// `Square`, `Add`, `Sub`, `Mul`, `Div`): skips `Piece::default()` stack zeroing, `d/da/db`
    /// scratch juggling, and `push_decs`, while producing bit-identical `Piece`s.
    #[inline]
    fn piece_simple(&mut self, pp: &Pp, i: usize, k: i32) -> Piece {
        let x = self.s[i];
        let ar = pp.span(x.a as usize).0;
        let a = pp.get(ar);
        let (b, br) = if x.op >= 15 {
            let br = pp.span(x.b as usize).0;
            (pp.get(br), br)
        } else {
            (a, NO_PIECE)
        };
        let mut p = Piece { step_idx: i as u32, ek: k, ea: ar, eb: br, ..Default::default() };
        let jet = self.needs_jet(i);
        self.form_into(&x, k, (a, b, a), jet, true, &mut p);
        self.bound(&x, k, a, b, a, &mut p);
        if !self.exact {
            if p.f.jet {
                self.factor(pp, &x, k, a, ar, b, br, &mut p);
            } else if !p.f.bad && p.f.k == 0.0 && p.f.deg == 0 {
                p.own = false;
                p.coef = p.f.p[0];
            }
        }
        if (x.op == 11 || x.op == 12 || (x.op == 7 && k == 1)) && p.f.jet {
            p.via_op = x.op;
            p.via_idx = ar;
        } else if x.op == 5 && a.via_op != 0 {
            p.via_op = a.via_op;
            p.via_idx = a.via_idx;
            p.via_flip = !a.via_flip;
        }
        p
    }
    /// A constant's or a coordinate's one piece.
    fn leaf_piece(&mut self, j: usize) -> Piece {
        let x = self.s[j];
        let jet = self.needs_jet(j);
        let mut p = Piece { step_idx: j as u32, ..Default::default() };
        if x.op == 0 || x.op == 4 {
            let v = if x.op == 0 { x.v } else { 0.0 };
            p.f.p[0] = v;
            p.f.bad = !v.is_finite();
            p.lo = if v.is_nan() { f64::NEG_INFINITY } else { v };
            p.hi = if v.is_nan() { f64::INFINITY } else { v };
            if !self.exact && !p.f.bad {
                p.own = false;
                p.coef = v;
            }
            if jet {
                p.j_idx = self.l.push_jet(jconst(v));
            }
        } else {
            let ax = x.op as usize - 1;
            p.f.p[x.op as usize] = 1.0;
            p.f.deg = 1;
            p.lo = self.c[ax] - self.h[ax];
            p.hi = self.c[ax] + self.h[ax];
            if jet {
                let mut jt = [0.0; 10];
                jt[0] = self.pt_ei[ax];
                jt[x.op as usize] = 1.0;
                p.j_idx = self.l.push_jet(jt);
            }
        }
        p
    }
    pub(super) fn grow(&mut self, t: &mut Table, i: usize) -> bool {
        let (mut todo, mut need) = (std::mem::take(&mut self.l.todo), std::mem::take(&mut self.l.need));
        todo.push(i);
        while let Some(j) = todo.pop() {
            if self.l.seen[j] {
                continue;
            }
            self.l.seen[j] = true;
            need.push(j);
            let x = self.s[j];
            if x.op >= 5 {
                todo.push(x.a as usize);
            }
            if x.op >= 15 {
                todo.push(x.b as usize);
            }
            if x.op == 24 {
                todo.push(x.c as usize);
            }
        }
        need.sort_unstable();
        for &j in &need {
            let x = self.s[j];
            let off = t.pp.pieces.len() as u32;
            // (A step of one operand piece, or two, undecided: its one piece, `piece_simple`.)
            let lone = |r: u32| {
                let (o, n) = t.pp.span(r as usize);
                (n == 1 && t.pp.get(o).d_len == 0).then(|| t.pp.get(o))
            };
            let one = match x.op {
                0..=4 => Some(self.leaf_piece(j)),
                5 | 8 | 9 | 11 | 12 | 13 if lone(x.a).is_some() => Some(self.piece_simple(&t.pp, j, 0)),
                6 if lone(x.a).is_some_and(|a| a.lo >= 0.0 || a.hi < 0.0) => {
                    let k = i32::from(lone(x.a).unwrap().lo >= 0.0);
                    Some(self.piece_simple(&t.pp, j, k))
                }
                7 if lone(x.a).is_some_and(|a| a.lo >= 0.0 && !self.touches(&t.pp, a)) => Some(self.piece_simple(&t.pp, j, 1)),
                15..=18 if lone(x.a).is_some() && lone(x.b).is_some() => Some(self.piece_simple(&t.pp, j, 0)),
                _ => None,
            };
            if let Some(p) = one {
                t.pp.pieces.push(p);
                t.pp.spans[j] = (off, 1);
            } else {
                t.cur.clear();
                self.pieces(&t.pp, &mut t.cur, j);
                let len = t.cur.len() as u32;
                t.pp.pieces.append(&mut t.cur);
                t.pp.spans[j] = (off, len);
            }
            if self.failed {
                break;
            }
        }
        need.clear();
        (self.l.todo, self.l.need) = (todo, need);
        !self.failed
    }
}
