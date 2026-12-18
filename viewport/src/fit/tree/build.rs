//! A step's inside (below zero) as a node of atoms, the root's written out as a table or a list
//! of ops, and checked against the formula at the box's points.

use super::super::algebra::{Form, affine, pval, smax, values_at_in};
use super::*;

impl TreeBuilder<'_> {
    fn leaf(&mut self, t: &mut Table, i: usize, pos: bool) -> i32 {
        if self.failed || !self.grow(t, i) {
            return 0;
        }
        let pp = &t.pp;
        let (off, len) = pp.span(i);
        if len == 0 {
            self.fail(6);
            return 0;
        }
        let slice = &pp.pieces[off as usize..(off + len) as usize];
        // Fast path: single piece with no decisions (the common case for algebraic leaves).
        if len == 1 && slice[0].d_len == 0 {
            let p = &slice[0];
            return if pos { self.pos_of(pp, p) } else { self.neg_of(pp, p, 0.0) };
        }
        // Fast path: no free decisions on any piece (skip `real`/`rises`/`Held` allocations).
        let any_free = slice.iter().any(|p| self.l.decs_of(p).iter().any(|d| d.free));
        if !any_free {
            let mut result = 0;
            for p in slice {
                let mut node = if pos { self.pos_of(pp, p) } else { self.neg_of(pp, p, 0.0) };
                let (doff, dlen) = (p.d_off as usize, p.d_len as usize);
                for k in 0..dlen {
                    let dn = self.l.decs[doff + k].node;
                    node = self.mk(3, node, dn);
                }
                result = self.mk(4, result, node);
            }
            return result;
        }
        let mut all: Vec<Held> = slice.iter().enumerate().map(|(n, p)| Held { p: off + n as u32, d: self.l.decs_of(p).to_vec(), fixed: -1 }).collect();
        let mut real = std::mem::take(&mut self.l.real);
        real.clear();
        real.resize(2 * self.s.len(), false);
        let mut rises = std::mem::take(&mut self.l.rises);
        let mut more = true;
        while more && !self.failed {
            more = false;
            rises.clear();
            rises.resize(2 * self.s.len(), 0u8);
            for h in &all {
                for d in &h.d {
                    let k = d.kink as usize;
                    if !d.free && (d.na != 0 || d.nb != 0) {
                        real[k] = true;
                    }
                    if d.free {
                        let bit = if d.any { 1 } else { 2 };
                        if self.l.forced[k] || (rises[k] | bit) == 3 {
                            real[k] = true;
                        }
                        rises[k] |= bit;
                    }
                }
            }
            for h in all.iter_mut() {
                let top = h.d.iter().filter(|d| d.free && real[d.kink as usize]).map(|d| d.kink).max().unwrap_or(-1);
                if top < 0 {
                    continue;
                }
                more = true;
                for e in 0..h.d.len() {
                    if h.d[e].kink <= top && !self.resolve(pp, &mut h.d, e) {
                        h.p = NO_PIECE;
                        for f in h.d.iter_mut() {
                            f.free = false;
                        }
                        break;
                    }
                }
            }
        }
        self.l.real = real;
        self.l.rises = rises;
        if self.failed {
            return 0;
        }
        let kept: Vec<Held> = all.into_iter().filter(|h| h.p != NO_PIECE).collect();
        self.gather(pp, &kept, pos)
    }
    fn gather(&mut self, pp: &Pp, set: &[Held], pos: bool) -> i32 {
        if self.failed {
            return 0;
        }
        let (mut last, mut any) = (-1, false);
        for h in set {
            for d in &h.d {
                if d.free && d.kink > last {
                    last = d.kink;
                    any = d.any;
                }
            }
        }
        if last < 0 {
            let mut result = 0;
            for h in set {
                let mut node = if h.fixed >= 0 {
                    h.fixed
                } else {
                    let p = pp.get(h.p);
                    if pos { self.pos_of(pp, p) } else { self.neg_of(pp, p, 0.0) }
                };
                for d in &h.d {
                    node = self.mk(3, node, d.node);
                }
                result = self.mk(4, result, node);
            }
            return result;
        }
        let mut side: [Vec<Held>; 2] = [Vec::new(), Vec::new()];
        let mut rest = Vec::new();
        for h in set {
            let mut b = -1;
            let mut g = Held { p: h.p, d: Vec::new(), fixed: h.fixed };
            for d in &h.d {
                if d.kink == last && d.free && d.any == any {
                    b = d.branch;
                    if d.lost && g.fixed < 0 {
                        g.fixed = if any != pos { 0 } else { 1 };
                    }
                } else {
                    g.d.push(*d);
                }
            }
            if b < 0 {
                rest.push(h.clone());
            } else {
                side[b as usize].push(g);
            }
        }
        let x = self.gather(pp, &side[0], pos);
        let y = self.gather(pp, &side[1], pos);
        let both = if side[0].is_empty() {
            y
        } else if side[1].is_empty() {
            x
        } else {
            self.mk(if any != pos { 4 } else { 3 }, x, y)
        };
        if rest.is_empty() {
            both
        } else {
            let r = self.gather(pp, &rest, pos);
            self.mk(4, r, both)
        }
    }
    fn inside(&mut self, t: &mut Table, i: usize, pos: bool) -> i32 {
        if self.failed {
            return 0;
        }
        let slot = 2 * i + !pos as usize;
        if self.l.memo[slot] >= 0 {
            return self.l.memo[slot];
        }
        let x = self.s[i];
        // (Exact, a side that decides alone is all there is: the other, never read, is not built.)
        let r = match x.op {
            19 | 20 | 23 => {
                let and = (x.op == 19) == pos;
                let a = self.inside(t, x.a as usize, pos);
                if self.exact && a == !and as i32 {
                    a
                } else {
                    let b = self.inside(t, x.b as usize, pos);
                    self.mk(if and { 3 } else { 4 }, a, b)
                }
            }
            5 => self.inside(t, x.a as usize, !pos),
            24 => {
                let a = self.inside(t, x.a as usize, false);
                if self.exact && a < 2 {
                    self.inside(t, if a == 1 { x.b } else { x.c } as usize, pos)
                } else {
                    let b = self.inside(t, x.b as usize, pos);
                    let c = self.inside(t, x.c as usize, pos);
                    let na = self.mk(5, a, 0);
                    let right = self.mk(3, na, c);
                    let left = self.mk(3, a, b);
                    self.mk(4, left, right)
                }
            }
            _ => self.leaf(t, i, pos),
        };
        self.l.memo[slot] = r;
        r
    }
    pub fn build(mut self, t: &mut Table) -> Built {
        std::mem::swap(&mut self.l, &mut t.spare);
        self.l.reset(self.s.len());
        let b = self.build_in(t);
        std::mem::swap(&mut self.l, &mut t.spare);
        b
    }
    fn build_in(&mut self, t: &mut Table) -> Built {
        let n = self.s.len();
        let ei = self.ei;
        self.pt_ei = [self.c[0] + ((ei % 3) as f64 - 1.0) * self.h[0], self.c[1] + ((ei / 3 % 3) as f64 - 1.0) * self.h[1], self.c[2] + ((ei / 9) as f64 - 1.0) * self.h[2]];
        t.pp.pieces.clear();
        t.grown.clear();
        if t.pp.spans.len() < n {
            t.pp.spans.resize(n, (0, 0));
        }
        self.mark_need_jet();
        let mut root = self.inside(t, n - 1, false);
        let mut atoms: Vec<Form> = Vec::new();
        let mut used: Vec<i32> = Vec::new();
        if !self.failed && root >= 2 {
            let nn = self.l.nodes.len();
            self.l.vis.clear();
            self.l.vis.resize(nn, false);
            self.l.btodo.clear();
            self.l.btodo.push(root);
            while let Some(k) = self.l.btodo.pop() {
                if self.l.vis[k as usize] {
                    continue;
                }
                self.l.vis[k as usize] = true;
                let x = self.l.nodes[k as usize];
                if x.kind == 2 {
                    used.push(x.a);
                } else if x.kind >= 3 {
                    self.l.btodo.push(x.a);
                    if x.kind != 5 {
                        self.l.btodo.push(x.b);
                    }
                }
            }
            used.sort_unstable();
        }
        // (Exact, a tree of more atoms than are kept is not written out: every reachable atom is one.)
        if self.exact && !self.failed && root >= 2 && used.len() > self.surfaces.max(8) {
            self.fail(3);
        }
        let table = !self.failed && root >= 2 && used.len() <= 8;
        if table {
            const VAR_MASK: [[u64; 4]; 8] = [
                [0xAAAA_AAAA_AAAA_AAAA; 4],
                [0xCCCC_CCCC_CCCC_CCCC; 4],
                [0xF0F0_F0F0_F0F0_F0F0; 4],
                [0xFF00_FF00_FF00_FF00; 4],
                [0xFFFF_0000_FFFF_0000; 4],
                [0xFFFF_FFFF_0000_0000; 4],
                [0, !0, 0, !0],
                [0, 0, !0, !0],
            ];
            let mut n = used.len();
            self.l.bat.clear();
            self.l.bat.resize(self.l.out_atoms.len(), -1);
            for (j, &u) in used.iter().enumerate() {
                self.l.bat[u as usize] = j as i32;
            }
            let words = if n <= 6 {
                1
            } else if n == 7 {
                2
            } else {
                4
            };
            let nn = self.l.nodes.len();
            if self.l.bval.len() < nn {
                self.l.bval.resize(nn, [0; 4]);
            }
            // Bit-parallel evaluation of all 2^n assignments at once over reachable nodes only.
            for k in 0..nn {
                if !self.l.vis[k] {
                    continue;
                }
                let x = self.l.nodes[k];
                let mut v = [0u64; 4];
                match x.kind {
                    0 => {}
                    1 => v = [!0u64; 4],
                    2 => {
                        let slot = self.l.bat[x.a as usize];
                        if slot >= 0 {
                            v = VAR_MASK[slot as usize];
                        }
                    }
                    3 => {
                        let (va, vb) = (self.l.bval[x.a as usize], self.l.bval[x.b as usize]);
                        for w in 0..words {
                            v[w] = va[w] & vb[w];
                        }
                    }
                    4 => {
                        let (va, vb) = (self.l.bval[x.a as usize], self.l.bval[x.b as usize]);
                        for w in 0..words {
                            v[w] = va[w] | vb[w];
                        }
                    }
                    _ => {
                        let va = self.l.bval[x.a as usize];
                        for w in 0..words {
                            v[w] = !va[w];
                        }
                    }
                }
                self.l.bval[k] = v;
            }
            let mut tab = self.l.bval[root as usize];
            if n < 6 {
                tab[0] &= (1u64 << (1 << n)) - 1;
            }
            for j in (0..n).rev() {
                let w_now = if n <= 6 {
                    1
                } else if n == 7 {
                    2
                } else {
                    4
                };
                let matters = match j {
                    7 => tab[0] != tab[2] || tab[1] != tab[3],
                    6 => tab[0] != tab[1] || (w_now == 4 && tab[2] != tab[3]),
                    _ => {
                        let s = 1usize << j;
                        let mask = !VAR_MASK[j][0];
                        let limit_mask = if n < 6 { (1u64 << (1 << n)) - 1 } else { !0u64 };
                        (0..w_now).any(|w| ((tab[w] ^ (tab[w] >> s)) & mask & limit_mask) != 0)
                    }
                };
                if matters {
                    continue;
                }
                match j {
                    7 => {}
                    6 => tab[1] = tab[2],
                    _ => {
                        let mut next = [0u64; 4];
                        let low_mask = (1usize << j) - 1;
                        let count = 1usize << (n - 1);
                        for dst in 0..count {
                            let src = (dst & low_mask) | ((dst & !low_mask) << 1);
                            if (tab[src >> 6] >> (src & 63)) & 1 != 0 {
                                next[dst >> 6] |= 1u64 << (dst & 63);
                            }
                        }
                        tab = next;
                    }
                }
                used.remove(j);
                n -= 1;
            }
            if n == 0 {
                root = (tab[0] & 1) as i32;
                *self.l.memo.last_mut().unwrap() = root;
            } else {
                let nbytes = ((1usize << n) / 8).max(1);
                self.out_ops = vec![0; 1 + nbytes];
                self.out_ops[0] = 255;
                if n < 3 {
                    self.out_ops[1] = (tab[0] & ((1u64 << (1 << n)) - 1)) as u8;
                } else {
                    for (w, chunk) in self.out_ops[1..].chunks_mut(8).enumerate() {
                        let bytes = tab[w].to_le_bytes();
                        chunk.copy_from_slice(&bytes[..chunk.len()]);
                    }
                }
                atoms = used.iter().map(|&u| self.l.out_atoms[u as usize]).collect();
            }
        } else if !self.failed && root >= 2 {
            // `self.l.vis` already marks the exact nodes reachable from `root`.
            let nn = self.l.nodes.len();
            self.l.bslot.clear();
            self.l.bslot.resize(nn, -1);
            self.l.bat.clear();
            self.l.bat.resize(self.l.out_atoms.len(), -1);
            self.out_ops = vec![254, 0];
            let mut count = 0;
            for k in 0..nn {
                if self.failed {
                    break;
                }
                if !self.l.vis[k] {
                    continue;
                }
                let x = self.l.nodes[k];
                if count == 255 {
                    self.fail(3);
                    break;
                }
                let mut b = 0u8;
                let a = if x.kind == 2 {
                    if self.l.bat[x.a as usize] < 0 {
                        if atoms.len() == 32 {
                            self.fail(3);
                            break;
                        }
                        self.l.bat[x.a as usize] = atoms.len() as i32;
                        atoms.push(self.l.out_atoms[x.a as usize]);
                    }
                    self.l.bat[x.a as usize] as u8
                } else {
                    if x.kind != 5 {
                        b = self.l.bslot[x.b as usize] as u8;
                    }
                    self.l.bslot[x.a as usize] as u8
                };
                self.l.bslot[k] = count;
                count += 1;
                self.out_ops.extend_from_slice(&[x.kind, a, b]);
            }
            self.out_ops[1] = count as u8;
        }
        if !self.failed {
            self.ensure_pt();
            let pt = self.l.pt.get_mut();
            let (s, tv, tc) = (self.s, &mut self.l.truth_vals, &mut self.l.truth_const);
            let truth = match self.truth {
                Some(c) => *c.get_or_init(|| values_at_in(s, pt, tv, tc)),
                None => values_at_in(s, pt, tv, tc),
            };
            if root < 2 {
                let inside = root == 1;
                for &v in &truth {
                    if v.abs() > self.tol && inside != (v < 0.0) {
                        self.fail(6);
                        break;
                    }
                }
            } else if self.out_ops.first() == Some(&255) {
                let mut is_aff = [false; 8];
                for (j, a) in atoms.iter().enumerate() {
                    is_aff[j] = affine(&a.p);
                }
                for (m, &v) in truth.iter().enumerate() {
                    if v.abs() > self.tol {
                        let [x, y, z] = pt[m];
                        let mut bits = 0usize;
                        for (j, a) in atoms.iter().enumerate() {
                            let mut fv = if is_aff[j] { a.p[0] + a.p[1] * x + a.p[2] * y + a.p[3] * z } else { pval(&a.p, x, y, z) };
                            if a.k != 0.0 {
                                fv += a.k * smax(pval(&a.q, x, y, z), 0.0).sqrt();
                            }
                            bits |= ((fv < 0.0) as usize) << j;
                        }
                        let inside = (self.out_ops[1 + (bits >> 3)] >> (bits & 7)) & 1 == 1;
                        if inside != (v < 0.0) {
                            self.fail(6);
                            break;
                        }
                    }
                }
            } else {
                for (m, &v) in truth.iter().enumerate() {
                    if v.abs() > self.tol && run(&self.out_ops, &atoms, pt[m]) != (v < 0.0) {
                        self.fail(6);
                        break;
                    }
                }
            }
        }
        if self.failed {
            Built { state: 0, why: self.out_why, atoms: Vec::new(), ops: Vec::new() }
        } else if root < 2 {
            Built { state: 2, ..Default::default() }
        } else {
            Built { state: 1, why: 0, atoms, ops: std::mem::take(&mut self.out_ops) }
        }
    }
}

#[inline(always)]
fn fval_fast(f: &Form, x: f64, y: f64, z: f64) -> f64 {
    let p = &f.p;
    let mut v = if affine(p) { p[0] + p[1] * x + p[2] * y + p[3] * z } else { pval(p, x, y, z) };
    if f.k != 0.0 {
        v += f.k * smax(pval(&f.q, x, y, z), 0.0).sqrt();
    }
    v
}

pub fn run(ops: &[u8], atoms: &[Form], p: [f64; 3]) -> bool {
    if ops.first() == Some(&255) {
        let mut bits = 0usize;
        for (j, a) in atoms.iter().enumerate() {
            bits |= ((fval_fast(a, p[0], p[1], p[2]) < 0.0) as usize) << j;
        }
        return (ops[1 + (bits >> 3)] >> (bits & 7)) & 1 == 1;
    }
    let n = ops[1] as usize;
    let mut v = [false; 256];
    for k in 0..n {
        let o = &ops[2 + 3 * k..5 + 3 * k];
        v[k] = match o[0] {
            2 => fval_fast(&atoms[o[1] as usize], p[0], p[1], p[2]) < 0.0,
            3 => v[o[1] as usize] && v[o[2] as usize],
            4 => v[o[1] as usize] || v[o[2] as usize],
            _ => !v[o[1] as usize],
        };
    }
    v[n - 1]
}
