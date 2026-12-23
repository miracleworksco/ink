//! Flat-plane detection: rim snapping and the plane/collar checks on collapses.

use super::{COS_COLLAR, COS_FLAT, Field, NONE, State, centroid, has_area, ids, max_edge2, mid, probe};
use ink_core::V3;
use ink_core::sign::inside;
use ink_core::v3::{cross, dot, norm, normal, sub};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

/// Inserts `pid` unless the slot is full or holds the same plane already.
pub(super) fn add_plane(slot: &mut [u32; 3], pid: u32, planes: &[(V3, f64)], eps: f64) -> bool {
    let cand = planes[pid as usize];
    for p in slot.iter_mut() {
        if *p == NONE {
            *p = pid;
            return true;
        }
        let q = planes[*p as usize];
        if *p == pid || (dot(q.0, cand.0) >= COS_FLAT && (q.1 - cand.1).abs() <= eps) {
            return false;
        }
    }
    false
}

/// Minimum-norm projection onto the intersection of 1..=3 planes; `None` if
/// they are nearly dependent.
fn project_onto_planes(orig: V3, ps: &[(V3, f64)]) -> Option<V3> {
    match ps {
        [(n0, d0)] => {
            let r0 = dot(*n0, orig) + d0;
            Some(std::array::from_fn(|k| orig[k] - r0 * n0[k]))
        }
        [(n0, d0), (n1, d1)] => {
            let r0 = dot(*n0, orig) + d0;
            let r1 = dot(*n1, orig) + d1;
            let c = dot(*n0, *n1);
            let det = 1.0 - c * c;
            if det <= 1e-4 {
                return None;
            }
            let l0 = (r0 - c * r1) / det;
            let l1 = (r1 - c * r0) / det;
            Some(std::array::from_fn(|k| orig[k] - l0 * n0[k] - l1 * n1[k]))
        }
        [(n0, d0), (n1, d1), (n2, d2)] => {
            let r0 = dot(*n0, orig) + d0;
            let r1 = dot(*n1, orig) + d1;
            let r2 = dot(*n2, orig) + d2;
            let c0 = cross(*n1, *n2);
            let c1 = cross(*n2, *n0);
            let c2 = cross(*n0, *n1);
            let det = dot(*n0, c0);
            if det.abs() <= 1e-4 {
                return None;
            }
            Some(std::array::from_fn(|k| orig[k] - (r0 * c0[k] + r1 * c1[k] + r2 * c2[k]) / det))
        }
        _ => None,
    }
}

impl State<'_> {
    /// Finds flat faces, snaps rim/crease vertices within `tol` onto them, and
    /// records per-vertex planes so no collapse pulls a flat face off its plane.
    pub(super) fn snap_planar_rims(&mut self, tol: f64, field: Option<Field>) {
        let nv = self.pos.len();
        let nt = self.tris.len();
        let plane_eps = (1e-4 * tol).clamp(1e-12, 1e-6);
        self.plane_eps = plane_eps;
        self.tol = tol;

        let un: Vec<Option<V3>> = self
            .tris
            .par_iter()
            .map(|&t| {
                let p = self.tri(t);
                let n = normal(p);
                has_area(p, n).then(|| {
                    let l = norm(n);
                    n.map(|c| c / l)
                })
            })
            .collect();

        let strict_plane: Vec<bool> = (0..nv)
            .into_par_iter()
            .map(|u| {
                if self.fixed[u] || self.vt[u].len() < 3 {
                    return false;
                }
                let Some(n0) = un[self.vt[u][0] as usize] else { return false };
                let d0 = -dot(n0, self.pos[u]);
                for &t in &self.vt[u] {
                    let Some(nt) = un[t as usize] else { return false };
                    if dot(nt, n0) < COS_FLAT {
                        return false;
                    }
                    for &w in &self.tris[t as usize] {
                        if (dot(n0, self.pos[w as usize]) + d0).abs() > plane_eps {
                            return false;
                        }
                    }
                }
                true
            })
            .collect();

        let mut is_flat_tri = vec![false; nt];
        for (u, &sp) in strict_plane.iter().enumerate() {
            if sp {
                for &t in &self.vt[u] {
                    is_flat_tri[t as usize] = true;
                }
            }
        }

        let mut planes: Vec<(V3, f64)> = Vec::new();
        let mut tri_plane = vec![NONE; nt];
        let mut queue: Vec<u32> = Vec::new();
        for start in 0..nt {
            if !is_flat_tri[start] || tri_plane[start] != NONE {
                continue;
            }
            let Some(n0) = un[start] else { continue };
            let d0 = -dot(n0, self.pos[self.tris[start][0] as usize]);
            let pid = planes.len() as u32;
            planes.push((n0, d0));
            tri_plane[start] = pid;
            queue.clear();
            queue.push(start as u32);
            let mut head = 0;
            while head < queue.len() {
                let t = queue[head] as usize;
                head += 1;
                for &v in &self.tris[t] {
                    for &nb in &self.vt[v as usize] {
                        let nb_i = nb as usize;
                        if !is_flat_tri[nb_i] || tri_plane[nb_i] != NONE {
                            continue;
                        }
                        let Some(nn) = un[nb_i] else { continue };
                        if dot(nn, n0) >= COS_FLAT && self.tris[nb_i].iter().all(|&w| (dot(n0, self.pos[w as usize]) + d0).abs() <= plane_eps) {
                            tri_plane[nb_i] = pid;
                            queue.push(nb);
                        }
                    }
                }
            }
        }
        if planes.is_empty() {
            return;
        }

        let mut vert_planes = vec![[NONE; 3]; nv];
        let mut frontier: Vec<(u32, u32)> = Vec::new();
        for (ti, &pid) in tri_plane.iter().enumerate() {
            if pid == NONE {
                continue;
            }
            for &v in &self.tris[ti] {
                if add_plane(&mut vert_planes[v as usize], pid, &planes, plane_eps) && self.vt[v as usize].iter().any(|&t| tri_plane[t as usize] != pid) {
                    frontier.push((v, pid));
                }
            }
        }

        // Flood from patch rims through collar triangles (not walls, chamfers,
        // flares) to off-plane rim/crease vertices within tol.
        let mut cand_planes = vert_planes.clone();
        while !frontier.is_empty() {
            let mut next: Vec<(u32, u32)> = Vec::new();
            for &(w, pid) in &frontier {
                let (n, d) = planes[pid as usize];
                for &t in &self.vt[w as usize] {
                    let Some(nt) = un[t as usize] else { continue };
                    if dot(nt, n) <= COS_COLLAR {
                        continue;
                    }
                    for &v in &self.tris[t as usize] {
                        if self.fixed[v as usize] {
                            continue;
                        }
                        if (dot(n, self.orig[v as usize]) + d).abs() > tol {
                            continue;
                        }
                        if add_plane(&mut cand_planes[v as usize], pid, &planes, plane_eps) {
                            next.push((v, pid));
                        }
                    }
                }
            }
            frontier = next;
        }

        // Each vertex's plane stack (satisfied planes, then the rest by distance)
        // lets a bad multi-plane snap step down to fewer planes, not drop it all.
        let mut cand_pos = self.pos.clone();
        let mut snapped = vec![false; nv];
        let mut snap_stack: Vec<[(V3, f64); 3]> = vec![[([0.0; 3], 0.0); 3]; nv];
        let mut snap_base_len = vec![0u8; nv];
        let mut snap_len = vec![0u8; nv];
        for v in 0..nv {
            if self.fixed[v] || cand_planes[v][0] == NONE {
                continue;
            }
            let p0 = self.orig[v];
            let mut already: Vec<(V3, f64)> = Vec::new();
            let mut extra: Vec<(f64, (V3, f64))> = Vec::new();
            for pid in ids(&cand_planes[v]) {
                let pl = planes[pid as usize];
                let r = (dot(pl.0, p0) + pl.1).abs();
                if r <= plane_eps {
                    already.push(pl);
                } else if r <= tol {
                    extra.push((r, pl));
                }
            }
            if extra.is_empty() || already.len() >= 3 {
                continue;
            }
            extra.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            let base = already.len();
            let mut len = base;
            snap_stack[v][..base].copy_from_slice(&already);
            let mut best: Option<V3> = None;
            for (_, pl) in extra {
                if len >= 3 {
                    break;
                }
                snap_stack[v][len] = pl;
                if let Some(p) = project_onto_planes(p0, &snap_stack[v][..len + 1])
                    && norm(sub(p, p0)) <= tol
                {
                    len += 1;
                    best = Some(p);
                }
            }
            if let Some(p) = best {
                snap_base_len[v] = base as u8;
                snap_len[v] = len as u8;
                cand_pos[v] = p;
                snapped[v] = true;
            }
        }

        if snapped.iter().any(|&s| s) {
            let touched_tris: Vec<usize> = (0..nt).filter(|&t| self.tris[t].iter().any(|&v| snapped[v as usize])).collect();
            let mut neighborhood = vec![[0.0; 3]; nv];
            if touched_tris.iter().any(|&t| un[t].is_none()) {
                for (&tri, &n) in self.tris.iter().zip(&un) {
                    if let Some(n) = n {
                        for v in tri {
                            for (sum, component) in neighborhood[v as usize].iter_mut().zip(n) {
                                *sum += component;
                            }
                        }
                    }
                }
            }
            let tri_ok = |t: usize, pos: &[V3]| -> bool {
                let tri = self.tris[t];
                let pn = tri.map(|i| pos[i as usize]);
                let nn = normal(pn);
                let reference = un[t].unwrap_or_else(|| std::array::from_fn(|k| tri.iter().map(|&v| neighborhood[v as usize][k]).sum()));
                if !(has_area(pn, nn) && dot(reference, nn) > 0.0 && (0..3).all(|k| (pn[k][0] - pn[(k + 1) % 3][0]).abs() <= self.along_x)) {
                    return false;
                }
                // Never snap a triangle flat onto a detected face while facing opposite to it.
                for vid in tri {
                    for pid in ids(&cand_planes[vid as usize]) {
                        let (n, d) = planes[pid as usize];
                        if pn.iter().all(|&p| (dot(n, p) + d).abs() <= plane_eps) && dot(nn, n) <= 0.0 {
                            return false;
                        }
                    }
                }
                // Never fold a triangle coplanar onto an edge-adjacent neighbour.
                for k in 0..3 {
                    let (a, b, c) = (tri[k], tri[(k + 1) % 3], tri[(k + 2) % 3]);
                    for &nb in &self.vt[a as usize] {
                        let nb = nb as usize;
                        if nb == t {
                            continue;
                        }
                        let nbt = self.tris[nb];
                        if !nbt.contains(&b) {
                            continue;
                        }
                        let Some(d) = nbt.into_iter().find(|&w| w != a && w != b) else { continue };
                        let nb_n = normal(nbt.map(|i| pos[i as usize]));
                        if dot(nn, nb_n) < 0.0 && ink_kernel::mesh::Coordinates::Binary.overlaps([pos[a as usize], pos[b as usize], pos[c as usize], pos[d as usize]]) {
                            return false;
                        }
                    }
                }
                true
            };
            let step_down = |v: usize, snap_len: &mut [u8], cand_pos: &mut [V3], snapped: &mut [bool]| {
                snap_len[v] -= 1;
                while snap_len[v] > snap_base_len[v] {
                    if let Some(p) = project_onto_planes(self.orig[v], &snap_stack[v][..snap_len[v] as usize])
                        && norm(sub(p, self.orig[v])) <= tol
                    {
                        cand_pos[v] = p;
                        return;
                    }
                    snap_len[v] -= 1;
                }
                cand_pos[v] = self.orig[v];
                snapped[v] = false;
            };
            // Step down only the vertex snapped farthest, so a crease sliver
            // keeps its other two on the crease.
            let worst_snapped = |verts: &[u32], snap_len: &[u8], cand_pos: &[V3], snapped: &[bool]| -> Option<usize> {
                verts.iter().map(|&v| v as usize).filter(|&v| snapped[v]).max_by(|&a, &b| {
                    let score = |v: usize| {
                        let pl = snap_stack[v][snap_len[v] as usize - 1];
                        let r = (dot(pl.0, self.orig[v]) + pl.1).abs();
                        let d = norm(sub(cand_pos[v], self.orig[v]));
                        (r, d)
                    };
                    let (ra, da) = score(a);
                    let (rb, db) = score(b);
                    ra.total_cmp(&rb).then_with(|| da.total_cmp(&db)).then(a.cmp(&b))
                })
            };
            // No snap moves a vertex farther off the field's surface than it was
            // (a flare vertex snapped onto the floor leaves the floor's footprint).
            if let Some(f) = field {
                let mut check_vs: Vec<usize> = (0..nv).filter(|&v| snapped[v]).collect();
                let mut orig_f = vec![0.0; nv];
                let orig_pts: Vec<V3> = check_vs.iter().map(|&v| self.orig[v]).collect();
                for (&v, val) in check_vs.iter().zip(f(&orig_pts)) {
                    orig_f[v] = val.abs();
                }
                while !check_vs.is_empty() {
                    let cand_pts: Vec<V3> = check_vs.iter().map(|&v| cand_pos[v]).collect();
                    let cand_vals = f(&cand_pts);
                    let mut next_vs = Vec::new();
                    for (&v, val) in check_vs.iter().zip(cand_vals) {
                        if val.abs() <= orig_f[v] * (1.0 + 1e-6) + 1e-9 {
                            continue;
                        }
                        step_down(v, &mut snap_len, &mut cand_pos, &mut snapped);
                        if snapped[v] {
                            next_vs.push(v);
                        }
                    }
                    check_vs = next_vs;
                }
            }
            let edge_key = |a, b| if a < b { (a, b) } else { (b, a) };
            let mut edge_tris = HashMap::<_, Vec<usize>>::new();
            let mut queued = vec![false; nt];
            let mut dirty_tris = VecDeque::new();
            for t in touched_tris {
                queued[t] = true;
                dirty_tris.push_back(t);
                if field.is_some() {
                    let [a, b, c] = self.tris[t];
                    for edge in [edge_key(a, b), edge_key(b, c), edge_key(c, a)] {
                        edge_tris.entry(edge).or_default().push(t);
                    }
                }
            }
            let mut dirty_verts: Vec<usize> = (0..nv).filter(|&v| snapped[v]).collect();
            let mut changed = snapped.clone();
            let mut probe_tris = vec![false; nt];
            let enqueue = |v: usize, queued: &mut [bool], dirty_tris: &mut VecDeque<usize>| {
                for &t in &self.vt[v] {
                    let t = t as usize;
                    if !queued[t] {
                        queued[t] = true;
                        dirty_tris.push_back(t);
                    }
                }
            };
            loop {
                while let Some(t) = dirty_tris.pop_front() {
                    queued[t] = false;
                    if self.tris[t].iter().any(|&v| snapped[v as usize])
                        && !tri_ok(t, &cand_pos)
                        && let Some(v) = worst_snapped(&self.tris[t], &snap_len, &cand_pos, &snapped)
                    {
                        step_down(v, &mut snap_len, &mut cand_pos, &mut snapped);
                        enqueue(v, &mut queued, &mut dirty_tris);
                        if !changed[v] {
                            changed[v] = true;
                            dirty_verts.push(v);
                        }
                    }
                }

                let Some(f) = field else { break };
                let mut pending_probes = Vec::new();
                for v in dirty_verts.drain(..) {
                    changed[v] = false;
                    for &t in &self.vt[v] {
                        let t = t as usize;
                        if !probe_tris[t] {
                            probe_tris[t] = true;
                            pending_probes.push(t);
                        }
                    }
                }
                let mut items: Vec<(Vec<u32>, [V3; 2], [V3; 2])> = Vec::new();
                let mut edges = Vec::new();
                let mut seen_edges = HashSet::new();
                for t in pending_probes {
                    probe_tris[t] = false;
                    let tri = self.tris[t];
                    if !tri.iter().any(|&v| snapped[v as usize]) {
                        continue;
                    }
                    let pn = tri.map(|i| cand_pos[i as usize]);
                    let po = tri.map(|i| self.orig[i as usize]);
                    let (nn, no) = (normal(pn), normal(po));
                    if norm(nn) > 0.0 && norm(no) > 0.0 {
                        items.push((tri.to_vec(), probe(centroid(pn), nn, tol), probe(centroid(po), no, tol)));
                    }
                    for k in 0..3 {
                        let (a, b) = (tri[k], tri[(k + 1) % 3]);
                        let edge = edge_key(a, b);
                        if (snapped[a as usize] || snapped[b as usize]) && seen_edges.insert(edge) {
                            edges.push(edge);
                        }
                    }
                }
                for (a, b) in edges {
                    let mut nn = [0.0; 3];
                    let mut no = [0.0; 3];
                    for &t in &edge_tris[&(a, b)] {
                        let tri = self.tris[t];
                        let n1 = normal(tri.map(|i| cand_pos[i as usize]));
                        let n0 = normal(tri.map(|i| self.orig[i as usize]));
                        for k in 0..3 {
                            nn[k] += n1[k];
                            no[k] += n0[k];
                        }
                    }
                    if norm(nn) > 0.0 && norm(no) > 0.0 {
                        let (pa, pb) = (a as usize, b as usize);
                        items.push((vec![a, b], probe(mid(cand_pos[pa], cand_pos[pb]), nn, tol), probe(mid(self.orig[pa], self.orig[pb]), no, tol)));
                    }
                }
                if items.is_empty() {
                    break;
                }
                let pts: Vec<V3> = items.iter().flat_map(|it| it.1).collect();
                let vals = f(&pts);
                let failed: Vec<usize> = (0..items.len()).filter(|&i| !inside(vals[2 * i]) || inside(vals[2 * i + 1])).collect();
                if failed.is_empty() {
                    break;
                }
                let old_pts: Vec<V3> = failed.iter().flat_map(|&i| items[i].2).collect();
                let old_vals = f(&old_pts);
                for (k, &i) in failed.iter().enumerate() {
                    let old_ok = inside(old_vals[2 * k]) && !inside(old_vals[2 * k + 1]);
                    if old_ok
                        && let Some(v) = worst_snapped(&items[i].0, &snap_len, &cand_pos, &snapped)
                        && !changed[v]
                    {
                        changed[v] = true;
                        dirty_verts.push(v);
                    }
                }
                if dirty_verts.is_empty() {
                    break;
                }
                for &v in &dirty_verts {
                    step_down(v, &mut snap_len, &mut cand_pos, &mut snapped);
                    enqueue(v, &mut queued, &mut dirty_tris);
                }
            }

            self.pos = cand_pos;
            for v in 0..nv {
                if snapped[v] {
                    self.moved[v] = norm(sub(self.pos[v], self.orig[v]));
                }
            }
        }

        for v in 0..nv {
            for pid in ids(&cand_planes[v]) {
                let (n, d) = planes[pid as usize];
                if (dot(n, self.pos[v]) + d).abs() <= plane_eps {
                    add_plane(&mut vert_planes[v], pid, &planes, plane_eps);
                }
            }
        }
        self.planes = Arc::from(planes);
        self.vert_planes = vert_planes;
    }

    /// Whether `u` stays on every flat plane it belongs to when moved to `v`.
    pub(super) fn keeps_planes(&self, u: u32, v: u32) -> bool {
        let pv = self.pos[v as usize];
        ids(&self.vert_planes[u as usize]).all(|pid| {
            let (n, d) = self.planes[pid as usize];
            (dot(n, pv) + d).abs() <= self.plane_eps
        })
    }

    /// Collar invariant for `old -> new`: where `new` faces a plane P of its
    /// vertices (and is flat on no other) or is a sliver within tol of P, `old`
    /// must already have been off P the same way, and the collapse either
    /// slides along `old`'s plane parallel to P (extruded fillets and chamfers
    /// still coarsen) or grows neither area nor longest edge.
    pub(super) fn keeps_planar_collar(&self, u: u32, v: u32, new_ids: [u32; 3], po: [V3; 3], pn: [V3; 3], no: V3, nn: V3) -> bool {
        if self.vert_planes[u as usize][0] == NONE
            && self.vert_planes[new_ids[0] as usize][0] == NONE
            && self.vert_planes[new_ids[1] as usize][0] == NONE
            && self.vert_planes[new_ids[2] as usize][0] == NONE
        {
            return true;
        }
        let mut pids = [NONE; 12];
        let mut n_pids = 0usize;
        for vid in [u, new_ids[0], new_ids[1], new_ids[2]] {
            for pid in ids(&self.vert_planes[vid as usize]) {
                if !pids[..n_pids].contains(&pid) {
                    pids[n_pids] = pid;
                    n_pids += 1;
                }
            }
        }
        if n_pids == 0 {
            return true;
        }
        let nn2 = dot(nn, nn);
        let eps = self.plane_eps;
        let tol = self.tol;
        let mut flat_on: u32 = NONE;
        for &pid in &pids[..n_pids] {
            let (n, d) = self.planes[pid as usize];
            if pn.iter().all(|&p| (dot(n, p) + d).abs() <= eps) {
                let dn = dot(nn, n);
                if dn > 0.0 && dn * dn >= COS_FLAT * COS_FLAT * nn2 {
                    flat_on = pid;
                    break;
                }
            }
        }
        let no2 = dot(no, no);
        let dv = sub(self.pos[v as usize], self.pos[u as usize]);
        let d_old = dot(no, dv);
        let shrinks = || nn2 <= no2 && max_edge2(pn) <= max_edge2(po);
        let mut mon_ok: Option<bool> = None;
        for &pid in &pids[..n_pids] {
            if pid == flat_on {
                continue;
            }
            let (n, d) = self.planes[pid as usize];
            let dn = dot(nn, n);
            if pn.iter().all(|&p| (dot(n, p) + d).abs() <= eps) {
                // On P but not flat on it (an eps-tall sliver on a crease of P):
                // never create or grow one.
                if (dn <= 0.0 || dn * dn < COS_FLAT * COS_FLAT * nn2) && (!po.iter().all(|&p| (dot(n, p) + d).abs() <= eps) || !*mon_ok.get_or_insert_with(shrinks)) {
                    return false;
                }
                continue;
            }
            let facing = flat_on == NONE && dn * dn > COS_COLLAR * COS_COLLAR * nn2;
            let thin_sliver = pn.iter().all(|&p| (dot(n, p) + d).abs() <= tol);
            if !facing && !thin_sliver {
                continue;
            }
            let do_ = dot(no, n);
            if po.iter().all(|&p| (dot(n, p) + d).abs() <= eps) {
                return false;
            }
            if facing && do_ * do_ <= COS_COLLAR * COS_COLLAR * no2 {
                return false;
            }
            // Sliding along an extruded strip: same height off P, and within eps
            // of `old`'s plane across the line P ∩ plane(old).
            if facing {
                let no_perp2 = (no2 - do_ * do_).max(0.0);
                if (dot(n, dv)).abs() <= eps && no_perp2 > 0.0 && d_old * d_old <= eps * eps * no_perp2 {
                    continue;
                }
            }
            if !*mon_ok.get_or_insert_with(shrinks) {
                return false;
            }
        }
        true
    }
}
