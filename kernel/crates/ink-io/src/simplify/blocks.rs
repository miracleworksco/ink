//! Simplifying blocks of space independently, in parallel.

use super::{DEAD, Field, NONE, Quadric, State, centroid};
use ink_core::V3;
use ink_core::v3::{norm, sub};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::sync::Arc;

const BLOCK_EDGES: f64 = 48.0;

pub(super) struct Block {
    verts: Vec<u32>,
    tris: Vec<u32>,
    out: Vec<[u32; 3]>,
    quad: Vec<Quadric>,
    stays: Vec<bool>,
    owner: Vec<u32>,
    moved: Vec<f64>,
    vert_planes: Vec<[u32; 3]>,
}

/// Caches per-block simplification outputs across `simplify_uncrossed` retries so blocks whose
/// vertices and triangles are untouched by newly-kept vertices reuse their exact prior result.
pub(super) struct RetryCache {
    pub(super) planes: Arc<[(V3, f64)]>,
    pub(super) grid: (V3, f64),
    pub(super) pos: Vec<V3>,
    pub(super) fixed: Vec<bool>,
    pub(super) quad: Vec<Quadric>,
    pub(super) vert_planes: Vec<[u32; 3]>,
    pub(super) pass0: FxHashMap<[i64; 3], Arc<Block>>,
    pub(super) tris_after0: Vec<[u32; 3]>,
    pub(super) pass1: FxHashMap<[i64; 3], Arc<Block>>,
}

impl State<'_> {
    pub(super) fn grid(&self) -> (V3, f64) {
        let mut lo = [f64::INFINITY; 3];
        let mut edges = 0.0;
        for t in &self.tris {
            let [a, b] = [t[0], t[1]].map(|i| self.pos[i as usize]);
            (0..3).for_each(|c| lo[c] = lo[c].min(a[c]));
            edges += norm(sub(a, b));
        }
        (lo, BLOCK_EDGES * edges / self.tris.len().max(1) as f64)
    }

    /// Simplifies each block of space (shifted `shift` blocks) alone on one
    /// thread: whole-mesh passes sync all threads every step and scale badly.
    /// Vertices spanning blocks have open fans and stay; the half-shifted
    /// pass and the final `run` take them.
    pub(super) fn by_blocks(
        &mut self,
        tol: f64,
        field: Option<Field>,
        (lo, side): (V3, f64),
        shift: f64,
        mut cache: Option<(&mut FxHashMap<[i64; 3], Arc<Block>>, Option<&[[u32; 3]]>, &mut [bool])>,
    ) {
        if !(side > 0.0) {
            return;
        }
        let key = |t: u32| -> [i64; 3] {
            let m = centroid(self.tri(self.tris[t as usize]));
            std::array::from_fn(|c| ((m[c] - lo[c]) / side + shift).floor() as i64)
        };
        let mut keyed: Vec<([i64; 3], u32)> = (0..self.tris.len() as u32).into_par_iter().filter(|&t| self.tris[t as usize] != DEAD).map(|t| (key(t), t)).collect();
        keyed.par_sort_unstable();
        let mut blocks: Vec<&[([i64; 3], u32)]> = keyed.chunk_by(|a, b| a.0 == b.0).collect();
        if blocks.len() < 2 {
            return;
        }
        // Schedule heaviest blocks first (LPT) to avoid single-block straggler tails.
        blocks.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a[0].0.cmp(&b[0].0)));
        let done: Vec<([i64; 3], Arc<Block>, bool)> = match cache.as_ref() {
            Some((prev_map, prev_tris, dirty_v)) if !prev_map.is_empty() => blocks
                .par_iter()
                .with_min_len(1)
                .map(|b| {
                    let bkey = b[0].0;
                    let cur_tris: Vec<u32> = b.iter().map(|x| x.1).collect();
                    if let Some(cached) = prev_map.get(&bkey)
                        && cached.tris == cur_tris
                        && cached.verts.iter().all(|&w| !dirty_v[w as usize])
                        && prev_tris.is_none_or(|pt| cur_tris.iter().all(|&t| self.tris[t as usize] == pt[t as usize] && self.tracked(t).all(|w| !dirty_v[w as usize])))
                    {
                        return (bkey, Arc::clone(cached), false);
                    }
                    (bkey, Arc::new(self.alone(&cur_tris, tol, field)), true)
                })
                .collect(),
            _ => blocks.par_iter().with_min_len(1).map(|b| (b[0].0, Arc::new(self.alone(&b.iter().map(|x| x.1).collect::<Vec<_>>(), tol, field)), true)).collect(),
        };
        if let Some((map, _, dirty_v)) = cache.as_mut() {
            for (bkey, b, recomputed) in &done {
                if *recomputed {
                    if let Some(old) = map.get(bkey) {
                        for &w in &old.verts {
                            dirty_v[w as usize] = true;
                        }
                    }
                    for &w in &b.verts {
                        dirty_v[w as usize] = true;
                    }
                    map.insert(*bkey, Arc::clone(b));
                }
            }
        }
        for (_, b, _) in done {
            for (k, &t) in b.tris.iter().enumerate() {
                self.tris[t as usize] = match b.out[k] {
                    DEAD => DEAD,
                    o => o.map(|w| b.verts[w as usize]),
                };
            }
            for (k, &w) in b.verts.iter().enumerate() {
                let w = w as usize;
                (self.quad[w], self.stays[w], self.moved[w], self.vert_planes[w]) = (b.quad[k], b.stays[k], b.moved[k], b.vert_planes[k]);
                if b.owner[k] != NONE {
                    self.owner[w] = b.tris[b.owner[k] as usize];
                }
            }
        }
        self.vt.iter_mut().for_each(Vec::clear);
        for (t, tri) in self.tris.iter().enumerate().filter(|t| *t.1 != DEAD) {
            tri.iter().for_each(|&w| self.vt[w as usize].push(t as u32));
        }
        self.head.fill(NONE);
        for w in 0..self.pos.len() {
            let t = self.owner[w];
            if t != NONE {
                self.next[w] = self.head[t as usize];
                self.head[t as usize] = w as u32;
            }
        }
    }

    fn alone(&self, tris: &[u32], tol: f64, field: Option<Field>) -> Block {
        let tracked = |t: u32| self.tracked(t);
        let mut verts: Vec<u32> = tris.iter().flat_map(|&t| self.tris[t as usize].into_iter().chain(tracked(t))).collect();
        verts.sort_unstable();
        verts.dedup();
        let local = |w: u32| verts.binary_search(&w).unwrap() as u32;
        let orig: Vec<V3> = verts.iter().map(|&w| self.orig[w as usize]).collect();
        let pos: Vec<V3> = verts.iter().map(|&w| self.pos[w as usize]).collect();
        let local_tris: Vec<[u32; 3]> = tris.iter().map(|&t| self.tris[t as usize].map(local)).collect();
        let mut s = State::new_seq(&orig, pos, local_tris);
        s.planes = Arc::clone(&self.planes);
        s.plane_eps = self.plane_eps;
        s.tol = self.tol;
        for (k, &w) in verts.iter().enumerate() {
            let w = w as usize;
            s.fixed[k] |= self.fixed[w];
            (s.quad[k], s.stays[k], s.moved[k], s.vert_planes[k]) = (self.quad[w], self.stays[w], self.moved[w], self.vert_planes[w]);
        }
        for (k, &t) in tris.iter().enumerate() {
            for w in tracked(t).map(local) {
                (s.owner[w as usize], s.next[w as usize], s.head[k]) = (k as u32, s.head[k], w);
            }
        }
        s.along_x = self.along_x;
        if !self.region.is_empty() {
            s.region = tris.iter().map(|&t| self.region[t as usize]).collect();
            s.seam = verts.iter().map(|&w| self.seam[w as usize]).collect();
            s.reads = self.reads;
        }
        s.run(tol, field);
        let State { tris: out, quad, stays, owner, moved, vert_planes, .. } = s;
        Block { verts, tris: tris.to_vec(), out, quad, stays, owner, moved, vert_planes }
    }
}
