use super::pack::append_tree;
use super::{Anchor, Body, Built, COMPILED, Cell, Dump, KIND_FOLD, KIND_PLANE, KIND_QUADRIC, KIND_ROOT, NODE, Quad, REFUSED};
use ink_core::hash::MixHash;
use rayon::prelude::*;
use std::collections::HashMap;

const SHARED: usize = 4096;

#[derive(Clone, Copy)]
struct Brick {
    pos: [u32; 3],
    lg: [u32; 3],
    program: u32,
    refused: bool,
    lipschitz: f32,
}

fn locate(mut l: f32, mut h: f32, lo: f32, hi: f32) -> Option<(u32, u32)> {
    let (mut lv, mut idx) = (0, 0);
    while !(l == lo && h == hi) {
        let m = (l + h) * 0.5;
        if hi <= m {
            h = m;
            idx *= 2;
        } else if lo >= m {
            l = m;
            idx = idx * 2 + 1;
        } else {
            return None;
        }
        lv += 1;
        if lv > 30 {
            return None;
        }
    }
    Some((lv, idx))
}

/// Each slot (x | y << 2 | z << 4) of the 4x4x4 node from `min`, slots `1 << sh` wide, that `b` covers.
#[inline(always)]
fn each_slot(b: &Brick, min: [u32; 3], sh: u32, mut f: impl FnMut(usize)) {
    let span = 4u32 << sh;
    let range = |k: usize| ((b.pos[k].max(min[k]) - min[k]) >> sh, ((b.pos[k] + (1u32 << b.lg[k])).min(min[k] + span) - 1 - min[k]) >> sh);
    let ((x0, x1), (y0, y1), (z0, z1)) = (range(0), range(1), range(2));
    if x0 == x1 && y0 == y1 && z0 == z1 {
        f((x0 | y0 << 2 | z0 << 4) as usize);
        return;
    }
    for z in z0..=z1 {
        for y in y0..=y1 {
            let yz = y << 2 | z << 4;
            for x in x0..=x1 {
                f((x | yz) as usize);
            }
        }
    }
}

struct Making<'a> {
    d: &'a Dump,
    bricks: &'a [Brick],
    lo: [f64; 3],
    unit: [f64; 3],
    la: u32,
    whole: [f32; 3],
    shared: usize,
}

impl Making<'_> {
    fn anchor_of(&self, pos: [u32; 3]) -> [f32; 3] {
        if self.la == 255 {
            return self.whole;
        }
        let s = 1u32 << (2 * self.la);
        pos.map(|p| ((p & !(s - 1)) + s / 2) as f32)
    }

    fn key_of(&self, pos: [u32; 3]) -> u64 {
        if self.la == 255 {
            return 0;
        }
        let sh = 2 * self.la;
        (pos[0] >> sh) as u64 | ((pos[1] >> sh) as u64) << 20 | ((pos[2] >> sh) as u64) << 40
    }

    /// The bricks of `items` in each slot of the node at `level` from `min`, appended to `scratch`:
    /// slot `i`'s at `scratch[base + at[i]..base + at[i + 1]]`.
    fn slots_into(&self, level: u32, min: [u32; 3], items: &[u32], scratch: &mut Vec<u32>) -> ([u32; 65], usize) {
        let at = self.count_slots(level, min, items);
        let base = scratch.len();
        scratch.resize(base + at[64] as usize, 0);
        self.fill_slots(level, min, items, at, &mut scratch[base..]);
        (at, base)
    }

    /// `slots_into` of the bricks `scratch[lo..hi]`.
    fn slots_into_range(&self, level: u32, min: [u32; 3], lo: usize, hi: usize, scratch: &mut Vec<u32>) -> ([u32; 65], usize) {
        let at = self.count_slots(level, min, &scratch[lo..hi]);
        let base = scratch.len();
        scratch.resize(base + at[64] as usize, 0);
        let (src, dst) = scratch.split_at_mut(base);
        self.fill_slots(level, min, &src[lo..hi], at, dst);
        (at, base)
    }

    fn count_slots(&self, level: u32, min: [u32; 3], items: &[u32]) -> [u32; 65] {
        let mut at = [0u32; 65];
        for &id in items {
            each_slot(&self.bricks[id as usize], min, 2 * level, |i| at[i + 1] += 1);
        }
        for i in 0..64 {
            at[i + 1] += at[i];
        }
        at
    }

    fn fill_slots(&self, level: u32, min: [u32; 3], items: &[u32], mut next: [u32; 65], list: &mut [u32]) {
        for &id in items {
            each_slot(&self.bricks[id as usize], min, 2 * level, |i| {
                list[next[i] as usize] = id;
                next[i] += 1;
            });
        }
    }

    fn is_leaf(&self, level: u32, ids: &[u32]) -> bool {
        let b = &self.bricks[ids[0] as usize];
        ids.len() == 1 && (0..3).all(|k| 1u32 << b.lg[k] >= 1u32 << (2 * level))
    }

    fn node(&self, level: u32, min: [u32; 3], items: &[u32]) -> Lay {
        let mut lay = Lay::for_making(self, items.len());
        if level < self.la || items.len() < self.shared {
            let mut scratch = Vec::with_capacity(items.len() * 2);
            lay.node(self, level, min, items, &mut scratch);
            return lay;
        }
        let mut list = Vec::with_capacity(items.len());
        let (at, _) = self.slots_into(level, min, items, &mut list);
        let s = 1u32 << (2 * level);
        let held: Vec<usize> = (0..64).filter(|&i| at[i] < at[i + 1]).collect();
        let kids: Vec<(Lay, Option<u32>)> = held
            .par_iter()
            .map(|&i| {
                let ids = &list[at[i] as usize..at[i + 1] as usize];
                if self.is_leaf(level, ids) {
                    let mut lay = Lay::for_making(self, 1);
                    let w = lay.leaf(self, &self.bricks[ids[0] as usize]);
                    return (lay, Some(w));
                }
                assert!(level > 0, "boxes overlap");
                let i = i as u32;
                (self.node(level - 1, [min[0] + (i & 3) * s, min[1] + (i >> 2 & 3) * s, min[2] + (i >> 4) * s], ids), None)
            })
            .collect();
        let mask = held.iter().fold(0u64, |m, &i| m | 1 << i);
        lay.tree.extend([mask as u32, (mask >> 32) as u32]);
        lay.tree.resize(2 + held.len(), 0);
        for (rank, (kid, leaf)) in kids.into_iter().enumerate() {
            lay.tree[2 + rank] = lay.take(kid, leaf);
        }
        lay
    }
}

#[derive(Default)]
struct Lay {
    tree: Vec<u32>,
    progs: Vec<[u32; 4]>,
    aidx: Vec<u32>,
    surf: Vec<f64>,
    curved: bool,
    /// When `la == 255` (single body-wide anchor, `key == 0`), index directly by `program`/`atom`
    /// ID in O(1) instead of hashing `(id, 0)` on every leaf.
    prog_flat: Vec<u32>,
    atom_flat: Vec<u32>,
    prog_at: HashMap<(u32, u64), u32, MixHash>,
    atom_at: HashMap<(u32, u64), u32, MixHash>,
    changing_at: HashMap<(u32, u32, u32), u32, MixHash>,
}

impl Lay {
    fn for_making(m: &Making, items: usize) -> Self {
        let mut lay = Self { tree: Vec::with_capacity(items.saturating_mul(2).min(1 << 20)), ..Self::default() };
        if m.la == 255 && items > 1 {
            lay.prog_flat = vec![u32::MAX; m.d.programs.len()];
            lay.atom_flat = vec![u32::MAX; m.d.atoms.len()];
        }
        lay
    }
    fn node(&mut self, m: &Making, level: u32, min: [u32; 3], items: &[u32], scratch: &mut Vec<u32>) -> u32 {
        let (at, base) = m.slots_into(level, min, items, scratch);
        self.node_from_slots(m, level, min, at, base, scratch)
    }

    fn node_from_slots(&mut self, m: &Making, level: u32, min: [u32; 3], at: [u32; 65], base: usize, scratch: &mut Vec<u32>) -> u32 {
        let s = 1u32 << (2 * level);
        let mut mask = 0u64;
        for i in 0..64 {
            if at[i] < at[i + 1] {
                mask |= 1 << i;
            }
        }
        let here = self.tree.len();
        self.tree.push(mask as u32);
        self.tree.push((mask >> 32) as u32);
        self.tree.resize(here + 2 + mask.count_ones() as usize, 0);
        let mut rank = 0;
        let mut rem = mask;
        while rem != 0 {
            let i = rem.trailing_zeros() as usize;
            rem &= rem - 1;
            let lo = base + at[i] as usize;
            let hi = base + at[i + 1] as usize;
            let word = if m.is_leaf(level, &scratch[lo..hi]) {
                self.leaf(m, &m.bricks[scratch[lo] as usize])
            } else {
                assert!(level > 0, "boxes overlap");
                let iu = i as u32;
                let sub_min = [min[0] + (iu & 3) * s, min[1] + (iu >> 2 & 3) * s, min[2] + (iu >> 4) * s];
                let (c_at, c_base) = m.slots_into_range(level - 1, sub_min, lo, hi, scratch);
                NODE | self.node_from_slots(m, level - 1, sub_min, c_at, c_base, scratch)
            };
            self.tree[here + 2 + rank] = word;
            rank += 1;
        }
        scratch.truncate(base);
        here as u32
    }

    fn leaf(&mut self, m: &Making, b: &Brick) -> u32 {
        let d = m.d;
        if b.refused {
            let (k, pieces) = d.compiled[&b.program];
            let progs = &mut self.progs;
            let copy = *self.changing_at.entry((k, pieces, b.lipschitz.to_bits())).or_insert_with(|| {
                progs.push([REFUSED, COMPILED | k, pieces, b.lipschitz.to_bits()]);
                progs.len() as u32 - 1
            });
            assert!(copy < 1 << 28);
            return copy | b.lg[0] << 28;
        }
        let use_flat = !self.prog_flat.is_empty();
        let key = if use_flat { 0 } else { m.key_of(b.pos) };
        if use_flat {
            let copy = self.prog_flat[b.program as usize];
            if copy != u32::MAX {
                return copy | b.lg[0] << 28;
            }
        } else if let Some(&copy) = self.prog_at.get(&(b.program, key)) {
            return copy | b.lg[0] << 28;
        }
        let g = &d.programs[b.program as usize];
        let a = m.anchor_of(b.pos);
        let (lo, unit) = (m.lo, m.unit);
        let at: [f64; 3] = std::array::from_fn(|k| lo[k] + unit[k] * a[k] as f64);
        let h_ext = if m.la == 255 { (2.0 * m.whole.iter().copied().fold(1.0f32, f32::max) as f64).max(1.0) } else { (1u64 << (2 * m.la)) as f64 };
        assert!(g.qcount <= 32);
        let qcount = g.qcount as usize;
        let mut refs = [0u32; 32];
        let qoff = g.qoffset as usize;
        for (dst, &id) in refs[..qcount].iter_mut().zip(&d.atom_idx[qoff..qoff + qcount]) {
            let cached = if use_flat {
                let r = self.atom_flat[id as usize];
                (r != u32::MAX).then_some(r)
            } else {
                self.atom_at.get(&(id, key)).copied()
            };
            let r = match cached {
                Some(r) => r,
                None => {
                    let (surf, curved) = (&mut self.surf, &mut self.curved);
                    let atom = &d.atoms[id as usize];
                    let mut p = if atom.p >= 0 { moved(&d.quads[atom.p as usize], at, unit) } else { [0.0; 10] };
                    clean_quad_f64(&mut p, h_ext);
                    let off = surf.len() as u32;
                    assert!(off < 1 << 30);
                    let r = if atom.q >= 0 && atom.k != 0.0 {
                        let q = moved(&d.quads[atom.q as usize], at, unit);
                        if let Some(l) = plane_squared(&q) {
                            surf.push(atom.k);
                            surf.extend_from_slice(&p);
                            surf.extend_from_slice(&l);
                            KIND_FOLD << 30 | off
                        } else {
                            if !is_plane(&p) {
                                *curved = true;
                            }
                            let mut r = rule(&p, &q, atom.k);
                            clean_quad_f64(&mut r, h_ext);
                            // When p is a nonzero constant (p1=p2=p3=0), p + k*sqrt(q) < 0 has the exact
                            // same sign, roots, and normal as plain quadric Q (k>0, p0<0) or -Q (k<0, p0>0).
                            let constant = p[1] == 0.0 && p[2] == 0.0 && p[3] == 0.0;
                            if constant && atom.k > 0.0 && p[0] < 0.0 {
                                emit_quad_or_plane(surf, off, r)
                            } else if constant && atom.k < 0.0 && p[0] > 0.0 {
                                emit_quad_or_plane(surf, off, r.map(|v| -v))
                            } else {
                                surf.push(atom.k);
                                surf.extend_from_slice(&p[..4]);
                                surf.extend_from_slice(&r);
                                KIND_ROOT << 30 | off
                            }
                        }
                    } else {
                        emit_quad_or_plane(surf, off, p)
                    };
                    if use_flat {
                        self.atom_flat[id as usize] = r;
                    } else {
                        self.atom_at.insert((id, key), r);
                    }
                    r
                }
            };
            *dst = r;
        }
        let refs = &refs[..qcount];
        let ops = &d.ops[g.offset as usize..];
        let table = g.qcount <= 5 && ops[0] == 255;
        // (Its own bytes alone: what is stored after it would tell programs alike apart.)
        let own = (1usize << g.qcount.min(5)).div_ceil(8);
        let w1 = if table { u32::from_le_bytes(std::array::from_fn(|i| if i < own { *ops.get(1 + i).unwrap_or(&0) } else { 0 })) } else { g.offset as u32 };
        let (w2, w3) = if refs.len() <= 2 {
            (refs.first().copied().unwrap_or(0), refs.get(1).copied().unwrap_or(0))
        } else {
            self.aidx.extend_from_slice(refs);
            ((self.aidx.len() - refs.len()) as u32, 0)
        };
        self.progs.push([g.qcount as u32 | (table as u32) << 8, w1, w2, w3]);
        let copy = self.progs.len() as u32 - 1;
        if use_flat {
            self.prog_flat[b.program as usize] = copy;
        } else {
            self.prog_at.insert((b.program, key), copy);
        }
        assert!(copy < 1 << 28);
        copy | b.lg[0] << 28
    }

    fn take(&mut self, kid: Lay, leaf: Option<u32>) -> u32 {
        let (surf0, aidx0) = (self.surf.len() as u32, self.aidx.len() as u32);
        let moved = |r: u32| (r & 0xc000_0000) | ((r & 0x3fff_ffff) + surf0);
        let mut copy = Vec::with_capacity(kid.progs.len());
        for p in kid.progs {
            if p[0] == REFUSED {
                let progs = &mut self.progs;
                copy.push(*self.changing_at.entry((p[1] & !COMPILED, p[2], p[3])).or_insert_with(|| {
                    progs.push(p);
                    progs.len() as u32 - 1
                }));
                continue;
            }
            let n = p[0] & 63;
            let (w2, w3) = match n {
                0 => (p[2], p[3]),
                1 => (moved(p[2]), p[3]),
                2 => (moved(p[2]), moved(p[3])),
                _ => (p[2] + aidx0, p[3]),
            };
            copy.push(self.progs.len() as u32);
            self.progs.push([p[0], p[1], w2, w3]);
        }
        assert!(self.progs.len() < 1 << 28);
        self.aidx.extend(kid.aidx.iter().map(|&r| moved(r)));
        self.surf.extend_from_slice(&kid.surf);
        self.curved |= kid.curved;
        let word = |w: u32| (w & 0xf000_0000) | copy[(w & 0x0fff_ffff) as usize];
        if let Some(w) = leaf {
            return word(w);
        }
        NODE | append_tree(&mut self.tree, &kid.tree, word)
    }
}

// Zero f64 rounding dust (e.g. 1e-16 from matrix transforms or least-squares fits) whose
// maximum contribution over the anchor block `[-h, h]^3` is `< 1e-11` of the dominant term
// (10,000x below f32 machine epsilon).
fn clean_quad_f64(c: &mut [f64; 10], h: f64) {
    let h2 = h * h;
    let mut mx = c[0].abs();
    for &v in &c[1..4] {
        mx = mx.max(v.abs() * h);
    }
    for &v in &c[4..10] {
        mx = mx.max(v.abs() * h2);
    }
    if mx == 0.0 {
        return;
    }
    let tol = 1e-11 * mx;
    if c[0].abs() < tol {
        c[0] = 0.0;
    }
    for v in &mut c[1..4] {
        if v.abs() * h < tol {
            *v = 0.0;
        }
    }
    for v in &mut c[4..10] {
        if v.abs() * h2 < tol {
            *v = 0.0;
        }
    }
}

fn is_plane(c: &[f64; 10]) -> bool {
    c[4..].iter().all(|&v| v == 0.0)
}

fn emit_quad_or_plane(surf: &mut Vec<f64>, off: u32, c: [f64; 10]) -> u32 {
    if is_plane(&c) {
        surf.extend_from_slice(&c[..4]);
        KIND_PLANE << 30 | off
    } else {
        surf.extend_from_slice(&c);
        KIND_QUADRIC << 30 | off
    }
}

fn moved(q: &Quad, at: [f64; 3], u: [f64; 3]) -> [f64; 10] {
    let c = &q.c;
    let [x, y, z] = at;
    [
        c[0] + c[1] * x + c[2] * y + c[3] * z + c[4] * x * x + c[5] * y * y + c[6] * z * z + c[7] * x * y + c[8] * x * z + c[9] * y * z,
        (c[1] + 2.0 * c[4] * x + c[7] * y + c[8] * z) * u[0],
        (c[2] + 2.0 * c[5] * y + c[7] * x + c[9] * z) * u[1],
        (c[3] + 2.0 * c[6] * z + c[8] * x + c[9] * y) * u[2],
        c[4] * u[0] * u[0],
        c[5] * u[1] * u[1],
        c[6] * u[2] * u[2],
        c[7] * u[0] * u[1],
        c[8] * u[0] * u[2],
        c[9] * u[1] * u[2],
    ]
}

fn rule(p: &[f64; 10], q: &[f64; 10], k: f64) -> [f64; 10] {
    let kk = k * k;
    [
        kk * q[0] - p[0] * p[0],
        kk * q[1] - 2.0 * p[0] * p[1],
        kk * q[2] - 2.0 * p[0] * p[2],
        kk * q[3] - 2.0 * p[0] * p[3],
        kk * q[4] - p[1] * p[1],
        kk * q[5] - p[2] * p[2],
        kk * q[6] - p[3] * p[3],
        kk * q[7] - 2.0 * p[1] * p[2],
        kk * q[8] - 2.0 * p[1] * p[3],
        kk * q[9] - 2.0 * p[2] * p[3],
    ]
}

fn plane_squared(q: &[f64; 10]) -> Option<[f64; 4]> {
    let big = (1..4).max_by(|&a, &b| q[3 + a].total_cmp(&q[3 + b])).unwrap();
    if q[3 + big] <= 0.0 {
        return None;
    }
    let lead = q[3 + big].sqrt();
    let mixed = |a: usize, b: usize| -> f64 {
        match (a.min(b), a.max(b)) {
            (1, 2) => q[7],
            (1, 3) => q[8],
            _ => q[9],
        }
    };
    let mut l = [0.0; 4];
    l[big] = lead;
    for (k, lk) in l.iter_mut().enumerate().skip(1) {
        if k != big {
            *lk = mixed(big, k) / (2.0 * lead);
        }
    }
    l[0] = q[big] / (2.0 * lead);
    let again =
        [l[0] * l[0], 2.0 * l[0] * l[1], 2.0 * l[0] * l[2], 2.0 * l[0] * l[3], l[1] * l[1], l[2] * l[2], l[3] * l[3], 2.0 * l[1] * l[2], 2.0 * l[1] * l[3], 2.0 * l[2] * l[3]];
    let scale = q.iter().chain(&again).fold(0f64, |m, v| m.max(v.abs()));
    (0..10).all(|i| (q[i] - again[i]).abs() <= 1e-12 * scale).then_some(l)
}

impl Dump {
    /// Whether this is a fitted body's store as `fit::Store::finish` makes one, which
    /// `build_body` builds without reading past a table, panicking or failing: one body, every
    /// number finite, each program's atoms and ops blob in range and whole, and each box drawn
    /// one of its body's halvings, cut evenly, within the tree's seven levels, overlapping no
    /// other. A store read from a project's cache or a pack is anyone's.
    pub(crate) fn sound(&self) -> bool {
        let [body] = self.bodies[..] else { return false };
        let finite = |v: &[f32; 3]| v.iter().all(|x| x.is_finite());
        if body.start != 0 || body.count as usize != self.cells.len() || !self.instances.is_empty() || !finite(&body.lo) || !finite(&body.hi) {
            return false;
        }
        let quad = |i: i32| i == -1 || usize::try_from(i).is_ok_and(|i| i < self.quads.len());
        // The fitter only emits p + k sqrt(q) with affine p (fit::tree::form).
        // Enforce that before anchoring, where the sign rule needs a plane.
        let sound_atom = |a: &super::Atom| {
            if !quad(a.p) || !quad(a.q) || !a.k.is_finite() {
                return false;
            }
            a.q < 0 || a.k == 0.0 || a.p < 0 || is_plane(&self.quads[a.p as usize].c)
        };
        if !self.quads.iter().all(|q| q.c.iter().all(|v| v.is_finite()))
            || !self.atoms.iter().all(sound_atom)
            || self.atom_idx.iter().any(|&a| a as usize >= self.atoms.len())
            || !self.programs.iter().all(|g| g.closed != 3 || self.tree_sound(g))
            || self.compiled.keys().any(|&k| k as usize >= self.programs.len())
        {
            return false;
        }
        let mut placed = Vec::new();
        for c in &self.cells {
            let Some(g) = self.programs.get(c.program as usize) else { return false };
            if !finite(&c.lo)
                || !finite(&c.hi)
                || c.lipschitz.is_nan()
                || c.lipschitz < 0.0
                || (0..3).any(|k| !(body.lo[k] <= c.lo[k] && c.lo[k] < c.hi[k] && c.hi[k] <= body.hi[k]))
            {
                return false;
            }
            if g.closed == 3 || self.compiled.contains_key(&c.program) {
                let [Some(x), Some(y), Some(z)] = [0, 1, 2].map(|k| locate(body.lo[k], body.hi[k], c.lo[k], c.hi[k])) else { return false };
                placed.push([x, y, z]);
            }
        }
        // As `build_body_inner` places them: each box `j` levels below the least level on every
        // axis (else cut unevenly), at most 14 halvings in all (its tree's 7 levels of 4x4x4).
        let least: [u32; 3] = std::array::from_fn(|k| placed.iter().map(|p| p[k].0).min().unwrap_or(0));
        let mut most = 0;
        for p in &placed {
            let j = p[0].0 - least[0];
            if (1..3).any(|k| p[k].0 - least[k] != j) {
                return false;
            }
            most = most.max(j);
        }
        if least.iter().max().unwrap() + most > 14 {
            return false;
        }
        // Each box as a run of an octree order over the finest cells: its block at the least
        // levels, then the 3-bit digits below it. Runs of an octree's cells nest or part, so
        // none overlaps another if, in order, each starts past the one before it.
        let mut runs: Vec<(u128, u128)> = placed
            .iter()
            .map(|p| {
                let j = p[0].0 - least[0];
                let block = p.iter().fold(0u128, |b, &(_, i)| b << 14 | u128::from(i >> j));
                let digits = (0..j).rev().fold(0u128, |m, t| p.iter().fold(m, |m, &(_, i)| m << 1 | u128::from(i >> t & 1)));
                let below = 3 * (14 - j);
                (block << 42 | digits << below, 1 << below)
            })
            .collect();
        if !runs.is_sorted() {
            runs.sort_unstable();
        }
        runs.windows(2).all(|w| w[0].0 + w[0].1 <= w[1].0)
    }

    /// A fitted tree's program: its atoms in range and its ops blob (`pack::ops_blob`) exactly
    /// its bytes, a truth table over its atoms or steps each reading an atom or a step before it.
    fn tree_sound(&self, g: &super::Program) -> bool {
        let (Ok(at), Ok(len), Ok(qat), Ok(q)) = (usize::try_from(g.offset), usize::try_from(g.count), usize::try_from(g.qoffset), usize::try_from(g.qcount)) else { return false };
        if q > 32 || qat + q > self.atom_idx.len() {
            return false;
        }
        match at.checked_add(len).and_then(|end| self.ops.get(at..end)) {
            Some([255, table @ ..]) => table.len() as u64 == (1u64 << q).div_ceil(8),
            Some([254, n, steps @ ..]) => {
                steps.len() == 3 * *n as usize
                    && steps.chunks(3).enumerate().all(|(k, s)| match s[0] {
                        2 => (s[1] as usize) < q,
                        3 | 4 => (s[1] as usize) < k && (s[2] as usize) < k,
                        5 => (s[1] as usize) < k,
                        _ => false,
                    })
            }
            _ => false,
        }
    }
}

pub fn build_body(d: &Dump, body: &Body, anchor: Anchor) -> Result<Built, String> {
    build_body_inner(d, body, anchor, SHARED, true, true)
}

pub(super) fn build_body_aligned(d: &Dump, body: &Body, anchor: Anchor, align_parity: bool) -> Result<Built, String> {
    build_body_inner(d, body, anchor, SHARED, align_parity, false)
}

#[cfg(test)]
pub(super) fn build_body_shared(d: &Dump, body: &Body, anchor: Anchor, shared: usize, align_parity: bool) -> Result<Built, String> {
    build_body_inner(d, body, anchor, shared, align_parity, true)
}

fn build_body_inner<'a>(d: &'a Dump, body: &Body, anchor: Anchor, shared: usize, align_parity: bool, keep_surf: bool) -> Result<Built, String> {
    let cells = &d.cells[body.start as usize..(body.start + body.count) as usize];
    // Each box drawn (fitted, or refused and compiled) as its level and index on each axis, with
    // the least and most levels among them; in chunks on all threads where there are many.
    let place = |chunk: &'a [Cell]| -> Result<(Vec<_>, [u32; 3], [u32; 3]), String> {
        let mut local = Vec::with_capacity(chunk.len());
        let mut c_min = [u32::MAX; 3];
        let mut c_max = [0u32; 3];
        for c in chunk {
            if d.programs[c.program as usize].closed != 3 && !d.compiled.contains_key(&c.program) {
                continue;
            }
            let mut lv = [0; 3];
            let mut idx = [0; 3];
            for k in 0..3 {
                (lv[k], idx[k]) = locate(body.lo[k], body.hi[k], c.lo[k], c.hi[k]).ok_or("a box is not one of its body's halvings")?;
                c_min[k] = c_min[k].min(lv[k]);
                c_max[k] = c_max[k].max(lv[k]);
            }
            local.push((lv, idx, c));
        }
        Ok((local, c_min, c_max))
    };
    let chunks: Vec<_> = if cells.len() >= 8192 { cells.par_chunks(4096).map(place).collect::<Result<_, String>>()? } else { vec![place(cells)?] };
    let mut placed = Vec::with_capacity(cells.len());
    let mut cell_lv = [u32::MAX; 3];
    let mut max_lv = [0u32; 3];
    for (local, c_min, c_max) in chunks {
        for k in 0..3 {
            cell_lv[k] = cell_lv[k].min(c_min[k]);
            max_lv[k] = max_lv[k].max(c_max[k]);
        }
        placed.extend(local);
    }
    if placed.is_empty() {
        cell_lv = [0; 3];
    }
    let cut = (0..3).map(|k| max_lv[k] - cell_lv[k].min(max_lv[k])).max().unwrap();
    let mut fine: [u32; 3] = std::array::from_fn(|k| cell_lv[k] + cut);
    let mut depth = fine.iter().max().unwrap().div_ceil(2).max(1);
    if depth > 7 {
        return Err(format!("a body {} halvings deep: more than the tree's 7 levels", fine.iter().max().unwrap()));
    }
    // In our 4x4x4 tree, bricks with odd `lg` span 8 child slots (8x leaf duplication), whereas even `lg`
    // occupies a single slot. Shifting `fine` by +1 flips odd <-> even; pick parity=1 when it fits within
    // depth <= 7 and strictly reduces total leaf entries.
    if align_parity && !placed.is_empty() && *fine.iter().max().unwrap() < 14 {
        let leaf_cost = |p: u32| -> u64 {
            let mut total = 0u64;
            for (lv, _, _) in &placed {
                let lg = fine[0] + p - lv[0];
                let c = if lg > 7 {
                    // Splitting a brick with lg > 7 down to lg = 7 (which is odd -> 8 slots each)
                    1u64 << (3 * (lg - 7) + 3)
                } else if lg & 1 == 1 {
                    8
                } else {
                    1
                };
                total = total.saturating_add(c);
            }
            total
        };
        if leaf_cost(1) < leaf_cost(0) {
            fine = fine.map(|f| f + 1);
            depth = fine.iter().max().unwrap().div_ceil(2).max(1);
        }
    }
    let lo = body.lo.map(|v| v as f64);
    let unit: [f64; 3] = std::array::from_fn(|k| (body.hi[k] as f64 - lo[k]) / (1u64 << fine[k]) as f64);
    let n = fine.map(|f| 1u32 << f);
    let mut odd = 0usize;
    let mut bricks: Vec<Brick> = Vec::with_capacity(placed.len());
    for (lv, idx, c) in &placed {
        let lg: [u32; 3] = std::array::from_fn(|k| fine[k] - lv[k]);
        if lg[1] != lg[0] || lg[2] != lg[0] {
            odd += 1;
            continue;
        }
        let pos: [u32; 3] = std::array::from_fn(|k| idx[k] << lg[k]);
        let refused = d.programs[c.program as usize].closed != 3;
        if lg[0] <= 7 {
            bricks.push(Brick { pos, lg, program: c.program, refused, lipschitz: c.lipschitz });
        } else {
            // Split oversized bricks (lg > 7) cleanly into lg = 7 sub-bricks sharing the same program.
            let step = 1u32 << 7;
            let cnt = 1u32 << (lg[0] - 7);
            for dz in 0..cnt {
                for dy in 0..cnt {
                    for dx in 0..cnt {
                        bricks.push(Brick { pos: [pos[0] + dx * step, pos[1] + dy * step, pos[2] + dz * step], lg: [7; 3], program: c.program, refused, lipschitz: c.lipschitz });
                    }
                }
            }
        }
    }

    if odd > 0 {
        return Err("a box cut unevenly along its axes, or more than seven halvings below its body's cell: the leaf word has no room for it".into());
    }
    let big_lg = bricks.iter().filter(|b| !b.refused).map(|b| b.lg[0]).max().unwrap_or(0);
    let Anchor::Block(l) = anchor;
    let la = l.clamp(big_lg.div_ceil(2), 15);
    let whole: [f32; 3] = n.map(|v| (v / 2) as f32);
    // When one anchor block covers the whole body, anchor at the body's centre
    // (`la = 255`, shader.wgsl `I.anchor.xyz`) rather than `4^la / 2`, which
    // otherwise sits many body-widths away on small/coarse bodies and blows up
    // single-precision quadric coefficients.
    let la = if 1u64 << (2 * la) >= *n.iter().max().unwrap() as u64 { 255 } else { la };
    let ids: Vec<u32> = (0..bricks.len() as u32).collect();
    let made = Making { d, bricks: &bricks, lo, unit, la, whole, shared }.node(depth - 1, [0; 3], &ids);
    let Lay { tree, progs, aidx, surf: surf_f64, curved, .. } = made;
    let surf: Vec<f32> = if keep_surf { surf_f64.iter().map(|&v| v as f32).collect() } else { Vec::new() };
    if curved {
        return Err("a surface p + k sqrt(q) whose p is not a plane: the rule for its sign does not hold".into());
    }

    let big = *n.iter().max().unwrap() as f32;
    let pad = f32::from_bits(big.to_bits() + 1) - big;
    let marched = bricks.iter().filter(|b| b.refused).count();
    let refused = cells.len() - placed.len();
    Ok(Built { tree, progs, aidx, surf, surf_f64, root: 0, depth, la, anchor: whole, n, unit, lo, pad, boxes: bricks.len(), marched, refused })
}
