//! Paint steps cut into a mesh (`Cut`), and the reads that keep a simplified seam on its regions' sides (`Sides`).

use super::paint::{Paint, RunLocal, apart, stepping};
use super::{PAINT_STEP, lerp};
use ink_core::V3;
use ink_kernel::mesh::Mesh;
use ink_kernel::octree::Local;

/// Paint steps cut into a mesh. Each triangle whose corners have two paints (one against two) is cut along the
/// bisected change on its two edges from the lone corner, at a vertex on each edge that every triangle on it
/// shares (any other triangle there is halved), so each piece has one paint and the mesh stays closed;
/// three-paint triangles stay whole and keep their corners, gradual ones stay whole. Pieces joined by an edge
/// other than a cut are one region. A cut vertex is one vertex, read by each piece at that piece's end of its
/// bisection (`reads`). A cut whose bisection never left an end of its edge (the paint steps at that vertex) is
/// that vertex: the pieces on its side have it as theirs, those across read it at the cut's far end, and no
/// piece lies between. A cut's vertex with one region on both sides (its seam ends at three paints or a gradual
/// change), or with cuts that disagree, stays where it is (`keep`).
pub(super) struct Cut {
    pub(super) mesh: Mesh,
    pub(super) region: Vec<u32>,
    /// Each vertex's cut, where one region meets another (`NONE` elsewhere).
    pub(super) seam: Vec<u32>,
    pub(super) keep: Vec<bool>,
    /// Per cut: its bisection's ends and the region on each side.
    ends: Vec<([V3; 2], [u32; 2])>,
    /// Where each piece's corners read their paint: cut k's bisection's end 0 or 1 (2 k, 2 k + 1), or the
    /// corner's own vertex (`NONE`).
    reads: Vec<[u32; 3]>,
}

/// `at`: the paint at each vertex.
pub(super) fn cut_paint(m: Mesh, at: &[f64], paint: &Paint) -> Cut {
    use rustc_hash::FxHashMap;
    const NONE: u32 = u32::MAX;
    let n = paint.tapes.len();
    let nv = m.verts.len();
    if n == 0 {
        return Cut { region: Vec::new(), seam: vec![NONE; nv], keep: Vec::new(), ends: Vec::new(), reads: Vec::new(), mesh: m };
    }
    let steps = stepping(&m, at, paint);
    let at = |i: u32| &at[i as usize * n..(i as usize + 1) * n];
    let same = |a: u32, b: u32| apart(at(a), at(b)) <= PAINT_STEP;
    let mut keep = vec![false; nv];
    let lone: Vec<Option<[u32; 3]>> = m
        .tris
        .iter()
        .zip(&steps)
        .map(|(&t, &s)| {
            if !s {
                return None;
            }
            let lone = match (same(t[0], t[1]), same(t[1], t[2]), same(t[2], t[0])) {
                (false, true, false) => Some(t),
                (false, false, true) => Some([t[1], t[2], t[0]]),
                (true, false, false) => Some([t[2], t[0], t[1]]),
                _ => None,
            };
            if lone.is_none() {
                t.iter().for_each(|&i| keep[i as usize] = true);
            }
            lone
        })
        .collect();
    let key = |a: u32, b: u32| (a.min(b), a.max(b));
    let mut cuts: FxHashMap<(u32, u32), u32> = FxHashMap::default();
    // Per cut: its edge's ends (the lone corner's first) and the bisection's ends near each.
    let mut ends: Vec<([u32; 2], [V3; 2])> = Vec::new();
    for c in lone.iter().flatten() {
        for o in [c[1], c[2]] {
            cuts.entry(key(c[0], o)).or_insert_with(|| {
                ends.push(([c[0], o], [m.verts[c[0] as usize], m.verts[o as usize]]));
                ends.len() as u32 - 1
            });
        }
    }
    let firsts: Vec<V3> = ends.iter().map(|e| e.1[0]).collect();
    let edge_runs = paint.runs(&firsts);
    let share = edge_runs.len() == 1;
    for edges in edge_runs {
        let run = paint.run(share);
        for _ in 0..20 {
            let mids: Vec<V3> = edges.iter().map(|&k| lerp(ends[k as usize].1[0], ends[k as usize].1[1], 0.5)).collect();
            let pm = run.read(&mids);
            for (&k, (pm, x)) in edges.iter().zip(pm.chunks(n).zip(mids)) {
                let e = &mut ends[k as usize];
                let near = (apart(pm, at(e.0[0])) > apart(pm, at(e.0[1]))) as usize;
                e.1[near] = x;
            }
        }
    }
    // Pieces, with the end of its edge each corner on a cut lies nearer (NONE off one); cuts within a triangle.
    let mut verts = m.verts;
    // A paint change splits an edge of the drawn surface. Projecting the
    // cut back onto the field can fold a triangle across a nearby sheet.
    verts.extend(ends.iter().map(|e| lerp(e.1[0], e.1[1], 0.5)));
    let mid = |a: u32, b: u32| cuts.get(&key(a, b)).map(|&k| nv as u32 + k);
    let (mut pieces, mut near, mut walls): (Vec<[u32; 3]>, Vec<[u32; 3]>, Vec<(u32, u32)>) = (Vec::new(), Vec::new(), Vec::new());
    for (t, c) in m.tris.iter().zip(&lone) {
        let r = |i: usize| t[i % 3];
        let mids = [0, 1, 2].map(|e| mid(r(e), r(e + 1)));
        let mut push = |p: [u32; 3], e: [u32; 3]| {
            pieces.push(p);
            near.push(e);
        };
        match (c, mids.iter().flatten().count()) {
            (Some([l, a, b]), 2) if mid(*a, *b).is_none() => {
                let (la, lb) = (mid(*l, *a).unwrap(), mid(*l, *b).unwrap());
                push([*l, la, lb], [NONE, *l, *l]);
                push([la, *a, *b], [*a, NONE, NONE]);
                push([la, *b, lb], [*a, NONE, *b]);
                walls.push(key(la, lb));
            }
            (_, 0) => push(*t, [NONE; 3]),
            (_, k) => {
                // Halved on each cut edge; each new corner nearer the edge's end it shares a piece with.
                if c.is_some() {
                    t.iter().for_each(|&i| keep[i as usize] = true);
                }
                let side = |p: [u32; 3]| {
                    p.map(|w| match (0..3).find(|&e| mids[e] == Some(w)) {
                        Some(e) if p.contains(&r(e + 1)) => r(e + 1),
                        Some(e) => r(e),
                        None => NONE,
                    })
                };
                let pieces: Vec<[u32; 3]> = match k {
                    1 => {
                        let e = mids.iter().position(Option::is_some).unwrap();
                        let (p, q, s, pq) = (r(e), r(e + 1), r(e + 2), mids[e].unwrap());
                        vec![[p, pq, s], [pq, q, s]]
                    }
                    2 => {
                        let u = mids.iter().position(Option::is_none).unwrap();
                        let (s, p, q) = (r(u), r(u + 1), r(u + 2));
                        let (pq, qs) = (mids[(u + 1) % 3].unwrap(), mids[(u + 2) % 3].unwrap());
                        vec![[pq, q, qs], [p, pq, qs], [p, qs, s]]
                    }
                    _ => {
                        let [ab, bc, ca] = mids.map(Option::unwrap);
                        vec![[t[0], ab, ca], [ab, t[1], bc], [ca, bc, t[2]], [ab, bc, ca]]
                    }
                };
                pieces.into_iter().for_each(|p| push(p, side(p)));
            }
        }
    }
    // A cut at or indistinguishable in export (GLB f32 or 3MF {:.5}) from an end of its edge is that vertex;
    // the pieces that leaves without area go.
    let same_3mf = |a: f64, b: f64| (a - b).abs() < 2e-5 && format!("{a:.5}") == format!("{b:.5}");
    let same_export = |a: V3, b: V3| (0..3).all(|d| a[d] as f32 == b[d] as f32) || (0..3).all(|d| same_3mf(a[d], b[d]));
    let at_end: Vec<Option<usize>> = ends
        .iter()
        .enumerate()
        .map(|(k, e)| {
            let v = verts[nv + k];
            (0..2).find(|&i| e.1[i] == verts[e.0[i] as usize]).or_else(|| {
                (0..2).filter(|&i| same_export(v, verts[e.0[i] as usize])).min_by(|&a, &b| {
                    let d = |i: usize| (0..3).map(|c| (v[c] - verts[e.0[i] as usize][c]).powi(2)).sum::<f64>();
                    d(a).total_cmp(&d(b))
                })
            })
        })
        .collect();
    let place = |w: u32| match (w as usize).checked_sub(nv).and_then(|k| at_end[k].map(|i| ends[k].0[i])) {
        Some(end) => end,
        None => w,
    };
    let mut reads: Vec<[u32; 3]> = pieces
        .iter()
        .zip(&near)
        .map(|(p, e)| {
            std::array::from_fn(|c| {
                let k = if e[c] == NONE { return NONE } else { p[c] as usize - nv };
                let side = (e[c] == ends[k].0[1]) as usize;
                (2 * k + side) as u32
            })
        })
        .collect();
    if at_end.iter().any(Option::is_some) {
        pieces.iter_mut().for_each(|p| *p = p.map(place));
        let whole = |p: &[u32; 3]| p[0] != p[1] && p[1] != p[2] && p[2] != p[0];
        let mut kept = pieces.iter().map(whole);
        reads.retain(|_| kept.next().unwrap());
        pieces.retain(whole);
        walls = walls.iter().map(|&(a, b)| key(place(a), place(b))).filter(|w| w.0 != w.1).collect();
    }
    // Regions: pieces joined across every edge but a cut within a triangle.
    let mut parent: Vec<u32> = (0..pieces.len() as u32).collect();
    let edges: Vec<((u32, u32), u32)> = {
        use rayon::prelude::*;
        let mut e: Vec<((u32, u32), u32)> = pieces.par_iter().enumerate().flat_map_iter(|(f, p)| (0..3).map(move |e| (key(p[e], p[(e + 1) % 3]), f as u32))).collect();
        e.par_sort_unstable();
        walls.par_sort_unstable();
        e
    };
    for on in edges.chunk_by(|a, b| a.0 == b.0).filter(|on| walls.binary_search(&on[0].0).is_err()) {
        for &(_, f) in &on[1..] {
            let (a, b) = (ink_kernel::mesh::find(&mut parent, on[0].1), ink_kernel::mesh::find(&mut parent, f));
            parent[a.max(b) as usize] = a.min(b);
        }
    }
    let region: Vec<u32> = (0..pieces.len() as u32).map(|f| ink_kernel::mesh::find(&mut parent, f)).collect();
    // Each cut's regions by side: the pieces reading its ends, and those with the vertex it is as theirs.
    let mut at_vertex: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
    for (k, i) in at_end.iter().enumerate() {
        if let Some(i) = i {
            at_vertex.entry(ends[k].0[*i]).or_default().push(k as u32);
        }
    }
    let mut sides: Vec<[Option<u32>; 2]> = vec![[None; 2]; ends.len()];
    let mut mixed = vec![false; ends.len()];
    let mut side = |k: usize, i: usize, g: u32| {
        mixed[k] |= sides[k][i].is_some_and(|r| r != g);
        sides[k][i] = Some(g);
    };
    for ((p, r), &g) in pieces.iter().zip(&reads).zip(&region) {
        for (&w, &r) in p.iter().zip(r) {
            match r {
                NONE => at_vertex.get(&w).into_iter().flatten().for_each(|&k| side(k as usize, at_end[k as usize].unwrap(), g)),
                r => side(r as usize / 2, r as usize % 2, g),
            }
        }
    }
    // A seam: one region a side, and different. A vertex several cuts are is on a seam where they agree.
    let seamed = |k: usize| match (sides[k], mixed[k]) {
        ([Some(a), Some(b)], false) if a != b => Some([a, b]),
        _ => None,
    };
    let mut seam = vec![NONE; verts.len()];
    keep.resize(verts.len(), false);
    for k in (0..ends.len()).filter(|&k| at_end[k].is_none()) {
        match seamed(k) {
            Some(_) => seam[nv + k] = k as u32,
            None => keep[nv + k] = true,
        }
    }
    for (&w, cuts) in &at_vertex {
        let across = |k: u32| seamed(k as usize).map(|s| (s[at_end[k as usize].unwrap()], s[1 - at_end[k as usize].unwrap()]));
        match across(cuts[0]) {
            Some(first) if cuts.iter().all(|&k| across(k) == Some(first)) => seam[w as usize] = cuts[0],
            _ => keep[w as usize] = true,
        }
    }
    let ends: Vec<([V3; 2], [u32; 2])> = ends.iter().zip(&sides).map(|(e, s)| (e.1, s.map(|r| r.unwrap_or(NONE)))).collect();
    Cut { mesh: Mesh { verts, tris: pieces }, region, seam, keep, ends, reads }
}

impl Cut {
    /// The simplified mesh, closed, with where paint is read and each triangle's corners' places among those
    /// (`Viewed::paint`): a vertex's own place, or the first end of a cut's bisection its corners read
    /// if none reads the vertex.
    pub(super) fn closed(&self, s: crate::simplify::Simplified, paint: &Paint, original: &[f64]) -> (Mesh, Vec<V3>, Vec<[u32; 3]>) {
        use rustc_hash::FxHashMap;
        const NONE: u32 = u32::MAX;
        let mut m = s.mesh;
        if self.region.is_empty() {
            let at = m.verts.clone();
            return (m, at, Vec::new());
        }
        // A triangle that came to a seam's vertex as the seam was simplified reads on its region's side.
        let mut reads: Vec<[u32; 3]> = m
            .tris
            .iter()
            .zip(&s.tris_from)
            .map(|(t, &from)| {
                std::array::from_fn(|c| {
                    let w = s.verts_from[t[c] as usize] as usize;
                    if self.mesh.tris[from as usize][c] == w as u32 && self.reads[from as usize][c] != NONE {
                        return self.reads[from as usize][c];
                    }
                    let Some((_, regions)) = self.ends.get(self.seam[w] as usize) else { return NONE };
                    let side = (self.region[from as usize] == regions[1]) as usize;
                    2 * self.seam[w] + side as u32
                })
            })
            .collect();
        let mut index = vec![NONE; m.verts.len()];
        let mut verts = Vec::with_capacity(m.verts.len());
        let mut snapped = Vec::new();
        let n = paint.tapes.len();
        for t in &mut m.tris {
            for w in t.iter_mut() {
                if index[*w as usize] == NONE {
                    index[*w as usize] = verts.len() as u32;
                    verts.push(m.verts[*w as usize]);
                    let from = s.verts_from[*w as usize] as usize;
                    if from < original.len() / n && self.mesh.verts[from] != m.verts[*w as usize] {
                        snapped.push((index[*w as usize] as usize, from));
                    }
                }
                *w = index[*w as usize];
            }
        }
        m.verts = verts;
        let mut own = vec![false; m.verts.len()];
        for (t, r) in m.tris.iter().zip(&reads) {
            t.iter().zip(r).filter(|(_, r)| **r == NONE).for_each(|(&w, _)| own[w as usize] = true);
        }
        // Snapping a rim to a plane can cross a paint step. In that
        // case read the input point that determined the triangle's side.
        let mut at = m.verts.clone();
        let values = paint.at(&snapped.iter().map(|&(i, _)| at[i]).collect::<Vec<_>>());
        for ((i, from), value) in snapped.into_iter().zip(values.chunks(n)) {
            if apart(value, &original[from * n..(from + 1) * n]) > PAINT_STEP {
                at[i] = self.mesh.verts[from];
            }
        }
        let mut place: FxHashMap<(u32, u32), u32> = FxHashMap::default();
        for (t, r) in m.tris.iter().zip(&mut reads) {
            for (&w, r) in t.iter().zip(r.iter_mut()) {
                *r = match *r {
                    NONE => w,
                    end => *place.entry((w, end)).or_insert_with(|| {
                        let end = self.ends[(end / 2) as usize].0[(end % 2) as usize];
                        match std::mem::replace(&mut own[w as usize], true) {
                            false => {
                                at[w as usize] = end;
                                w
                            }
                            true => {
                                at.push(end);
                                at.len() as u32 - 1
                            }
                        }
                    }),
                };
            }
        }
        if reads == m.tris {
            reads.clear();
        }
        (m, at, reads)
    }
}

/// Whether points read the paint on a region's side of a cut (`Seams::reads`): within a step of its bisection's
/// end there, read from any thread and counted.
pub(super) struct Sides<'a> {
    local: RunLocal<'a>,
    work_before: usize,
    channels: usize,
    under: &'a (dyn Fn(&[V3]) -> Vec<V3> + Sync + 'a),
    cut: &'a Cut,
    /// Each cut's paint at each end.
    ends: Vec<f64>,
    read: std::sync::atomic::AtomicUsize,
}

impl<'a> Sides<'a> {
    pub(super) fn new(paint: &'a Paint<'a>, cut: &'a Cut) -> Sides<'a> {
        let ends = paint.at(&cut.ends.iter().flat_map(|e| e.0).collect::<Vec<_>>());
        let local = match paint.shared_local() {
            Some(shared) => RunLocal::Shared(shared),
            None => RunLocal::Owned(Local::new(paint.many, paint.ctx, paint.origin, paint.size).with_bounds(paint.hi)),
        };
        let work_before = local.as_local().work();
        Sides { local, work_before, channels: paint.tapes.len(), under: paint.under, cut, ends, read: Default::default() }
    }

    pub(super) fn read(&self, q: &[(V3, u32, u32)]) -> Vec<bool> {
        let n = self.channels;
        let at = (self.under)(&q.iter().map(|p| p.0).collect::<Vec<_>>());
        let vals = self.local.as_local().eval_many(&at);
        self.read.fetch_add(q.len(), std::sync::atomic::Ordering::Relaxed);
        q.iter()
            .enumerate()
            .map(|(i, &(_, k, region))| {
                let Some(side) = self.cut.ends[k as usize].1.iter().position(|&r| r == region) else { return false };
                let want = &self.ends[(2 * k as usize + side) * n..][..n];
                (0..n).all(|j| (vals[i * n + j].clamp(0.0, 1.0) - want[j]).abs() <= PAINT_STEP)
            })
            .collect()
    }

    /// Adds its reads to the paint's.
    pub(super) fn counted(&self, paint: &Paint) {
        let [r, w, b] = paint.reads.get();
        let read = self.read.load(std::sync::atomic::Ordering::Relaxed);
        let local = self.local.as_local();
        let added_blocks = if self.local.is_shared() { 0 } else { local.blocks_work() };
        paint.reads.set([r + read, w + local.work() - self.work_before, b + added_blocks]);
    }
}
