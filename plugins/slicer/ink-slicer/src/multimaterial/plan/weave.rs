//! Solid, backed multi-spool relief. Intersect touching paint fields with
//! the same rows. Only the outside of the union gets an end inset. Changing
//! paint need not end the physical stroke when both sides use the same PLA.

use super::MultiMaterialConfig;
use super::color::Plane;
use crate::multimaterial::MultiMaterialPart;
use crate::plan::{PathRole, PathSegment, ToolPath};
use crate::profile::bead_width_from_area;
use crate::sdf::SdfField;
use crate::{Result, SlicerError};
use rayon::prelude::*;

struct Span {
    region: usize,
    row: i32,
    across: f64,
    left: f64,
    right: f64,
}

// Use the same intersection, inset and footprint tests for both directions.
// Raster coordinates are (distance along a stroke, distance across strokes).
fn xy(along_y: bool, u: f64, v: f64) -> [f64; 2] {
    if along_y { [v, u] } else { [u, v] }
}

struct Raster<'a> {
    field: &'a SdfField,
    region: usize,
    z: f64,
    along_y: bool,
}

impl Raster<'_> {
    fn point(&self, u: f64, v: f64) -> [f64; 3] {
        let [x, y] = xy(self.along_y, u, v);
        [x, y, self.z]
    }

    // A small painted column may occupy only three of the 250 rows.
    // Reject whole bands only with a positive interval lower bound.
    fn rows(
        &self,
        first: i32,
        stop: i32,
        y: &impl Fn(i32) -> f64,
        a: f64,
        b: f64,
        spans: &mut Vec<Span>,
    ) {
        if first >= stop {
            return;
        }
        if stop - first <= 4 {
            for row in first..stop {
                self.intersect(row, y(row), a, b, spans);
            }
            return;
        }
        if self
            .field
            .eval_interval_box(self.point(a, y(first)), self.point(b, y(stop - 1)))
            .lo
            > 0.
        {
            return;
        }
        let mid = first + (stop - first) / 2;
        self.rows(first, mid, y, a, b, spans);
        self.rows(mid, stop, y, a, b, spans);
    }

    // Bisect on a common grid down to the precision of serialized XY. Interval
    // rejection skips air and accepts whole interiors, including annular runs.
    fn intersect(&self, row: i32, y: f64, a: f64, b: f64, spans: &mut Vec<Span>) {
        let region = self.region;
        let d = self
            .field
            .eval_interval_box(self.point(a, y), self.point(b, y));
        if d.lo > 0. {
            return;
        }
        let m = (a + b) * 0.5;
        if d.hi > 0. {
            if b - a > 0.0001 {
                self.intersect(row, y, a, m, spans);
                self.intersect(row, y, m, b, spans);
                return;
            }
            if self.field.eval(self.point(m, y)) > 0. {
                return;
            }
        }
        if let Some(prev) = spans.last_mut()
            && prev.row == row
            && prev.region == region
            && prev.right == a
        {
            prev.right = b;
        } else {
            spans.push(Span {
                region,
                row,
                across: y,
                left: a,
                right: b,
            });
        }
    }
}

pub(super) type Rows = Vec<[Vec<ToolPath>; 5]>;

#[derive(Clone, Copy)]
struct Grid {
    origin: f64,
    pitch: f64,
    first: i32,
    stop: i32,
}

// A global raster can give two copies of one swatch different numbers of
// beads. Fit a whole number of equal-area rows to an isolated solid stack.
// Keep the shared raster for neighbors, non-box shapes and woven screens.
fn fit_isolated(
    grids: &mut [Grid],
    fields: &[(usize, SdfField)],
    cfg: &MultiMaterialConfig,
    v: usize,
) {
    if !cfg.weave_isolated || cfg.optical_stacks.is_empty() {
        return;
    }
    // Resolve the span more finely than a serialized XY tick.
    const TICK: f64 = 0.0001;
    let bounds: Vec<_> = fields
        .par_iter()
        .map(|(_, f)| f.refined_bed_bounds(TICK / 10.))
        .collect();
    for (k, (region, f)) in fields.iter().enumerate() {
        let Some(stack) = cfg.optical_stacks.get(region) else {
            continue;
        };
        let grid = &mut grids[*region];
        let (lo, hi) = bounds[k];
        if stack.iter().any(Option::is_none)
            // Keep nearby paint on one lattice when the gap is sub-nozzle.
            || bounds.iter().enumerate().any(|(j, (a, b))| {
                j != k && (0..2).all(|d| lo[d] - b[d] < grid.pitch && a[d] - hi[d] < grid.pitch)
            })
            || (0..3).any(|d| hi[d] - lo[d] <= 2. * TICK)
            || !(f.eval_interval_box(lo.map(|x| x + TICK), hi.map(|x| x - TICK))
                .hi
                <= 0.)
        {
            continue;
        }
        let ticks = |x: f64| (x / TICK).round() as i64;
        // Round the span once. Rounding each edge independently could
        // change the row count at a half-pitch tie after translation.
        let width = ticks(hi[v] - lo[v]);
        let nominal = ticks(grid.pitch);
        let count = (width + nominal / 2) / nominal;
        // Preserve single-bead features and toolpaths already aligned to
        // the precision of the assembly box used to place the shared grid.
        let offset = lo[v] - grid.origin;
        let phase = offset - (offset / grid.pitch).round() * grid.pitch;
        if count < 2 || (width % nominal == 0 && phase.abs() <= crate::sdf::BOUNDS_TOLERANCE_MM) {
            continue;
        }
        *grid = Grid {
            origin: (lo[v] + hi[v] - width as f64 * TICK) * 0.5,
            pitch: width as f64 * TICK / count as f64,
            first: 0,
            stop: count as i32,
        };
    }
}

pub(super) fn plan(
    part: &MultiMaterialPart,
    cfg: &MultiMaterialConfig,
    groups: &[(usize, &[(usize, u8)])],
    planes: &[Plane],
) -> Result<Vec<Option<Rows>>> {
    // Precompute one exact period per selected region, shared by the
    // raster and perimeter. Neighboring layers shift to avoid vertical stacks.
    let screens: Vec<_> = groups
        .iter()
        .enumerate()
        .map(|(i, (_, r))| cfg.balanced_regions.contains(&i).then(|| balanced(r)))
        .collect();
    let machine = &cfg.slice.machine;
    let pitch = machine.nozzle_diameter_mm;
    let fields = groups
        .iter()
        .enumerate()
        .filter(|(i, (_, r))| r.len() > 1 || cfg.optical_stacks.contains_key(i))
        .map(|(i, &(j, _))| Ok((i, part.zones[j].field.placed_on_bed(machine)?)))
        .collect::<Result<Vec<_>>>()?;
    let Some((_, first)) = fields.first() else {
        return Err(SlicerError::InvalidGeometry(
            "weave needs mixtures or programmed optical regions".into(),
        ));
    };
    let (lo, hi) = first.bed_bounds();
    let along_y = cfg.optical_raster_y;
    let u = usize::from(along_y);
    let v = 1 - u;
    let cy = (lo[v] + hi[v]) * 0.5;
    let n = ((hi[v] - cy) / pitch).ceil() as i32;
    let mut grids = vec![
        Grid {
            origin: cy,
            pitch,
            first: -n,
            stop: n
        };
        groups.len()
    ];
    fit_isolated(&mut grids, &fields, cfg, v);
    let layers: Vec<_> = planes
        .par_iter()
        .map(|&(z, _, _)| {
            let mut spans = Vec::new();
            for (i, f) in &fields {
                let grid = grids[*i];
                let y = |row: i32| grid.origin + (f64::from(row) + 0.5) * grid.pitch;
                Raster {
                    field: f,
                    region: *i,
                    z,
                    along_y,
                }
                .rows(grid.first, grid.stop, &y, lo[u], hi[u], &mut spans);
            }
            spans.sort_unstable_by(|a, b| {
                a.across
                    .total_cmp(&b.across)
                    .then(a.left.total_cmp(&b.left))
            });
            spans
        })
        .collect();

    // Test the material boundary before insetting free edges. When the
    // terrace next door ends, a newly exposed end needs a half-bead inset
    // even though the footprint of this column has stayed constant.
    if !cfg.optical_stacks.is_empty() {
        let mut first = vec![None; groups.len()];
        for spans in &layers {
            let mut footprints = vec![Vec::new(); groups.len()];
            for s in spans {
                if cfg.optical_stacks.contains_key(&s.region) {
                    footprints[s.region].push((s.row, s.left, s.right));
                }
            }
            for (prev, now) in first.iter_mut().zip(footprints) {
                if now.is_empty() {
                    continue;
                }
                if prev.as_ref().is_some_and(|p| *p != now) {
                    return Err(SlicerError::InvalidConfig(
                        "optical stack: changing footprint would expose lower layers".into(),
                    ));
                }
                prev.get_or_insert(now);
            }
        }
    }

    // Leave isolated swatches on their original volume schedules. Once a
    // region touches another, keep its rows even when the neighbor ends.
    let mut out: Vec<Option<Rows>> = vec![None; groups.len()];
    if cfg.weave_isolated {
        for &(i, _) in &fields {
            out[i] = Some(vec![Default::default(); planes.len()]);
        }
    }
    for layer in &layers {
        for pair in layer.windows(2) {
            if touches(&pair[0], &pair[1]) {
                for s in pair {
                    out[s.region].get_or_insert_with(|| vec![Default::default(); planes.len()]);
                }
            }
        }
    }
    if out.iter().all(Option::is_none) {
        return Err(SlicerError::InvalidGeometry(
            "no adjoining mixed rows to weave".into(),
        ));
    }
    let feed = cfg
        .quality
        .top_surface_speed_mm_s
        .unwrap_or(cfg.slice.derive()?.outer_wall_speed_mm_s);
    for (li, spans) in layers.iter().enumerate() {
        let h = planes[li].2;
        let disks = rims(
            spans, along_y, pitch, h, feed, li, groups, &screens, &mut out,
        );
        for (j, s) in spans.iter().enumerate() {
            let Some(paths) = &mut out[s.region] else {
                continue;
            };
            if li == 0 {
                return Err(SlicerError::InvalidGeometry(
                    "weave requires raised paint above a backing".into(),
                ));
            }
            let mut a = s.left;
            let mut b = s.right;
            let width = bead_width_from_area(h, grids[s.region].pitch * h);
            if let Some(d) = &disks[s.region] {
                let dx = d.fill_half_length(s.across, pitch);
                a = a.max(d.x - dx);
                b = b.min(d.x + dx);
            } else {
                if j == 0 || !touches(&spans[j - 1], s) {
                    a += width * 0.5;
                }
                if j + 1 == spans.len() || !touches(s, &spans[j + 1]) {
                    b -= width * 0.5;
                }
            }
            if b - a < pitch * 0.25 {
                if cfg.optical_stacks.contains_key(&s.region) {
                    return Err(SlicerError::InvalidGeometry(
                        "optical stack row too short to deposit".into(),
                    ));
                }
                continue;
            }
            // A common ordered screen gives neighboring recipes nested
            // rows. Advance through depth so each column sees all ingredients.
            let k = select(s.row, li, groups[s.region].1, &screens[s.region]);
            if s.row.rem_euclid(2) == 1 {
                std::mem::swap(&mut a, &mut b);
            }
            paths[li][k].push(ToolPath {
                role: PathRole::TopSkin,
                closed: false,
                target_iso_level_mm: None,
                segments: vec![PathSegment::Line {
                    start: xy(along_y, a, s.across),
                    end: xy(along_y, b, s.across),
                    width_mm: width,
                    feed_mm_s: feed,
                }],
            });
        }
    }
    Ok(out)
}

// On a disk, row ends alone scallop the silhouette at every terrace.
// Recognize a circular exterior from the chords, check it against *all*
// occupied rows and reserve one continuous track around the raster.
struct Disk {
    x: f64,
    y: f64,
    radius: f64,
}

impl Disk {
    // Integrate the circular chord across the entire row. At a tangent
    // a midpoint chord can be zero even with half a row still to fill.
    fn fill_half_length(&self, y: f64, pitch: f64) -> f64 {
        let r = self.radius - pitch;
        let integral = |offset: f64| {
            let t = (offset / r).clamp(-1., 1.);
            0.5 * r * r * (t.asin() + t * (1. - t * t).sqrt())
        };
        let dy = y - self.y;
        (integral(dy + 0.5 * pitch) - integral(dy - 0.5 * pitch)) / pitch
    }

    fn fit(chords: &[(f64, f64, f64)], pitch: f64) -> Option<Self> {
        let &(y0, l0, r0) = chords.first()?;
        let &(y1, l1, r1) = chords.last()?;
        if y1 - y0 < 4. * pitch {
            return None;
        }
        let x = (l0 + r0) / 2.;
        let y = (y0 + y1 + ((r1 - l1).powi(2) - (r0 - l0).powi(2)) / (4. * (y1 - y0))) / 2.;
        let radius = (x - l0).hypot(y - y0);
        let disk = Self { x, y, radius };
        let mut prev = y0 - pitch;
        for &(v, l, r) in chords {
            if (v - prev - pitch).abs() > 1e-6
                || l >= x
                || r <= x
                || [l, r]
                    .iter()
                    .any(|&u| ((u - x).hypot(v - y) - radius).abs() > 0.001)
            {
                return None;
            }
            prev = v;
        }
        if y - radius < y0 - pitch || y + radius > y1 + pitch {
            return None;
        }
        Some(disk)
    }
}

fn rims(
    spans: &[Span],
    along_y: bool,
    pitch: f64,
    h: f64,
    feed: f64,
    li: usize,
    groups: &[(usize, &[(usize, u8)])],
    screens: &[Option<Vec<usize>>],
    out: &mut [Option<Rows>],
) -> Vec<Option<Disk>> {
    let mut chords = vec![Vec::new(); groups.len()];
    let mut runs = Vec::new();
    for run in spans.chunk_by(touches) {
        let a = &run[0];
        let b = run.last().unwrap();
        if a.region == b.region && out[a.region].is_some() {
            chords[a.region].push((a.across, a.left, b.right));
        }
        runs.push(run);
    }
    chords
        .into_iter()
        .enumerate()
        .map(|(i, c)| {
            let disk = Disk::fit(&c, pitch)?;
            let width = bead_width_from_area(h, pitch * h);
            let r = disk.radius - width / 2.;
            let sectors = 20;
            // At a small crown the perimeter would degenerate into
            // one-bead color changes. Keep the longer straight rows
            // unless each sector can fit at least two nozzle widths.
            if std::f64::consts::TAU * r < 2. * pitch * sectors as f64 {
                return None;
            }
            // Keep the loop in its own paint. A thin annulus can vanish
            // before its inner neighbor. In that case keep ordinary rows.
            for run in &runs {
                let a = &run[0];
                let b = run.last().unwrap();
                if !run.iter().any(|s| s.region == i) {
                    continue;
                }
                if a.region != i || b.region != i {
                    return None;
                }
                if run.len() > 1
                    && [a.right, b.left]
                        .iter()
                        .any(|x| (x - disk.x).hypot(a.across - disk.y) > disk.radius - pitch)
                {
                    return None;
                }
            }
            let paths = &mut out[i].as_mut().unwrap()[li];
            let steps = (std::f64::consts::TAU * r / (sectors as f64 * pitch)).ceil() as usize;
            // Golden-angle rotation keeps sector joins from stacking.
            let rotation = li as f64 * (3. - 5_f64.sqrt()) / 2.;
            let point = |j: usize| {
                let angle =
                    std::f64::consts::TAU * (j as f64 / (steps * sectors) as f64 + rotation);
                xy(along_y, disk.x + r * angle.cos(), disk.y + r * angle.sin())
            };
            for sector in 0..sectors {
                let k = select(sector as i32, li, groups[i].1, &screens[i]);
                let segments = (sector * steps..(sector + 1) * steps)
                    .map(|j| PathSegment::Line {
                        start: point(j),
                        end: point(j + 1),
                        width_mm: width,
                        feed_mm_s: feed,
                    })
                    .collect();
                paths[k].push(ToolPath {
                    role: PathRole::TopSkin,
                    closed: false,
                    target_iso_level_mm: None,
                    segments,
                });
            }
            Some(disk)
        })
        .collect()
}
fn touches(a: &Span, b: &Span) -> bool {
    a.across == b.across && a.right == b.left
}
fn spool(row: i32, li: usize, recipe: &[(usize, u8)]) -> usize {
    // Both strides are coprime to 20. Every 20 rows (or layers)
    // cover all 5% ranks. Diffuse residual percentages over five repeats.
    let rank = (row * 7 + li as i32 * 9).rem_euclid(20);
    let residual = (row.div_euclid(20) + li as i32 / 20).rem_euclid(5);
    let mut bucket = rank * 5 + residual;
    recipe
        .iter()
        .position(|&(_, pct)| {
            bucket -= i32::from(pct);
            bucket < 0
        })
        .expect("validated CMYKW percentages sum to 100")
}

#[test]
fn all_ranks_across_rows_and_layers() {
    for recipe in [
        vec![(0, 5), (1, 5), (2, 10), (3, 15), (4, 65)],
        vec![(1, 2), (2, 3), (3, 1), (4, 94)],
    ] {
        for axis in 0..2 {
            let mut counts = vec![0; recipe.len()];
            for i in 0..100 {
                let index = if axis == 0 {
                    spool(i - 50, 7, &recipe)
                } else {
                    spool(-7, i as usize, &recipe)
                };
                counts[index] += 1;
            }
            assert_eq!(counts, recipe.iter().map(|&(_, p)| p).collect::<Vec<_>>());
        }
    }
}

// Smooth weighted round robin. Reduce the period so a 20-row exposure
// reproduces every multiple of 5%, including multi-spool mixtures.
fn balanced(recipe: &[(usize, u8)]) -> Vec<usize> {
    let period = (1..=100)
        .find(|n| recipe.iter().all(|&(_, p)| n * i32::from(p) % 100 == 0))
        .unwrap();
    let mut debt = [0i32; 5];
    (0..period)
        .map(|_| {
            let mut best = 0;
            for (i, &(_, p)) in recipe.iter().enumerate() {
                debt[i] += i32::from(p);
                if debt[i] > debt[best] {
                    best = i;
                }
            }
            debt[best] -= 100;
            best
        })
        .collect()
}

fn select(row: i32, li: usize, recipe: &[(usize, u8)], screen: &Option<Vec<usize>>) -> usize {
    match screen {
        Some(pattern) => pattern[(row + 9 * li as i32).rem_euclid(pattern.len() as i32) as usize],
        None => spool(row, li, recipe),
    }
}

#[test]
fn balanced_windows_preserve_dose_and_alternate_half_mix() {
    for recipe in [
        vec![(0, 50), (1, 50)],
        vec![(0, 5), (1, 5), (2, 10), (3, 5), (4, 75)],
        vec![(0, 3), (2, 97)],
    ] {
        let screen = Some(balanced(&recipe));
        let n = screen.as_ref().unwrap().len();
        for i in -20..20 {
            let row: Vec<_> = (0..n)
                .map(|j| select(i + j as i32, 3, &recipe, &screen))
                .collect();
            for (k, &(_, p)) in recipe.iter().enumerate() {
                assert_eq!(
                    row.iter().filter(|&&v| v == k).count() * 100,
                    usize::from(p) * n
                );
            }
            if n == 2 {
                assert_ne!(row[0], row[1]);
            }
        }
    }
}

/// Reassign the existing, verified-pitch paths rather than changing Z,
/// bead width or tool offsets. A single flat footprint is essential here:
/// a receding edge would expose stripes from the buried planes.
pub(super) fn stack(
    rows: &mut Rows,
    stack: &[Option<usize>],
    count: usize,
    along_y: bool,
) -> Result<()> {
    let cross = usize::from(!along_y);
    let bad = |msg: &str| SlicerError::InvalidConfig(format!("optical stack: {msg}"));
    if count > 5
        || !matches!(stack.last(), Some(Some(_)))
        || stack.iter().flatten().any(|&i| i >= count)
    {
        return Err(bad("expected a solid top and valid component indices"));
    }
    let mut started = false;
    let mut passes = stack.iter();
    for plane in rows {
        if plane.iter().all(Vec::is_empty) {
            if started && passes.len() > 0 {
                return Err(bad("gap between active planes"));
            }
            continue;
        }
        started = true;
        for path in plane.iter().flatten() {
            let [PathSegment::Line { start, end, .. }] = path.segments.as_slice() else {
                return Err(bad("requires straight raster rows"));
            };
            if start[cross] != end[cross] {
                return Err(bad("requires straight rows on the requested axis"));
            }
        }
        if let Some(component) = *passes
            .next()
            .ok_or_else(|| bad("more planes than assignments"))?
        {
            let mut paths: Vec<_> = plane.iter_mut().flat_map(std::mem::take).collect();
            paths.sort_by(|a, b| {
                a.segments[0].start()[cross].total_cmp(&b.segments[0].start()[cross])
            });
            plane[component] = paths;
        }
    }
    if passes.len() != 0 {
        return Err(bad("more assignments than planes"));
    }
    Ok(())
}
