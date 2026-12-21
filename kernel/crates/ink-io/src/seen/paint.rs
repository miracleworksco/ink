//! Paint read at vertices and along edges: edges split where a stroke finer than res crosses them, points
//! moved beneath the surface to read their own material, and blocks read in Morton-ordered runs.

use super::{PAINT_STEP, lerp, paint_fits_split};
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::interval::I;
use ink_core::tape::Tape;
use ink_core::v3::norm;
use ink_kernel::mesh::Mesh;
use ink_kernel::octree::Local;
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// Triangles with an edge a paint steps across rather than changes along: each edge a channel changes along by
/// more than a step quartered twice toward where it changes. Every channel's quarter points are read at once, a
/// point once.
pub(super) fn stepping(m: &Mesh, at: &[f64], paint: &Paint) -> Vec<bool> {
    use rayon::prelude::*;
    let mut steps = vec![false; m.tris.len()];
    let n = paint.tapes.len();
    // Per channel: each such edge's triangle, its ends and the channel's values there, and the change.
    let mut open: Vec<Vec<(usize, [V3; 2], [f64; 2], f64)>> = (0..n)
        .map(|j| {
            let v = |i: usize| at[i * n + j];
            m.tris
                .par_iter()
                .enumerate()
                .flat_map_iter(|(f, t)| {
                    (0..3).filter_map(move |e| {
                        let (a, b) = (t[e] as usize, t[(e + 1) % 3] as usize);
                        let d = (v(a) - v(b)).abs();
                        (d > PAINT_STEP).then(|| (f, [m.verts[a], m.verts[b]], [v(a), v(b)], d))
                    })
                })
                .collect()
        })
        .collect();
    for _ in 0..2 {
        // Every channel's quarter points, each read once (alike by their bits).
        let quarters: Vec<V3> = open.iter().flatten().flat_map(|(_, [a, b], _, _)| [0.25, 0.5, 0.75].map(|s| lerp(*a, *b, s))).collect();
        let (pts, place) = distinct(&quarters);
        let mut places = place.as_chunks::<3>().0.iter();
        let q = paint.at(&pts);
        for (j, open) in open.iter_mut().enumerate() {
            let read = |i: u32| q[i as usize * n + j];
            *open = std::mem::take(open)
                .into_iter()
                .filter_map(|(f, [a, b], [va, vb], d)| {
                    let [q1, q2, q3] = places.next().unwrap().map(read);
                    let vals = [va, q1, q2, q3, vb];
                    let mut jumps = (0..4).filter(|&i| (vals[i + 1] - vals[i]).abs() > PAINT_STEP);
                    let (i, None) = (jumps.next()?, jumps.next()) else { return None };
                    let (s0, s1) = (i as f64 / 4.0, (i + 1) as f64 / 4.0);
                    Some((f, [lerp(a, b, s0), lerp(a, b, s1)], [vals[i], vals[i + 1]], d))
                })
                .collect();
        }
    }
    for (f, _, [va, vb], d) in open.into_iter().flatten() {
        if (vb - va).abs() > 0.5 * d {
            steps[f] = true;
        }
    }
    steps
}

/// The distinct points (by their bits) of `all` in the order each first comes, and each point's place among
/// them: sorted into shards by a hash of their bits, each shard's told apart side by side.
fn distinct(all: &[V3]) -> (Vec<V3>, Vec<u32>) {
    use rayon::prelude::*;
    use std::hash::BuildHasher;
    const SHARDS: usize = 64;
    // Middle bits: a shard's table slots by the low bits and tells entries apart by the high ones.
    let shard_of: Vec<u8> = all.par_iter().map(|p| (rustc_hash::FxBuildHasher.hash_one(p.map(f64::to_bits)) >> 32) as u8 % SHARDS as u8).collect();
    let mut members: [_; SHARDS] = std::array::from_fn(|_| Vec::new());
    for (i, &s) in shard_of.iter().enumerate() {
        members[s as usize].push(i as u32);
    }
    let count = members
        .par_iter_mut()
        .map(|m| {
            let mut index = FxHashMap::with_capacity_and_hasher(m.len(), Default::default());
            for i in m {
                *i = *index.entry(all[*i as usize].map(f64::to_bits)).or_insert(*i);
            }
            index.len()
        })
        .sum();
    // Replay the same shard order. Each duplicate's first occurrence already has its final place.
    let mut firsts = members.map(Vec::into_iter);
    let mut pts = Vec::with_capacity(count);
    let mut place = Vec::with_capacity(all.len());
    for (i, s) in shard_of.into_iter().enumerate() {
        let first = firsts[s as usize].next().unwrap() as usize;
        if first == i {
            place.push(pts.len() as u32);
            pts.push(all[i]);
        } else {
            place.push(place[first]);
        }
    }
    (pts, place)
}

/// Halves edges where a paint leaves its ends' range by a step at a quarter point (a stroke finer than res would
/// vanish between vertices), twice; only in blocks where some paint may vary. With the paint at each vertex.
pub(super) fn split_paint(mut m: Mesh, paint: &Paint, h: f64) -> (Mesh, Vec<f64>) {
    let n = paint.tapes.len();
    if n == 0 {
        return (m, Vec::new());
    }
    let size = 8.0 * h;
    let block = |p: V3| -> [i64; 3] { std::array::from_fn(|a| (p[a] / size).floor() as i64) };
    let mut varies: FxHashMap<[i64; 3], bool> = FxHashMap::default();
    // An edge with no vertex from the last pass was already checked.
    let mut at_vert: Vec<f64> = Vec::new();
    let mut fresh = 0u32;
    for _ in 0..2 {
        use rayon::prelude::*;
        let mut edges: Vec<(u32, u32)> =
            m.tris.par_iter().flat_map_iter(|t| (0..3).map(move |e| (t[e].min(t[(e + 1) % 3]), t[e].max(t[(e + 1) % 3]))).filter(move |&(_, b)| b >= fresh)).collect();
        edges.par_sort_unstable();
        edges.dedup();
        let keys: Vec<[i64; 3]> = edges.par_iter().map(|&(a, b)| block(lerp(m.verts[a as usize], m.verts[b as usize], 0.5))).collect();
        let mut new_keys: Vec<[i64; 3]> = keys.par_iter().filter(|k| !varies.contains_key(*k)).copied().collect();
        new_keys.par_sort_unstable();
        new_keys.dedup();
        let found: Vec<bool> = {
            let (bounds, ctx, fits) = (paint.bounds, paint.ctx, paint.fits);
            new_keys
                .par_iter()
                .map(|k| {
                    let b: [I; 3] = std::array::from_fn(|a| I { lo: k[a] as f64 * size - h, hi: (k[a] + 1) as f64 * size + h });
                    !paint_fits_split(bounds, ctx, b, fits)
                })
                .collect()
        };
        varies.extend(new_keys.into_iter().zip(found));
        let edges: Vec<(u32, u32)> = edges.into_par_iter().zip(&keys).filter(|(_, k)| varies[*k]).map(|(e, _)| e).collect();
        // The vertices not yet read, read with the quarter points.
        let fresh_verts = &m.verts[at_vert.len() / n..];
        let mut pts: Vec<V3> = Vec::with_capacity(fresh_verts.len() + 3 * edges.len());
        pts.extend_from_slice(fresh_verts);
        let qpts: Vec<V3> = edges
            .par_iter()
            .flat_map_iter(|&(a, b)| {
                let (a, b) = (m.verts[a as usize], m.verts[b as usize]);
                [0.25, 0.5, 0.75].map(|s| lerp(a, b, s))
            })
            .collect();
        pts.extend_from_slice(&qpts);
        let mut vals = paint.at(&pts);
        at_vert.extend(vals.drain(..fresh_verts.len() * n));
        let split: Vec<(u32, u32)> = (0..edges.len())
            .into_par_iter()
            .filter(|&k| {
                let (a, b) = (edges[k].0 as usize, edges[k].1 as usize);
                (0..n).any(|j| {
                    let (va, vb) = (at_vert[a * n + j], at_vert[b * n + j]);
                    (0..3).map(|s| vals[(3 * k + s) * n + j]).any(|q| q < va.min(vb) - PAINT_STEP || q > va.max(vb) + PAINT_STEP)
                })
            })
            .map(|k| edges[k])
            .collect();
        if split.is_empty() {
            break;
        }
        let chords: Vec<V3> = split.iter().map(|&(a, b)| lerp(m.verts[a as usize], m.verts[b as usize], 0.5)).collect();
        let base = m.verts.len() as u32;
        fresh = base;
        m.verts.extend(chords);
        let middle: FxHashMap<(u32, u32), u32> = split.iter().enumerate().map(|(k, &e)| (e, base + k as u32)).collect();
        let half = |a: u32, b: u32| middle.get(&(a.min(b), a.max(b))).copied();
        let mut tris = Vec::with_capacity(m.tris.len() + 3 * split.len());
        for t in &m.tris {
            let mids = [0, 1, 2].map(|e| half(t[e], t[(e + 1) % 3]));
            let r = |i: usize| t[i % 3];
            match mids.iter().filter(|x| x.is_some()).count() {
                0 => tris.push(*t),
                1 => {
                    let e = mids.iter().position(Option::is_some).unwrap();
                    let (p, q, s, pq) = (r(e), r(e + 1), r(e + 2), mids[e].unwrap());
                    tris.extend([[p, pq, s], [pq, q, s]]);
                }
                2 => {
                    let u = mids.iter().position(Option::is_none).unwrap();
                    let (s, p, q) = (r(u), r(u + 1), r(u + 2));
                    let (pq, qs) = (mids[(u + 1) % 3].unwrap(), mids[(u + 2) % 3].unwrap());
                    tris.extend([[pq, q, qs], [p, pq, qs], [p, qs, s]]);
                }
                _ => {
                    let [ab, bc, ca] = mids.map(Option::unwrap);
                    tris.extend([[t[0], ab, ca], [ab, t[1], bc], [ca, bc, t[2]], [ab, bc, ca]]);
                }
            }
        }
        m.tris = tris;
    }
    at_vert.extend(paint.at(&m.verts[at_vert.len() / n..]));
    (m, at_vert)
}

/// Points moved `d` beneath the surface by Newton steps (kept once half that deep), so paint is read in the
/// point's own material, not across a gap; points that can't get there (no gradient, thinner than `d`) stay.
pub(super) fn beneath(local: &Local, pts: &[V3], d: f64) -> Vec<V3> {
    if pts.is_empty() {
        return Vec::new();
    }
    let mut at = pts.to_vec();
    let mut todo: Vec<usize> = Vec::new();
    for step in 0..4 {
        let g = if step == 0 {
            local.grads(pts)
        } else {
            if todo.is_empty() {
                break;
            }
            let query: Vec<V3> = todo.iter().map(|&i| at[i]).collect();
            local.grads(&query)
        };
        if step == 0 {
            for (i, g) in g.into_iter().enumerate() {
                let n = norm([g[1], g[2], g[3]]);
                if g[0] <= -0.5 * d * n {
                    continue;
                }
                if !(n > 0.0 && n.is_finite()) {
                    at[i] = pts[i];
                    continue;
                }
                let t = (g[0] + d * n) / (n * n);
                at[i] = std::array::from_fn(|k| at[i][k] - t * g[k + 1]);
                todo.push(i);
            }
        } else {
            let mut next = Vec::new();
            for (i, g) in todo.into_iter().zip(g) {
                let n = norm([g[1], g[2], g[3]]);
                if g[0] <= -0.5 * d * n {
                    continue;
                }
                if !(n > 0.0 && n.is_finite()) || step == 3 {
                    at[i] = pts[i];
                    continue;
                }
                let t = (g[0] + d * n) / (n * n);
                at[i] = std::array::from_fn(|k| at[i][k] - t * g[k + 1]);
                next.push(i);
            }
            todo = next;
        }
    }
    at
}

/// Paint read on tapes simplified per block of 8 cells (as `Local`), in Morton-ordered runs of `RUN_BLOCKS`
/// blocks so only one run's blocks are held at a time. Read as one tape (`Tape::many`): channels share most of
/// what they read (a wrapped lettering's outline), each block's narrowed and run once for all.
pub(super) struct Paint<'a> {
    pub(super) tapes: &'a [Arc<Tape>],
    pub(super) many: &'a Arc<Tape>,
    pub(super) bounds: Option<&'a Local<'a>>,
    pub(super) ctx: &'a Ctx,
    pub(super) under: &'a (dyn Fn(&[V3]) -> Vec<V3> + Sync + 'a),
    pub(super) origin: V3,
    pub(super) hi: V3,
    pub(super) size: f64,
    /// Values read, their instructions, and the instructions building the blocks' tapes.
    pub(super) reads: std::cell::Cell<[usize; 3]>,
    /// The instructions bounding paint over blocks (`paint_fits`).
    pub(super) fits: &'a std::sync::atomic::AtomicUsize,
}

const RUN_BLOCKS: usize = 2048;

impl<'a> Paint<'a> {
    /// The shared `paint_local` when its origin and block size match this `Paint` (avoids re-narrowing
    /// the combined paint tape from scratch across `paint_fits`, `split_paint`, `stepping`, `cut_paint`,
    /// and `Sides`).
    pub(super) fn shared_local(&self) -> Option<&'a Local<'a>> {
        self.bounds.filter(|l| l.origin() == self.origin && l.size() == self.size)
    }

    /// Every channel at each point, a point's together.
    pub(super) fn at(&self, pts: &[V3]) -> Vec<f64> {
        let n = self.tapes.len();
        if n == 0 || pts.is_empty() {
            return Vec::new();
        }
        if let Some(shared) = self.shared_local() {
            return Run { paint: self, local: RunLocal::Shared(shared) }.read(pts);
        }
        let mut out = vec![0.0; n * pts.len()];
        for run in self.runs(pts) {
            let v = self.run(false).read(&run.iter().map(|&i| pts[i as usize]).collect::<Vec<_>>());
            for (&i, v) in run.iter().zip(v.chunks(n.max(1))) {
                out[i as usize * n..(i as usize + 1) * n].copy_from_slice(v);
            }
        }
        out
    }

    pub(super) fn runs(&self, pts: &[V3]) -> Vec<Vec<u32>> {
        use rayon::prelude::*;
        let spread = |v: u64| (0..21).fold(0u64, |m, b| m | ((v >> b) & 1) << (3 * b));
        let (origin, size) = (self.origin, self.size);
        let key = |p: &V3| -> u64 {
            (0..3).fold(0, |m, a| {
                let k = ((p[a] - origin[a]) / size).floor() + 1.0;
                m | spread(k.clamp(0.0, (1u64 << 21) as f64 - 1.0) as u64) << a
            })
        };
        let mut order: Vec<(u64, u32)> = pts.par_iter().enumerate().map(|(i, p)| (key(p), i as u32)).collect();
        order.par_sort_unstable();
        let mut runs: Vec<Vec<u32>> = vec![Vec::new()];
        let (mut blocks, mut last) = (0, None);
        for (k, i) in order {
            if last != Some(k) {
                if blocks == RUN_BLOCKS {
                    runs.push(Vec::new());
                    blocks = 0;
                }
                (blocks, last) = (blocks + 1, Some(k));
            }
            runs.last_mut().unwrap().push(i);
        }
        runs
    }

    pub(super) fn run(&self, share: bool) -> Run<'_> {
        let local = match share.then(|| self.shared_local()).flatten() {
            Some(shared) => RunLocal::Shared(shared),
            None => RunLocal::Owned(Local::new(self.many, self.ctx, self.origin, self.size).with_bounds(self.hi)),
        };
        Run { paint: self, local }
    }
}

pub(super) enum RunLocal<'a> {
    Shared(&'a Local<'a>),
    Owned(Local<'a>),
}

impl<'a> RunLocal<'a> {
    pub(super) fn as_local(&self) -> &Local<'a> {
        match self {
            RunLocal::Shared(l) => l,
            RunLocal::Owned(l) => l,
        }
    }

    pub(super) fn is_shared(&self) -> bool {
        matches!(self, RunLocal::Shared(_))
    }
}

pub(super) struct Run<'a> {
    paint: &'a Paint<'a>,
    local: RunLocal<'a>,
}

impl Run<'_> {
    /// `Paint::at` within the run.
    pub(super) fn read(&self, pts: &[V3]) -> Vec<f64> {
        if self.paint.tapes.is_empty() || pts.is_empty() {
            return Vec::new();
        }
        let at = (self.paint.under)(pts);
        let local = self.local.as_local();
        let (work, blocks) = (local.work(), local.blocks_work());
        let mut all = local.eval_many(&at);
        all.iter_mut().for_each(|v| *v = v.clamp(0.0, 1.0));
        let [r, w, b] = self.paint.reads.get();
        let added_blocks = if self.local.is_shared() { 0 } else { local.blocks_work() - blocks };
        self.paint.reads.set([r + all.len(), w + local.work() - work, b + added_blocks]);
        all
    }
}

pub(super) fn apart(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).fold(0.0, |d, (x, y)| d.max((x - y).abs()))
}
