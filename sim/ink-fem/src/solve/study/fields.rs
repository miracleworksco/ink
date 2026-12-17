//! The material fields' ranges over a box: HC4-contracted to the solid, judged resolved, gentle and seen,
//! and the interfaces between materials a cell holds.

use crate::cells::{MAX_DEPTH, PROPERTY, PROPERTY_ROUNDING, PROPERTY_SHRINK, PROPERTY_STEEP, PROPERTY_UNSEEN, THIN, variation_resolved};
use crate::eval::{eval_interval, eval_points};
use ink_core::{V3, eval, interval};

use super::contract::{contract_solid, lagrange_select_clamps};
use super::{SOLID_FIELDS_DEPTH, Study, eval_at, eval_fields, flat, inv_range, meet, same, seen_bounds, shrunk, tiling, width, within};

impl<'a> Study<'a> {
    /// The fields' ranges over the material (`shape <= 0`) in `b`, `None` where proven all air:
    /// HC4 contraction, then a shallow octree where solid samples do not witness the range.
    pub(in crate::solve) fn solid_fields(&self, b: [interval::I; 3]) -> Option<Vec<interval::I>> {
        let whole = eval_fields(&self.props, self.series, self.ctx, b);
        if flat(&whole) {
            return Some(whole);
        }
        let (sr, tight) = self.solid_fields_hc4(b, &whole)?;
        if sr.hi <= 0.0 || flat(&tight) || self.solid_range_witnessed(b, &tight) {
            return Some(tight);
        }
        let mut acc = None;
        self.solid_fields_in(b, 0, &mut acc);
        let mut acc = acc?.into_iter().zip(&tight).map(|(a, t)| meet(a, *t)).collect::<Option<Vec<_>>>()?;
        if self.series {
            let n = self.props.len();
            acc[n] = meet(acc[n], inv_range(acc[0]))?;
        }
        Some(acc)
    }

    fn solid_fields_hc4(&self, b: [interval::I; 3], whole: &[interval::I]) -> Option<(interval::I, Vec<interval::I>)> {
        let Study { s, ctx, ref props, ref shared, series, .. } = *self;
        let mut s_vals = Vec::new();
        let sr = eval::eval_interval_clamped(&s.shape, ctx, b, &[], &mut s_vals)?;
        if sr.clear_of_surface() {
            return None;
        }
        if sr.hi <= 0.0 {
            return Some((sr, whole.to_vec()));
        }
        let orig = s_vals.clone();
        if !contract_solid(&s.shape.ssa, &mut s_vals) {
            return None;
        }
        let mut out = whole.to_vec();
        let (mut p_vals, mut clamps) = (Vec::new(), Vec::new());
        let mut shape_lin = None;
        for (k, prop) in props.iter().enumerate() {
            if width(&out[k]) == 0.0 {
                continue;
            }
            clamps.clear();
            for &(si, pi) in &shared[k] {
                let (o, cur) = (orig[si], s_vals[si]);
                if (cur.lo > o.lo || cur.hi < o.hi) && !cur.lo.is_nan() && !cur.hi.is_nan() {
                    clamps.push((pi, cur));
                }
            }
            if clamps.is_empty() && !prop.ssa.iter().any(|i| matches!(i.op, ink_core::tape::Op::Select)) {
                continue;
            }
            out[k] = meet(eval::eval_interval_clamped(prop, ctx, b, &clamps, &mut p_vals)?, out[k])?;
            if width(&out[k]) > 0.0 {
                let n = clamps.len();
                super::contract::clamp_switches(&s.shape, &orig, &s_vals, prop, &p_vals, b, &mut clamps);
                if clamps.len() > n {
                    out[k] = meet(eval::eval_interval_clamped(prop, ctx, b, &clamps, &mut p_vals)?, out[k])?;
                }
            }
            if width(&out[k]) > 0.0 && lagrange_select_clamps(&s.shape, &orig, prop, &p_vals, ctx, b, &mut shape_lin, &mut clamps) {
                out[k] = meet(eval::eval_interval_clamped(prop, ctx, b, &clamps, &mut p_vals)?, out[k])?;
            }
        }
        if series {
            let n = props.len();
            out[n] = meet(inv_range(out[0]), out[n])?;
        }
        Some((sr, out))
    }

    /// Whether solid samples in `b` (corners, centre) already reach both ends of each varying
    /// range in `r`: then subdividing cannot narrow it.
    fn solid_range_witnessed(&self, b: [interval::I; 3], r: &[interval::I]) -> bool {
        let mut pts = Vec::with_capacity(9);
        pts.push([b[0].mid(), b[1].mid(), b[2].mid()]);
        for o in 0..8usize {
            pts.push(std::array::from_fn(|a| if o >> a & 1 == 1 { b[a].hi } else { b[a].lo }));
        }
        let sv = eval_at(&self.s.shape, self.ctx, &pts);
        let solid: Vec<V3> = pts.into_iter().zip(sv).filter_map(|(p, v)| (v <= 0.0).then_some(p)).collect();
        if solid.len() < 2 {
            return false;
        }
        let mut pv = Vec::new();
        for (k, prop) in self.props.iter().enumerate() {
            if width(&r[k]) == 0.0 {
                continue;
            }
            eval_points(prop, self.ctx, &solid, &mut pv);
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            for &v in &pv {
                if v.is_finite() {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            if !lo.is_finite() || !same(lo, r[k].lo) || !same(hi, r[k].hi) {
                return false;
            }
        }
        true
    }

    fn solid_fields_in(&self, b: [interval::I; 3], depth: u8, acc: &mut Option<Vec<interval::I>>) {
        let covered = |acc: &Option<Vec<interval::I>>, f: &[interval::I]| acc.as_deref().is_some_and(|a| a.iter().zip(f).all(|(x, y)| x.lo <= y.lo && y.hi <= x.hi));
        let mid: V3 = std::array::from_fn(|a| b[a].mid());
        let mut cut: Vec<([interval::I; 3], Vec<interval::I>)> = Vec::new();
        for o in 0..8usize {
            let sub: [interval::I; 3] = std::array::from_fn(|a| if o >> a & 1 == 1 { interval::I::new(mid[a], b[a].hi) } else { interval::I::new(b[a].lo, mid[a]) });
            let whole = eval_fields(&self.props, self.series, self.ctx, sub);
            let (sr, f) = if flat(&whole) {
                let sr = eval_interval(&self.s.shape, self.ctx, sub, None);
                if sr.clear_of_surface() {
                    continue;
                }
                (sr, whole)
            } else if let Some(res) = self.solid_fields_hc4(sub, &whole) {
                res
            } else {
                continue;
            };
            if covered(acc, &f) {
                continue;
            }
            if sr.hi <= 0.0 || flat(&f) || depth + 1 >= SOLID_FIELDS_DEPTH {
                match acc {
                    None => *acc = Some(f),
                    Some(a) => {
                        for (x, y) in a.iter_mut().zip(&f) {
                            x.lo = x.lo.min(y.lo);
                            x.hi = x.hi.max(y.hi);
                        }
                    }
                }
            } else {
                cut.push((sub, f));
            }
        }
        for (sub, f) in cut {
            if !covered(acc, &f) {
                self.solid_fields_in(sub, depth + 1, acc);
            }
        }
    }

    pub(in crate::solve) fn solid_hulls(&self, ctr: V3, size: f64) -> Option<Vec<interval::I>> {
        self.solid_fields(shrunk(ctr, size))
    }

    /// Whether the material's ranges `r` over a box are resolved at its size. An all-air inner
    /// box falls back to unconditioned `hulls`, so `r = 0` cannot relax the half-to-full ceiling.
    pub(in crate::solve) fn resolved_box(&self, ctr: V3, size: f64, r: &[interval::I]) -> bool {
        if flat(r) {
            return true;
        }
        let (Some(quarter), Some(half)) = (self.solid_hulls(ctr, 0.25 * size), self.solid_hulls(ctr, 0.5 * size)) else {
            let (q, h, f) = (self.hulls(ctr, 0.25 * size), self.hulls(ctr, 0.5 * size), self.hulls(ctr, size));
            return (0..r.len()).all(|k| width(&r[k]) == 0.0 || variation_resolved(width(&q[k]), width(&h[k]), width(&f[k])));
        };
        (0..r.len()).all(|k| variation_resolved(width(&quarter[k]), width(&half[k]), width(&r[k])))
    }

    /// Bounded over the full box: a sound outer bound on slopes over `shape <= 0`.
    pub(in crate::solve) fn slopes(&self, ctr: V3, size: f64, r: &[interval::I]) -> Vec<Option<interval::G>> {
        let b = shrunk(ctr, size);
        let inv = self.series && width(&r[self.props.len()]) != 0.0;
        self.props.iter().enumerate().map(|(k, t)| (width(&r[k]) != 0.0 || k == 0 && inv).then(|| eval::eval_interval_grad(t, self.ctx, b))).collect()
    }

    /// No steeper than `PROPERTY_STEEP` allows: rejects jumps, and judges 1/k too, as a soft film
    /// in series is steep in 1/k while small in k's range.
    pub(in crate::solve) fn gentle(&self, size: f64, r: &[interval::I], g: &[Option<interval::G>]) -> bool {
        let steep = |g: &Option<interval::G>, over: f64, w: f64| g.as_ref().is_some_and(|g| interval::lipschitz(g) / over * size <= PROPERTY_STEEP * w);
        let n = self.props.len();
        (0..n).all(|k| width(&r[k]) == 0.0 || steep(&g[k], 1.0, width(&r[k])))
            && (!self.series || width(&r[n]) == 0.0 || r[0].lo > 0.0 && r[0].hi.is_finite() && steep(&g[0], r[0].lo * r[0].lo, width(&r[n])))
    }

    /// A range reaching `PROPERTY_UNSEEN` past what the centres round take (`at`) may hide a film
    /// every grid misses. Interval bounds overreach on polynomials, so retry slope-bounded
    /// (`within`), then by eighths: a slope bound's overreach is first order in size.
    pub(in crate::solve) fn seen(&self, ctr: V3, size: f64, r: &[interval::I], at: impl Fn(usize) -> (f64, f64, f64)) -> bool {
        let Study { ctx, ref props, .. } = *self;
        let half = 0.5 * size * (1.0 - PROPERTY_SHRINK);
        let whole = shrunk(ctr, size);
        let halves: Vec<V3> = (0..8).map(|i| std::array::from_fn(|a| ctr[a] + 0.25 * size * if i >> a & 1 == 1 { 1.0 } else { -1.0 })).collect();
        let half_box =
            |c: V3| -> [interval::I; 3] { std::array::from_fn(|a| if c[a] < ctr[a] { interval::I::new(ctr[a] - half, ctr[a]) } else { interval::I::new(ctr[a], ctr[a] + half) }) };
        let mut v = Vec::new();
        props.iter().zip(r).enumerate().all(|(k, (t, r))| {
            if width(r) == 0.0 {
                return true;
            }
            let (centre, lo, hi) = at(k);
            if !centre.is_finite() || !lo.is_finite() || !hi.is_finite() {
                return false;
            }
            let inside = |b: interval::I| b.hi <= hi + (PROPERTY_UNSEEN + PROPERTY_ROUNDING) * hi.abs() && b.lo >= lo - (PROPERTY_UNSEEN + PROPERTY_ROUNDING) * lo.abs();
            inside(*r) || inside(within(*r, centre, &eval::eval_interval_grad(t, ctx, whole), half)) || {
                eval_points(t, ctx, &halves, &mut v);
                halves.iter().zip(&v).all(|(&c, &at)| {
                    let b = half_box(c);
                    inside(within(eval_interval(t, ctx, b, None), at, &eval::eval_interval_grad(t, ctx, b), 0.25 * size))
                })
            }
        })
    }

    pub(in crate::solve) fn seen_round(&self, ctr: V3, size: f64, r: &[interval::I]) -> bool {
        let pts: Vec<V3> = (0..27).map(|i| std::array::from_fn(|a| ctr[a] + ((i / 3usize.pow(a as u32) % 3) as f64 - 1.0) * size)).collect();
        let sv = eval_at(&self.s.shape, self.ctx, &pts);
        let in_part: [bool; 27] = std::array::from_fn(|j| sv[j] <= 0.0);
        let values: Vec<Vec<f64>> = self.props.iter().map(|t| eval_at(t, self.ctx, &pts)).collect();
        self.seen(ctr, size, r, |k| seen_bounds(&std::array::from_fn(|j| values[k][j]), &in_part))
    }

    /// A cell's (thin, resolved) PROPERTY bits. Resolved where its judged tiles are resolved and
    /// `gentle`, and every floor box is resolved and `seen`: a film hides only within one floor box.
    pub(in crate::solve) fn property(&self, ctr: V3, size: f64, level: u8) -> (u8, u8) {
        let Study { ref props, tiles, .. } = *self;
        if props.is_empty() || self.solid_hulls(ctr, size).is_none_or(|r| flat(&r)) {
            return (0, PROPERTY);
        }
        let side = size / tiles as f64;
        let judged = tiling(ctr, size, tiles).all(|c| {
            let Some(r) = self.solid_hulls(c, side) else { return true };
            self.resolved_box(c, side, &r) && self.gentle(side, &r, &self.slopes(c, side, &r))
        });
        let n = tiles << (MAX_DEPTH - level);
        let floor = size / n as f64;
        let floors = || {
            let m = n + 2;
            let lattice: Vec<V3> = (0..m * m * m).map(|i| std::array::from_fn(|a| ctr[a] - 0.5 * size + floor * ((i / m.pow(a as u32) % m) as f64 - 0.5))).collect();
            let shape_v = eval_at(&self.s.shape, self.ctx, &lattice);
            let values: Vec<Vec<f64>> = props.iter().map(|t| eval_at(t, self.ctx, &lattice)).collect();
            tiling(ctr, size, n).enumerate().all(|(i, c)| {
                let at = |a: usize| i / n.pow(a as u32) % n + 1;
                let idx = |j: usize| {
                    let o: [usize; 3] = std::array::from_fn(|a| at(a) + j / 3usize.pow(a as u32) % 3 - 1);
                    o[0] + m * (o[1] + m * o[2])
                };
                let in_part: [bool; 27] = std::array::from_fn(|j| shape_v[idx(j)] <= 0.0);
                let Some(r) = self.solid_hulls(c, floor) else { return true };
                self.resolved_box(c, floor, &r) && self.seen(c, floor, &r, |k| seen_bounds(&std::array::from_fn(|j| values[k][idx(j)]), &in_part))
            })
        };
        if judged && floors() { (0, PROPERTY) } else { (PROPERTY, 0) }
    }

    /// One interface between materials each THIN cells thick: above the floor, a one-material
    /// column from each side reaches within a floor cell of the other; at the floor, each range
    /// end is held by a resolved, gentle, seen box touching the cell.
    pub(in crate::solve) fn material_held(&self, ctr: V3, size: f64, level: u8) -> bool {
        let Study { s, ctx, .. } = *self;
        let Some(r) = self.solid_hulls(ctr, size) else {
            return true;
        };
        let varies: Vec<usize> = (0..r.len()).filter(|&k| width(&r[k]) > 0.0).collect();
        if varies.is_empty() {
            return true;
        }
        let half = 0.5 * size * (1.0 - PROPERTY_SHRINK);
        if level < MAX_DEPTH {
            let n = 1usize << (MAX_DEPTH - level);
            let floor = size / n as f64;
            (0..3).any(|a| {
                let column = |sg: f64, k: usize| -> Option<Vec<f64>> {
                    let (mut lo, mut hi): (V3, V3) = (ctr.map(|c| c - half), ctr.map(|c| c + half));
                    let face = ctr[a] + sg * 0.5 * size;
                    let (near, far) = (face - sg * k as f64 * floor, face + sg * THIN * size);
                    (lo[a], hi[a]) = (near.min(far), near.max(far));
                    self.one_material(lo, hi)
                };
                // Material all along the column (each quarter of its depth holds some), so air
                // beyond a face holds none of it.
                let reach = |sg: f64| -> Option<(usize, Vec<f64>)> {
                    let deep = (0..4).all(|j| {
                        let (n, f) = (ctr[a] + sg * (0.5 + 0.5 * j as f64) * size, ctr[a] + sg * (0.5 + 0.5 * (j + 1) as f64) * size);
                        let b: [interval::I; 3] =
                            std::array::from_fn(|b| if b == a { interval::I::new(n.min(f), n.max(f)) } else { interval::I::new(ctr[b] - half, ctr[b] + half) });
                        eval_interval(&s.shape, ctx, b, None).lo < 0.0
                    });
                    let values = column(sg, 0).filter(|_| deep)?;
                    let (mut k, mut out) = (0, n);
                    while out - k > 1 {
                        let mid = (k + out) / 2;
                        if column(sg, mid).is_some() { k = mid } else { out = mid }
                    }
                    Some((k, values))
                };
                let (Some((kp, up)), Some((km, um))) = (reach(1.0), reach(-1.0)) else { return false };
                kp + km + 1 >= n
                    && varies.iter().all(|&k| {
                        let (lo, hi) = (r[k].lo, r[k].hi);
                        (same(up[k], lo) && same(um[k], hi)) || (same(up[k], hi) && same(um[k], lo))
                    })
            })
        } else {
            let mut ends: Vec<(usize, f64)> = varies.iter().flat_map(|&k| [(k, r[k].lo), (k, r[k].hi)]).collect();
            let side = THIN * size;
            // Boxes touching the cell: 1.5 cells off (a hair less, to share the cell's face), their
            // middle quarter all material.
            for o in (0..27).map(|i| [i % 3, i / 3 % 3, i / 9].map(|v| v as f64 - 1.0)).filter(|o| *o != [0.0; 3]) {
                let p: V3 = std::array::from_fn(|a| ctr[a] + o[a] * (1.5 - 1e-5) * size);
                let core: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(p[a] - 0.125 * side, p[a] + 0.125 * side));
                let solid_core = eval_interval(&s.shape, ctx, core, None).hi < 0.0;
                if !solid_core {
                    continue;
                }
                let Some(r) = self.solid_hulls(p, side) else { continue };
                let holds = |&(k, v): &(usize, f64)| r[k].lo <= v && v <= r[k].hi;
                if !ends.iter().any(holds) || !self.resolved_box(p, side, &r) || !self.gentle(side, &r, &self.slopes(p, side, &r)) || !self.seen_round(p, side, &r) {
                    continue;
                }
                ends.retain(|e| !holds(e));
                if ends.is_empty() {
                    return true;
                }
            }
            false
        }
    }
}
