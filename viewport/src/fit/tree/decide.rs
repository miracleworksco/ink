//! The tree's nodes, hash-consed (`mk`), and where a piece is below zero (`neg_of`): an atom, or
//! a node of the decisions it was made under.

use super::super::algebra::{Form, constant, gradient, smax, smin, times, times_deg};
use super::*;
use std::cell::Cell;

impl TreeBuilder<'_> {
    pub(super) fn mk(&mut self, kind: u8, a: i32, b: i32) -> i32 {
        if kind == 5 {
            if a < 2 {
                return 1 - a;
            }
            if self.l.nodes[a as usize].kind == 5 {
                return self.l.nodes[a as usize].a;
            }
        }
        if kind == 3 {
            if a == 0 || b == 0 {
                return 0;
            }
            if a == 1 {
                return b;
            }
            if b == 1 || a == b {
                return a;
            }
        }
        if kind == 4 {
            if a == 1 || b == 1 {
                return 1;
            }
            if a == 0 {
                return b;
            }
            if b == 0 || a == b {
                return a;
            }
        }
        if self.l.nodes.len() <= 16 {
            if let Some(n) = self.l.nodes.iter().skip(2).position(|x| x.kind == kind && x.a == a && x.b == b) {
                return n as i32 + 2;
            }
            let id = self.l.nodes.len() as i32;
            self.l.nodes.push(Node { kind, a, b });
            if self.l.nodes.len() == 17 {
                self.l.node_map.reserve(32);
                for (idx, x) in self.l.nodes.iter().enumerate().skip(2) {
                    self.l.node_map.insert((x.kind, x.a, x.b), idx as i32);
                }
            }
            return id;
        }
        if let Some(&id) = self.l.node_map.get(&(kind, a, b)) {
            return id;
        }
        let id = self.l.nodes.len() as i32;
        self.l.nodes.push(Node { kind, a, b });
        self.l.node_map.insert((kind, a, b), id);
        id
    }
    pub(super) fn neg(&mut self, f: &Form) -> i32 {
        let (lo, hi) = self.range(f);
        if hi < 0.0 {
            return 1;
        }
        if lo > 0.0 {
            return 0;
        }
        self.neg_checked(f)
    }
    fn neg_checked(&mut self, f: &Form) -> i32 {
        if constant(&f.p) && f.p[0] == 0.0 && (f.k == 0.0 || (constant(&f.q) && f.q[0] == 0.0)) {
            return 0;
        }
        let mut e = *f;
        for v in e.p.iter_mut() {
            *v += 0.0;
        }
        e.k += 0.0;
        let eb = e.bits();
        if self.l.out_bits.is_empty() {
            self.l.out_atoms.push(e);
            self.l.out_bits.push(eb);
            return self.mk(2, 0, 0);
        }
        let mut g = *f;
        g.p = times(f.p, -1.0);
        g.k = -f.k;
        for v in g.p.iter_mut() {
            *v += 0.0;
        }
        g.k += 0.0;
        let gb = g.bits();
        let (eb0, gb0) = (eb[0], gb[0]);
        let no_q = e.k == 0.0;
        let mut j = 0;
        while j < self.l.out_bits.len() {
            let have = &self.l.out_bits[j];
            if have[0] == eb0 && (if no_q { have[10] == 0 && have[..10] == eb[..10] } else { *have == eb }) {
                break;
            }
            if have[0] == gb0 && (if no_q { have[10] == 0 && have[..10] == gb[..10] } else { *have == gb }) {
                let s = self.mk(2, j as i32, 0);
                return self.mk(5, s, 0);
            }
            j += 1;
        }
        if j == self.l.out_atoms.len() {
            self.l.out_atoms.push(e);
            self.l.out_bits.push(eb);
        }
        self.mk(2, j as i32, 0)
    }
    /// A piece's slope where its jet is made, or at the box's middle where it has a form of its own.
    fn slope(&self, p: &Piece) -> f64 {
        let g = if p.j_idx != u32::MAX {
            let j = self.l.jet_of(p);
            [j[1], j[2], j[3]]
        } else {
            gradient(&self.l.form_of(&p.f), self.c)
        };
        (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt()
    }
    pub(super) fn neg_of(&mut self, pp: &Pp, p: &Piece, less: f64) -> i32 {
        if self.failed {
            return 0;
        }
        if p.lo - less >= 0.0 {
            return 0;
        }
        if p.hi - less < 0.0 {
            return 1;
        }
        if p.via_op == 7 && p.via_flip && less == 0.0 {
            return self.pos_of(pp, pp.get(p.via_idx));
        }
        if p.f.bad {
            if !p.own && less == 0.0 {
                return self.parity(pp, p);
            }
            self.fail(1);
            return 0;
        }
        if !p.f.jet {
            let mut o = p.f;
            o.p[0] -= less;
            let (lo, hi) = self.range_one(&o);
            if hi < 0.0 {
                return 1;
            }
            if lo > 0.0 {
                return 0;
            }
            let f = self.l.form_of(&o);
            return self.neg_checked(&f);
        }
        // (An exact tree has no piece from samples: the build is over.)
        self.by_jet();
        if self.failed {
            return 0;
        }
        let mut o = p.f;
        o.p[0] -= less;
        let off = self.misfit(pp, p);
        let (lo, hi) = self.range_one(&o);
        if hi + 2.0 * off < 0.0 {
            return 1;
        }
        if lo - 2.0 * off > 0.0 {
            return 0;
        }
        // (Zero all over the box but for rounding, as the difference of one surface worked out two
        // ways is: neither side of it is anything.)
        if lo - off >= -self.noise && hi + off <= self.noise {
            return 0;
        }
        let mut slope = self.slope(p);
        if p.step_idx == STEP_SUB {
            // Which of two values is the less (`less`): where the form's sign is wrong, the value
            // taken is no further from the right one than the form is from their difference. So it
            // moves a surface by that over the values' own slopes, not over the difference's, which
            // is nothing where a rounding runs into its wall.
            slope = smax(slope, smin(self.slope(pp.get(p.ea)), self.slope(pp.get(p.eb))));
        }
        if !(off <= self.tol * smax(slope, 1e-12)) {
            if !p.own && less == 0.0 {
                return self.parity(pp, p);
            }
            if (p.via_op == 11 || p.via_op == 12) && less == 0.0 {
                return self.wave(pp, p);
            }
            self.fail(4);
            return 0;
        }
        if hi < 0.0 {
            return 1;
        }
        if lo > 0.0 {
            return 0;
        }
        let f = self.l.form_of(&o);
        self.neg_checked(&f)
    }
    pub(super) fn pos_of(&mut self, pp: &Pp, p: &Piece) -> i32 {
        if p.hi <= 0.0 {
            return 0;
        }
        if p.lo > 0.0 {
            return 1;
        }
        if p.via_op == 7 {
            return if p.via_flip { 0 } else { self.pos_of(pp, pp.get(p.via_idx)) };
        }
        let mut n = p.clone();
        n.lo = -p.hi;
        n.hi = -p.lo;
        if p.f.jet {
            let neg_j = times(*self.l.jet_of(p), -1.0);
            n.j_idx = self.l.push_jet(neg_j);
        }
        let (np, nd) = times_deg(&p.f.p, p.f.deg, -1.0);
        n.f.p = np;
        n.f.deg = nd;
        n.f.k = -p.f.k;
        n.coef = -p.coef;
        n.via_flip = !p.via_flip;
        n.esign_neg = !p.esign_neg;
        n.mis = Cell::new(-1.0);
        n.outer_row.set(NO_ROW);
        n.inner_row.set(NO_ROW);
        let orow = p.outer_row.get();
        if orow != NO_ROW && p.step_idx == STEP_NONE {
            let values = self.l.outer.borrow()[orow as usize];
            self.keep_outer(&n, values.map(|v| -v));
        }
        self.neg_of(pp, &n, 0.0)
    }
    pub(super) fn apart(a: &[Dec], b: &[Dec], all: bool) -> bool {
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            if a[i].kink < b[j].kink {
                i += 1;
            } else if b[j].kink < a[i].kink {
                j += 1;
            } else {
                if a[i].branch != b[j].branch && (all || (!a[i].free && !b[j].free)) {
                    return true;
                }
                i += 1;
                j += 1;
            }
        }
        false
    }
    fn where_(&mut self, pp: &Pp, o: &Piece) -> i32 {
        if o.d_len == 0 {
            return 1;
        }
        let mut ds = self.l.decs_of(o).to_vec();
        let mut n = 1;
        for e in 0..ds.len() {
            if !self.resolve(pp, &mut ds, e) {
                return 0;
            }
            n = self.mk(3, n, ds[e].node);
        }
        n
    }
    pub(super) fn resolve(&mut self, pp: &Pp, ds: &mut [Dec], e: usize) -> bool {
        if !ds[e].free {
            return true;
        }
        let d = ds[e];
        self.l.forced[d.kink as usize] = true;
        ds[e].free = false;
        ds[e].node = 0;
        if d.lost {
            return false;
        }
        let is_min = self.s[d.kink as usize].op == 19;
        let (na, nb, side) = (d.na as usize, d.nb as usize, d.branch);
        let me = d.own_idx;
        let other = if side != 0 { na } else { nb };
        let (other_off, other_len) = pp.span(other);
        let mut node = 0;
        let mut n = 0;
        while n < other_len && !self.failed {
            let o_idx = other_off + n;
            let op = pp.get(o_idx);
            if Self::apart(ds, self.l.decs_of(op), true) {
                n += 1;
                continue;
            }
            let c = self.where_(pp, op);
            if self.failed || c == 0 {
                n += 1;
                continue;
            }
            let t = if side != 0 { self.below(pp, o_idx, me) } else { self.below(pp, me, o_idx) };
            let t = if (side == 0) == is_min { t } else { self.mk(5, t, 0) };
            let t = self.mk(3, c, t);
            node = self.mk(4, node, t);
            n += 1;
        }
        if self.failed {
            return false;
        }
        ds[e].node = node;
        node != 0
    }
    pub(super) fn carry(&mut self, pp: &Pp, d_off: u32, d_len: u32, m: i32, to: &mut Vec<Dec>) -> bool {
        to.clear();
        if d_len == 0 {
            return true;
        }
        to.extend_from_slice(&self.l.decs[d_off as usize..(d_off + d_len) as usize]);
        for e in 0..to.len() {
            if to[e].free {
                if m < 0 {
                    to[e].any = !to[e].any;
                } else if m == 0 && !self.resolve(pp, to, e) {
                    return false;
                }
            }
        }
        true
    }
    pub(super) fn join(&mut self, pp: &Pp, a: &[Dec], b: &[Dec], o: &mut Vec<Dec>) -> bool {
        o.clear();
        let (mut i, mut j) = (0, 0);
        let mut clash = false;
        while i < a.len() || j < b.len() {
            if j == b.len() || (i < a.len() && a[i].kink < b[j].kink) {
                o.push(a[i]);
                i += 1;
            } else if i == a.len() || b[j].kink < a[i].kink {
                o.push(b[j]);
                j += 1;
            } else {
                if a[i].branch != b[j].branch {
                    return false;
                }
                clash |= a[i].free && b[j].free && a[i].any != b[j].any;
                o.push(if a[i].free { b[j] } else { a[i] });
                i += 1;
                j += 1;
            }
        }
        if clash {
            for e in 0..o.len() {
                if !self.resolve(pp, o, e) {
                    return false;
                }
            }
        }
        !self.failed
    }
}
