use super::{Extreme, Mixed, Readout, Solution, cell_scalar, peaks_by_cell, top};
use crate::cells::place;
use crate::creases::Mask;
use crate::eval::{Ctx, eval_grads};
use crate::occupancy::{at_xi, surface_cell};
use crate::tape::Tape;
use ink_core::{V3, v3};
use rayon::prelude::*;
use std::sync::Arc;

impl Solution {
    fn climbed(&self) -> Option<&(Vec<(u32, V3)>, Vec<u32>)> {
        let c = self.corners.as_deref()?;
        let cell = if self.fields_set { &self.climbed } else { &c.climbed };
        Some(ink_kernel::once::get_or_compute::<(Vec<(u32, V3)>, Vec<u32>)>(cell, || {
            let Ok(top) = self.max_cell_scalar().map(|e| e.value) else { return (Vec::new(), Vec::new()) };
            let mask = self.left_mask();
            let counts: Vec<u32> = (0..self.cells.len()).map(|ci| mask.count(ci) as u32).collect();
            (self.climb(&c.shape, &c.ctx, &mask, top, None), counts)
        }))
    }

    fn climb(&self, shape: &Arc<Tape>, ctx: &Ctx, mask: &Mask, top: f64, only: Option<&[bool]>) -> Vec<(u32, V3)> {
        let g = self.grid();
        let finest = self.cells.iter().map(|c| c.level).max().unwrap_or(0);
        let mut start: Vec<Option<(f64, V3)>> = vec![None; self.cells.len()];
        for &(ci, v, at) in self.reads() {
            let ci = ci as usize;
            if only.is_some_and(|o| !o[ci]) || !v.is_finite() {
                continue;
            }
            let surface = at != place(&g, &self.cells[ci]).0;
            if surface && self.cells[ci].frac >= 0.5 && mask.reads(ci, at) && start[ci].is_none_or(|s| v > s.0) {
                start[ci] = Some((v, at));
            }
        }
        let corners: Vec<V3> = (0..8).map(|k| std::array::from_fn(|a| if k >> a & 1 == 1 { 2.0 } else { -2.0 })).collect();
        let _ = self.spr_adj();
        let starts: Vec<(usize, f64, V3, Option<super::spr::SprFit>)> = start
            .par_iter()
            .enumerate()
            .filter_map(|(i, s)| s.map(|s| (i, s.0, s.1)))
            .filter_map(|(i, v0, p0)| {
                if !self.away(mask, i) {
                    return None;
                }
                let (ctr, size) = place(&g, &self.cells[i]);
                let fit = self.spr_patch_fit(i);
                let passes = match &fit {
                    Some(fit) => corners.iter().any(|&xi| !(cell_scalar(self.physics, &fit.eval(ctr, size, xi)) < top)),
                    None => self.fields_in_cell_no_spr(i, &corners).is_some_and(|fs| fs.iter().any(|f| !(cell_scalar(self.physics, f) < top))),
                };
                passes.then_some((i, v0, p0, fit))
            })
            .collect();
        let mut found: Vec<(u32, V3)> = starts
            .par_iter()
            .filter_map(|(ci, v0, p0, fit)| {
                let (ci, v0, p0) = (*ci, *v0, *p0);
                let (ctr, size) = place(&g, &self.cells[ci]);
                let xi = |p: V3| -> V3 { std::array::from_fn(|a| (p[a] - ctr[a]) * 2.0 / size) };
                let inside = |p: V3| xi(p).iter().all(|v| v.abs() <= 2.0);
                let value = |pts: &[V3]| -> Option<Vec<f64>> {
                    if let Some(fit) = fit {
                        return Some(
                            pts.iter()
                                .map(|&p| {
                                    let x = xi(p).map(|v| v.clamp(-2.0, 2.0));
                                    cell_scalar(self.physics, &fit.eval(ctr, size, x))
                                })
                                .collect(),
                        );
                    }
                    let xs: Vec<V3> = pts.iter().map(|&p| xi(p)).collect();
                    self.fields_in_cell_no_spr(ci, &xs).map(|fs| fs.iter().map(|f| cell_scalar(self.physics, f)).collect())
                };
                let onto = |p: V3| -> Option<(V3, V3)> {
                    let mut q = p;
                    for _ in 0..4 {
                        let gr = eval_grads(shape, ctx, &[q])[0];
                        let n2 = gr[1] * gr[1] + gr[2] * gr[2] + gr[3] * gr[3];
                        if !(n2 > 0.0) {
                            return None;
                        }
                        q = std::array::from_fn(|a| q[a] - gr[0] * gr[1 + a] / n2);
                    }
                    let gr = eval_grads(shape, ctx, &[q])[0];
                    let n = v3::direction([gr[1], gr[2], gr[3]])?;
                    (gr[0].abs() <= 1e-6 * size * v3::norm([gr[1], gr[2], gr[3]])).then_some((q, n))
                };
                let takes = |q: V3, n: V3| surface_cell(&self.cells, &|i| self.cells_at(i), &g, finest, q, n, &|c| self.cells[c].frac >= 0.5).is_none_or(|c| c.0 == ci);
                let (p, n) = onto(p0)?;
                let v = value(&[p])?[0];
                if !(v.is_finite() && v >= v0 - 1e-9 * v0.abs() && takes(p, n) && mask.reads(ci, p)) {
                    return None;
                }
                let (p, v) = ascend((p, n, v), size, &value, &onto, &|q, m| inside(q) && takes(q, m) && mask.reads(ci, q));
                (v > v0).then(|| (ci as u32, xi(p)))
            })
            .collect();
        found.sort_by_key(|p| p.0);
        found
    }

    fn climbed_reads(&self, mask: &Mask) -> Vec<(u32, f64, V3)> {
        let Some((cached, counts)) = self.climbed() else { return Vec::new() };
        let stale: Vec<bool> = counts.iter().enumerate().map(|(ci, &seen)| mask.count(ci) != seen as usize).collect();
        let read = |pts: &[(u32, V3)], skip_stale: bool| -> Vec<_> {
            pts.chunk_by(|a, b| a.0 == b.0)
                .filter(|group| !skip_stale || !stale[group[0].0 as usize])
                .flat_map(|group| self.read_group(group))
                .filter(|r| r.1.is_finite())
                .collect()
        };
        let mut reads = read(cached, true);
        if let Some(c) = self.corners.as_deref()
            && stale.contains(&true)
            && let Ok(top) = self.max_cell_scalar().map(|e| e.value)
        {
            reads.extend(read(&self.climb(&c.shape, &c.ctx, mask, top, Some(&stale)), false));
            reads.sort_by_key(|r| r.0);
        }
        reads
    }

    fn read_group(&self, group: &[(u32, V3)]) -> impl Iterator<Item = (u32, f64, V3)> + '_ {
        let ci = group[0].0;
        let xis: Vec<V3> = group.iter().map(|p| p.1).collect();
        let (ctr, size) = place(&self.grid(), &self.cells[ci as usize]);
        let fs = self.fields_in_cell(ci as usize, &xis);
        xis.into_iter().enumerate().map(move |(k, xi)| {
            let v = fs.as_ref().map_or(f64::NAN, |fs| cell_scalar(self.physics, &fs[k]));
            (ci, if v.is_finite() { v } else { f64::NAN }, at_xi(ctr, size, xi.map(|v| v.clamp(-2.0, 2.0))))
        })
    }

    pub fn climbed_scalar(&self) -> Option<Extreme> {
        self.climbed_peak(Readout::Scalar)
    }

    pub fn climbed_ratio(&self, scale: &dyn Fn(&[V3]) -> Vec<f64>, mixed: Mixed) -> Option<Extreme> {
        self.climbed_peak(Readout::Ratio(scale, mixed))
    }

    fn climbed_peak(&self, readout: Readout<'_>) -> Option<Extreme> {
        let _ = self.max_cell_scalar();
        self.beyond(|mask| {
            let reads = self.climbed_reads(mask);
            let one = match readout {
                Readout::Scalar => None,
                Readout::Ratio(_, mixed) => Some(self.of_one_material(&self.reliable_cells(mask)?, mixed)),
            };
            let reads = reads.into_iter().filter(|&(ci, _, at)| {
                let ci = ci as usize;
                mask.reads(ci, at) && one.as_ref().map_or_else(|| self.reliable(mask, ci), |one| one.binary_search(&ci).is_ok())
            });
            Ok(top(peaks_by_cell(readout.values(reads))))
        })
        .ok()
        .flatten()
    }

    pub(crate) fn reads(&self) -> &[(u32, f64, V3)] {
        ink_kernel::once::get_or_compute::<Vec<_>>(&self.reads, || {
            let g = self.grid();
            let _ = self.spr_adj();
            let groups: Vec<&[(u32, V3)]> = self.surface_points.chunk_by(|a, b| a.0 == b.0).collect();
            let surface: Vec<_> = groups.par_iter().flat_map_iter(|group| self.read_group(group)).collect();
            let mut out: Vec<(u32, f64, V3)> = self
                .cells
                .iter()
                .zip(&self.cell_field)
                .enumerate()
                .map(|(ci, (c, f))| {
                    if c.lam.is_some() {
                        let f = self.fields_in_cell(ci, &[[0.0; 3]]).map_or([f64::NAN; 6], |f| f[0]);
                        return (ci as u32, cell_scalar(self.physics, &f), place(&g, c).0);
                    }
                    (ci as u32, cell_scalar(self.physics, f), place(&g, c).0)
                })
                .collect();
            out.extend(surface);
            out.sort_by_key(|r| r.0);
            out
        })
    }

    pub(super) fn peaks(&self) -> &[(f64, V3)] {
        ink_kernel::once::get_or_compute::<Vec<_>>(&self.peaks, || {
            let mut out = vec![(f64::NEG_INFINITY, [0.0; 3]); self.cells.len()];
            for &(ci, v, at) in self.reads() {
                if v > out[ci as usize].0 {
                    out[ci as usize] = (v, at);
                }
            }
            out
        })
    }

    pub fn scalar_near(&self, p: V3) -> Option<f64> {
        if let Some((_, s, f)) = self.field_at(p)
            && f >= 0.25
        {
            return Some(s);
        }
        let mut best: Option<(f64, f64)> = None;
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let q = [p[0] + dx as f64 * self.h, p[1] + dy as f64 * self.h, p[2] + dz as f64 * self.h];
                    if let Some((ci, _)) = self.cell_of(q) {
                        let c = &self.cells[ci];
                        if c.frac > best.map_or(0.0, |b| b.1) {
                            best = Some((cell_scalar(self.physics, &self.cell_field[ci]), c.frac));
                        }
                    }
                }
            }
        }
        best.map(|b| b.0)
    }
}

fn ascend(
    (mut p, mut n, mut v): (V3, V3, f64),
    size: f64,
    value: &dyn Fn(&[V3]) -> Option<Vec<f64>>,
    onto: &dyn Fn(V3) -> Option<(V3, V3)>,
    allowed: &dyn Fn(V3, V3) -> bool,
) -> (V3, f64) {
    let d = 1e-3 * size;
    let mut step = 0.25 * size;
    for _ in 0..80 {
        if step < 1e-3 * size {
            break;
        }
        let probe: Vec<V3> = (0..6).map(|k| std::array::from_fn(|a| p[a] + if a == k / 2 { if k % 2 == 0 { d } else { -d } } else { 0.0 })).collect();
        let Some(fd) = value(&probe) else { break };
        let grad: V3 = std::array::from_fn(|a| (fd[2 * a] - fd[2 * a + 1]) / (2.0 * d));
        let gn = v3::dot(grad, n);
        let Some(t) = v3::direction(std::array::from_fn(|a| grad[a] - gn * n[a])) else { break };
        let next = onto(std::array::from_fn(|a| p[a] + step * t[a])).filter(|&(q, m)| allowed(q, m));
        match next.and_then(|(q, m)| value(&[q]).map(|w| (q, m, w[0]))) {
            Some((q, m, w)) if w.is_finite() && w > v => (p, n, v) = (q, m, w),
            _ => step *= 0.5,
        }
    }
    (p, v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_climb_from_beyond_a_corner_s_margin_stays_beyond_it() {
        let onto = |p: V3| Some(([p[0], p[1], 0.0], [0.0, 0.0, 1.0]));
        let value = |pts: &[V3]| Some(pts.iter().map(|p| p[0]).collect::<Vec<_>>());
        let (p, v) = ascend(([0.0; 3], [0.0, 0.0, 1.0], 0.0), 1.0, &value, &onto, &|q, _| q[0] <= 1.0);
        assert!(p[0] <= 1.0 && v > 0.99, "{p:?} {v}");
        let (p, _) = ascend(([0.0; 3], [0.0, 0.0, 1.0], 0.0), 1.0, &value, &onto, &|_, _| true);
        assert!(p[0] > 10.0, "{p:?}");
    }
}
