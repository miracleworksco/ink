//! One collapse, proposed and checked: its shape (topology, flips, slivers,
//! planes), paint seams, and where its tracked vertices land.

use super::super::{Candidate, DEAD, NONE, Near, Plan, Proposal, State, centroid, fan_step, has_area, segment_dist2};
use ink_core::V3;
use ink_core::v3::{dot, normal};

enum Seam {
    Any,
    Blocked,
    Pair([u32; 2]),
}

#[derive(Default)]
pub(super) struct TrackScratch {
    fan: Vec<(u32, [u32; 3])>,
    after: Vec<(u32, [u32; 3], Near)>,
    seams: Vec<(u32, [V3; 2])>,
    first: Vec<usize>,
}

#[derive(Default)]
pub(super) struct ProposeScratch {
    plan: Plan,
    pub(super) track: TrackScratch,
    costs: Vec<(f64, u32)>,
    pub(super) edges: Vec<(u32, V3)>,
}

impl State<'_> {
    pub(super) fn propose(&self, u: u32, tol: f64, refused: [&[u32]; 2], need_probes: bool, scratch: &mut ProposeScratch) -> Proposal {
        if self.fixed[u as usize] || self.stays[u as usize] {
            return Proposal::Shape(None);
        }
        let along = self.along_seam(u);
        if matches!(along, Seam::Blocked) {
            return Proposal::Shape(None);
        }
        let q = self.quad[u as usize];
        scratch.costs.clear();
        // `u` is not fixed, so its fan is closed: the vertex right after `u` in each incident
        // triangle enumerates every distinct neighbour of `u` exactly once.
        for &t in &self.vt[u as usize] {
            let v = fan_step(self.tris[t as usize], u).0;
            if let Seam::Pair([a, b]) = along
                && v != a
                && v != b
            {
                continue;
            }
            if self.fixed[v as usize] || refused[0].contains(&v) || refused[1].contains(&v) || !self.keeps_planes(u, v) {
                continue;
            }
            let mut qv = q;
            qv.add(&self.quad[v as usize]);
            scratch.costs.push((qv.eval(self.pos[v as usize]).max(0.0), v));
        }
        scratch.costs.sort_unstable_by(|p, q| p.0.total_cmp(&q.0).then(p.1.cmp(&q.1)));
        if refused[0].is_empty() && refused[1].is_empty() {
            let c = scratch.costs.iter().copied().find(|&(_, v)| self.plan(u, v, &mut scratch.plan));
            return Proposal::Shape(c.map(|(cost, v)| Candidate { cost, u, v, checked: false }));
        }
        let mut list = Vec::new();
        for i in 0..scratch.costs.len() {
            let (cost, v) = scratch.costs[i];
            if self.plan(u, v, &mut scratch.plan) && self.track(tol, &mut scratch.plan, &mut scratch.track) {
                let sides = if self.reads.is_some() { self.side_probes(&scratch.plan).collect() } else { Vec::new() };
                let probes = if need_probes { self.probes_in(&scratch.plan, tol, &mut scratch.edges) } else { Vec::new() };
                list.push((Candidate { cost, u, v, checked: true }, probes, sides));
            }
        }
        Proposal::Checked(list)
    }

    /// Where u's triangles lie in more than one paint region, the neighbours
    /// u may move onto: the two along its seam (none where seams meet).
    fn along_seam(&self, u: u32) -> Seam {
        if self.region.is_empty() {
            return Seam::Any;
        }
        let tu = &self.vt[u as usize];
        let Some(&t0) = tu.first() else { return Seam::Any };
        let r0 = self.region[t0 as usize];
        if tu.iter().all(|&t| self.region[t as usize] == r0) {
            return Seam::Any;
        }
        let mut on = [NONE; 2];
        let mut n = 0usize;
        for &t in tu {
            let rt = self.region[t as usize];
            for x in self.tris[t as usize] {
                if x == u || on[..n].contains(&x) {
                    continue;
                }
                let across = tu.iter().copied().find(|&o| o != t && self.tris[o as usize].contains(&x));
                if across.is_some_and(|o| self.region[o as usize] != rt) {
                    if n == 2 {
                        return Seam::Blocked;
                    }
                    on[n] = x;
                    n += 1;
                }
            }
        }
        if n == 2 { Seam::Pair(on) } else { Seam::Blocked }
    }

    /// The edges of v's new fan between two paint regions, by the triangle
    /// holding each. An edge out of the fan whose other triangle is unknown
    /// (another block's) counts as none.
    fn seam_edges(&self, fan: &[(u32, [u32; 3])], tu: &[u32], out: &mut Vec<(u32, [V3; 2])>) {
        out.clear();
        for &(t, tri) in fan {
            let rt = self.region[t as usize];
            for k in 0..3 {
                let (a, b) = (tri[k], tri[(k + 1) % 3]);
                let across = match fan.iter().find(|&&(o, ot)| o != t && ot.contains(&a) && ot.contains(&b)) {
                    Some(&(o, _)) => Some(o),
                    None => self.vt[a as usize].iter().copied().find(|&o| o != t && !tu.contains(&o) && self.tris[o as usize].contains(&b)),
                };
                if across.is_some_and(|o| self.region[o as usize] != rt) {
                    out.push((t, [self.pos[a as usize], self.pos[b as usize]]));
                }
            }
        }
    }

    /// Where `read_sides` reads a plan's new triangles, and the seam and region each is read for.
    pub(super) fn side_probes<'p>(&'p self, p: &'p Plan) -> impl Iterator<Item = (V3, u32, u32)> + 'p {
        p.rewrite.iter().filter(|r| r.1 != DEAD).flat_map(move |&(t, tri)| {
            let c = centroid(self.tri(tri));
            tri.into_iter().filter(|&w| self.seam[w as usize] != NONE).map(move |w| (c, self.seam[w as usize], self.region[t as usize]))
        })
    }

    /// False if collapsing u onto v changes topology or flips a triangle. Far
    /// vertices keep >= 3 neighbours under concurrent collapses: each takes 3
    /// consecutive triangles of the fan, which no other chosen one touches.
    pub(super) fn plan(&self, u: u32, v: u32, p: &mut Plan) -> bool {
        p.u = u;
        p.v = v;
        p.rewrite.clear();
        p.assign.clear();
        let (tu, tv) = (&self.vt[u as usize], &self.vt[v as usize]);
        // Both `u` and `v` are non-fixed, so each has a closed fan where the vertex right after
        // the centre in each triangle enumerates every distinct neighbour exactly once.
        let (mut a, mut b) = (NONE, NONE);
        let mut nu_stack = [0u32; 32];
        let mut nu_len = 0usize;
        let mut nu_heap: Vec<u32> = Vec::new();
        for &t in tu {
            let (v1, v2) = fan_step(self.tris[t as usize], u);
            if v1 == v || v2 == v {
                let apex = if v1 == v { v2 } else { v1 };
                if a == NONE {
                    a = apex;
                } else if b == NONE {
                    b = apex;
                } else {
                    return false;
                }
                continue;
            }
            if nu_heap.is_empty() {
                if nu_len < nu_stack.len() {
                    nu_stack[nu_len] = v1;
                    nu_len += 1;
                } else {
                    nu_heap.extend_from_slice(&nu_stack);
                    nu_heap.push(v1);
                }
            } else {
                nu_heap.push(v1);
            }
        }
        if b == NONE || self.vt[a as usize].len() <= 3 || self.vt[b as usize].len() <= 3 {
            return false;
        }
        // Remove the apexes `a` and `b` from `nu` so the `tv` scan needs no extra inequalities.
        let nu: &[u32] = if nu_heap.is_empty() {
            for ap in [a, b] {
                if let Some(pos) = nu_stack[..nu_len].iter().position(|&x| x == ap) {
                    nu_len -= 1;
                    nu_stack[pos] = nu_stack[nu_len];
                }
            }
            &nu_stack[..nu_len]
        } else {
            for ap in [a, b] {
                if let Some(pos) = nu_heap.iter().position(|&x| x == ap) {
                    nu_heap.swap_remove(pos);
                }
            }
            &nu_heap
        };
        // Link condition: no neighbour of `v` is in `N(u) \ {u, v, a, b}`.
        if tv.iter().any(|&t| nu.contains(&fan_step(self.tris[t as usize], v).0)) {
            return false;
        }
        // An input sliver's orientation is judged against u's whole fan (lazy: almost all triangles have area).
        let mut fan: Option<V3> = None;
        let check_x = self.along_x.is_finite();
        let has_planes = !self.planes.is_empty();
        for &t in tu {
            let old = self.tris[t as usize];
            if old.contains(&v) {
                p.rewrite.push((t, DEAD));
                continue;
            }
            let new = old.map(|w| if w == u { v } else { w });
            let (po, pn) = (self.tri(old), self.tri(new));
            let (no, nn) = (normal(po), normal(pn));
            let reference = if has_area(po, no) {
                no
            } else {
                *fan.get_or_insert_with(|| {
                    tu.iter().fold([0.0; 3], |s, &t| {
                        let n = normal(self.tri(self.tris[t as usize]));
                        [s[0] + n[0], s[1] + n[1], s[2] + n[2]]
                    })
                })
            };
            if !has_area(pn, nn) || dot(reference, nn) <= 0.0 {
                return false;
            }
            if check_x && (0..3).any(|k| (pn[k][0] - pn[(k + 1) % 3][0]).abs() > self.along_x) {
                return false;
            }
            if has_planes && !self.keeps_planar_collar(u, v, new, po, pn, no, nn) {
                return false;
            }
            p.rewrite.push((t, new));
        }
        // Reject collapses that fold any rewritten triangle coplanar onto an edge-adjacent neighbour.
        for (idx, &(t, new)) in p.rewrite.iter().enumerate() {
            if new == DEAD {
                continue;
            }
            let nn = normal(self.tri(new));
            for k in 0..3 {
                let (ea, eb, ec) = (new[k], new[(k + 1) % 3], new[(k + 2) % 3]);
                let folds = |ed: u32, nb_tri: [u32; 3]| {
                    let nb_n = normal(self.tri(nb_tri));
                    dot(nn, nb_n) < 0.0
                        && ink_kernel::mesh::Coordinates::Binary.overlaps([self.pos[ea as usize], self.pos[eb as usize], self.pos[ec as usize], self.pos[ed as usize]])
                };
                if ea == v || eb == v {
                    let other = if ea == v { eb } else { ea };
                    for &(_, new2) in &p.rewrite[idx + 1..] {
                        if new2 != DEAD
                            && new2.contains(&other)
                            && let Some(ed) = new2.into_iter().find(|&w| w != v && w != other)
                            && folds(ed, new2)
                        {
                            return false;
                        }
                    }
                    if other == a || other == b {
                        for &nb in tv {
                            let nbt = self.tris[nb as usize];
                            if nbt != DEAD
                                && !nbt.contains(&u)
                                && nbt.contains(&other)
                                && let Some(ed) = nbt.into_iter().find(|&w| w != v && w != other)
                                && folds(ed, nbt)
                            {
                                return false;
                            }
                        }
                    }
                } else {
                    for &nb in &self.vt[ea as usize] {
                        if nb == t {
                            continue;
                        }
                        let nbt = self.tris[nb as usize];
                        if nbt != DEAD
                            && !nbt.contains(&u)
                            && nbt.contains(&eb)
                            && let Some(ed) = nbt.into_iter().find(|&w| w != ea && w != eb)
                            && folds(ed, nbt)
                        {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    /// Retracks u and its triangles' tracked vertices onto v's new fan: false if
    /// one lies beyond tol (a seam vertex, beyond tol of the fan's seam). Each
    /// tries its own rewritten triangle first, or for a removed triangle
    /// (u, v, x), those at x.
    pub(super) fn track(&self, tol: f64, p: &mut Plan, ts: &mut TrackScratch) -> bool {
        let (u, v) = (p.u, p.v);
        let (tu, tv) = (&self.vt[u as usize], &self.vt[v as usize]);
        ts.fan.clear();
        ts.fan.extend(tv.iter().map(|&t| (t, self.tris[t as usize])).filter(|(_, tri)| !tri.contains(&u)));
        ts.fan.extend(p.rewrite.iter().copied().filter(|&(_, tri)| tri != DEAD));
        let on_seam = |w: u32| self.seam[w as usize] != NONE;
        let has_seams = !self.region.is_empty() && (on_seam(u) || tu.iter().any(|&t| self.tracked(t).any(on_seam)));
        if has_seams {
            self.seam_edges(&ts.fan, tu, &mut ts.seams);
        } else {
            ts.seams.clear();
        }
        ts.after.clear();
        let tol2 = tol * tol;
        let ensure_after = |after: &mut Vec<(u32, [u32; 3], Near)>| {
            if after.is_empty() {
                after.extend(ts.fan.iter().map(|&(t, tri)| (t, tri, Near::new(self.tri(tri)))));
            }
        };
        let track_vert = |w: u32, first: &[usize], after: &mut Vec<(u32, [u32; 3], Near)>, assign: &mut Vec<(u32, u32, f64)>| {
            let q = self.orig[w as usize];
            if on_seam(w) {
                for &(t, s) in &ts.seams {
                    let d = segment_dist2(q, s);
                    if d <= tol2 {
                        assign.push((w, t, d.sqrt()));
                        return true;
                    }
                }
                return false;
            }
            ensure_after(after);
            let rest = (0..after.len()).filter(|k| !first.contains(k));
            for k in first.iter().copied().chain(rest) {
                let d = after[k].2.dist2(q);
                if d <= tol2 {
                    assign.push((w, after[k].0, d.sqrt()));
                    return true;
                }
            }
            false
        };
        if !track_vert(u, &[], &mut ts.after, &mut p.assign) {
            return false;
        }
        for &t in tu {
            let mut w = self.head[t as usize];
            if w == NONE {
                continue;
            }
            ts.first.clear();
            let mut first_ready = false;
            while w != NONE {
                if !on_seam(w) && !first_ready {
                    ensure_after(&mut ts.after);
                    match ts.after.iter().position(|a| a.0 == t) {
                        Some(k) => ts.first.push(k),
                        None => {
                            let tri = self.tris[t as usize];
                            let x = tri.into_iter().find(|&y| y != u && y != v).unwrap_or(tri[2]);
                            ts.first.extend(ts.after.iter().enumerate().filter(|(_, a)| a.1.contains(&x)).map(|(k, _)| k));
                        }
                    }
                    first_ready = true;
                }
                if !track_vert(w, &ts.first, &mut ts.after, &mut p.assign) {
                    return false;
                }
                w = self.next[w as usize];
            }
        }
        true
    }
}
