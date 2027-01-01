use super::params::{BeadParams, VariableBead, local_thickness};
use crate::contour::MedialGraph;
use crate::contour::{ContourLoop, SliceField2D, hypot2};
use crate::plan::{PathRole, PathSegment, ToolPath, WallTaper};
use std::collections::HashMap;

/// Outcome of re-laying one wall loop.
pub(super) enum LoopOutcome {
    Unchanged,
    Replaced(Vec<VariableBead>),
}

/// Resample a closed or open path into points no farther apart than `step`.
pub(super) fn resample_path(path: &ToolPath, step: f64) -> Vec<[f64; 2]> {
    let mut pts = Vec::new();
    for seg in &path.segments {
        let len = seg.length_mm();
        let n = ((len / step).ceil() as usize).max(1);
        match *seg {
            PathSegment::Line { start, end, .. } | PathSegment::Travel { start, end, .. } => {
                for k in 0..n {
                    let u = k as f64 / n as f64;
                    pts.push([
                        start[0] + u * (end[0] - start[0]),
                        start[1] + u * (end[1] - start[1]),
                    ]);
                }
            }
            PathSegment::Arc {
                start,
                end,
                center,
                radius_mm,
                ccw,
                ..
            } => {
                let a0 = (start[1] - center[1]).atan2(start[0] - center[0]);
                let a1 = (end[1] - center[1]).atan2(end[0] - center[0]);
                let sweep = crate::arc_fit::arc_sweep_angle(a0, a1, ccw);
                for k in 0..n {
                    let th = sweep * k as f64 / n as f64;
                    let a = if ccw { a0 + th } else { a0 - th };
                    pts.push([
                        center[0] + radius_mm * a.cos(),
                        center[1] + radius_mm * a.sin(),
                    ]);
                }
            }
        }
    }
    if !path.closed
        && let Some(last) = path.segments.last()
    {
        pts.push(last.end());
    }
    pts
}

/// How far the printed surface sits inside the sliced boundary, by boundary point.
///
/// Wall 0 is extracted after elephant-foot, hole and outer contour compensation and their
/// clamps. Lanes rebuilt from the raw boundary must start from that same surface, and the
/// material between two surfaces is thinner by both their insets.
pub(crate) struct Insets {
    /// The inset where no wall-0 contour ran, and everywhere when only elephant-foot
    /// compensation moves contours.
    base: f64,
    max: f64,
    cell: f64,
    /// Boundary points under the wall-0 contours, each with that contour's inset.
    feet: HashMap<Cell, Vec<(P, f64)>>,
}

impl Insets {
    /// Every surface is inset by `efc` alone.
    pub fn uniform(efc: f64) -> Self {
        Self {
            base: efc,
            max: efc,
            cell: 1.,
            feet: HashMap::new(),
        }
    }

    /// Read each wall-0 contour's inset off the contour itself: its depth below the raw
    /// boundary less the nominal `depth` of wall 0. This is the offset the planner actually
    /// applied, including clamps beside a thin ligament, so it is applied exactly once.
    pub fn measured<'a>(
        field: &SliceField2D,
        walls: impl Iterator<Item = &'a ContourLoop>,
        depth: f64,
        efc: f64,
        step: f64,
    ) -> Self {
        let mut out = Self {
            cell: 2. * step,
            ..Self::uniform(efc)
        };
        for lp in walls {
            for (i, &a) in lp.pts.iter().enumerate() {
                let b = lp.pts[(i + 1) % lp.pts.len()];
                let n = ((hypot2(a, b) / step).ceil() as usize).max(1);
                for k in 0..n {
                    let u = k as f64 / n as f64;
                    let p = [a[0] + u * (b[0] - a[0]), a[1] + u * (b[1] - a[1])];
                    let (d, g) = field.eval_grad(p);
                    if !d.is_finite() || d >= 0. {
                        continue;
                    }
                    let foot = [p[0] - d * g[0], p[1] - d * g[1]];
                    let inset = -d - depth;
                    out.max = out.max.max(inset);
                    out.feet
                        .entry(cell(foot, out.cell))
                        .or_default()
                        .push((foot, inset));
                }
            }
        }
        out
    }

    /// The inset of the surface over boundary point `foot`.
    fn at(&self, foot: P) -> f64 {
        if self.feet.is_empty() {
            return self.base;
        }
        let (x, y) = cell(foot, self.cell);
        (x - 1..=x + 1)
            .flat_map(|i| (y - 1..=y + 1).map(move |j| (i, j)))
            .filter_map(|key| self.feet.get(&key))
            .flatten()
            .map(|&(q, inset)| (hypot2(q, foot), inset))
            .filter(|&(d, _)| d <= self.cell)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(self.base, |(_, inset)| inset)
    }

    /// Mean inset of the two surfaces a ridge lies between: thickness is `2 (r - mean)`.
    fn between(&self, a: P, b: P) -> f64 {
        0.5 * (self.at(a) + self.at(b))
    }
}

/// Map each conventional offset to the lanes owned by the graph. Keep untouched arcs.
fn allocate_ring(
    field: &SliceField2D,
    path: &ToolPath,
    j: usize,
    solver: &Allocation,
) -> LoopOutcome {
    let bp = solver.bp;
    let pts = resample_path(path, bp.step_mm);
    if pts.len() < 3 {
        return LoopOutcome::Unchanged;
    }
    let reach = solver.reach();
    let measured = !solver.insets.feet.is_empty();
    // (laid point, width, keep, touched by Arachne)
    let lay = |p: [f64; 2]| -> ([f64; 2], f64, bool, bool) {
        if !solver.regions.contains_key(&cell(p, reach)) {
            return (p, bp.nominal_width(j), true, false);
        }
        let Some(s) = local_thickness(field, p, reach, bp.central_cos) else {
            return (p, bp.nominal_width(j), true, false);
        };
        // This side's inset. Wall 0 is its own surface: read it off the path, so a lane the
        // graph leaves at nominal depth lands back on the path it came from.
        let inset = if j == 0 && measured {
            hypot2(p, s.foot) - bp.nominal_depth(0)
        } else {
            solver.insets.at(s.foot)
        };
        let (ridge, r, mean) = if let Some(r) = s.effective_radius {
            (s.ridge, r, 0.5 * (inset + solver.insets.at(s.opposite)))
        } else if s.ridge_radius.is_some()
            && let Some(end) = solver.terminal(s.ridge, s.foot)
        {
            end
        } else {
            return (p, bp.nominal_width(j), true, false);
        };
        let r_eff = r - mean;
        if r_eff <= 1e-6 {
            return (p, 0.0, false, true);
        }
        let t = 2.0 * r_eff;
        let n = solver.count(ridge, t);
        if 2 * (j + 1) > n {
            return (p, 0.0, false, true);
        }
        let (depth, width) = solver.layout(ridge, t, n, j, s.normal, s.projection);
        if j == 0
            && (width - bp.outer_width_mm).abs() < 1e-9
            && (hypot2(p, s.foot) - inset - depth).abs() < 0.01
        {
            return (p, width, true, false);
        }
        let depth = inset + depth;
        let mut q = [
            s.foot[0] - depth * s.normal[0],
            s.foot[1] - depth * s.normal[1],
        ];
        // A wider bead can pass the original corner bisector. Intersect
        // both offset half-planes by moving along the first site's tangent.
        if !s.central && s.ridge_radius.is_some_and(|r| r < depth) {
            let (d, m) = field.eval_grad(q);
            let v = [-s.normal[1], s.normal[0]];
            let slope = m[0] * v[0] + m[1] * v[1];
            if d > -depth && slope.abs() > 1e-6 {
                let shift = -(depth + d) / slope;
                q = [q[0] + shift * v[0], q[1] + shift * v[1]];
            }
        }
        (q, width, true, true)
    };
    let laid: Vec<([f64; 2], f64, bool, bool)> = pts.iter().map(|&p| lay(p)).collect();
    if !laid.iter().any(|l| l.3) {
        return LoopOutcome::Unchanged;
    }
    // Exact transition between a kept vertex `k` and a dropped neighbour `d` on the nominal
    // contour: bisect for the last point where this wall's bead still exists.
    let transition = |k: usize, d: usize| -> ([f64; 2], f64) {
        let (pk, pd) = (pts[k], pts[d]);
        let (mut lo, mut hi) = (0.0f64, 1.0f64);
        let mut best = (laid[k].0, laid[k].1);
        for _ in 0..14 {
            let mid = 0.5 * (lo + hi);
            let q = [pk[0] + mid * (pd[0] - pk[0]), pk[1] + mid * (pd[1] - pk[1])];
            let l = lay(q);
            if l.2 {
                lo = mid;
                best = (l.0, l.1);
            } else {
                hi = mid;
            }
        }
        best
    };
    let all_kept = laid.iter().all(|l| l.2);
    let mut beads = Vec::new();
    if all_kept {
        beads.push(VariableBead {
            pts: laid.iter().map(|l| l.0).collect(),
            widths: laid.iter().map(|l| l.1).collect(),
            closed: true,
            wall_index: Some(j),
        });
    } else {
        // Rotate so the loop starts at a dropped vertex, then split into kept runs whose ends
        // sit exactly on the bead-count transitions.
        let n = laid.len();
        let start = laid.iter().position(|l| !l.2).unwrap_or(0);
        let mut run: Vec<([f64; 2], f64)> = Vec::new();
        for k in 0..=n {
            let idx = (start + k) % n;
            let l = &laid[idx];
            if l.2 && k < n {
                if run.is_empty() {
                    run.push(transition(idx, (idx + n - 1) % n));
                }
                run.push((l.0, l.1));
            } else if !run.is_empty() {
                let last = (idx + n - 1) % n;
                run.push(transition(last, idx));
                let taken = std::mem::take(&mut run);
                let len: f64 = taken.windows(2).map(|w| hypot2(w[0].0, w[1].0)).sum();
                if taken.len() >= 2 && len >= 0.5 * bp.min_width_mm {
                    beads.push(VariableBead {
                        pts: taken.iter().map(|t| t.0).collect(),
                        widths: taken.iter().map(|t| t.1).collect(),
                        closed: false,
                        wall_index: Some(j),
                    });
                }
            }
        }
    }
    LoopOutcome::Replaced(beads)
}

/// Convert a variable-width bead into line segments (segment width = mean of endpoint widths),
/// merging collinear runs of equal width.
fn bead_to_toolpath(
    role: PathRole,
    bead: &VariableBead,
    feed: f64,
    nominal: f64,
    tapers: &mut Vec<WallTaper>,
) -> Option<ToolPath> {
    let n = bead.pts.len();
    if n < 2 {
        return None;
    }
    let mut idx: Vec<usize> = (0..n).collect();
    if bead.closed {
        idx.push(0);
    }
    let mut segs: Vec<PathSegment> = Vec::with_capacity(idx.len());
    for w in idx.windows(2) {
        let (a, b) = (bead.pts[w[0]], bead.pts[w[1]]);
        if hypot2(a, b) < 1e-6 {
            continue;
        }
        let widths = [bead.widths[w[0]], bead.widths[w[1]]];
        if bead.wall_index == Some(0) && widths.iter().any(|v| (v - nominal).abs() > 1e-9) {
            tapers.push(WallTaper {
                start: a,
                end: b,
                widths,
                role,
            });
        }
        let width = 0.5 * (widths[0] + widths[1]);
        if let Some(PathSegment::Line {
            start,
            end,
            width_mm,
            ..
        }) = segs.last_mut()
            && (*width_mm - width).abs() < 1e-6
        {
            let d1 = [end[0] - start[0], end[1] - start[1]];
            let d2 = [b[0] - a[0], b[1] - a[1]];
            let cross = d1[0] * d2[1] - d1[1] * d2[0];
            let l1 = d1[0].hypot(d1[1]);
            let l2 = d2[0].hypot(d2[1]);
            if cross.abs() <= 1e-7 * l1 * l2 && d1[0] * d2[0] + d1[1] * d2[1] > 0.0 {
                *end = b;
                continue;
            }
        }
        let mut start = a;
        let ramp = if bead.wall_index == Some(0) {
            [width, width]
        } else {
            widths
        };
        for (end, width_mm) in super::graph::ramp(a, b, ramp) {
            segs.push(PathSegment::Line {
                start,
                end,
                width_mm,
                feed_mm_s: feed,
            });
            start = end;
        }
    }
    (!segs.is_empty()).then_some(ToolPath {
        role,
        closed: bead.closed,
        target_iso_level_mm: None,
        segments: segs,
    })
}

type P = [f64; 2];
type Cell = (i64, i64);
fn cell(p: P, size: f64) -> Cell {
    ((p[0] / size).floor() as i64, (p[1] / size).floor() as i64)
}

#[derive(Default)]
struct Region {
    ends: Vec<usize>,
    shared: Vec<(P, usize)>,
    splits: Vec<Split>,
}

#[derive(Clone, Copy)]
struct Split {
    p: P,
    normal: P,
    count: usize,
}

// A neck between two wider sections need not split both offsets into
// three paths. Keep the pair if the *whole* odd-count interval admits
// both nominal contours and printable inner lanes. A genuine taper down
// to a smaller count must keep its shared bead through the transition.
fn fits_pair(bp: &BeadParams, t: f64, n: usize) -> bool {
    let pitch = |w| crate::profile::bead_solid_spacing_mm(w, bp.height_mm);
    n >= 3
        && n % 2 == 1
        // The two offsets must remain distinct even at the contour fit limit.
        && t > 2. * (bp.nominal_depth(n / 2) + crate::plan::layer::WALL_TOL_MM)
        && t - bp.outer_width_mm - pitch(bp.outer_width_mm)
            >= (n - 1) as f64 * pitch(bp.min_width_mm)
}

fn pair_necks(bp: &BeadParams, graph: &MedialGraph, inset: &[f64], counts: &mut [usize]) {
    let mut seen = vec![false; counts.len()];
    for i in 0..counts.len() {
        let n = counts[i];
        if seen[i] || n < 3 || n.is_multiple_of(2) {
            continue;
        }
        let mut run = vec![i];
        seen[i] = true;
        let mut fits = true;
        let mut k = 0;
        while k < run.len() {
            let id = run[k];
            k += 1;
            fits &= fits_pair(bp, 2. * (graph.nodes[id].r - inset[id]), n);
            for &e in &graph.incident[id] {
                let [a, b] = graph.edges[e];
                let j = a ^ b ^ id;
                if counts[j] == n && !seen[j] {
                    seen[j] = true;
                    run.push(j);
                }
                fits &= counts[j] >= n;
            }
        }
        if fits {
            for id in run {
                counts[id] += 1;
            }
        }
    }
}

pub(crate) struct Allocation<'a> {
    bp: &'a BeadParams,
    graph: &'a MedialGraph,
    insets: Insets,
    /// Mean inset of the two surfaces at each graph node.
    inset: Vec<f64>,
    /// From each node's ridge point to the middle of the material left between its two
    /// surfaces: half their inset difference, toward the less inset one. Empty when every
    /// surface is inset alike.
    shift: Vec<P>,
    regions: HashMap<Cell, Region>,
}

impl<'a> Allocation<'a> {
    pub fn new(bp: &'a BeadParams, graph: &'a MedialGraph, insets: Insets) -> Self {
        let cap = bp.wall_depth_mm + insets.max;
        let inset: Vec<f64> = graph
            .nodes
            .iter()
            .map(|c| insets.between(c.foot, c.opposite))
            .collect();
        let shift = match insets.feet.is_empty() {
            true => Vec::new(),
            false => graph
                .nodes
                .iter()
                .map(|c| {
                    let l = hypot2(c.foot, c.opposite);
                    if l < 1e-9 {
                        return [0.; 2];
                    }
                    let half = 0.5 * (insets.at(c.foot) - insets.at(c.opposite)) / l;
                    [
                        half * (c.opposite[0] - c.foot[0]),
                        half * (c.opposite[1] - c.foot[1]),
                    ]
                })
                .collect(),
        };
        let mut regions = HashMap::<Cell, Region>::new();
        let cells = |p: P| {
            let (x, y) = cell(p, cap);
            (x - 1..=x + 1).flat_map(move |i| (y - 1..=y + 1).map(move |j| (i, j)))
        };
        let mut counts: Vec<_> = graph
            .nodes
            .iter()
            .zip(&inset)
            .map(|(a, inset)| bp.bead_count(2. * (a.r - inset)))
            .collect();
        pair_necks(bp, graph, &inset, &mut counts);
        // Two full wall stacks fit where the material left between the surfaces allows.
        let roomy = |r: f64, inset: f64| r >= bp.wall_depth_mm + inset;
        for (i, a) in graph.nodes.iter().enumerate() {
            if roomy(a.r, inset[i]) {
                continue;
            }
            for key in cells(a.p) {
                let entry = regions.entry(key).or_default();
                if counts[i] >= 3 && counts[i] % 2 == 1 {
                    entry.shared.push((a.p, counts[i]));
                }
                if graph.incident[i].len() == 1 {
                    entry.ends.push(i)
                }
            }
        }
        for &[i, j] in &graph.edges {
            if counts[i] == counts[j] {
                continue;
            }
            let (mut a, mut b) = ((graph.nodes[i], inset[i]), (graph.nodes[j], inset[j]));
            if a.0.r > b.0.r {
                std::mem::swap(&mut a, &mut b)
            }
            let ((a, ia), (b, ib)) = (a, b);
            let count = counts[i].min(counts[j]);
            if roomy(a.r, ia) {
                continue;
            }
            let (mut lo, mut hi) = (0., 1.);
            for _ in 0..18 {
                let t = 0.5 * (lo + hi);
                if bp.bead_count(2. * (a.r + t * (b.r - a.r) - (ia + t * (ib - ia)))) == count {
                    lo = t
                } else {
                    hi = t
                }
            }
            let p = [
                a.p[0] + lo * (b.p[0] - a.p[0]),
                a.p[1] + lo * (b.p[1] - a.p[1]),
            ];
            // Orient the two branches by the tangent towards increasing
            // thickness, independent of site enumeration and bed axes.
            let l = hypot2(a.p, b.p);
            let normal = [(a.p[1] - b.p[1]) / l, (b.p[0] - a.p[0]) / l];
            for key in cells(p) {
                regions
                    .entry(key)
                    .or_default()
                    .splits
                    .push(Split { p, normal, count })
            }
        }
        Self {
            bp,
            graph,
            insets,
            inset,
            shift,
            regions,
        }
    }

    /// How far from a boundary a lane can sit: the wall stack below the deepest surface.
    /// Also the size of a region cell.
    fn reach(&self) -> f64 {
        self.bp.wall_depth_mm + self.insets.max
    }

    fn count(&self, p: P, t: f64) -> usize {
        let n = self.bp.bead_count(t);
        // A contour probe can lie between graph samples. Only cut the
        // offset if a shared strand will actually be printed in its place.
        if fits_pair(self.bp, t, n)
            && !self.regions.get(&cell(p, self.reach())).is_some_and(|r| {
                r.shared
                    .iter()
                    .any(|&(q, m)| m == n && hypot2(p, q) <= 1.5 * self.bp.step_mm)
            })
        {
            return n + 1;
        }
        n
    }

    // A rib end inherits its terminal inscribed disk. This gives the
    // entire end cap one count, rather than probing past the corner.
    // Its centre, radius and the mean inset of its two surfaces.
    fn terminal(&self, ridge: P, foot: P) -> Option<(P, f64, f64)> {
        let region = self.regions.get(&cell(ridge, self.reach()))?;
        region
            .ends
            .iter()
            .map(|&id| (self.graph.nodes[id], self.inset[id]))
            .filter(|(c, _)| hypot2(c.p, foot) <= std::f64::consts::SQRT_2 * c.r + self.bp.step_mm)
            .min_by(|a, b| hypot2(a.0.p, ridge).total_cmp(&hypot2(b.0.p, ridge)))
            .map(|(c, inset)| (c.p, c.r, inset))
    }

    fn layout(&self, p: P, t: f64, n: usize, j: usize, normal: P, projection: f64) -> (f64, f64) {
        let bp = self.bp;
        let (depth, w) = bp.projected_layout(t, n, j, projection);
        if n == 3 || (n > 3 && j == 0) {
            return (depth, w);
        }
        // Grow a new lane from printable minimum over a wall pitch. Its
        // neighbour owns the complementary area throughout the transition.
        let len = bp.outer_width_mm;
        let Some(region) = self.regions.get(&cell(p, self.reach())) else {
            return (depth, w);
        };
        let Some((d, s)) = region
            .splits
            .iter()
            .filter(|s| s.count + 1 == n)
            .map(|s| (hypot2(s.p, p), s))
            .filter(|(d, _)| *d < len)
            .min_by(|a, b| a.0.total_cmp(&b.0))
        else {
            return (depth, w);
        };
        let u = d / len;
        let weight = 1. - u * u * (3. - 2. * u);
        use crate::profile::{bead_solid_spacing_mm, bead_width_from_area};
        let h = bp.height_mm;
        let pitch = |x| bead_solid_spacing_mm(x, h);
        let delta =
            (pitch(w) - pitch(bp.min_width_mm)).min(pitch(bp.max_width_mm) - pitch(w)) * weight;
        let delta = if n.is_multiple_of(2) {
            if j != n / 2 - 1 {
                return (depth, w);
            }
            if normal[0] * s.normal[0] + normal[1] * s.normal[1] > 0. {
                delta
            } else {
                -delta
            }
        } else if j == n / 2 {
            -delta
        } else {
            delta / (n - 3) as f64
        };
        let shift = if n.is_multiple_of(2) {
            0.5 * delta
        } else {
            (j as f64 - 0.5) * delta
        };
        (
            depth + shift,
            bead_width_from_area(h, h * (pitch(w) + delta)),
        )
    }

    pub fn ring(
        &self,
        field: &SliceField2D,
        path: ToolPath,
        index: usize,
        tapers: &mut Vec<WallTaper>,
    ) -> Vec<ToolPath> {
        if self.regions.is_empty() {
            return vec![path];
        }
        match allocate_ring(field, &path, index, self) {
            LoopOutcome::Unchanged => vec![path],
            LoopOutcome::Replaced(beads) => beads
                .iter()
                .filter_map(|b| {
                    bead_to_toolpath(
                        path.role,
                        b,
                        path.segments[0].feed_mm_s(),
                        self.bp.outer_width_mm,
                        tapers,
                    )
                })
                .collect(),
        }
    }

    pub fn centerlines(&self, nozzle: f64) -> crate::thin_wall::ThinWallLayerResult {
        let bp = self.bp;
        let mut result = crate::thin_wall::warnings(self.graph, nozzle);
        result.centerline_paths = self.graph.walk_strands(
            0.5 * bp.min_width_mm,
            true,
            &self.inset,
            &self.shift,
            |p, r| {
                let t = 2. * r;
                if t < bp.min_width_mm || t >= 2. * bp.wall_depth_mm {
                    return None;
                }
                let n = self.count(p, t);
                (n % 2 == 1).then(|| self.layout(p, t, n, n / 2, [0., 0.], 1.).1)
            },
        );
        result
    }
}
