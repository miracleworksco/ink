use super::pack::append_tree;
use super::{Anchor, Body, Built, COMPILED, Dump, Fast, KIND_FOLD, KIND_PLANE, KIND_QUADRIC, KIND_ROOT, NODE, Quad, REFUSED};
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

    fn slots(&self, level: u32, min: [u32; 3], items: &[u32]) -> ([u32; 65], Vec<u32>) {
        let s = 1u32 << (2 * level);
        let range = |id: u32| -> [(u32, u32); 3] {
            let b = &self.bricks[id as usize];
            std::array::from_fn(|k| {
                let a = b.pos[k].max(min[k]);
                let z = (b.pos[k] + (1 << b.lg[k])).min(min[k] + 4 * s);
                ((a - min[k]) / s, (z - 1 - min[k]) / s)
            })
        };
        let each = |r: [(u32, u32); 3], f: &mut dyn FnMut(usize)| {
            for z in r[2].0..=r[2].1 {
                for y in r[1].0..=r[1].1 {
                    for x in r[0].0..=r[0].1 {
                        f((x | y << 2 | z << 4) as usize);
                    }
                }
            }
        };
        let mut at = [0u32; 65];
        for &id in items {
            each(range(id), &mut |i| at[i + 1] += 1);
        }
        for i in 0..64 {
            at[i + 1] += at[i];
        }
        let mut list = vec![0u32; at[64] as usize];
        let mut next = at;
        for &id in items {
            each(range(id), &mut |i| {
                list[next[i] as usize] = id;
                next[i] += 1;
            });
        }
        (at, list)
    }

    fn is_leaf(&self, level: u32, ids: &[u32]) -> bool {
        let b = &self.bricks[ids[0] as usize];
        ids.len() == 1 && (0..3).all(|k| 1u32 << b.lg[k] >= 1u32 << (2 * level))
    }

    fn node(&self, level: u32, min: [u32; 3], items: &[u32]) -> Lay {
        let mut lay = Lay::default();
        if level < self.la || items.len() < self.shared {
            lay.node(self, level, min, items);
            return lay;
        }
        let (at, list) = self.slots(level, min, items);
        let s = 1u32 << (2 * level);
        let held: Vec<usize> = (0..64).filter(|&i| at[i] < at[i + 1]).collect();
        let kids: Vec<(Lay, Option<u32>)> = held
            .par_iter()
            .map(|&i| {
                let ids = &list[at[i] as usize..at[i + 1] as usize];
                if self.is_leaf(level, ids) {
                    let mut lay = Lay::default();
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
    prog_at: HashMap<(u32, u64), u32, Fast>,
    atom_at: HashMap<(u32, u64), u32, Fast>,
    changing_at: HashMap<(u32, u32, u32), u32, Fast>,
}

impl Lay {
    fn node(&mut self, m: &Making, level: u32, min: [u32; 3], items: &[u32]) -> u32 {
        let s = 1u32 << (2 * level);
        let (at, list) = m.slots(level, min, items);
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
        for i in 0..64 {
            let ids = &list[at[i] as usize..at[i + 1] as usize];
            if ids.is_empty() {
                continue;
            }
            let word = if m.is_leaf(level, ids) {
                self.leaf(m, &m.bricks[ids[0] as usize])
            } else {
                assert!(level > 0, "boxes overlap");
                let i = i as u32;
                NODE | self.node(m, level - 1, [min[0] + (i & 3) * s, min[1] + (i >> 2 & 3) * s, min[2] + (i >> 4) * s], ids)
            };
            self.tree[here + 2 + rank] = word;
            rank += 1;
        }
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
        let key = m.key_of(b.pos);
        if let Some(&copy) = self.prog_at.get(&(b.program, key)) {
            return copy | b.lg[0] << 28;
        }
        let g = &d.programs[b.program as usize];
        let a = m.anchor_of(b.pos);
        let (lo, unit) = (m.lo, m.unit);
        let at: [f64; 3] = std::array::from_fn(|k| lo[k] + unit[k] * a[k] as f64);
        let h_ext = if m.la == 255 { (2.0 * m.whole.iter().copied().fold(1.0f32, f32::max) as f64).max(1.0) } else { (1u64 << (2 * m.la)) as f64 };
        let mut refs = Vec::with_capacity(g.qcount as usize);
        for j in 0..g.qcount {
            let id = d.atom_idx[(g.qoffset + j) as usize];
            let (surf, curved) = (&mut self.surf, &mut self.curved);
            let r = *self.atom_at.entry((id, key)).or_insert_with(|| {
                let atom = &d.atoms[id as usize];
                let mut p = if atom.p >= 0 { moved(&d.quads[atom.p as usize], at, unit) } else { [0.0; 10] };
                clean_quad_f64(&mut p, h_ext);
                let off = surf.len() as u32;
                assert!(off < 1 << 30);
                if atom.q >= 0 && atom.k != 0.0 {
                    let q = moved(&d.quads[atom.q as usize], at, unit);
                    if let Some(l) = plane_squared(&q) {
                        surf.push(atom.k);
                        surf.extend_from_slice(&p);
                        surf.extend_from_slice(&l);
                        return KIND_FOLD << 30 | off;
                    }
                    if p[4..].iter().any(|&v| v != 0.0) {
                        *curved = true;
                    }
                    let mut r = rule(&p, &q, atom.k);
                    clean_quad_f64(&mut r, h_ext);
                    // When p is a nonzero constant (p1=p2=p3=0), p + k*sqrt(q) < 0 has the exact
                    // same sign, roots, and normal as plain quadric Q (k>0, p0<0) or -Q (k<0, p0>0).
                    if p[1] == 0.0 && p[2] == 0.0 && p[3] == 0.0 {
                        if atom.k > 0.0 && p[0] < 0.0 {
                            return emit_quad_or_plane(surf, off, r);
                        }
                        if atom.k < 0.0 && p[0] > 0.0 {
                            return emit_quad_or_plane(surf, off, r.map(|v| -v));
                        }
                    }
                    surf.push(atom.k);
                    surf.extend_from_slice(&p[..4]);
                    surf.extend_from_slice(&r);
                    KIND_ROOT << 30 | off
                } else {
                    emit_quad_or_plane(surf, off, p)
                }
            });
            refs.push(r);
        }
        assert!(g.qcount <= 32);
        let ops = &d.ops[g.offset as usize..];
        let table = g.qcount <= 5 && ops[0] == 255;
        let w1 = if table { u32::from_le_bytes(std::array::from_fn(|i| *ops.get(1 + i).unwrap_or(&0))) } else { g.offset as u32 };
        let (w2, w3) = if refs.len() <= 2 {
            (refs.first().copied().unwrap_or(0), refs.get(1).copied().unwrap_or(0))
        } else {
            self.aidx.extend_from_slice(&refs);
            ((self.aidx.len() - refs.len()) as u32, 0)
        };
        self.progs.push([g.qcount as u32 | (table as u32) << 8, w1, w2, w3]);
        let copy = self.progs.len() as u32 - 1;
        self.prog_at.insert((b.program, key), copy);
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

fn emit_quad_or_plane(surf: &mut Vec<f64>, off: u32, c: [f64; 10]) -> u32 {
    if c[4..].iter().all(|&v| v == 0.0) {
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

pub fn build_body(d: &Dump, body: &Body, anchor: Anchor) -> Result<Built, String> {
    build_body_shared(d, body, anchor, SHARED, true)
}

pub(super) fn build_body_aligned(d: &Dump, body: &Body, anchor: Anchor, align_parity: bool) -> Result<Built, String> {
    build_body_shared(d, body, anchor, SHARED, align_parity)
}

pub(super) fn build_body_shared(d: &Dump, body: &Body, anchor: Anchor, shared: usize, align_parity: bool) -> Result<Built, String> {
    let cells = &d.cells[body.start as usize..(body.start + body.count) as usize];
    let mut placed = Vec::with_capacity(cells.len());
    let mut cell_lv = [u32::MAX; 3];
    let mut max_lv = [0u32; 3];
    for c in cells {
        if d.programs[c.program as usize].closed != 3 && !d.compiled.contains_key(&c.program) {
            continue;
        }
        let mut lv = [0; 3];
        let mut idx = [0; 3];
        for k in 0..3 {
            (lv[k], idx[k]) = locate(body.lo[k], body.hi[k], c.lo[k], c.hi[k]).ok_or("a box is not one of its body's halvings")?;
            cell_lv[k] = cell_lv[k].min(lv[k]);
            max_lv[k] = max_lv[k].max(lv[k]);
        }
        placed.push((lv, idx, c));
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
    let surf: Vec<f32> = surf_f64.iter().map(|&v| v as f32).collect();
    let root = 0;
    if curved {
        return Err("a surface p + k sqrt(q) whose p is not a plane: the rule for its sign does not hold".into());
    }

    let big = *n.iter().max().unwrap() as f32;
    let pad = f32::from_bits(big.to_bits() + 1) - big;
    let marched = bricks.iter().filter(|b| b.refused).count();
    let refused = cells.len() - placed.len();
    Ok(Built { tree, progs, aidx, surf, surf_f64, root, depth, la, anchor: whole, n, unit, lo, pad, boxes: bricks.len(), marched, refused })
}
