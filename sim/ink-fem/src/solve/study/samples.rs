//! A cell's samples: where each reads its material, the pieces a cut cell splits into, and the fix values,
//! regions and faces they meet.

use crate::cells::{AIR, K, MATERIAL, PROPERTY, THIN, sample_chords, sample_chords_with_grads, thin_and_resolved};
use crate::eval::{Ctx, eval_points};
use crate::gaps::Around;
use crate::occupancy::{Classified, Cov, at_xi, occupied_spread, occupied_spread_with_raw, spread_moments};
use crate::octree::Cell;
use crate::surface::{Facet, conforming_surface, part_surface, part_surface_filtered, surface_samples};
use crate::tape::Tape;
use crate::{Fix, Held, RegionSel};
use ink_core::{V3, interval, v3};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{Study, flat, same, width};

impl<'a> Study<'a> {
    /// What the cell's samples leave out of branches their centres do not follow (`uncounted`).
    pub(in crate::solve) fn uncounted(&self, t: &Arc<Tape>, size: f64, pts: &[V3], occ: &[(f64, V3, Cov)]) -> crate::uncounted::Told {
        crate::uncounted::uncounted_in(t, &self.s.shape, self.ctx, size, pts, &self.xis, occ)
    }

    pub(in crate::solve) fn sampled(&self, t: &Tape, ctr: V3, size: f64) -> (Vec<V3>, Vec<(f64, V3, Cov)>, u64) {
        let Study { ctx, ref xis, .. } = *self;
        let pts: Vec<V3> = xis.iter().map(|&xi| at_xi(ctr, size, xi)).collect();
        let occ = occupied_spread(t, ctx, &pts, xis, size);
        let material = occ.iter().enumerate().fold(0u64, |m, (i, &(o, _, _))| if o > 0.0 { m | 1 << i } else { m });
        (pts, occ, material)
    }

    pub(in crate::solve) fn sampled_with_grads(
        &self,
        t: &Tape,
        ctr: V3,
        size: f64,
    ) -> (Vec<V3>, Vec<(f64, V3, Cov)>, u64, Option<Vec<[f64; 4]>>, Option<(bool, [interval::I; 3], [i8; 3])>) {
        let Study { ctx, ref xis, .. } = *self;
        let pts: Vec<V3> = xis.iter().map(|&xi| at_xi(ctr, size, xi)).collect();
        let (occ, raw_g, cell_mono) = occupied_spread_with_raw(t, ctx, &pts, xis, size, true);
        let material = occ.iter().enumerate().fold(0u64, |m, (i, &(o, _, _))| if o > 0.0 { m | 1 << i } else { m });
        (pts, occ, material, raw_g, cell_mono)
    }

    pub(in crate::solve) fn full_cells(&self, ctrs: &[V3], size: f64) -> Vec<(u8, u8, Option<f64>)> {
        let Study { s, ctx, h, judge, ref local, .. } = *self;
        sample_chords(&s.shape, Some(local), None, ctx, ctrs, size, THIN * size * (judge / h).max(1.0))
            .into_iter()
            .map(|c| match c[0] {
                Some(v) if v < THIN * size => (MATERIAL, 0, Some(v)),
                Some(v) => (0, MATERIAL, Some(v)),
                None => (0, 0, None),
            })
            .collect()
    }

    /// Samples `mask` holding exactly two materials: Some(the axis they layer along, which layers
    /// hold the larger), or Some(None) where not layered. None for one material or a gradient.
    pub(in crate::solve) fn layered(&self, co: &[f64], mask: u64) -> Option<Option<(usize, u8)>> {
        let xis = &self.xis;
        let of = || (0..co.len()).filter(|i| mask >> i & 1 == 1);
        let (lo, hi) = of().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), i| (l.min(co[i]), h.max(co[i])));
        if same(lo, hi) || !of().all(|i| same(co[i], lo) || same(co[i], hi)) {
            return None;
        }
        let along = |i: usize, a: usize| (((xis[i][a] + 1.0) * 0.5 * K as f64) as usize).min(K - 1);
        Some((0..3).find_map(|a| {
            let mut at = [None; K];
            of().all(|i| *at[along(i, a)].get_or_insert(same(co[i], hi)) == same(co[i], hi)).then(|| (a, (0..K).fold(0u8, |b, k| b | u8::from(at[k] == Some(true)) << k)))
        }))
    }

    /// A confirmed solid point in each occupied sample: its material centroid, else a local
    /// search, as curved or thin geometry can put the centroid in air.
    pub(in crate::solve) fn solid_sample_pts(&self, t: &Tape, size: f64, pts: &[V3], occ: &[(f64, V3, Cov)]) -> Vec<Option<V3>> {
        self.solid_pts_of(t, size, pts, &self.xis, occ)
    }

    /// Where each sample of a piece reads its properties: its confirmed solid point, else the
    /// nearest in the piece. A sliver's centre is air, where a density step read 8x the part's.
    pub(in crate::solve) fn material_pts(&self, t: &Tape, size: f64, pts: &[V3], xs: &[V3], occ: &[(f64, V3, Cov)], mask: Option<u64>) -> Vec<Option<V3>> {
        let mut out = self.solid_pts_of(t, size, pts, xs, occ);
        let of = |i: usize| mask.is_none_or(|m| m >> i & 1 == 1);
        let confirmed: Vec<V3> = out.iter().enumerate().filter(|&(i, _)| of(i)).filter_map(|x| *x.1).collect();
        for (i, q) in out.iter_mut().enumerate().filter(|(i, q)| q.is_none() && of(*i) && occ[*i].0 > 0.0) {
            *q = confirmed.iter().copied().min_by(|a, b| v3::norm(v3::sub(*a, pts[i])).total_cmp(&v3::norm(v3::sub(*b, pts[i]))));
        }
        out
    }

    fn solid_pts_of(&self, t: &Tape, size: f64, pts: &[V3], xs: &[V3], occ: &[(f64, V3, Cov)]) -> Vec<Option<V3>> {
        let mut out: Vec<Option<V3>> = vec![None; pts.len()];
        let mut check_idx = Vec::with_capacity(pts.len());
        let mut check_pts = Vec::with_capacity(pts.len());
        for (i, (&p, &(o, xi, _))) in pts.iter().zip(occ).enumerate() {
            if o <= 0.0 {
                continue;
            }
            check_idx.push(i);
            check_pts.push(if o < 1.0 { std::array::from_fn(|a| p[a] + (xi[a] - xs[i][a]) * 0.5 * size) } else { p });
        }
        if check_pts.is_empty() {
            return out;
        }
        let mut sv = Vec::new();
        eval_points(t, self.ctx, &check_pts, &mut sv);
        let mut bad = Vec::new();
        for ((&i, &c), &v) in check_idx.iter().zip(&check_pts).zip(&sv) {
            if v <= 0.0 {
                out[i] = Some(c);
            } else {
                bad.push((i, c));
            }
        }
        if bad.is_empty() {
            return out;
        }
        let s = size / K as f64;
        let half = 0.5 * s;
        let grads = crate::eval::eval_grads(t, self.ctx, &bad.iter().map(|&(_, c)| c).collect::<Vec<V3>>());
        const PER_BAD: usize = 27 + 8 + 2;
        let mut probes = Vec::with_capacity(bad.len() * PER_BAD);
        for (&(i, c), g) in bad.iter().zip(&grads) {
            let p = pts[i];
            let (d, q) = ([-half, 0.0, half], [-0.25 * s, 0.25 * s]);
            probes.extend((0..27).map(|o| [p[0] + d[o % 3], p[1] + d[o / 3 % 3], p[2] + d[o / 9]]));
            probes.extend((0..8).map(|o| [p[0] + q[o & 1], p[1] + q[o >> 1 & 1], p[2] + q[o >> 2]]));
            let n2 = g[1] * g[1] + g[2] * g[2] + g[3] * g[3];
            for scale in [1.0, 1.05] {
                let step = if n2 > 0.0 && g[0].is_finite() { scale * g[0] / n2 } else { 0.0 };
                probes.push(std::array::from_fn(|a| (c[a] - step * g[a + 1]).clamp(p[a] - half, p[a] + half)));
            }
        }
        eval_points(t, self.ctx, &probes, &mut sv);
        let mut still_bad = Vec::new();
        for (k, &(i, _)) in bad.iter().enumerate() {
            let base = k * PER_BAD;
            if let Some((best_p, _)) = probes[base..base + PER_BAD].iter().zip(&sv[base..base + PER_BAD]).filter(|&(_, &v)| v <= 0.0).min_by(|a, b| a.1.total_cmp(b.1)) {
                out[i] = Some(*best_p);
            } else {
                still_bad.push(i);
            }
        }
        if still_bad.is_empty() {
            return out;
        }
        // Rare: a narrow ring missed by the coarse probes, its centroid in air at zero gradient.
        const GRID5: usize = 125;
        let step = 0.25 * s;
        let lattice: Vec<V3> = still_bad
            .iter()
            .flat_map(|&i| (0..GRID5).map(move |o| [o % 5, o / 5 % 5, o / 25].map(|v| v as f64 - 2.0)).map(move |d| [0, 1, 2].map(|a| pts[i][a] + d[a] * step)))
            .collect();
        let lgrads = crate::eval::eval_grads(t, self.ctx, &lattice);
        let mut take = |i: usize, found: Result<V3, Option<(V3, [f64; 4])>>, active: &mut Vec<(usize, V3, [f64; 4])>| match found {
            Ok(p) => out[i] = Some(p),
            Err(from) => active.extend(from.map(|(p, g)| (i, p, g))),
        };
        let mut active = Vec::new();
        for (k, &i) in still_bad.iter().enumerate() {
            let at = k * GRID5..(k + 1) * GRID5;
            take(i, lowest(&lattice[at.clone()], &lgrads[at]), &mut active);
        }
        for _ in 0..4 {
            if active.is_empty() {
                break;
            }
            let mut cands = Vec::with_capacity(active.len() * 2);
            for &(i, q, g) in &active {
                let p = pts[i];
                let n2 = g[1] * g[1] + g[2] * g[2] + g[3] * g[3];
                let base = g[0] / n2;
                let over = (1.05 * base).max(base + 1e-12 * s * n2.sqrt().recip());
                for step in [base, over] {
                    let step = if step.is_finite() { step } else { 0.0 };
                    cands.push(std::array::from_fn(|a| (q[a] - step * g[a + 1]).clamp(p[a] - half, p[a] + half)));
                }
            }
            let cgrads = crate::eval::eval_grads(t, self.ctx, &cands);
            let mut next = Vec::new();
            for (k, &(i, _, _)) in active.iter().enumerate() {
                take(i, lowest(&cands[2 * k..2 * k + 2], &cgrads[2 * k..2 * k + 2]), &mut next);
            }
            active = next;
        }
        out
    }

    /// A cut cell's pieces, each a cell of its own (a gap the samples resolve splits the cell).
    #[cfg(test)]
    pub(in crate::solve) fn pieces_of(
        &self,
        t: &Arc<Tape>,
        idx: [i64; 3],
        level: u8,
        sub: [u16; 3],
        size: f64,
        pts: &[V3],
        occ: &[(f64, V3, Cov)],
        material: u64,
    ) -> Vec<Classified> {
        self.pieces_of_with_grads(t, idx, level, sub, size, pts, occ, material, None)
    }

    /// A cut cell's pieces, reusing precomputed gradients from `sampled_with_grads` when available.
    pub(in crate::solve) fn pieces_of_with_grads(
        &self,
        t: &Arc<Tape>,
        idx: [i64; 3],
        level: u8,
        sub: [u16; 3],
        size: f64,
        pts: &[V3],
        occ: &[(f64, V3, Cov)],
        material: u64,
        raw_grads: Option<&[[f64; 4]]>,
    ) -> Vec<Classified> {
        let Study { s, ctx, h, judge, w_q, .. } = *self;
        // Properties are read at a confirmed solid point, not the sample's centre, which can lie
        // in air where `by-body` switches to a neighbouring body.
        let varying_stiffness = s.coef_const.is_none() || s.nu.is_some();
        let solid_pts = if varying_stiffness { self.solid_sample_pts(t, size, pts, occ) } else { Vec::new() };
        let solid: Vec<(usize, V3)> = solid_pts.iter().enumerate().filter_map(|(i, p)| p.map(|q| (i, q))).collect();
        let mut co = vec![s.coef_const.unwrap_or(1.0); pts.len()];
        let mut nus = vec![self.default_nu; pts.len()];
        if !solid.is_empty() {
            let at: Vec<V3> = solid.iter().map(|x| x.1).collect();
            for ((&(i, _), c), n) in solid.iter().zip(self.coef_at(&at)).zip(self.nu_at(&at)) {
                co[i] = c;
                nus[i] = n;
            }
        }
        let reach = THIN * size * (judge / h).max(1.0);
        let mut chords = sample_chords_with_grads(&s.shape, Some(&self.local), Some(t), raw_grads, ctx, pts, size, reach);
        // A phase off a sample's centre line (a part's corner past two faces, a hollow corner's
        // air) is read through its own centroid: else a plate's cells round a hole split to the floor.
        let off_line: Vec<(usize, usize, V3)> = (0..pts.len())
            .flat_map(|i| [(i, 0, occ[i].0 > 0.0), (i, 1, occ[i].0 < 1.0)])
            .filter(|&(i, phase, held)| held && chords[i][phase].is_none())
            .map(|(i, phase, _)| {
                let of_material: V3 = std::array::from_fn(|a| (occ[i].1[a] - self.xis[i][a]) * 0.5 * size);
                let share = if phase == 0 { 1.0 } else { -occ[i].0 / (1.0 - occ[i].0) };
                (i, phase, std::array::from_fn(|a| pts[i][a] + share * of_material[a]))
            })
            .collect();
        if !off_line.is_empty() {
            let through = sample_chords(&s.shape, Some(&self.local), Some(t), ctx, &off_line.iter().map(|x| x.2).collect::<Vec<V3>>(), size, reach);
            for (&(i, phase, _), c) in off_line.iter().zip(&through) {
                chords[i][phase] = c[phase];
            }
        }
        let partial = occ.iter().enumerate().fold(0u64, |m, (i, &(o, _, _))| if o > 0.0 && o < 1.0 { m | 1 << i } else { m });
        // A phase no chord point fell in is thinner than their spacing (a foil): thin, unmeasured.
        for (c, &(o, _, _)) in chords.iter_mut().zip(occ) {
            if o > 0.0 && c[0].is_none() {
                c[0] = Some(0.0);
            }
            if o < 1.0 && c[1].is_none() {
                c[1] = Some(0.0);
            }
        }
        let [(thin_m, resolved_m), (thin_a, resolved_a)] = thin_and_resolved(occ, &chords, size);
        let air_narrowest = chords.iter().filter_map(|c| c[1]).min_by(f64::total_cmp);
        let ctr = at_xi(pts[0], size, self.xis[0].map(|v| -v));
        let around = Around { shape: &s.shape, local: Some(&self.local), ctx, ctr, size };
        // Each sample's own material: its share's middle.
        let within = |i: usize| (occ[i].0 > 0.0).then(|| std::array::from_fn(|a| pts[i][a] + (occ[i].1[a] - self.xis[i][a]) * 0.5 * size));
        let (masks, gap) = around.pieces(material, &(0..pts.len()).map(within).collect::<Vec<_>>());
        let mut kept = Vec::new();
        for mask in masks {
            let in_piece = |i: usize| mask >> i & 1 == 1;
            // A piece with no confirmed solid point is never read at air: it stays unresolved
            // (`PROPERTY`), so refinement splits it and `material_held` cannot clear it.
            let any_unconfirmed = varying_stiffness && (0..pts.len()).any(|i| in_piece(i) && solid_pts[i].is_none());
            let piece_confirmed: Vec<(usize, V3)> = if any_unconfirmed { solid.iter().copied().filter(|&(j, _)| in_piece(j)).collect() } else { Vec::new() };
            let unconfirmed_material = any_unconfirmed && piece_confirmed.is_empty();
            let mut m = [0.0; 27];
            let (mut vol, mut csum, mut nusum) = (0.0, 0.0, 0.0);
            let mut piece_nu: Option<Option<f64>> = None;
            for (i, &(o, xi, cov)) in occ.iter().enumerate() {
                if !in_piece(i) {
                    continue;
                }
                let src = if !varying_stiffness || solid_pts[i].is_some() {
                    i
                } else {
                    let p = pts[i];
                    let d2 = |a: &V3| (a[0] - p[0]).powi(2) + (a[1] - p[1]).powi(2) + (a[2] - p[2]).powi(2);
                    let pool = if piece_confirmed.is_empty() { &solid } else { &piece_confirmed };
                    pool.iter().min_by(|(_, a), (_, b)| d2(a).total_cmp(&d2(b))).map_or(i, |&(j, _)| j)
                };
                let (c, nu) = (co[src], nus[src]);
                // A uniform nu is kept exactly (its mean could round off it).
                piece_nu = match piece_nu {
                    None => Some(Some(nu)),
                    Some(Some(first)) if first == nu => Some(Some(first)),
                    _ => Some(None),
                };
                let w_q = w_q * o;
                vol += w_q;
                csum += w_q * c;
                nusum += w_q * nu;
                for (m, v) in m.iter_mut().zip(spread_moments(xi, &cov)) {
                    *m += w_q * c * v;
                }
            }
            kept.push(Classified {
                idx,
                frac: vol / 8.0,
                coef: csum / vol,
                nu: piece_nu.flatten().unwrap_or(nusum / vol),
                moments: Some(m),
                tape: Some(t.clone()),
                mask,
                partial,
                thin: if thin_m & mask != 0 { MATERIAL } else { 0 } | if thin_a != 0 { AIR } else { 0 } | if unconfirmed_material { PROPERTY } else { 0 },
                resolved: if resolved_m & mask != 0 { MATERIAL } else { 0 } | if resolved_a != 0 { AIR } else { 0 },
                unconfirmed_material,
                level,
                sub,
                thinnest: (0..64).filter(|&i| in_piece(i)).filter_map(|i| chords[i][0]).chain(air_narrowest).min_by(f64::total_cmp),
                lam: None,
                gap: gap.clone(),
            });
        }
        kept
    }

    pub(in crate::solve) fn one_material(&self, lo: V3, hi: V3) -> Option<Vec<f64>> {
        let r = self.solid_fields(std::array::from_fn(|a| interval::I::new(lo[a], hi[a])))?;
        flat(&r).then(|| r.iter().map(|i| 0.5 * (i.lo + i.hi)).collect())
    }

    pub(in crate::solve) fn stiffness_varies(&self, ctr: V3, size: f64) -> bool {
        let n = usize::from(self.s.coef_const.is_none()) + usize::from(self.s.nu.is_some());
        n > 0 && self.solid_hulls(ctr, size).is_some_and(|r| r[..n].iter().any(|i| width(i) > 0.0))
    }

    pub(in crate::solve) fn hold_at(&self, t: f64) {
        self.held_t.store(t.to_bits(), Ordering::Relaxed);
    }

    /// Compare the temperatures the solver actually imposes, including the initial state.
    pub(in crate::solve) fn temperatures(&self, values: impl Iterator<Item = f64>) {
        if self.ndof == 1 && !self.thermal_drive.load(Ordering::Relaxed) {
            for t in values {
                let first = self.first_temperature.get_or_init(|| self.s.transient.map_or(t, |tr| tr.initial));
                if t != *first {
                    self.thermal_drive.store(true, Ordering::Relaxed);
                    break;
                }
            }
        }
    }

    pub(in crate::solve) fn values_at(&self, fx: &Fix, pts: &[V3]) -> Vec<[f64; 3]> {
        let t = f64::from_bits(self.held_t.load(Ordering::Relaxed));
        let at = (t.to_bits() != self.ctx.t.to_bits()).then(|| Ctx { t, ..self.ctx.clone() });
        let ctx = at.as_ref().unwrap_or(self.ctx);
        let mut out = vec![[0.0; 3]; pts.len()];
        let mut vals = Vec::new();
        for (d, v) in fx.value.iter().enumerate() {
            match v {
                Held::Number(x) => out.iter_mut().for_each(|o| o[d] = *x),
                Held::Field(t) => {
                    eval_points(t, ctx, pts, &mut vals);
                    out.iter_mut().zip(&vals).for_each(|(o, &x)| o[d] = x);
                }
            }
        }
        self.temperatures(out.iter().map(|v| v[0]));
        out
    }

    pub(in crate::solve) fn region_overlaps(&self, r: &RegionSel, idx: [i64; 3]) -> bool {
        r.may_touch(self.ctx, self.grid.cell_box(Cell { i: idx, size: 1 }))
    }

    pub(in crate::solve) fn whole_surface(&self, split: &[([i64; 3], u8)]) -> Vec<Facet> {
        let Study { s, ctx, ref grid, ref local, .. } = *self;
        part_surface(&s.shape, Some(local), ctx, grid, s.lo, s.hi, split)
    }

    pub(in crate::solve) fn conforming_surface(&self, split: &[([i64; 3], u8)]) -> Vec<Facet> {
        let Study { s, ctx, ref grid, ref local, .. } = *self;
        conforming_surface(&s.shape, local, ctx, grid, s.lo, s.hi, split)
    }

    pub(in crate::solve) fn whole_surface_near(&self, split: &[([i64; 3], u8)], regions: &[&Tape]) -> Vec<Facet> {
        let Study { s, ctx, ref grid, ref local, .. } = *self;
        part_surface_filtered(&s.shape, Some(local), ctx, grid, s.lo, s.hi, split, Some(regions))
    }

    pub(in crate::solve) fn cut_face(&self, fc: &Facet) -> Option<(usize, f64)> {
        let Study { h, ref mirrors, .. } = *self;
        mirrors.iter().copied().find(|&(axis, at)| fc.normal[axis].abs() > 1.0 - 1e-8 && fc.corners.iter().all(|p| (p[axis] - at).abs() <= 1e-8 * h))
    }

    pub(in crate::solve) fn sample_faces(&self, facets: &[Facet]) -> Vec<V3> {
        let mut points = surface_samples(&self.s.shape, Some(&self.local), self.ctx, facets);
        // Surface projection stops at a finite distance: snap mirror samples onto the exact cut,
        // or one nudged into the solid can put bore pressure on an internal face.
        for (fc, samples) in facets.iter().zip(points.as_chunks_mut::<4>().0) {
            if let Some((axis, at)) = self.cut_face(fc) {
                for p in samples {
                    p[axis] = at;
                }
            }
        }
        points
    }

    /// Projects only facets with `active[i] == true` onto the surface; inactive facets keep their
    /// flat barycentric points (strictly inside the facet's own box, which interval bounds already
    /// proved outside every fix region).
    pub(in crate::solve) fn sample_faces_where(&self, facets: &[Facet], active: &[bool]) -> Vec<V3> {
        const W: [[f64; 3]; 4] = [[4.0 / 6.0, 1.0 / 6.0, 1.0 / 6.0], [1.0 / 6.0, 4.0 / 6.0, 1.0 / 6.0], [1.0 / 6.0, 1.0 / 6.0, 4.0 / 6.0], [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0]];
        let selected: Vec<(usize, Facet)> = facets.iter().enumerate().filter(|&(i, _)| active[i]).map(|(i, f)| (i, *f)).collect();
        let mut out = vec![[0.0; 3]; facets.len() * 4];
        for (i, (f, dst)) in facets.iter().zip(out.as_chunks_mut::<4>().0).enumerate() {
            if !active[i] {
                for (q, w) in W.iter().enumerate() {
                    dst[q] = std::array::from_fn(|k| w[0] * f.corners[0][k] + w[1] * f.corners[1][k] + w[2] * f.corners[2][k]);
                }
            }
        }
        if !selected.is_empty() {
            let sub: Vec<Facet> = selected.iter().map(|&(_, f)| f).collect();
            let proj = self.sample_faces(&sub);
            for ((i, _), ps) in selected.into_iter().zip(proj.as_chunks::<4>().0) {
                out[4 * i..4 * i + 4].copy_from_slice(ps);
            }
        }
        out
    }
}

/// The lowest solid probe, else the lowest with a usable gradient to step from.
fn lowest(ps: &[V3], gs: &[[f64; 4]]) -> Result<V3, Option<(V3, [f64; 4])>> {
    let low = |keep: fn(&[f64; 4]) -> bool| ps.iter().zip(gs).filter(|(_, g)| keep(g)).min_by(|a, b| a.1[0].total_cmp(&b.1[0])).map(|(p, g)| (*p, *g));
    low(|g| g[0] <= 0.0).map(|(p, _)| p).ok_or_else(|| {
        low(|g| {
            let n2 = g[1] * g[1] + g[2] * g[2] + g[3] * g[3];
            g[0].is_finite() && n2.is_finite() && n2 > 0.0
        })
    })
}
