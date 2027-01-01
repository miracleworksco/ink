use super::{Extreme, GridFields, Mixed, MixedCell, NO_FIX, NearestSupport, Own, Readout, Solution, TOP, cell_of, cell_scalar, peaks_by_cell, top};
use crate::Physics;
use crate::cells::{PROPERTY_ROUNDING, PROPERTY_SHRINK, nearest_piece, place};
use crate::creases::Mask;
use crate::element::{b_matrix, d_matrix, element_basis, full_moments, laminate_mean, laminate_strains, shape_dn, shape_n, small_turn};
use crate::laminate::Laminate;
use crate::numerics::max_nonfinite;
use crate::report::spread_of;
use crate::system::cells_at;
use ink_core::{V3, grid};
use rayon::prelude::*;

/// As the solve tells its materials apart.
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= PROPERTY_ROUNDING * a.abs().max(b.abs())
}

impl Solution {
    pub fn max_cell_scalar(&self) -> Result<Extreme, String> {
        self.max_cell(Readout::Scalar, 0)
    }

    pub fn max_cell_ratio(&self, scale: &dyn Fn(&[V3]) -> Vec<f64>, mixed: Mixed) -> Result<Extreme, String> {
        self.max_cell(Readout::Ratio(scale, mixed), 0)
    }

    /// The peak outside the support margin of a grid `2^doubled` times as coarse.
    pub fn max_clear_scalar(&self, doubled: u8) -> Option<Extreme> {
        self.max_cell(Readout::Scalar, doubled).ok().filter(|e| e.value.is_finite())
    }

    pub fn max_clear_ratio(&self, doubled: u8, scale: &dyn Fn(&[V3]) -> Vec<f64>, mixed: Mixed) -> Option<Extreme> {
        self.max_cell(Readout::Ratio(scale, mixed), doubled).ok().filter(|e| e.value.is_finite())
    }

    fn max_cell(&self, readout: Readout<'_>, doubled: u8) -> Result<Extreme, String> {
        let taken = |i: usize| doubled == 0 || self.clear.get(i).is_some_and(|&c| c >= doubled);
        let peak = match readout {
            Readout::Scalar => {
                self.valid()?;
                let peaks = self.peaks();
                let mut base: Vec<(f64, V3, usize)> = (0..self.cells.len())
                    .filter(|&i| self.cells[i].frac >= 0.5 && self.near_support[i] == NO_FIX && taken(i))
                    .map(|i| {
                        let (v, at) = peaks[i];
                        (v, at, i)
                    })
                    .collect();
                let order_desc = |a: &(f64, V3, usize), b: &(f64, V3, usize)| b.0.total_cmp(&a.0).then(a.2.cmp(&b.2));
                if base.len() >= 4096 {
                    base.par_sort_unstable_by(order_desc);
                } else {
                    base.sort_unstable_by(order_desc);
                }
                // Min-heap entry whose `Ord` puts the worst candidate of the top-`TOP` set at the root.
                #[derive(Clone, Copy)]
                struct TopEntry(f64, V3, usize);
                impl PartialEq for TopEntry {
                    fn eq(&self, other: &Self) -> bool {
                        self.0.to_bits() == other.0.to_bits() && self.2 == other.2
                    }
                }
                impl Eq for TopEntry {}
                impl PartialOrd for TopEntry {
                    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
                        Some(self.cmp(other))
                    }
                }
                impl Ord for TopEntry {
                    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
                        // Reverse of `order_desc`: smaller value (or larger cell index on ties) pops first.
                        other.0.total_cmp(&self.0).then(self.2.cmp(&other.2))
                    }
                }
                self.beyond(|mask| {
                    let mut heap = std::collections::BinaryHeap::<TopEntry>::with_capacity(TOP + 1);
                    let mut any_reliable = false;
                    for &(base_v, base_at, i) in &base {
                        if heap.len() == TOP {
                            let worst = heap.peek().expect("non-empty");
                            // `peak_beyond(mask, i).0 <= base_v`, so once `base_v` cannot beat the
                            // `TOP`-th entry, no remaining cell can enter the top `TOP`.
                            if !base_v.is_nan() && base_v.total_cmp(&worst.0).then(worst.2.cmp(&i)).is_lt() {
                                break;
                            }
                        }
                        let (v, at) = if mask.count(i) == 0 {
                            any_reliable = true;
                            (base_v, base_at)
                        } else {
                            if !self.away(mask, i) {
                                continue;
                            }
                            any_reliable = true;
                            self.peak_beyond(mask, i)
                        };
                        if !v.is_nan() {
                            if heap.len() < TOP {
                                heap.push(TopEntry(v, at, i));
                            } else if let Some(mut worst) = heap.peek_mut()
                                && v.total_cmp(&worst.0).then(worst.2.cmp(&i)).is_gt()
                            {
                                *worst = TopEntry(v, at, i);
                            }
                        }
                    }
                    if !any_reliable {
                        self.reliable_cells(mask)?;
                    }
                    let mut out: Vec<(f64, V3, usize)> = heap.into_iter().map(|e| (e.0, e.1, e.2)).collect();
                    out.sort_by(order_desc);
                    Ok(out.into_iter().map(|(value, at, ci)| (Extreme { value, at }, ci)).collect())
                })?
            }
            Readout::Ratio(_, mixed) => self.beyond(|mask| {
                let mut cells = self.reliable_cells(mask)?;
                cells.retain(|&i| taken(i));
                let one = self.of_one_material(&cells, mixed);
                if one.is_empty() {
                    return Err(format!(
                        "no cell of {} mm at least half material away from the supports is of one material: the factor is only bounded there (yield-between-reads); refine res",
                        self.h
                    ));
                }
                // Gathered in parallel, in the cells' order.
                let reads: Vec<(u32, f64, V3)> = one.par_iter().flat_map_iter(|&ci| self.reads_of(ci).iter().copied().filter(move |r| mask.reads(ci, r.2))).collect();
                Ok(top(peaks_by_cell(readout.values(reads.into_iter()))))
            })?,
        };
        Ok(peak.unwrap_or(Extreme { value: f64::NEG_INFINITY, at: [0.0; 3] }))
    }

    fn read_region(&self, ci: usize) -> (V3, V3) {
        let (c, size) = place(&self.grid(), &self.cells[ci]);
        let (mut lo, mut hi): (V3, V3) = (c.map(|v| v - 0.5 * size), c.map(|v| v + 0.5 * size));
        for &(_, _, p) in self.reads_of(ci) {
            for a in 0..3 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        }
        (lo, hi)
    }

    fn material_classes<'a>(&self, cells: &'a [usize], mixed: Mixed) -> impl Iterator<Item = (usize, Option<MixedCell>)> + use<'a> {
        self.reads();
        let regions: Vec<_> = cells.par_iter().map(|&ci| self.read_region(ci)).collect();
        cells.iter().copied().zip(mixed(&regions))
    }

    pub(super) fn of_one_material(&self, cells: &[usize], mixed: Mixed) -> Vec<usize> {
        self.material_classes(cells, mixed).filter_map(|(ci, m)| m.is_none().then_some(ci)).collect()
    }

    pub fn ratio_between_reads(&self, near: bool, mixed: Mixed) -> Option<Extreme> {
        self.valid().ok()?;
        if near {
            return self.ratio_between_reads_in(&|i| self.near_support[i] != NO_FIX, mixed).first().map(|e| e.0);
        }
        self.beyond(|mask| Ok(self.ratio_between_reads_in(&|i| self.away(mask, i), mixed))).ok().flatten()
    }

    fn ratio_between_reads_in(&self, cell: &dyn Fn(usize) -> bool, mixed: Mixed) -> Vec<(Extreme, usize)> {
        let cells: Vec<usize> = (0..self.cells.len()).filter(|&i| self.cells[i].frac >= 0.5 && cell(i)).collect();
        top(self.material_classes(&cells, mixed).filter_map(|(ci, m)| m.map(|m| (self.cell_ratio_upper(ci, m, mixed), self.cell_center(ci), ci))).collect())
    }

    /// The most stress over yield, past `above`, in the cells not of one material that the solve took as what they hold
    /// (`sides`): each point's stress is its own side's, strain along the face and traction across it shared, over its own yield.
    /// Read up to the step itself, not only at the cells' own reads: halving towards the part whose corners' stress over its
    /// least yield is highest, down to 1/128 of the cell.
    pub fn max_stepped_ratio(&self, above: f64, own: Own) -> Option<Extreme> {
        self.beyond(|mask| {
            let cells = self.reliable_cells(mask)?;
            let found: Vec<(f64, V3, usize)> = cells.into_par_iter().filter_map(|ci| self.stepped_peak(ci, mask, above, own).map(|(v, at)| (v, at, ci))).collect();
            // The highest alone: where a corner found by it leaves it out, all are read again.
            Ok(top(found).into_iter().take(1).collect())
        })
        .ok()
        .flatten()
    }

    /// The most stress over yield the cells `max_stepped_ratio` cannot read may reach: each one's bound (`ratio_between_reads`),
    /// in flat layers each layer's own yield under its own stiffness, not the least of one under the most of another.
    pub fn unread_ratio(&self, mixed: Mixed, own: Own) -> Option<Extreme> {
        self.beyond(|mask| {
            let cells: Vec<usize> = self.reliable_cells(mask)?.into_par_iter().filter(|&ci| self.sides(ci, own).is_none()).collect();
            let upper = |ci: usize, m: MixedCell| {
                let layers = (0..3).find_map(|axis| self.layers(ci, axis, own)).filter(|_| self.cells[ci].lam.is_none());
                let each = layers.map(|l| l.iter().map(|[e, nu, y]| MixedCell { least: y.0, stiffest: e.1 / (1.0 + nu.0) }).collect());
                each.unwrap_or(vec![m]).into_iter().map(|m| self.cell_ratio_upper(ci, m, mixed)).fold(f64::NEG_INFINITY, max_nonfinite)
            };
            Ok(top(self.material_classes(&cells, mixed).filter_map(|(ci, m)| m.map(|m| (upper(ci, m), self.cell_center(ci), ci))).collect()))
        })
        .ok()
        .flatten()
    }

    /// The (E, nu) a cell was solved with, one or a laminate's two, where all it is read over is of them, in layers flat along
    /// the cells; None where a film, a gradient or a face oblique to it is solved as something else, so that its strain is
    /// not either material's.
    fn sides(&self, ci: usize, own: Own) -> Option<Vec<(f64, f64)>> {
        let c = &self.cells[ci];
        let (axis, sides) = match c.lam.as_deref() {
            None => (0, vec![(c.coef, c.nu)]),
            Some(l) => (l.n.iter().position(|v| (v.abs() - 1.0).abs() < 1e-12)?, vec![l.a, l.b]),
        };
        self.layers(ci, axis, own)?.iter().all(|[e, nu, _]| sides.iter().any(|s| same(s.0, e.0) && same(s.1, nu.0))).then_some(sides)
    }

    /// The ranges (`Own::over`) in each slab of one E and nu across `axis` where a cell is read, but for a millionth of the
    /// cell at each face between them; None where they are not flat across it.
    fn layers(&self, ci: usize, axis: usize, own: Own) -> Option<Vec<[(f64, f64); 3]>> {
        /// To a millionth.
        const HALVINGS: usize = 20;
        /// Slabs left varying at once: two at each face, or it is a slope, or a face across them.
        const FACES: usize = 16;
        let (lo, hi) = self.read_region(ci);
        // Off the walls, so that a face on one is not taken as in it.
        let cut = PROPERTY_SHRINK * self.cell_size(ci);
        let (lo, hi) = (lo.map(|v| v + cut), hi.map(|v| v - cut));
        let (mut slabs, mut layers) = (vec![(lo[axis], hi[axis])], Vec::new());
        for _ in 0..HALVINGS {
            let mut varied = Vec::new();
            for (from, to) in slabs {
                let (mut lo, mut hi) = (lo, hi);
                (lo[axis], hi[axis]) = (from, to);
                let ranges = (own.over)(lo, hi);
                if ranges[..2].iter().all(|r| same(r.0, r.1)) {
                    layers.push(ranges);
                } else {
                    varied.extend([(from, 0.5 * (from + to)), (0.5 * (from + to), to)]);
                }
            }
            if varied.len() > FACES {
                return None;
            }
            slabs = varied;
        }
        Some(layers)
    }

    fn stepped_peak(&self, ci: usize, mask: &Mask, above: f64, own: Own) -> Option<(f64, V3)> {
        const HALVINGS: usize = 7;
        // Include the surface beyond the cell wall. A thin weak layer there belongs to this cell alone.
        let (mut lo, mut hi) = self.read_region(ci);
        let ranges = (own.over)(lo, hi);
        if ranges.iter().all(|r| r.0 == r.1) {
            return None;
        }
        let sides = self.sides(ci, own)?;
        let (ctr, size) = place(&self.grid(), &self.cells[ci]);
        // Where stiffness varies its strain is its own alone: past its wall, no further.
        if ranges[..2].iter().any(|r| r.0 != r.1) {
            (lo, hi) = (ctr.map(|v| v - 0.5 * size), ctr.map(|v| v + 0.5 * size));
        }
        let cut = PROPERTY_SHRINK * size;
        (lo, hi) = (lo.map(|v| v + cut), hi.map(|v| v - cut));
        let mut best = (above, None);
        for _ in 0..HALVINGS {
            let pts: [V3; 27] = std::array::from_fn(|k| std::array::from_fn(|a| lo[a] + (hi[a] - lo[a]) * 0.5 * (k / 3usize.pow(a as u32) % 3) as f64));
            let xis = pts.map(|p| std::array::from_fn(|a| (p[a] - ctr[a]) * 2.0 / size));
            // Each side's, at every point.
            let stress: Vec<Vec<f64>> = if sides.len() == 1 {
                vec![self.fields_in_cell(ci, &xis)?.iter().map(|f| cell_scalar(self.physics, f)).collect()]
            } else {
                let fields = self.laminate_fields(ci, &xis, true)?;
                (0..2).map(|k| fields.iter().map(|f| f[k].map_or(f64::NAN, |f| cell_scalar(self.physics, &f))).collect()).collect()
            };
            for (i, (&p, [e, nu, y])) in pts.iter().zip((own.at)(&pts)).enumerate() {
                let Some(k) = sides.iter().position(|s| same(s.0, e) && same(s.1, nu)) else { continue };
                if stress[k][i] / y > best.0 && mask.reads(ci, p) {
                    best = (stress[k][i] / y, Some(p));
                }
            }
            let mid: V3 = std::array::from_fn(|a| 0.5 * (lo[a] + hi[a]));
            let (most, half) = (0..8)
                .map(|k| {
                    let up = |a: usize| k >> a & 1;
                    let half: (V3, V3) = (std::array::from_fn(|a| if up(a) == 1 { mid[a] } else { lo[a] }), std::array::from_fn(|a| if up(a) == 1 { hi[a] } else { mid[a] }));
                    let [e, nu, (least, _)] = (own.over)(half.0, half.1);
                    let holds = |r: (f64, f64), v: f64| (r.0 <= v || same(r.0, v)) && (v <= r.1 || same(r.1, v));
                    let corner = |c: usize| (0..3).map(|a| (up(a) + (c >> a & 1)) * 3usize.pow(a as u32)).sum::<usize>();
                    let held = stress.iter().zip(&sides).filter(|(_, s)| holds(e, s.0) && holds(nu, s.1));
                    let s = held.flat_map(|(s, _)| (0..8).map(|c| s[corner(c)])).fold(0.0, max_nonfinite);
                    (if least > 0.0 { s / least } else { f64::INFINITY }, half)
                })
                .max_by(|a, b| a.0.total_cmp(&b.0))?;
            if most <= best.0 {
                break;
            }
            (lo, hi) = half;
        }
        best.1.map(|at| (best.0, at))
    }

    /// Strains are affine along axis-parallel lines, so the convex scalar peaks at a box corner.
    fn cell_ratio_upper(&self, ci: usize, m: MixedCell, mixed: Mixed) -> f64 {
        let (lo, hi) = self.read_region(ci);
        let c = &self.cells[ci];
        let (ctr, size) = place(&self.grid(), c);
        let corners: [V3; 8] = std::array::from_fn(|k| std::array::from_fn(|a| ((if k >> a & 1 == 1 { hi[a] } else { lo[a] }) - ctr[a]) * 2.0 / size));
        let most = |vs: &mut dyn Iterator<Item = f64>| vs.fold(f64::NEG_INFINITY, max_nonfinite);
        let over = |v: f64, scale: f64| if scale > 0.0 { v / scale } else { f64::INFINITY };
        let own = |(e, nu): (f64, f64)| match self.physics {
            Physics::Elastic { .. } => e / (1.0 + nu),
            Physics::Heat => e,
        };
        let limits = |m: MixedCell, material| (m.least, if m.stiffest.is_nan() { f64::INFINITY } else { (m.stiffest / own(material)).max(1.0) });
        if let Some(lam) = &c.lam {
            let Some(fs) = self.laminate_fields(ci, &corners, true) else { return f64::INFINITY };
            let axis = (0..3).find(|&k| (lam.n[k].abs() - 1.0).abs() < 1e-12);
            let materials = [lam.a, lam.b];
            let [(ya, ka), (yb, kb)] = match (axis, lam.d) {
                (Some(k), Some(d)) => {
                    let at = ctr[k] + lam.n[k] * d * 0.5 * size;
                    let gap = 1e-6 * size;
                    let (mut below, mut above) = ((lo, hi), (lo, hi));
                    below.1[k] = below.1[k].min(at - gap);
                    above.0[k] = above.0[k].max(at + gap);
                    let regions = if lam.n[k] > 0.0 { [below, above] } else { [above, below] };
                    let sides = mixed(&regions);
                    let yields = lam.yields.unwrap_or([m.least; 2]);
                    std::array::from_fn(|i| sides[i].map_or((yields[i], 1.0), |m| limits(m, materials[i])))
                }
                _ => materials.map(|material| limits(m, material)),
            };
            let s = |f: &Option<[f64; 6]>| f.map_or(f64::NAN, |f| cell_scalar(self.physics, &f));
            return most(&mut fs.iter().flat_map(|[a, b]| [over(s(a) * ka, ya), over(s(b) * kb, yb)]));
        }
        let at = self.fields_in_cell(ci, &corners).map_or(f64::INFINITY, |fs| most(&mut fs.iter().map(|f| cell_scalar(self.physics, f)))).max(self.peaks()[ci].0);
        let (yield_, stiffer) = limits(m, (c.coef, c.nu));
        over(at * stiffer, yield_)
    }

    pub(super) fn reliable_cells(&self, mask: &Mask) -> Result<Vec<usize>, String> {
        self.valid()?;
        let v: Vec<usize> = (0..self.cells.len()).filter(|&i| self.reliable(mask, i)).collect();
        if !v.is_empty() {
            Ok(v)
        } else if self.cells.iter().any(|c| c.frac >= 0.5) {
            let (corners, them) = if mask.any() { (" and of the sharp inside corners load passes", "them") } else { ("", "the supports") };
            Err(format!(
                "no cell at least half material lies beyond the support margin of the fixes{corners} (support-margin, default 2 mm and at least 2 \
                 cells): nothing away from {them} to measure; refine res or set a smaller (support-margin mm)"
            ))
        } else {
            Err("no cell is at least half material: walls about 2 cells thick or thinner are not resolved; refine res".into())
        }
    }

    pub fn nearest_support(&self, at: V3) -> Option<NearestSupport> {
        let (i, d2) = self
            .near_support
            .iter()
            .enumerate()
            .filter(|(_, f)| **f != NO_FIX)
            .map(|(i, _)| {
                let c = self.cell_center(i);
                (i, (0..3).map(|a| (c[a] - at[a]).powi(2)).sum::<f64>())
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        let distance = d2.sqrt();
        Some(NearestSupport { fix: self.near_support[i] as usize, distance, beside: distance <= self.h * 3f64.sqrt() * (1.0 + 1e-9) })
    }

    pub fn max_near_supports(&self) -> Option<Extreme> {
        self.near_support_peak(Readout::Scalar)
    }

    pub fn max_near_supports_ratio(&self, scale: &dyn Fn(&[V3]) -> Vec<f64>, mixed: Mixed) -> Option<Extreme> {
        self.near_support_peak(Readout::Ratio(scale, mixed))
    }

    fn near_support_peak(&self, readout: Readout<'_>) -> Option<Extreme> {
        let near = (0..self.cells.len()).filter(|&i| self.cells[i].frac >= 0.5 && self.near_support[i] != NO_FIX);
        let (value, at) = match readout {
            Readout::Scalar => {
                let peaks = self.peaks();
                near.map(|i| peaks[i]).reduce(|b, x| if x.0 > b.0 { x } else { b })
            }
            Readout::Ratio(_, mixed) => {
                let one = self.of_one_material(&near.collect::<Vec<_>>(), mixed);
                let reads = one.into_iter().flat_map(|ci| self.reads_of(ci).iter().copied());
                readout.values(reads).map(|(_, v, at)| (v, at)).max_by(|a, b| a.0.total_cmp(&b.0))
            }
        }?;
        Some(Extreme { value, at })
    }

    pub fn max_rotation(&self) -> Option<Extreme> {
        if self.physics.ndof() != 3 {
            return None;
        }
        self.cells
            .iter()
            .enumerate()
            .filter(|(_, c)| c.frac >= 0.5)
            .map(|(i, _)| (i, small_turn(&self.element_u(i), self.cell_size(i))))
            .fold(None, |b: Option<(usize, f64)>, x| if b.is_none_or(|b| x.1 > b.1) { Some(x) } else { b })
            .map(|(i, v)| Extreme { value: v, at: self.cell_center(i) })
    }

    pub fn cell_scalar_percentiles(&self, qs: &[f64]) -> Result<Vec<f64>, String> {
        self.percentiles(qs, None)
    }

    /// Of the scalar at each cell's centre over `scale` there, of the cells of one material.
    pub fn cell_ratio_percentiles(&self, qs: &[f64], scale: &dyn Fn(&[V3]) -> Vec<f64>, mixed: Mixed) -> Result<Vec<f64>, String> {
        self.percentiles(qs, Some((scale, mixed)))
    }

    fn percentiles(&self, qs: &[f64], over: Option<(&dyn Fn(&[V3]) -> Vec<f64>, Mixed)>) -> Result<Vec<f64>, String> {
        // Each cell weighs as its volume, so splitting cells moves no percentile.
        let mask = self.left_mask();
        let mut cells: Vec<usize> = self.reliable_cells(&mask)?.into_iter().filter(|&i| mask.reads(i, self.cell_center(i))).collect();
        let scale = over.map(|(scale, mixed)| {
            cells = self.of_one_material(&cells, mixed);
            scale(&cells.iter().map(|&i| self.cell_center(i)).collect::<Vec<V3>>())
        });
        let mut v: Vec<(f64, f64)> = cells
            .iter()
            .enumerate()
            .map(|(k, &i)| (cell_scalar(self.physics, &self.cell_field[i]) / scale.as_ref().map_or(1.0, |s| s[k]), 0.125f64.powi(self.cells[i].level as i32)))
            .collect();
        if v.is_empty() {
            return Err(format!("no cell's centre lies beyond {} mm of the sharp inside corners load passes: refine res", self.crease_margin().unwrap_or(0.0)));
        }
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        let first = v.first().map_or(0.0, |x| x.1);
        let (mut at, mut mid) = (0.0, Vec::with_capacity(v.len()));
        for &(_, w) in &v {
            mid.push(at + 0.5 * (w - first));
            at += w;
        }
        let total = mid.last().copied().unwrap_or(0.0);
        Ok(qs
            .iter()
            .map(|q| {
                let t = q * total;
                let k = mid.partition_point(|&m| m < t);
                let k = if k > 0 && (k == mid.len() || t - mid[k - 1] < mid[k] - t) { k - 1 } else { k };
                v[k].0
            })
            .collect())
    }

    pub fn grid_fields(&self) -> GridFields {
        let d = self.dims.map(|v| v as usize);
        let nc = d[0] * d[1] * d[2];
        let (mut scalar, mut frac) = (vec![f32::NAN; nc], vec![0.0f32; nc]);
        for (lin, &ci) in self.cell_at.iter().enumerate() {
            if ci != u32::MAX {
                let c = ci as usize;
                scalar[lin] = cell_scalar(self.physics, &self.cell_field[c]) as f32;
                frac[lin] = self.cells[c].frac as f32;
            }
        }
        let nd = self.physics.ndof();
        let n = [d[0] + 1, d[1] + 1, d[2] + 1];
        let mut node_values = vec![f32::NAN; n[0] * n[1] * n[2] * nd];
        let sc = 1i64 << self.depth;
        for (k, g) in self.node_idx.iter().enumerate().filter(|(_, g)| g.iter().all(|v| v % sc == 0)) {
            let lin = grid::index(g.map(|v| (v / sc) as usize), n);
            let u = self.nodal(k);
            for j in 0..nd {
                node_values[lin * nd + j] = u[j] as f32;
            }
        }
        GridFields { origin: self.origin, h: self.h, dims: d, cell_scalar: scalar, cell_frac: frac, node_values }
    }

    pub fn cells_on_grid(&self, per_cell: &[f64]) -> Vec<f32> {
        let mut v = vec![f32::NAN; self.cell_at.len()];
        for (lin, &ci) in self.cell_at.iter().enumerate() {
            if ci != u32::MAX {
                v[lin] = per_cell[ci as usize] as f32;
            }
        }
        v
    }

    pub(crate) fn cell_center(&self, i: usize) -> V3 {
        place(&self.grid(), &self.cells[i]).0
    }

    pub(super) fn cell_size(&self, i: usize) -> f64 {
        place(&self.grid(), &self.cells[i]).1
    }

    pub fn cell_size_at(&self, p: V3) -> Option<f64> {
        self.cell_of(p).map(|(i, _)| self.cell_size(i))
    }

    pub(super) fn cells_at(&self, i: [i64; 3]) -> std::ops::Range<usize> {
        cells_at(&self.cells, &self.cell_at, self.dims, i)
    }

    pub(super) fn element_u_pub(&self, ci: usize) -> [f64; 24] {
        self.element_u(ci)
    }

    fn element_u(&self, ci: usize) -> [f64; 24] {
        let v = self.cell_values(ci);
        std::array::from_fn(|j| v[j])
    }

    pub(super) fn cell_of(&self, p: V3) -> Option<(usize, V3)> {
        cell_of(&self.grid(), self.dims, &self.cells, &self.cell_at, p)
    }

    fn cell_near(&self, p: V3) -> Option<(usize, V3)> {
        if let Some(c) = self.cell_of(p) {
            return Some(c);
        }
        let g = self.grid();
        let at: [i64; 3] = std::array::from_fn(|a| ((p[a] - g.origin[a]) / g.h).floor() as i64);
        let mut best: Option<(f64, usize)> = None;
        for d in 0..27 {
            let i: [i64; 3] = std::array::from_fn(|a| at[a] + [d % 3, d / 3 % 3, d / 9][a] - 1);
            for ci in self.cells_at(i) {
                let (c, size) = place(&g, &self.cells[ci]);
                let gap: f64 = (0..3).map(|a| ((p[a] - c[a]).abs() - 0.5 * size).max(0.0).powi(2)).sum();
                if best.is_none_or(|b| gap < b.0) {
                    best = Some((gap, ci));
                }
            }
        }
        let ci = best?.1;
        let (c, size) = place(&g, &self.cells[ci]);
        let xi: V3 = std::array::from_fn(|a| (p[a] - c[a]) * 2.0 / size);
        let (idx, level, sub) = (self.cells[ci].idx, self.cells[ci].level, self.cells[ci].sub);
        let same: Vec<usize> = self.cells_at(idx).filter(|&k| self.cells[k].level == level && self.cells[k].sub == sub).collect();
        Some((same[nearest_piece(same.iter().map(|&k| self.cells[k].mask), xi)], xi))
    }

    pub fn value_near(&self, p: V3) -> Option<Vec<f64>> {
        let (ci, xi) = self.cell_near(p)?;
        Some(self.interpolate(ci, xi))
    }

    pub fn value_at(&self, p: V3) -> Option<Vec<f64>> {
        let (ci, xi) = self.cell_of(p)?;
        Some(self.interpolate(ci, xi))
    }

    pub(super) fn interpolate(&self, ci: usize, xi: V3) -> Vec<f64> {
        let (nd, v) = (self.physics.ndof(), self.cell_values(ci));
        (0..nd).map(|d| (0..8).map(|k| shape_n(k, xi) * v[k * nd + d]).sum()).collect()
    }

    pub fn field_at(&self, p: V3) -> Option<([f64; 6], f64, f64)> {
        let (ci, _) = self.cell_of(p)?;
        let v = self.cell_field[ci];
        Some((v, cell_scalar(self.physics, &v), self.cells[ci].frac))
    }

    fn reported_mode(&self, k: usize) -> Option<&[f64]> {
        // Keep the trial vector for warm starts, but never offer it as the first mode.
        if self.report.buckle.as_ref().is_some_and(|b| b.stalled) {
            return None;
        }
        Some(self.mode_shapes.get(k.checked_sub(1)?)?)
    }

    pub fn mode_extent(&self, k: usize) -> Option<f64> {
        let shape = self.reported_mode(k)?;
        let nd = self.physics.ndof();
        let s = spread_of((0..self.node_idx.len()).filter(|n| (n + 1) * nd <= shape.len()).map(|n| (self.node_pos(n), (0..nd).map(|d| shape[n * nd + d].powi(2)).sum::<f64>())));
        Some(s.iter().map(|v| v * v).sum::<f64>().sqrt())
    }

    pub fn mode(&self, k: usize) -> Option<Solution> {
        Some(self.shaped(self.reported_mode(k)?))
    }

    fn shaped(&self, shape: &[f64]) -> Solution {
        let mut s = self.clone();
        s.fields_changed();
        s.u = shape.to_vec();
        s.rhs.clear();
        s.rhs_source.clear();
        s.rhs_lifted.clear();
        s.rhs_lifted_source.clear();
        s.rhs_lifted_held_abs.clear();
        s.held = Vec::new();
        let b0 = b_matrix([0.0; 3]);
        let g = s.grid();
        s.cell_field = s
            .cells
            .iter()
            .map(|c| {
                let ue: Vec<f64> = (0..24).map(|j| s.u[c.nodes[j / 3] as usize * 3 + j % 3]).collect();
                let eps: [f64; 6] = std::array::from_fn(|r| (0..24).map(|j| b0[r][j] * ue[j]).sum::<f64>() * 2.0 / place(&g, c).1);
                if let Some(lam) = &c.lam {
                    return laminate_mean(lam, true, &eps).map(|v| v * c.mult);
                }
                let dm = d_matrix(c.nu);
                std::array::from_fn(|r| c.coef * c.mult * (0..6).map(|q| dm[r][q] * eps[q]).sum::<f64>())
            })
            .collect();
        s
    }

    pub fn field_at_point(&self, p: V3) -> Option<([f64; 6], f64, f64)> {
        let (ci, xi) = self.cell_of(p)?;
        let v = self.fields_in_cell(ci, &[xi])?[0];
        Some((v, cell_scalar(self.physics, &v), self.cells[ci].frac))
    }

    pub(super) fn fields_in_cell(&self, ci: usize, xis: &[V3]) -> Option<Vec<[f64; 6]>> {
        let scalar = |f: &[f64; 6]| cell_scalar(self.physics, f);
        self.cell_fields(ci, xis, false, true, |[a, b]| a.into_iter().chain(b).max_by(|p, q| scalar(p).total_cmp(&scalar(q))).expect("a material"))
    }

    pub(super) fn fields_in_cell_no_spr(&self, ci: usize, xis: &[V3]) -> Option<Vec<[f64; 6]>> {
        let scalar = |f: &[f64; 6]| cell_scalar(self.physics, f);
        self.cell_fields(ci, xis, false, false, |[a, b]| a.into_iter().chain(b).max_by(|p, q| scalar(p).total_cmp(&scalar(q))).expect("a material"))
    }

    pub(super) fn laminate_fields(&self, ci: usize, xis: &[V3], either: bool) -> Option<Vec<[Option<[f64; 6]>; 2]>> {
        self.cells[ci].lam.as_ref()?;
        self.cell_fields(ci, xis, either, false, |fields| fields)
    }

    fn cell_fields<T>(&self, ci: usize, xis: &[V3], either: bool, use_spr: bool, read: impl Fn([Option<[f64; 6]>; 2]) -> T) -> Option<Vec<T>> {
        let c = &self.cells[ci];
        let lam = c.lam.as_deref();
        let size = self.cell_size(ci);
        let xis: Vec<V3> = xis.iter().map(|xi| xi.map(|v| v.clamp(-2.0, 2.0))).collect();
        let elastic = matches!(self.physics, Physics::Elastic { .. });
        let laminate = |lam: &Laminate, xi, strain: &[f64]| {
            let [a, b] = lam.stresses(elastic, strain).map(|f| f.map(|v| v * c.mult));
            let (ra, rb) = if either { (true, true) } else { lam.at(xi) };
            read([ra.then_some(a), rb.then_some(b)])
        };
        if elastic {
            if use_spr
                && lam.is_none()
                && let Some(fields) = self.spr_fields(ci, &xis)
            {
                return Some(fields.into_iter().map(|f| read([Some(f), None])).collect());
            }
            let moments = c.material.as_deref().copied().unwrap_or_else(full_moments);
            let u = self.element_u(ci);
            if let Some(lam) = lam {
                let strains = laminate_strains(lam, &moments, &u, &xis, size)?;
                return Some(strains.iter().zip(xis).map(|(e, xi)| laminate(lam, xi, e)).collect());
            }
            let mut pts = Vec::with_capacity(xis.len() + 1);
            pts.push([0.0; 3]);
            pts.extend(xis);
            let strains = element_basis(self.physics).strains(c.nu, &moments, &u, &pts, size)?;
            let centre = strains[0];
            let dm = d_matrix(c.nu);
            let v0 = self.cell_field[ci];
            return Some(
                strains[1..]
                    .iter()
                    .map(|e| {
                        let field = std::array::from_fn(|k| v0[k] + c.coef * c.mult * (0..6).map(|j| dm[k][j] * (e[j] - centre[j])).sum::<f64>());
                        read([Some(field), None])
                    })
                    .collect(),
            );
        }
        let temperatures = self.cell_values(ci);
        let scale = c.coef * c.mult * 2.0 / size;
        Some(
            xis.into_iter()
                .map(|xi| {
                    let mut field = if lam.is_some() { [0.0; 6] } else { self.cell_field[ci] };
                    for (i, &t) in temperatures.iter().enumerate() {
                        let dn = shape_dn(i, xi);
                        if lam.is_some() {
                            for a in 0..3 {
                                field[a] += dn[a] * 2.0 / size * t;
                            }
                        } else {
                            let centre = shape_dn(i, [0.0; 3]);
                            for a in 0..3 {
                                field[a] -= scale * (dn[a] - centre[a]) * t;
                            }
                        }
                    }
                    match lam {
                        Some(lam) => laminate(lam, xi, &field[..3]),
                        None => read([Some(field), None]),
                    }
                })
                .collect(),
        )
    }
}
