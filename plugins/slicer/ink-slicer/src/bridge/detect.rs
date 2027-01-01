//! Bridge detection: classify each unsupported region and lay span-aligned strands.

use super::probe::{
    Grid, LayerPair, LayerProbe, NEIGHBOURS, connected_regions, region_contains_disk,
};
use super::{
    BridgeAnalysis, BridgeConfig, BridgePath, BridgeRegionReport, BridgeStrand, UnsupportedKind,
};
use crate::error::Result;
use crate::plan::{LayerPlan, PathRole, PrintPlan};
use crate::risk::OverhangZone;
use crate::sdf::SdfField;
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::f64::consts::SQRT_2;

/// Share of a region that must lie on strands anchored at both ends for it to be a bridge.
const BRIDGE_COVERAGE: f64 = 0.9;
/// Lines cast across a region when scoring one candidate direction.
const SCORE_LINES: usize = 24;

/// One exact crossing of a region along a line: where it enters and leaves the unsupported
/// set, and how much supported material lies past each end.
struct Gap {
    line: usize,
    start: [f64; 2],
    end: [f64; 2],
    span: f64,
    anchor_start: f64,
    anchor_end: f64,
}

/// How well one direction bridges a region.
struct DirectionScore {
    theta_deg: f64,
    /// Share of crossed length on gaps anchored at both ends.
    coverage: f64,
    /// Longest and shortest span among gaps anchored at both ends.
    max_span: f64,
    min_span: f64,
    min_anchor: f64,
    touches_support: bool,
    gaps: Vec<Gap>,
    /// Where the lines start across the direction, and how far apart they are (mm).
    v_lo: f64,
    pitch: f64,
}

struct Region<'a> {
    pair: &'a LayerPair<'a>,
    grid: &'a Grid,
    cells: Vec<(i32, i32)>,
    set: HashSet<(i32, i32)>,
    cfg: &'a BridgeConfig,
}

impl Region<'_> {
    /// How far the region reaches from material supported on the layer below: the longest of
    /// the shortest paths through its cells (8-neighbour steps, so at most 8% long) from a cell
    /// with a supported cell beside it (edge to edge), plus the half cell at each end. `None`
    /// when no cell has supported material beside it.
    fn reach(&self) -> Option<f64> {
        self.reach_from(&[]).map(|(r, _)| r)
    }

    /// [`Self::reach`] of the cells not `bridged`, counting bridged cells (on strands anchored at
    /// both ends) as support beside them, with the farthest cell's centre. `bridged` is empty or
    /// one flag per cell. `None` when no cell is left or none has support beside it.
    fn reach_from(&self, bridged: &[bool]) -> Option<(f64, [f64; 2])> {
        let on_strand = |i: usize| bridged.get(i).copied().unwrap_or(false);
        const EIGHT: [(i32, i32); 8] = [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ];
        let g = self.grid.step;
        let index: HashMap<(i32, i32), usize> = self
            .cells
            .iter()
            .enumerate()
            .map(|(i, &c)| (c, i))
            .collect();
        let mut dist = vec![f64::INFINITY; self.cells.len()];
        // Distances start at -g/2, so shifted by g they are positive, and positive floats
        // order as their bits do.
        let key = |d: f64| Reverse((d + g).to_bits());
        let mut heap = BinaryHeap::new();
        for (i, &(x, y)) in self.cells.iter().enumerate() {
            if on_strand(i) {
                // A bridged cell holds up its neighbours as supported material does: each
                // step from it lands half a cell past its edge.
                dist[i] = -0.5 * g;
                heap.push((key(dist[i]), i));
                continue;
            }
            let beside = EIGHT[..4].iter().any(|&(dx, dy)| {
                let n = (x + dx, y + dy);
                !self.set.contains(&n) && self.pair.supported(self.grid.center(n))
            });
            if beside {
                dist[i] = 0.5 * g;
                heap.push((key(dist[i]), i));
            }
        }
        while let Some((stale, i)) = heap.pop() {
            let d = dist[i];
            if stale != key(d) {
                continue;
            }
            let (x, y) = self.cells[i];
            for &(dx, dy) in &EIGHT {
                let Some(&j) = index.get(&(x + dx, y + dy)) else {
                    continue;
                };
                let nd = d + if dx != 0 && dy != 0 { SQRT_2 * g } else { g };
                if nd < dist[j] {
                    dist[j] = nd;
                    heap.push((key(nd), j));
                }
            }
        }
        let (far, i) = (0..self.cells.len())
            .filter(|&i| !on_strand(i))
            .map(|i| (dist[i], i))
            .max_by(|a, b| a.0.total_cmp(&b.0))?;
        far.is_finite()
            .then(|| (far + 0.5 * g, self.grid.center(self.cells[i])))
    }

    /// Which cells strands anchored at both ends cover in `score` (laid with `lines: None`):
    /// those within half a line pitch of an anchored gap's line and half a cell of its span.
    fn bridged(&self, score: &DirectionScore) -> Vec<bool> {
        let (sin, cos) = score.theta_deg.to_radians().sin_cos();
        let (u, v) = ([cos, sin], [-sin, cos]);
        let dot = |p: [f64; 2], d: [f64; 2]| p[0] * d[0] + p[1] * d[1];
        let ov = self.cfg.anchor_overlap_mm;
        let mut by_line: HashMap<usize, Vec<(f64, f64)>> = HashMap::new();
        for gap in score
            .gaps
            .iter()
            .filter(|g| g.anchor_start.min(g.anchor_end) >= ov - 1e-9)
        {
            let (a, b) = (dot(gap.start, u), dot(gap.end, u));
            by_line
                .entry(gap.line)
                .or_default()
                .push((a.min(b), a.max(b)));
        }
        let half = 0.5 * self.grid.step;
        self.cells
            .iter()
            .map(|&cell| {
                let c = self.grid.center(cell);
                let line = ((dot(c, v) - score.v_lo) / score.pitch).floor();
                let t = dot(c, u);
                line >= 0.0
                    && by_line.get(&(line as usize)).is_some_and(|spans| {
                        spans.iter().any(|&(a, b)| t >= a - half && t <= b + half)
                    })
            })
            .collect()
    }

    /// Cast parallel lines at `theta_deg` across the region and measure every crossing exactly.
    /// `max_lines` caps the line count for scoring; `None` lays lines `line_spacing_mm` apart.
    fn score(&self, theta_deg: f64, max_lines: Option<usize>) -> DirectionScore {
        let (sin, cos) = theta_deg.to_radians().sin_cos();
        let (u, v) = ([cos, sin], [-sin, cos]);
        let g = self.grid.step;
        let (mut u_lo, mut u_hi, mut v_lo, mut v_hi) = (
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        );
        for &cell in &self.cells {
            let c = self.grid.center(cell);
            let (pu, pv) = (c[0] * u[0] + c[1] * u[1], c[0] * v[0] + c[1] * v[1]);
            u_lo = u_lo.min(pu);
            u_hi = u_hi.max(pu);
            v_lo = v_lo.min(pv - 0.5 * g);
            v_hi = v_hi.max(pv + 0.5 * g);
        }
        let extent = v_hi - v_lo;
        let mut lines = ((extent / self.cfg.line_spacing_mm).ceil() as usize).max(1);
        if let Some(cap) = max_lines {
            lines = lines.min(cap);
        }
        let at = |t: f64, s: f64| [t * u[0] + s * v[0], t * u[1] + s * v[1]];
        let ov = self.cfg.anchor_overlap_mm;

        let mut gaps = Vec::new();
        let mut touches_support = false;
        for line in 0..lines {
            let s = v_lo + (line as f64 + 0.5) * extent / lines as f64;
            let in_region = |t: f64| self.set.contains(&self.grid.cell_of(at(t, s)));
            let exact = |t: f64| self.pair.unsupported(at(t, s));
            // Walk the line in half cells; each run inside the region brackets one crossing.
            let steps = ((u_hi - u_lo + 2.0 * g) / (0.5 * g)).ceil() as usize;
            let mut run: Option<(f64, f64)> = None;
            for k in 0..=steps + 1 {
                let t = u_lo - g + k as f64 * 0.5 * g;
                if k <= steps && in_region(t) {
                    run = Some(run.map_or((t, t), |(a, _)| (a, t)));
                    continue;
                }
                let Some((a, b)) = run.take() else { continue };
                let mid = 0.5 * (a + b);
                if !exact(mid) {
                    continue;
                }
                // Refine each end between a point inside the gap and the first point outside.
                let edge = |dir: f64, from: f64| -> f64 {
                    let mut out = from + dir * 0.5 * g;
                    for _ in 0..8 {
                        if !exact(out) {
                            break;
                        }
                        out += dir * 0.5 * g;
                    }
                    let mut inside = mid;
                    for _ in 0..30 {
                        let m = 0.5 * (inside + out);
                        if exact(m) { inside = m } else { out = m }
                    }
                    0.5 * (inside + out)
                };
                let (t0, t1) = (edge(-1.0, a), edge(1.0, b));
                // Depth of supported material past each end, probed up to twice the overlap.
                let anchor = |t_edge: f64, dir: f64| -> f64 {
                    (1..=8)
                        .map(|k| 0.25 * ov * k as f64)
                        .take_while(|d| self.pair.supported(at(t_edge + dir * d, s)))
                        .last()
                        .unwrap_or(0.0)
                };
                let gap = Gap {
                    line,
                    start: at(t0, s),
                    end: at(t1, s),
                    span: t1 - t0,
                    anchor_start: anchor(t0, -1.0),
                    anchor_end: anchor(t1, 1.0),
                };
                touches_support |= gap.anchor_start > 0.0 || gap.anchor_end > 0.0;
                gaps.push(gap);
            }
        }

        let total: f64 = gaps.iter().map(|g| g.span).sum();
        let anchored = || {
            gaps.iter()
                .filter(|g| g.anchor_start.min(g.anchor_end) >= ov - 1e-9)
        };
        DirectionScore {
            theta_deg,
            coverage: if total > 0.0 {
                anchored().fold(0.0, |sum, g| sum + g.span) / total
            } else {
                0.0
            },
            max_span: anchored().map(|g| g.span).fold(0.0, f64::max),
            min_span: anchored().map(|g| g.span).fold(f64::INFINITY, f64::min),
            min_anchor: anchored()
                .map(|g| g.anchor_start.min(g.anchor_end))
                .fold(f64::INFINITY, f64::min),
            touches_support,
            gaps,
            v_lo,
            pitch: extent / lines as f64,
        }
    }

    /// Among `angles`, the direction that bridges with the shortest longest span.
    fn best_direction(
        &self,
        angles: impl Iterator<Item = f64>,
        mut best: DirectionScore,
    ) -> DirectionScore {
        for theta in angles {
            let s = self.score(theta, Some(SCORE_LINES));
            if s.coverage >= BRIDGE_COVERAGE && s.max_span < best.max_span - 1e-7 {
                best = s;
            }
        }
        best
    }

    fn analyze(
        &self,
        layer_index: usize,
        z: [f64; 3],
        max_flow_mm3_s: f64,
    ) -> (BridgeRegionReport, Option<BridgePath>) {
        let n = self.cells.len() as f64;
        let centers = || self.cells.iter().map(|&c| self.grid.center(c));
        let centroid = centers().fold([0.0, 0.0], |a, c| [a[0] + c[0] / n, a[1] + c[1] / n]);
        let dist2 = |c: [f64; 2]| (c[0] - centroid[0]).powi(2) + (c[1] - centroid[1]).powi(2);
        let probe = centers()
            .filter(|&c| {
                NEIGHBOURS.iter().all(|&(dx, dy)| {
                    let (x, y) = self.grid.cell_of(c);
                    self.set.contains(&(x + dx, y + dy))
                })
            })
            .min_by(|&a, &b| dist2(a).total_cmp(&dist2(b)))
            .unwrap_or(centroid);
        let mut report = BridgeRegionReport {
            layer_index,
            z_mm: z[0],
            z_sample_mm: z[1],
            z_below_mm: z[2],
            kind: UnsupportedKind::FloatingIsland,
            printable: false,
            exceeds_span: false,
            centroid_xy_mm: centroid,
            probe_xy_mm: probe,
            area_mm2: n * self.grid.step * self.grid.step,
            span_direction_deg: None,
            min_span_mm: 0.0,
            max_span_mm: 0.0,
            anchor_overlap_mm: 0.0,
            anchored_coverage: 0.0,
            reach_mm: None,
            reach_xy_mm: None,
        };

        // Every 5 degrees first, then 0.5 and 0.1 degree steps around the best.
        let coarse: Vec<DirectionScore> = (0..36)
            .map(|k| self.score(5.0 * k as f64, Some(SCORE_LINES)))
            .collect();
        report.anchored_coverage = coarse.iter().map(|s| s.coverage).fold(0.0, f64::max);
        if coarse.iter().any(|s| s.touches_support) {
            report.kind = UnsupportedKind::Cantilever;
        }
        let Some(best) = coarse
            .into_iter()
            .filter(|s| s.coverage >= BRIDGE_COVERAGE)
            .min_by(|a, b| a.max_span.total_cmp(&b.max_span))
        else {
            // No bridge: how far it reaches over air decides whether it prints.
            if let Some((reach, at)) = self.reach_from(&[]) {
                report.reach_mm = Some(reach);
                report.reach_xy_mm = Some(at);
            }
            return (report, None);
        };
        let c = best.theta_deg;
        let best = self.best_direction((-9..=9).map(|k| c + 0.5 * k as f64), best);
        let c = best.theta_deg;
        let best = self.best_direction((-4..=4).map(|k| c + 0.1 * k as f64), best);

        let theta = best.theta_deg.rem_euclid(180.0);
        let full = self.score(theta, None);
        let ov = self.cfg.anchor_overlap_mm;
        let (sin, cos) = theta.to_radians().sin_cos();
        let strands: Vec<BridgeStrand> = full
            .gaps
            .iter()
            .filter(|g| g.anchor_start.min(g.anchor_end) >= ov - 1e-9)
            .map(|g| {
                let a = [g.start[0] - ov * cos, g.start[1] - ov * sin];
                let b = [g.end[0] + ov * cos, g.end[1] + ov * sin];
                // Alternate direction line by line so the nozzle zig-zags across the region.
                let (start, end) = if g.line % 2 == 0 { (a, b) } else { (b, a) };
                BridgeStrand {
                    start,
                    end,
                    span_mm: g.span,
                }
            })
            .collect();

        report.kind = UnsupportedKind::Bridge;
        report.span_direction_deg = Some(theta);
        report.anchored_coverage = full.coverage;
        report.max_span_mm = full.max_span;
        report.min_span_mm = if full.min_span.is_finite() {
            full.min_span
        } else {
            0.0
        };
        report.anchor_overlap_mm = if full.min_anchor.is_finite() {
            full.min_anchor
        } else {
            0.0
        };
        report.exceeds_span = full.max_span > self.cfg.max_bridge_span_mm + 1e-6;
        // The share of the region no anchored strand crosses hangs off the strands and the
        // supported material beside it, as a region that is no bridge does.
        if let Some((reach, at)) = self.reach_from(&self.bridged(&full)) {
            report.reach_mm = Some(reach);
            report.reach_xy_mm = Some(at);
        }
        report.printable = !report.exceeds_span && !strands.is_empty();
        let strand_area = self.cfg.strand_area_mm2();
        let capped_speed = if strand_area > 0.0 {
            self.cfg
                .speed_mm_s
                .min((max_flow_mm3_s / strand_area) * 0.99)
        } else {
            self.cfg.speed_mm_s
        };
        let path = report.printable.then(|| BridgePath {
            layer_index,
            z_mm: z[0],
            z_sample_mm: z[1],
            z_below_mm: z[2],
            direction_deg: theta,
            strands,
            anchor_overlap_mm: ov,
            line_width_mm: self.cfg.line_width_mm,
            flow_ratio: self.cfg.flow_ratio,
            speed_mm_s: capped_speed,
            fan_percent: self.cfg.fan_percent,
        });
        (report, path)
    }
}

/// Find every unsupported region of `plan`'s layers on the exact SDF, classify it, and lay
/// span-aligned bridge strands over the printable bridges.
pub fn detect_bridges(
    sdf: &SdfField,
    plan: &PrintPlan,
    cfg: &BridgeConfig,
) -> Result<BridgeAnalysis> {
    let max_flow = plan.machine.max_volumetric_flow_mm3_s;
    let found = per_region(
        sdf,
        plan,
        cfg,
        |_| true,
        |region, below, layer| {
            if cfg.min_region_width_mm > 0.0
                && !region_contains_disk(
                    region.pair,
                    region.grid,
                    &region.cells,
                    cfg.min_region_width_mm,
                )
            {
                return None;
            }
            Some(region.analyze(
                layer.index,
                [layer.z_gcode_mm, layer.z_sample_mm, below.z_sample_mm],
                max_flow,
            ))
        },
    )?;
    let mut analysis = BridgeAnalysis::default();
    for (report, path) in found {
        analysis.regions.push(report);
        analysis.paths.extend(path);
    }
    Ok(analysis)
}

/// The unsupported regions of `plan` that cannot print without supports
/// ([`BridgeRegionReport::needs_support`]), each with its reach and limit (mm), lowest first.
/// Only two kinds of layer can hold one, so only those are searched: one within a layer of an
/// overhang zone of the risk report (a ledge's free edge is a perimeter stepping out over air),
/// and one with bottom skin (air under a region wider than its walls, as under the roof of a
/// sealed cavity, which no perimeter sees). A region that reaches no farther than the limit
/// prints whatever it is (a bridge it could be spans at most twice that), so only the rest are
/// classified.
pub fn unsupported_regions(
    sdf: &SdfField,
    plan: &PrintPlan,
    cfg: &BridgeConfig,
    zones: &[OverhangZone],
) -> Result<Vec<(BridgeRegionReport, f64, f64)>> {
    let near = |layer: &LayerPlan| {
        let h = layer.layer_height_mm;
        zones
            .iter()
            .any(|z| layer.z_gcode_mm >= z.z_min_mm - h && layer.z_gcode_mm <= z.z_max_mm + h)
            || layer.paths.iter().any(|p| p.role == PathRole::BottomSkin)
    };
    let max_flow = plan.machine.max_volumetric_flow_mm3_s;
    per_region(sdf, plan, cfg, near, |region, below, layer| {
        let limit = cfg.arch_reach_limit(layer.z_sample_mm - below.z_sample_mm);
        if region.reach()? <= limit {
            return None;
        }
        let (report, _) = region.analyze(
            layer.index,
            [layer.z_gcode_mm, layer.z_sample_mm, below.z_sample_mm],
            max_flow,
        );
        let (reach, limit) = report.needs_support(cfg)?;
        Some((report, reach, limit))
    })
}

/// `each` over every unsupported region of at least `cfg.min_region_area_mm2` on the layers
/// `keep` accepts, with the layer below and the layer, in layer order.
fn per_region<T: Send>(
    sdf: &SdfField,
    plan: &PrintPlan,
    cfg: &BridgeConfig,
    keep: impl Fn(&LayerPlan) -> bool + Sync,
    each: impl Fn(Region<'_>, &LayerPlan, &LayerPlan) -> Option<T> + Sync,
) -> Result<Vec<T>> {
    cfg.validate()?;
    let placed = sdf.placed_on_bed(&plan.machine)?;
    let (blo, bhi) = placed.bed_bounds();
    let step = cfg.grid_step_mm;
    let grid = Grid {
        origin: [blo[0] - step, blo[1] - step],
        step,
        nx: ((bhi[0] - blo[0]) / step).ceil() as i32 + 2,
        ny: ((bhi[1] - blo[1]) / step).ceil() as i32 + 2,
    };
    let root = (grid.nx.max(grid.ny).max(1) as u32).next_power_of_two() as i32;

    let per_layer: Vec<Vec<T>> = plan
        .layers
        .par_windows(2)
        .filter(|w| keep(&w[1]))
        .map(|w| {
            let (below, layer) = (&w[0], &w[1]);
            let pair = LayerPair {
                cur: LayerProbe::new(&placed, layer.z_sample_mm),
                below: LayerProbe::new(&placed, below.z_sample_mm),
            };
            let mut cells = Vec::new();
            grid.unsupported_cells(&pair, 0, 0, root, &mut cells);
            connected_regions(cells)
                .into_iter()
                .filter_map(|cells| {
                    if cells.len() as f64 * step * step < cfg.min_region_area_mm2 {
                        return None;
                    }
                    let set: HashSet<(i32, i32)> = cells.iter().copied().collect();
                    let region = Region {
                        pair: &pair,
                        grid: &grid,
                        cells,
                        set,
                        cfg,
                    };
                    each(region, below, layer)
                })
                .collect()
        })
        .collect();
    Ok(per_layer.into_iter().flatten().collect())
}
