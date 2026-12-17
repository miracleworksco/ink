//! The faces crossing a cell's samples, read from the field's tangents.

use super::occupied_centroid;
use super::parts::{SECANT_STEPS, sets_part};
use super::planes::{
    Slope, back_to_back, matching_slope, model_error_all_any_lazy, model_error_lazy, plane_at, plane_occupancy, plane_of, scaled_plane_at, share_at, shifted_unit_plane, slope,
    slope_from_unit, unit, unit_plane,
};
use crate::cells::K;
use crate::eval::{Ctx, eval_points};
use crate::tape::Tape;
use ink_core::{V3, v3};

pub(crate) fn tangent_offsets(tape: &Tape, ctx: &Ctx, pts: &[V3], h: f64) -> (Vec<(f64, V3)>, Vec<[f64; 4]>) {
    let (out, g, _) = tangent_near(tape, ctx, pts, h);
    (out, g)
}

pub(crate) fn tangent_near(tape: &Tape, ctx: &Ctx, pts: &[V3], h: f64) -> (Vec<(f64, V3)>, Vec<[f64; 4]>, Vec<usize>) {
    let (out, g, near, _, _) = tangent_near_with_raw(tape, ctx, pts, h, false);
    (out, g, near)
}

pub(crate) fn tangent_near_with_raw(tape: &Tape, ctx: &Ctx, pts: &[V3], h: f64, keep_raw: bool) -> (Vec<(f64, V3)>, Vec<[f64; 4]>, Vec<usize>, Option<Vec<[f64; 4]>>, Vec<f64>) {
    let s = h / K as f64;
    let mut g = crate::eval::eval_grads(tape, ctx, pts);
    let raw = keep_raw.then(|| g.clone());
    let (mut near, mut dir, mut t, mut f0, mut raw_v0): (Vec<usize>, Vec<V3>, Vec<f64>, Vec<f64>, Vec<f64>) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (i, gi) in g.iter_mut().enumerate() {
        if let Some((n, d)) = unit_plane(gi) {
            let raw_v = gi[0];
            *gi = plane_of((n, d));
            if d.abs() < s {
                near.push(i);
                dir.push(n);
                t.push(d);
                f0.push(raw_v);
                raw_v0.push(raw_v);
            }
        }
    }
    if !near.is_empty() {
        let mut t0 = vec![0.0; near.len()];
        let mut steps = vec![[0.0f64; 2]; near.len()];
        let mut active: Vec<usize> = (0..near.len()).collect();
        let mut at: Vec<V3> = Vec::with_capacity(near.len());
        let mut f = Vec::new();
        for _ in 0..SECANT_STEPS {
            at.clear();
            at.extend(active.iter().map(|&k| v3::add(pts[near[k]], v3::scale(dir[k], t[k]))));
            eval_points(tape, ctx, &at, &mut f);
            let mut moved = false;
            let mut next_active = Vec::with_capacity(active.len());
            for (ai, &k) in active.iter().enumerate() {
                let fk = f[ai];
                let (df, dt) = (fk - f0[k], t[k] - t0[k]);
                if fk == 0.0 || df == 0.0 || !((df > 0.0 && dt > 0.0) || (df < 0.0 && dt < 0.0)) {
                    continue;
                }
                let next = t[k] - (fk / df) * dt;
                if !(next.abs() < 2.0 * s) {
                    continue;
                }
                (t0[k], f0[k]) = (t[k], fk);
                let step = next - t[k];
                moved |= step.abs() > 1e-9 * s;
                steps[k] = [steps[k][1], step];
                t[k] = next;
                next_active.push(k);
            }
            if !moved || next_active.is_empty() {
                break;
            }
            active = next_active;
        }
        // Steps shrinking by a steady share (no slope on the zero) are summed to their limit, kept if the field vanishes there.
        let ahead: Vec<(usize, f64)> = (0..near.len())
            .filter_map(|k| {
                let [before, last] = steps[k];
                let share = last / before;
                (last.abs() > 1e-9 * s && share > 0.2 && share < 0.95).then(|| (k, t[k] + last * share / (1.0 - share))).filter(|x| x.1.abs() < 2.0 * s)
            })
            .collect();
        if !ahead.is_empty() {
            let at: Vec<V3> = ahead.iter().map(|&(k, to)| v3::add(pts[near[k]], v3::scale(dir[k], to))).collect();
            let mut f = Vec::new();
            eval_points(tape, ctx, &at, &mut f);
            for (&(k, to), f) in ahead.iter().zip(&f) {
                if f.abs() <= 1e-3 * f0[k].abs() {
                    t[k] = to;
                }
            }
        }
        for (k, &i) in near.iter().enumerate() {
            g[i][0] = -t[k];
        }
    }
    let out = g
        .iter()
        .map(|g| {
            let o = plane_occupancy(g, s);
            (o, if o > 0.0 && o < 1.0 { occupied_centroid(g, s) } else { [0.0; 3] })
        })
        .collect();
    (out, g, near, raw, raw_v0)
}

#[derive(Clone, Debug)]
pub(crate) struct Faces {
    pub(crate) planes: Vec<[f64; 4]>,
    pub(crate) any: bool,
    pub(crate) read: Vec<(usize, u16)>,
}

impl Faces {
    pub(crate) fn set(&self, inside: bool) -> (Vec<[f64; 4]>, bool) {
        if self.any { (self.planes.iter().map(|g| g.map(|v| -v)).collect(), !inside) } else { (self.planes.clone(), inside) }
    }

    pub(crate) fn at(&self, d: V3) -> f64 {
        let v = self.planes.iter().map(|g| match unit_plane(g) {
            Some((n, off)) => v3::dot(n, d) - off,
            None => plane_at(g, d) / slope(g).max(1e-300),
        });
        if self.any { v.fold(f64::INFINITY, f64::min) } else { v.fold(f64::NEG_INFINITY, f64::max) }
    }
}

/// 1 / phi^2: no face at a round place in a sample crosses the line between two points at this share.
const BETWEEN: f64 = 0.381_966_011_250_105;

pub(crate) fn region_faces(tape: &Tape, ctx: &Ctx, pts: &[V3], h: f64, several: bool, flat: bool) -> (Vec<(f64, V3)>, Vec<Faces>) {
    let (share, g, near) = tangent_near(tape, ctx, pts, h);
    let (share, faces, _) = region_faces_from_tangent(tape, ctx, pts, h / K as f64, share, &g, &near, several, flat);
    (share, faces)
}

pub(crate) fn region_faces_from_tangent(
    tape: &Tape,
    ctx: &Ctx,
    pts: &[V3],
    s: f64,
    mut share: Vec<(f64, V3)>,
    g: &[[f64; 4]],
    near: &[usize],
    several: bool,
    flat: bool,
) -> (Vec<(f64, V3)>, Vec<Faces>, Vec<[f64; 4]>) {
    let read = read_points(tape, ctx, pts, near, s);
    let (near_faces, _) = sample_faces_indexed(tape, ctx, pts, s, several, flat, Some(&mut share), g, near, &read, None);
    let mut faces: Vec<Faces> = g.iter().map(|g| Faces { planes: vec![*g], any: false, read: Vec::new() }).collect();
    for (&i, nf) in near.iter().zip(near_faces) {
        if let Some(f) = nf {
            faces[i] = f;
        }
    }
    (share, faces, read)
}

/// Point `q` of a sample's sixteen; nudged off-grid because a max-of-faces field has no gradient on a tie.
pub(crate) fn read_offset(q: usize, s: f64) -> V3 {
    let r = if q < 8 { 0.25 * s } else { 0.5 * s };
    std::array::from_fn(|a| if q >> a & 1 == 1 { r } else { -r } + [1e-6, 1.618e-6, 2.718e-6][a] * s)
}

pub(super) fn read_points(tape: &Tape, ctx: &Ctx, pts: &[V3], at: &[usize], s: f64) -> Vec<[f64; 4]> {
    crate::eval::eval_grads(tape, ctx, &at.iter().flat_map(|&i| (0..16).map(move |q| v3::add(pts[i], read_offset(q, s)))).collect::<Vec<V3>>())
}

const BESIDE: [(usize, usize); 20] =
    [(0, 1), (0, 2), (0, 4), (1, 3), (1, 5), (2, 3), (2, 6), (3, 7), (4, 5), (4, 6), (5, 7), (6, 7), (0, 8), (1, 9), (2, 10), (3, 11), (4, 12), (5, 13), (6, 14), (7, 15)];

#[inline]
fn dist_sq(a: V3, b: V3) -> f64 {
    let (dx, dy, dz) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    dx * dx + dy * dy + dz * dz
}

pub(super) type ReadInfo = [Option<(V3, f64, f64)>; 16];

/// Returns per-`near` face overrides (`None` means single default plane `g[near[n]]` with empty `read`),
/// plus the normals and distances computed here (empty if supplied by the caller).
pub(super) fn sample_faces_indexed(
    tape: &Tape,
    ctx: &Ctx,
    pts: &[V3],
    s: f64,
    several: bool,
    flat: bool,
    mut share: Option<&mut [(f64, V3)]>,
    g: &[[f64; 4]],
    near: &[usize],
    read: &[[f64; 4]],
    precomputed_infos: Option<&[ReadInfo]>,
) -> (Vec<Option<Faces>>, Vec<ReadInfo>) {
    let offsets: [V3; 16] = std::array::from_fn(|q| read_offset(q, s));
    let mut faces: Vec<Option<Faces>> = vec![None; near.len()];
    if near.is_empty() {
        return (faces, Vec::new());
    }
    let tol_s = 1e-9 * s;
    const NORM_TOL_SQ: f64 = 1e-18;
    // Precompute (unit_normal, unshifted_d, shifted_d) once per read point for every near sample.
    let owned_infos: Vec<ReadInfo> = if precomputed_infos.is_some() {
        Vec::new()
    } else {
        (0..near.len())
            .map(|n| {
                let sr = &read[16 * n..16 * n + 16];
                std::array::from_fn(|q| unit_plane(&sr[q]).map(|(un, d)| (un, d, d + v3::dot(un, offsets[q]))))
            })
            .collect()
    };
    let infos: &[ReadInfo] = precomputed_infos.unwrap_or(&owned_infos);
    let one_plane = |n: usize| {
        let Some((gn, gd)) = unit_plane(&g[near[n]]) else { return false };
        infos[n].iter().all(|info| info.is_some_and(|(ln, _, ld)| dist_sq(ln, gn) <= NORM_TOL_SQ && (ld - gd).abs() <= tol_s))
    };
    let open: Vec<usize> = (0..near.len()).filter(|&n| !one_plane(n)).collect();
    if open.is_empty() {
        return (faces, owned_infos);
    }
    let apart = |n: usize, p: usize, q: usize| {
        let up = infos[n][p].map_or([0.0; 3], |x| x.0);
        let uq = infos[n][q].map_or([0.0; 3], |x| x.0);
        v3::norm(v3::sub(up, uq))
    };
    let asked: Vec<(usize, usize, usize)> =
        if flat { Vec::new() } else { open.iter().flat_map(|&n| BESIDE.iter().map(move |&(p, q)| (n, p, q))).filter(|&(n, p, q)| apart(n, p, q) > 1e-9).collect() };
    let between = if asked.is_empty() {
        Vec::new()
    } else {
        crate::eval::eval_grads(
            tape,
            ctx,
            &asked
                .iter()
                .map(|&(n, p, q)| {
                    let (a, b) = (offsets[p], offsets[q]);
                    v3::add(pts[near[n]], std::array::from_fn(|k| a[k] + BETWEEN * (b[k] - a[k])))
                })
                .collect::<Vec<V3>>(),
        )
    };
    struct ExactEntry {
        n: usize,
        planes: [[f64; 4]; 16],
        read_at: [(usize, u16); 16],
        len: usize,
        any: bool,
    }
    let mut turn = asked.iter().zip(&between);
    let mut exact_at: Vec<ExactEntry> = Vec::new();
    for &n in &open {
        let i = near[n];
        #[inline]
        fn root(of: &[usize; 16], mut p: usize) -> usize {
            while of[p] != p {
                p = of[p];
            }
            p
        }
        #[inline]
        fn join(of: &mut [usize; 16], p: usize, q: usize) {
            let (a, b) = (root(of, p), root(of, q));
            of[a.max(b)] = a.min(b);
        }
        let mut of: [usize; 16] = std::array::from_fn(|k| k);
        if !flat {
            for &(p, q) in &BESIDE {
                let delta = apart(n, p, q);
                let one = if delta <= 1e-9 {
                    true
                } else {
                    let (_, m) = turn.next().expect("a gradient asked for");
                    let um = unit(m);
                    let up = infos[n][p].map_or([0.0; 3], |x| x.0);
                    let uq = infos[n][q].map_or([0.0; 3], |x| x.0);
                    v3::norm(v3::sub(um, up)).min(v3::norm(v3::sub(um, uq))) >= 0.5 * BETWEEN * delta
                };
                if one {
                    join(&mut of, p, q);
                }
            }
        }
        let info = &infos[n];
        if flat {
            if !several {
                continue;
            }
            // Sort valid normals by a fixed linear projection `k = n0 + phi^-1 n1 + phi^-2 n2`:
            // ||na - nb|| <= 1e-9 implies |ka - kb| <= 1.24e-9 < 2e-9, turning 120 pairwise checks
            // into ~15 adjacent checks on curved surfaces.
            const W1: f64 = 0.618_033_988_749_895;
            const W2: f64 = 0.381_966_011_250_105;
            let mut order = [(0.0f64, 0u8); 16];
            let mut n_ord = 0usize;
            for q in 0..16 {
                if let Some((nq, _, _)) = info[q] {
                    let key = nq[0] + W1 * nq[1] + W2 * nq[2];
                    let mut pos = n_ord;
                    while pos > 0 && order[pos - 1].0 > key {
                        order[pos] = order[pos - 1];
                        pos -= 1;
                    }
                    order[pos] = (key, q as u8);
                    n_ord += 1;
                }
            }
            let mut joined_any = false;
            for i in 0..n_ord {
                let (ka, p) = (order[i].0, order[i].1 as usize);
                let Some((na, _, da)) = info[p] else { continue };
                let rp = if joined_any { root(&of, p) } else { p };
                for j in i + 1..n_ord {
                    if order[j].0 - ka > 2e-9 {
                        break;
                    }
                    let q = order[j].1 as usize;
                    if joined_any && root(&of, q) == rp {
                        continue;
                    }
                    if let Some((nb, _, db)) = info[q]
                        && dist_sq(na, nb) <= NORM_TOL_SQ
                        && (da - db).abs() <= tol_s
                    {
                        join(&mut of, p, q);
                        joined_any = true;
                    }
                }
            }
            if !joined_any {
                continue;
            }
        } else {
            for p in 0..16 {
                let Some((na, _, da)) = info[p] else { continue };
                let rp = root(&of, p);
                for q in p + 1..16 {
                    if root(&of, q) == rp {
                        continue;
                    }
                    if let Some((nb, _, db)) = info[q]
                        && dist_sq(na, nb) <= NORM_TOL_SQ
                        && (da - db).abs() <= tol_s
                    {
                        join(&mut of, p, q);
                    }
                }
            }
        }
        let mut masks = [0u16; 16];
        for q in 0..16 {
            masks[root(&of, q)] |= 1u16 << q;
        }
        let mut planes = [[0.0; 4]; 16];
        let mut read_at = [(0usize, 0u16); 16];
        let mut n_planes = 0usize;
        let mut valid_planes = true;
        let mut any_multi = false;
        for &mask in &masks {
            if mask == 0 {
                continue;
            }
            if mask.count_ones() > 1 {
                any_multi = true;
            }
            let first_q = mask.trailing_zeros() as usize;
            let mut best_q = first_q;
            let mut best_depth = info[first_q].map_or(f64::INFINITY, |x| x.1.abs());
            let mut m = mask & (mask - 1);
            while m != 0 {
                let q = m.trailing_zeros() as usize;
                m &= m - 1;
                let depth = info[q].map_or(f64::INFINITY, |x| x.1.abs());
                if depth < best_depth {
                    best_depth = depth;
                    best_q = q;
                }
            }
            let Some((pn, _, pd)) = info[best_q] else {
                valid_planes = false;
                break;
            };
            planes[n_planes] = plane_of((pn, pd));
            read_at[n_planes] = (best_q, mask);
            n_planes += 1;
        }
        if !valid_planes {
            continue;
        }
        if n_planes == 1 {
            if !flat {
                faces[n] = Some(Faces { planes: vec![g[i]], any: false, read: vec![read_at[0]] });
            }
            continue;
        }
        if flat {
            if !several || !any_multi {
                continue;
            }
        } else if !several {
            continue;
        }
        let sample_read = &read[16 * n..16 * n + 16];
        let mut read_slope: [Option<Option<Slope>>; 16] = [None; 16];
        let mut scales = [Slope::Linear(1.0); 16];
        let mut valid_scales = true;
        for j in 0..n_planes {
            let q = read_at[j].0;
            let Some((pn, _, _)) = info[q] else {
                valid_scales = false;
                break;
            };
            let Some(sc) = *read_slope[q].get_or_insert_with(|| slope_from_unit(&sample_read[q], pn)) else {
                valid_scales = false;
                break;
            };
            scales[j] = sc;
        }
        if !valid_scales {
            continue;
        }
        let pslice = &planes[..n_planes];
        let sslice = &scales[..n_planes];
        if flat {
            let (all, any) = model_error_all_any_lazy(sample_read, info, &mut read_slope, &offsets, pslice, sslice, tol_s);
            if all.min(any) <= tol_s {
                exact_at.push(ExactEntry { n, planes, read_at, len: n_planes, any: any < all });
            }
            continue;
        }
        let (all, any) = model_error_all_any_lazy(sample_read, info, &mut read_slope, &offsets, pslice, sslice, f64::INFINITY);
        let one = match unit_plane(&g[i]).zip(matching_slope(&g[i], sample_read)) {
            Some((gp, g_sc)) => {
                let g_unit = plane_of(gp);
                model_error_lazy(sample_read, info, &mut read_slope, &offsets, sslice, false, f64::INFINITY, |d, sc_q| scaled_plane_at(&g_unit, d, g_sc, sc_q))
            }
            None => f64::INFINITY,
        };
        if all.min(any) < one {
            let f = Faces { planes: pslice.to_vec(), any: any < all, read: read_at[..n_planes].to_vec() };
            if let Some(sh) = share.as_deref_mut() {
                let (v, c, _) = sets_part(None, &[f.set(true)], s);
                sh[i] = share_at(v, c);
            }
            faces[n] = Some(f);
        }
    }
    if exact_at.is_empty() {
        return (faces, owned_infos);
    }
    // A plane is a flat face's if the field a ten-millionth of a sample from its point still reads it.
    let step: V3 = [0.618e-7 * s, -0.414e-7 * s, 0.732e-7 * s];
    let total_asked: usize = exact_at.iter().map(|e| e.len).sum();
    let mut asked_pts: Vec<V3> = Vec::with_capacity(total_asked);
    for e in &exact_at {
        let p = pts[near[e.n]];
        for j in 0..e.len {
            let off = offsets[e.read_at[j].0];
            asked_pts.push([p[0] + off[0] + step[0], p[1] + off[1] + step[1], p[2] + off[2] + step[2]]);
        }
    }
    let again = crate::eval::eval_grads(tape, ctx, &asked_pts);
    let mut cursor = 0usize;
    for e in exact_at {
        let mut is_flat = [false; 16];
        let mut flat_count = 0usize;
        for j in 0..e.len {
            let r = &again[cursor + j];
            let l = &e.planes[j];
            let d = v3::add(offsets[e.read_at[j].0], step);
            let ok = shifted_unit_plane(r, d).zip(unit_plane(l)).is_some_and(|((rn, rd), (ln, ld))| v3::norm(v3::sub(rn, ln)) <= 1e-12 && (rd - ld).abs() <= 1e-9 * s);
            is_flat[j] = ok;
            if ok {
                flat_count += 1;
            }
        }
        cursor += e.len;
        if flat_count < 2 {
            if flat_count == 1 && !e.any {
                let idx = (0..e.len).find(|&j| is_flat[j]).unwrap();
                faces[e.n] = Some(Faces { planes: vec![g[near[e.n]]], any: false, read: vec![e.read_at[idx]] });
            }
            continue;
        }
        let flat_planes: Vec<[f64; 4]> = (0..e.len).filter(|&j| is_flat[j]).map(|j| e.planes[j]).collect();
        if back_to_back(&flat_planes) {
            continue;
        }
        let f = Faces { planes: flat_planes, any: e.any, read: Vec::new() };
        let all_flat = flat_count == e.len;
        if all_flat && share.is_none() {
            faces[e.n] = Some(f);
            continue;
        }
        let (v, c, _) = sets_part(None, &[f.set(true)], s);
        let matches_all = all_flat || (sets_part(None, &[Faces { planes: e.planes[..e.len].to_vec(), any: e.any, read: Vec::new() }.set(true)], s).0 - v).abs() <= 1e-9;
        if matches_all {
            if let Some(sh) = share.as_deref_mut() {
                sh[near[e.n]] = share_at(v, c);
            }
            faces[e.n] = Some(f);
        } else if !e.any {
            let flats: Vec<(usize, u16)> = (0..e.len).filter(|&j| is_flat[j]).map(|j| e.read_at[j]).collect();
            faces[e.n] = Some(Faces { planes: vec![g[near[e.n]]], any: false, read: flats });
        }
    }
    (faces, owned_infos)
}
