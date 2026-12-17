use super::Facet;
use super::measure::{SURFACE_HALVINGS, centroid, quarter};
use crate::RegionSel;
use crate::eval::{Ctx, eval_interval, eval_points};
use crate::tape::Tape;
use ink_core::{V3, eval, interval, tape, v3};
use rayon::prelude::*;

pub(crate) const RIM: f64 = 0.866;

pub(crate) fn onto_surface(shape: &Tape, ctx: &Ctx, pts: &[V3], n: V3, reach: f64) -> Vec<V3> {
    if pts.is_empty() {
        return Vec::new();
    }
    let m = pts.len();
    let eval_batch = |p: &[V3], out: &mut Vec<f64>| {
        if p.len() >= 4096 {
            *out = eval::eval_points_par(shape, ctx, p);
        } else {
            eval_points(shape, ctx, p, out);
        }
    };
    let mut f0 = Vec::with_capacity(m);
    eval_batch(pts, &mut f0);
    let at = |c: &V3, t: f64| -> V3 { v3::add(*c, v3::scale(n, t)) };
    let far: Vec<V3> = pts.iter().zip(&f0).map(|(c, v)| at(c, if *v < 0.0 { reach } else { -reach })).collect();
    let mut f1 = Vec::with_capacity(m);
    eval_batch(&far, &mut f1);
    let mut lo = Vec::with_capacity(m);
    let mut hi = Vec::with_capacity(m);
    let mut found = Vec::with_capacity(m);
    let mut active = Vec::with_capacity(m);
    let tol = 4.0 * f64::EPSILON * (1.0 + reach);
    for k in 0..m {
        let neg = f0[k] < 0.0;
        let (a, b) = if neg { (0.0, reach) } else { (-reach, 0.0) };
        lo.push(a);
        hi.push(b);
        let ok = (f1[k] < 0.0) != neg;
        found.push(ok);
        if ok && b - a > tol {
            active.push(k);
        }
    }
    let mut mid_pts = Vec::with_capacity(active.len());
    let mut fm = Vec::with_capacity(active.len());
    let mut next_active = Vec::with_capacity(active.len());
    for _ in 0..SURFACE_HALVINGS {
        if active.is_empty() {
            break;
        }
        mid_pts.clear();
        for &k in &active {
            mid_pts.push(at(&pts[k], 0.5 * (lo[k] + hi[k])));
        }
        eval_batch(&mid_pts, &mut fm);
        next_active.clear();
        for (j, &k) in active.iter().enumerate() {
            let m_val = 0.5 * (lo[k] + hi[k]);
            let v = fm[j];
            if (v < 0.0) == (f0[k] < 0.0) {
                if f0[k] < 0.0 { lo[k] = m_val } else { hi[k] = m_val }
            } else if f0[k] < 0.0 {
                hi[k] = m_val
            } else {
                lo[k] = m_val
            }
            if hi[k] - lo[k] > tol {
                next_active.push(k);
            }
        }
        std::mem::swap(&mut active, &mut next_active);
    }
    pts.iter().zip(lo.iter().zip(&hi)).zip(found).map(|((c, (a, b)), found)| if found { at(c, 0.5 * (a + b)) } else { *c }).collect()
}

pub(crate) fn onto_face(shape: &Tape, ctx: &Ctx, pts: &[V3], n: V3, reach: f64) -> Vec<V3> {
    let on = onto_surface(shape, ctx, pts, n, reach);
    let grads = eval::eval_grads(shape, ctx, &on);
    on.into_iter().zip(pts).zip(&grads).map(|((q, p), g)| if v3::direction([g[1], g[2], g[3]]).is_some_and(|g| v3::dot(g, n) >= RIM) { q } else { *p }).collect()
}

pub(crate) fn rim_pieces(f: &Facet, shape: &Tape, ctx: &Ctx, r: &RegionSel, h: f64) -> Vec<(V3, f64)> {
    let mut tris = vec![f.corners];
    for _ in 0..RIM_DEPTH {
        tris = tris.into_iter().flat_map(quarter).collect();
    }
    let area = f.area / tris.len() as f64;
    let centres: Vec<V3> = tris.iter().map(centroid).collect();
    let on = onto_surface(shape, ctx, &centres, f.normal, f.step.max(1e-9 * h));
    let held = r.holds_on_surface(ctx, &on, h);
    on.into_iter().zip(held).filter(|(_, held)| *held).map(|(p, _)| (p, area)).collect()
}

const RIM_DEPTH: u32 = 4;

pub(crate) fn face_strips(pts: &[Facet], whole: &[bool], shape: &Tape, local: Option<&crate::octree::Local>, ctx: &Ctx, r: Option<&RegionSel>, h: f64) -> Vec<Vec<Strip>> {
    use std::collections::HashMap;
    if !whole.contains(&true) {
        return vec![Vec::new(); pts.len()];
    }
    let step = pts.iter().map(|f| f.step).fold(0.0, f64::max).max(1e-9 * h);
    let key = |p: V3| -> [i64; 3] { p.map(|x| (x / step).floor() as i64) };
    let (mut wlo, mut whi) = ([i64::MAX; 3], [i64::MIN; 3]);
    for (i, f) in pts.iter().enumerate() {
        if !whole[i] {
            continue;
        }
        let a = key(std::array::from_fn(|k| f.corners.iter().map(|c| c[k]).fold(f64::INFINITY, f64::min)));
        let b = key(std::array::from_fn(|k| f.corners.iter().map(|c| c[k]).fold(f64::NEG_INFINITY, f64::max)));
        for k in 0..3 {
            wlo[k] = wlo[k].min(a[k] - 1);
            whi[k] = whi[k].max(b[k] + 1);
        }
    }
    let mut near: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
    for (i, f) in pts.iter().enumerate() {
        let (a, b) = (
            key(std::array::from_fn(|k| f.corners.iter().map(|c| c[k]).fold(f64::INFINITY, f64::min))),
            key(std::array::from_fn(|k| f.corners.iter().map(|c| c[k]).fold(f64::NEG_INFINITY, f64::max))),
        );
        if (0..3).any(|k| b[k] < wlo[k] || a[k] > whi[k]) {
            continue;
        }
        for x in a[0].max(wlo[0])..=b[0].min(whi[0]) {
            for y in a[1].max(wlo[1])..=b[1].min(whi[1]) {
                for z in a[2].max(wlo[2])..=b[2].min(whi[2]) {
                    near.entry([x, y, z]).or_default().push(i);
                }
            }
        }
    }
    let holds = |j: usize, n: V3, q: V3| -> bool {
        let f = &pts[j];
        if v3::dot(f.normal, n) < RIM || v3::dot(v3::sub(q, f.corners[0]), f.normal).abs() > 0.5 * f.step {
            return false;
        }
        let [a, b, c] = f.corners;
        let turn = v3::cross(v3::sub(b, a), v3::sub(c, a));
        let side = |p: V3, s: V3| v3::dot(v3::cross(v3::sub(s, p), v3::sub(q, p)), turn) / (v3::norm(v3::sub(s, p)) * v3::norm(turn)).max(f64::MIN_POSITIVE);
        let e = 1e-9 * f.step;
        side(a, b) >= -e && side(b, c) >= -e && side(c, a) >= -e
    };
    let (near, holds) = (&near, &holds);
    let ends: Vec<(usize, V3, V3, V3)> = (0..pts.len())
        .into_par_iter()
        .filter(|&i| whole[i])
        .flat_map_iter(|i| {
            let f = &pts[i];
            (0..3).filter_map(move |k| {
                let (a, b, c) = (f.corners[k], f.corners[(k + 1) % 3], f.corners[(k + 2) % 3]);
                let mut out = v3::direction(v3::cross(v3::sub(b, a), f.normal))?;
                if v3::dot(out, v3::sub(c, a)) > 0.0 {
                    out = v3::scale(out, -1.0);
                }
                let mid = v3::scale(v3::add(a, b), 0.5);
                let q = v3::add(mid, v3::scale(out, 1e-6 * f.step));
                let held = near.get(&key(q)).is_some_and(|js| js.iter().any(|&j| j != i && holds(j, f.normal, q)));
                (!held).then_some((i, a, b, out))
            })
        })
        .collect();
    let mut strips = vec![Vec::new(); pts.len()];
    if ends.is_empty() {
        return strips;
    }
    let at: Vec<(V3, V3, V3, f64)> = ends.iter().flat_map(|&(i, a, b, out)| [a, v3::scale(v3::add(a, b), 0.5), b].map(|p| (p, out, pts[i].normal, pts[i].step))).collect();
    let reach = face_reach(&at, shape, local, ctx, r, h);
    for (e, &(i, a, b, out)) in ends.iter().enumerate() {
        let strip = Strip { a, b, out, reach: [reach[3 * e], reach[3 * e + 1], reach[3 * e + 2]] };
        if strip.area() != 0.0 {
            strips[i].push(strip);
        }
    }
    strips
}

#[derive(Clone, Copy)]
pub(crate) struct Strip {
    a: V3,
    b: V3,
    out: V3,
    reach: [f64; 3],
}

impl Strip {
    /// Simpson's rule over the reach at the edge's ends and middle: exact for a parabola.
    pub(crate) fn area(&self) -> f64 {
        let [s0, sm, s1] = self.reach;
        v3::norm(v3::sub(self.b, self.a)) * (s0 + 4.0 * sm + s1) / 6.0
    }

    pub(crate) fn at(&self) -> V3 {
        self.across(0.5)
    }

    fn along(&self, u: f64) -> (V3, f64) {
        let [s0, sm, s1] = self.reach;
        (std::array::from_fn(|k| self.a[k] + u * (self.b[k] - self.a[k])), s0 * (1.0 - u) * (1.0 - 2.0 * u) + 4.0 * sm * u * (1.0 - u) + s1 * u * (2.0 * u - 1.0))
    }

    fn across(&self, u: f64) -> V3 {
        let (p, reach) = self.along(u);
        v3::add(p, v3::scale(self.out, 0.5 * reach))
    }

    fn span(&self, u0: f64, u1: f64) -> Strip {
        let ((a, r0), (b, r1)) = (self.along(u0), self.along(u1));
        Strip { a, b, out: self.out, reach: [r0, self.along(0.5 * (u0 + u1)).1, r1] }
    }

    pub(crate) fn cut(&self, field: &dyn Fn(V3) -> f64, within: &mut Vec<Strip>, without: &mut Vec<Strip>) {
        let v: Vec<f64> = (0..=STRIP_SPANS).map(|k| field(self.across(k as f64 / STRIP_SPANS as f64))).collect();
        let mut cuts = vec![0.0];
        for k in 0..STRIP_SPANS {
            if (v[k] <= 0.0) != (v[k + 1] <= 0.0) {
                let (mut lo, mut hi) = (k as f64 / STRIP_SPANS as f64, (k + 1) as f64 / STRIP_SPANS as f64);
                let inside_lo = v[k] <= 0.0;
                for _ in 0..SURFACE_HALVINGS {
                    let mid = 0.5 * (lo + hi);
                    if !(mid > lo && mid < hi) {
                        break;
                    }
                    if (field(self.across(mid)) <= 0.0) == inside_lo { lo = mid } else { hi = mid }
                }
                cuts.push(0.5 * (lo + hi));
            }
        }
        cuts.push(1.0);
        if cuts.len() == 2 {
            if v[0] <= 0.0 {
                within.push(*self)
            } else {
                without.push(*self)
            }
            return;
        }
        for w in cuts.windows(2).filter(|w| w[1] > w[0]) {
            let part = self.span(w[0], w[1]);
            if field(part.at()) <= 0.0 { within.push(part) } else { without.push(part) }
        }
    }
}

const STRIP_SPANS: usize = 8;

pub(super) fn face_reach(at: &[(V3, V3, V3, f64)], shape: &Tape, local: Option<&crate::octree::Local>, ctx: &Ctx, r: Option<&RegionSel>, h: f64) -> Vec<f64> {
    if at.is_empty() {
        return Vec::new();
    }
    if let Some(local) = local {
        let block = at.iter().map(|x| x.3).fold(0.0f64, f64::max).max(1e-9) * 2.0;
        let mut order: Vec<([i64; 3], usize)> = at.iter().enumerate().map(|(i, &(p, _, _, _))| (p.map(|v| (v / block).floor() as i64), i)).collect();
        order.par_sort_unstable();
        let mut groups: Vec<&[([i64; 3], usize)]> = Vec::new();
        for g in order.chunk_by(|a, b| a.0 == b.0) {
            for c in g.chunks(64) {
                groups.push(c);
            }
        }
        let solved: Vec<Vec<(usize, f64)>> = groups
            .par_iter()
            .map(|chunk| {
                let m = chunk.len();
                let mut blo = [f64::INFINITY; 3];
                let mut bhi = [f64::NEG_INFINITY; 3];
                for &(_, idx) in *chunk {
                    let (p, _, _, s) = at[idx];
                    let pad = 2.0 * s + 1e-9 * h;
                    for a in 0..3 {
                        blo[a] = blo[a].min(p[a] - pad);
                        bhi[a] = bhi[a].max(p[a] + pad);
                    }
                }
                let b: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(blo[a], bhi[a]));
                let base = local.tape_over(&b);
                let t = if base.len() > 32 {
                    let mut ch = vec![tape::BOTH; base.len()];
                    eval_interval(&base, ctx, b, Some(&mut ch));
                    base.narrowed(&ch)
                } else {
                    base
                };
                let mut qs = Vec::with_capacity(m);
                let mut lo_hi = Vec::with_capacity(2 * m);
                let mut f_lh = Vec::with_capacity(2 * m);
                let mut mid_pts = Vec::with_capacity(m);
                let mut fm = Vec::with_capacity(m);
                let mut on_pts = Vec::with_capacity(m);
                let mut on_idx = Vec::with_capacity(m);
                let mut held_vals = Vec::with_capacity(m);
                let mut on_face_batch = |idxs: &[usize], dists: &[f64]| -> Vec<bool> {
                    let k_len = idxs.len();
                    let mut out = vec![false; k_len];
                    if k_len == 0 {
                        return out;
                    }
                    qs.clear();
                    lo_hi.clear();
                    for (&local_k, &dist) in idxs.iter().zip(dists) {
                        let (p, dir, n, s) = at[chunk[local_k].1];
                        let q = v3::add(p, v3::scale(dir, dist));
                        qs.push(q);
                        lo_hi.push(v3::sub(q, v3::scale(n, s)));
                        lo_hi.push(v3::add(q, v3::scale(n, s)));
                    }
                    eval_points(&t, ctx, &lo_hi, &mut f_lh);
                    let mut a_arr = vec![0.0; k_len];
                    let mut b_arr = vec![0.0; k_len];
                    let mut tol_arr = vec![0.0; k_len];
                    let mut inner_active = Vec::with_capacity(k_len);
                    let mut valid = Vec::with_capacity(k_len);
                    for j in 0..k_len {
                        if f_lh[2 * j] <= 0.0 && f_lh[2 * j + 1] > 0.0 {
                            let s = at[chunk[idxs[j]].1].3;
                            a_arr[j] = -s;
                            b_arr[j] = s;
                            tol_arr[j] = 4.0 * f64::EPSILON * s;
                            valid.push(j);
                            if b_arr[j] - a_arr[j] > tol_arr[j] {
                                inner_active.push(j);
                            }
                        }
                    }
                    if valid.is_empty() {
                        return out;
                    }
                    let mut next_inner = Vec::with_capacity(inner_active.len());
                    for _ in 0..SURFACE_HALVINGS {
                        if inner_active.is_empty() {
                            break;
                        }
                        mid_pts.clear();
                        for &j in &inner_active {
                            let n = at[chunk[idxs[j]].1].2;
                            mid_pts.push(v3::add(qs[j], v3::scale(n, 0.5 * (a_arr[j] + b_arr[j]))));
                        }
                        eval_points(&t, ctx, &mid_pts, &mut fm);
                        next_inner.clear();
                        for (pos, &j) in inner_active.iter().enumerate() {
                            let m_val = 0.5 * (a_arr[j] + b_arr[j]);
                            if fm[pos] <= 0.0 {
                                a_arr[j] = m_val;
                            } else {
                                b_arr[j] = m_val;
                            }
                            if b_arr[j] - a_arr[j] > tol_arr[j] {
                                next_inner.push(j);
                            }
                        }
                        std::mem::swap(&mut inner_active, &mut next_inner);
                    }
                    on_pts.clear();
                    on_idx.clear();
                    for &j in &valid {
                        let n = at[chunk[idxs[j]].1].2;
                        on_pts.push(v3::add(qs[j], v3::scale(n, 0.5 * (a_arr[j] + b_arr[j]))));
                        on_idx.push(j);
                    }
                    let grads = eval::eval_grads(&t, ctx, &on_pts);
                    let held: Vec<bool> = match r {
                        None => vec![true; on_pts.len()],
                        Some(RegionSel::Field(rt)) => {
                            eval_points(rt, ctx, &on_pts, &mut held_vals);
                            held_vals.iter().map(|&v| v <= 1e-9 * h).collect()
                        }
                        Some(reg) => reg.holds_on_surface(ctx, &on_pts, h),
                    };
                    for ((&j, g), is_held) in on_idx.iter().zip(&grads).zip(held) {
                        let n = at[chunk[idxs[j]].1].2;
                        out[j] = is_held && v3::direction([g[1], g[2], g[3]]).is_some_and(|g| v3::dot(g, n) >= RIM);
                    }
                    out
                };
                let all_idx: Vec<usize> = (0..m).collect();
                let zeros = vec![0.0; m];
                let start = on_face_batch(&all_idx, &zeros);
                let far: Vec<f64> = (0..m).map(|k| if start[k] { at[chunk[k].1].3 } else { -at[chunk[k].1].3 }).collect();
                let ends = on_face_batch(&all_idx, &far);
                let mut a = vec![0.0; m];
                let mut b = far.clone();
                let mut active: Vec<usize> = (0..m).filter(|&k| ends[k] != start[k] && (b[k] - a[k]).abs() > 2.0 * f64::EPSILON * at[chunk[k].1].3).collect();
                let mut mids = Vec::with_capacity(active.len());
                let mut next_active = Vec::with_capacity(active.len());
                for _ in 0..SURFACE_HALVINGS {
                    if active.is_empty() {
                        break;
                    }
                    mids.clear();
                    for &k in &active {
                        mids.push(0.5 * (a[k] + b[k]));
                    }
                    let on = on_face_batch(&active, &mids);
                    next_active.clear();
                    for (pos, &k) in active.iter().enumerate() {
                        if on[pos] == start[k] {
                            a[k] = mids[pos];
                        } else {
                            b[k] = mids[pos];
                        }
                        if (b[k] - a[k]).abs() > 2.0 * f64::EPSILON * at[chunk[k].1].3 {
                            next_active.push(k);
                        }
                    }
                    std::mem::swap(&mut active, &mut next_active);
                }
                (0..m).map(|k| (chunk[k].1, if ends[k] == start[k] { 0.0 } else { 0.5 * (a[k] + b[k]) })).collect()
            })
            .collect();
        let mut out = vec![0.0; at.len()];
        for chunk in solved {
            for (idx, val) in chunk {
                out[idx] = val;
            }
        }
        return out;
    }
    let on_face = |ts: &[f64]| -> Vec<bool> {
        let q: Vec<V3> = at.iter().zip(ts).map(|((p, out, _, _), t)| v3::add(*p, v3::scale(*out, *t))).collect();
        let (lo, hi): (Vec<V3>, Vec<V3>) = q.iter().zip(at).map(|(q, (_, _, n, s))| (v3::sub(*q, v3::scale(*n, *s)), v3::add(*q, v3::scale(*n, *s)))).unzip();
        let (flo, fhi) = (eval::eval_points_par(shape, ctx, &lo), eval::eval_points_par(shape, ctx, &hi));
        let found: Vec<bool> = flo.iter().zip(&fhi).map(|(a, b)| *a <= 0.0 && *b > 0.0).collect();
        let (mut a, mut b): (Vec<f64>, Vec<f64>) = at.iter().map(|(_, _, _, s)| (-s, *s)).unzip();
        let between =
            |a: &[f64], b: &[f64]| -> Vec<V3> { q.iter().zip(at).zip(a.iter().zip(b)).map(|((q, (_, _, n, _)), (a, b))| v3::add(*q, v3::scale(*n, 0.5 * (a + b)))).collect() };
        for _ in 0..SURFACE_HALVINGS {
            for (k, v) in eval::eval_points_par(shape, ctx, &between(&a, &b)).into_iter().enumerate() {
                let m = 0.5 * (a[k] + b[k]);
                if v <= 0.0 { a[k] = m } else { b[k] = m }
            }
        }
        let on = between(&a, &b);
        let grads = eval::eval_grads(shape, ctx, &on);
        let held = r.map_or_else(|| vec![true; on.len()], |r| r.holds_on_surface(ctx, &on, h));
        (0..at.len()).map(|k| found[k] && held[k] && v3::direction([grads[k][1], grads[k][2], grads[k][3]]).is_some_and(|g| v3::dot(g, at[k].2) >= RIM)).collect()
    };
    let start = on_face(&vec![0.0; at.len()]);
    let far: Vec<f64> = at.iter().zip(&start).map(|((_, _, _, s), on)| if *on { *s } else { -s }).collect();
    let ends = on_face(&far);
    let (mut a, mut b): (Vec<f64>, Vec<f64>) = (vec![0.0; at.len()], far.clone());
    for _ in 0..SURFACE_HALVINGS {
        let mid: Vec<f64> = a.iter().zip(&b).map(|(a, b)| 0.5 * (a + b)).collect();
        for (k, on) in on_face(&mid).into_iter().enumerate() {
            if on == start[k] { a[k] = mid[k] } else { b[k] = mid[k] }
        }
    }
    (0..at.len()).map(|k| if ends[k] == start[k] { 0.0 } else { 0.5 * (a[k] + b[k]) }).collect()
}
