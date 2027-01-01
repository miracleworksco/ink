//! Regular 2D perforation grids (rectangular and 60°-staggered hexagonal arrays), found and
//! certified to [`EQ_SP_POS`] so dense vent grilles collapse into crisp grid callouts and single
//! grouped hole-table entries instead of dozens of overlapping tags and ordinate dimensions.

use super::{EQ_SP_POS, same_size};
use crate::geom::*;
use crate::text::number;

/// Minimum holes and minimum rows/columns along each axis for a 2D perforation grid.
/// Keeps small mounting patterns (e.g. 2×4 or 4×6 = 22 holes) individual while collapsing dense
/// 5×5+ rectangular and hexagonal vent grilles cleanly.
const MIN_GRID_HOLES: usize = 25;
const MIN_GRID_SPAN: usize = 5;

/// Lattice topology of a certified 2D perforation grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridKind {
    /// Axis-aligned rectangular lattice (`cols × rows`, pitch `pitch_x × pitch_y`).
    Rect,
    /// 60°-staggered hexagonal lattice (horizontal rows or vertical columns, pitch `pitch_x`).
    Hex,
}

/// A regular 2D perforation grid of like holes certified to [`EQ_SP_POS`] mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoleGrid {
    pub kind: GridKind,
    /// Bounding-box centre of the grid's hole centres, in view millimetres.
    pub centre: P,
    /// Bounding box `(lo, hi)` of the grid's hole centres, in view millimetres.
    pub bounds: (P, P),
    /// Hole-to-hole pitch along the primary axis, rounded to the places its callout prints.
    pub pitch_x: f64,
    /// Nominal pitch along the secondary axis (`== pitch_x` for square and hex grids).
    pub pitch_y: f64,
    /// Exact `(cols, rows)` when a rectangular grid is 100% populated; `None` for hex or clipped grids.
    pub dims: Option<(usize, usize)>,
    /// Unoccupied lattice sites inside the bounds (excluding a hex row's natural stagger).
    pub omitted: usize,
    /// Shift of even rows from odd ones, counted from the bottom (or columns from the left).
    pub stagger: Option<P>,
}

impl HoleGrid {
    /// Pitch text as printed (e.g. `7 PITCH` or `7 × 9 PITCH`).
    pub fn pitch_text(&self) -> String {
        if self.kind == GridKind::Hex || same_size(self.pitch_x, self.pitch_y) {
            format!("{} PITCH", number(self.pitch_x, 4))
        } else {
            format!("{} \u{d7} {} PITCH", number(self.pitch_x, 4), number(self.pitch_y, 4))
        }
    }

    /// Second callout line appended to `Hole::callout()` (e.g. `6×6 GRID × 7 PITCH` or
    /// `HEX GRID × 8.5 PITCH`).
    pub fn callout_line(&self) -> String {
        match (self.kind, self.dims) {
            (GridKind::Rect, Some((cols, rows))) => format!("{cols}\u{d7}{rows} GRID \u{d7} {}", self.pitch_text()),
            (GridKind::Rect, None) => format!("RECT GRID \u{d7} {}", self.pitch_text()),
            (GridKind::Hex, _) => format!("HEX GRID \u{d7} {}", self.pitch_text()),
        }
    }

    /// Keep the pitch on its own line and identify the inset rows from the view datum.
    pub(super) fn notes(&self) -> impl Iterator<Item = String> {
        let stagger = self.stagger.map(|[x, y]| {
            let (rows, axis, shift) = if x != 0.0 { ("ROWS", "X", x) } else { ("COLS", "Y", y) };
            let inset = if shift > 0.0 { "EVEN" } else { "ODD" };
            format!("{inset} {rows} +{} {axis}", number(shift.abs(), 5))
        });
        let omissions = (self.omitted > 0).then(|| format!("{} OMITTED AS SHOWN", self.omitted));
        stagger.into_iter().chain(omissions)
    }

    /// Single-line specification printed in the ASME hole table `SIZE` column, explicitly noting
    /// `(CTR)` so the tabulated `(X, Y)` coordinate unambiguously locates the pattern centre.
    pub fn table_size(&self, hole_spec: &str, count: usize) -> String {
        if let Some((cols, rows)) = self.dims {
            return format!("{cols}×{rows} GRID {hole_spec} × {} (CTR)", self.pitch_text());
        }
        let mut size = format!("{count}× {hole_spec} ({}", self.callout_line());
        for note in self.notes() {
            size.push_str(", ");
            size.push_str(&note);
        }
        format!("{size}, CTR)")
    }
}

/// Unique sorted coordinates clustered within `tol`.
fn unique_coords(vals: &[f64], tol: f64) -> Vec<f64> {
    let mut s = vals.to_vec();
    s.sort_by(f64::total_cmp);
    let mut out: Vec<f64> = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let mut j = i + 1;
        while j < s.len() && s[j] - s[i] <= tol {
            j += 1;
        }
        out.push(s[i..j].iter().sum::<f64>() / (j - i) as f64);
        i = j;
    }
    out
}

/// Bounding box and centre of `pts`.
fn bounds_of(pts: &[P]) -> ((P, P), P) {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for &p in pts {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    ((lo, hi), lerp(lo, hi, 0.5))
}

/// Whether all four corners of `bounds` have at least one hole within `reach` mm.
/// Distinguishes rectangular-bounded grilles (`hex-box`, rect arrays) from circular `hex-disc`s.
fn corners_populated(pts: &[P], (lo, hi): (P, P), reach: f64) -> bool {
    let corners = [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]];
    corners.iter().all(|&c| pts.iter().any(|&p| dist(p, c) <= reach))
}

/// Smallest gap between neighbouring distinct coordinates.
fn min_gap(v: &[f64]) -> f64 {
    v.windows(2).map(|w| w[1] - w[0]).filter(|&d| d > 2.0 * EQ_SP_POS).fold(f64::INFINITY, f64::min)
}

/// Least-squares sums for `coord = origin + pitch * step`: `(Σ dk·dv, Σ dk², mean step, mean
/// coord)`, so the pitch is their ratio and fits from two directions can be pooled.
fn line_fit(steps: &[f64], coords: &[f64]) -> (f64, f64, f64, f64) {
    let n = steps.len() as f64;
    let (km, vm) = (steps.iter().sum::<f64>() / n, coords.iter().sum::<f64>() / n);
    let (skv, skk) = steps.iter().zip(coords).fold((0.0, 0.0), |(skv, skk), (k, v)| (skv + (k - km) * (v - vm), skk + (k - km) * (k - km)));
    (skv, skk, km, vm)
}

/// `v` to `places` decimal places.
fn rounded(v: f64, places: i32) -> f64 {
    let q = 10f64.powi(places);
    (v * q).round() / q
}

/// The pitch a grid's callout prints is the one checked: the fewest places (0.01 mm at least)
/// at which every hole lies within [`EQ_SP_POS`] of the lattice it states, as for a bolt circle.
const PITCH_PLACES: std::ops::RangeInclusive<i32> = 2..=4;

/// Certify `pts` as an axis-aligned rectangular perforation grid.
fn fit_rect_grid(pts: &[P], dia: f64) -> Option<HoleGrid> {
    if pts.len() < MIN_GRID_HOLES {
        return None;
    }
    let xs = unique_coords(&pts.iter().map(|p| p[0]).collect::<Vec<_>>(), 2.0 * EQ_SP_POS);
    let ys = unique_coords(&pts.iter().map(|p| p[1]).collect::<Vec<_>>(), 2.0 * EQ_SP_POS);
    if xs.len() < MIN_GRID_SPAN || ys.len() < MIN_GRID_SPAN {
        return None;
    }
    let (ex, ey) = (min_gap(&xs), min_gap(&ys));
    if !ex.is_finite() || !ey.is_finite() || ex <= dia || ey <= dia || ex > 4.0 * ey || ey > 4.0 * ex {
        return None;
    }
    let cells: Vec<(i64, i64)> = pts.iter().map(|p| (((p[0] - xs[0]) / ex).round() as i64, ((p[1] - ys[0]) / ey).round() as i64)).collect();
    let fit = |k: usize| {
        let steps: Vec<f64> = cells.iter().map(|c| [c.0, c.1][k] as f64).collect();
        line_fit(&steps, &pts.iter().map(|p| p[k]).collect::<Vec<_>>())
    };
    let ((sxv, sxx, kx, mx), (syv, syy, ky, my)) = (fit(0), fit(1));
    let (px, py) = PITCH_PLACES.map(|places| (rounded(sxv / sxx, places), rounded(syv / syy, places))).find(|&(px, py)| {
        let (x0, y0) = (mx - px * kx, my - py * ky);
        pts.iter().zip(&cells).all(|(&p, &(ix, iy))| dist(p, [x0 + ix as f64 * px, y0 + iy as f64 * py]) <= EQ_SP_POS)
    })?;
    let mut cells = cells;
    cells.sort_unstable();
    if cells.windows(2).any(|w| w[0] == w[1]) {
        return None;
    }
    let (min_ix, max_ix) = cells.iter().fold((i64::MAX, i64::MIN), |(a, b), &(x, _)| (a.min(x), b.max(x)));
    let (min_iy, max_iy) = cells.iter().fold((i64::MAX, i64::MIN), |(a, b), &(_, y)| (a.min(y), b.max(y)));
    let cols = (max_ix - min_ix + 1) as usize;
    let rows = (max_iy - min_iy + 1) as usize;
    if cols < MIN_GRID_SPAN || rows < MIN_GRID_SPAN || pts.len() * 100 < 85 * cols * rows {
        return None;
    }
    let (bounds, centre) = bounds_of(pts);
    if !corners_populated(pts, bounds, 1.15 * px.hypot(py)) {
        return None;
    }
    let dims = (pts.len() == cols * rows).then_some((cols, rows));
    Some(HoleGrid { kind: GridKind::Rect, centre, bounds, pitch_x: px, pitch_y: py, dims, omitted: cols * rows - pts.len(), stagger: None })
}

/// Certify `pts` as a 60°-staggered hexagonal perforation grid along `axis` (`0` = horizontal
/// rows with `dy = p * sqrt(3)/2`, `1` = vertical columns with `dx = p * sqrt(3)/2`).
fn fit_hex_axis(pts: &[P], dia: f64, axis: usize) -> Option<HoleGrid> {
    if pts.len() < MIN_GRID_HOLES {
        return None;
    }
    let (u, v) = (axis, 1 - axis);
    let vs = unique_coords(&pts.iter().map(|p| p[v]).collect::<Vec<_>>(), 2.0 * EQ_SP_POS);
    if vs.len() < MIN_GRID_SPAN {
        return None;
    }
    let dv_est = min_gap(&vs);
    let sqrt3_2 = 0.5 * 3.0_f64.sqrt();
    if !dv_est.is_finite() || dv_est <= 0.5 * dia {
        return None;
    }
    let p_from_v = dv_est / sqrt3_2;

    // Measure direct in-row pitch `du` from consecutive holes on the same row.
    let mut row_du = f64::INFINITY;
    for &vc in &vs {
        let mut us: Vec<f64> = pts.iter().filter(|p| (p[v] - vc).abs() <= 2.0 * EQ_SP_POS).map(|p| p[u]).collect();
        us.sort_by(f64::total_cmp);
        row_du = row_du.min(min_gap(&us));
    }
    if !row_du.is_finite() || (row_du - p_from_v).abs() > 0.02 * p_from_v || row_du <= dia {
        return None;
    }

    let (bounds, centre) = bounds_of(pts);
    let us: Vec<f64> = pts.iter().map(|p| p[u]).collect();
    let rows_j: Vec<i64> = pts.iter().map(|p| ((p[v] - vs[0]) / dv_est).round() as i64).collect();
    let js: Vec<f64> = rows_j.iter().map(|&j| j as f64).collect();
    let (sjv, sjj, jm, vm) = line_fit(&js, &pts.iter().map(|p| p[v]).collect::<Vec<_>>());
    for parity in [0_i64, 1] {
        // Odd rows of this parity sit half a pitch along.
        let half = |j: i64| if (j + parity).rem_euclid(2) == 1 { 0.5 } else { 0.0 };
        let u_min = pts.iter().zip(&rows_j).map(|(p, &j)| p[u] - half(j) * row_du).fold(f64::INFINITY, f64::min);
        let steps: Vec<f64> = us.iter().zip(&rows_j).map(|(&pu, &j)| ((pu - half(j) * row_du - u_min) / row_du).round() + half(j)).collect();
        let (skv, skk, km, um) = line_fit(&steps, &us);
        // Rows are `pitch * sqrt(3)/2` apart: one pitch fitted along and across the rows at once.
        let s = (skv + sqrt3_2 * sjv) / (skk + sqrt3_2 * sqrt3_2 * sjj);
        let Some(pitch) = PITCH_PLACES.map(|places| rounded(s, places)).find(|&pitch| {
            let (u0, v0) = (um - pitch * km, vm - pitch * sqrt3_2 * jm);
            pts.iter().zip(steps.iter().zip(&js)).all(|(p, (k, j))| (p[u] - u0 - pitch * k).hypot(p[v] - v0 - pitch * sqrt3_2 * j) <= EQ_SP_POS)
        }) else {
            continue;
        };
        let mut cells: Vec<(i64, i64)> = steps.iter().zip(&rows_j).map(|(k, &j)| ((2.0 * k).round() as i64, j)).collect();
        cells.sort_unstable();
        if cells.windows(2).any(|w| w[0] == w[1]) {
            continue;
        }
        let (min_j, max_j) = cells.iter().fold((i64::MAX, i64::MIN), |(a, b), &(_, j)| (a.min(j), b.max(j)));
        let rows = (max_j - min_j + 1) as usize;
        // Sorted lattice indices are in half-pitches. Rows sharing the leftmost
        // site's parity start there, the others one half-step in. A missing end
        // hole must not change the stagger or shrink that row's nominal capacity.
        let (first, j) = cells[0];
        let span = (cells.last()?.0 - first + 1) as usize;
        let max_row_cols = span.div_ceil(2);
        let even_inset = (j - min_j) % 2 == 0;
        let full_rows = if even_inset { rows.div_ceil(2) } else { rows / 2 };
        let cap = full_rows * max_row_cols + (rows - full_rows) * (span / 2);
        if rows < MIN_GRID_SPAN || max_row_cols < MIN_GRID_SPAN || cap == 0 || pts.len() * 100 < 80 * cap {
            continue;
        }
        if !corners_populated(pts, bounds, 1.25 * pitch) {
            continue;
        }
        let mut shift = [0.0; 2];
        shift[u] = if even_inset { 0.5 * pitch } else { -0.5 * pitch };
        return Some(HoleGrid { kind: GridKind::Hex, centre, bounds, pitch_x: pitch, pitch_y: pitch, dims: None, omitted: cap - pts.len(), stagger: Some(shift) });
    }
    None
}

fn fit_grid(pts: &[P], dia: f64) -> Option<HoleGrid> {
    fit_rect_grid(pts, dia).or_else(|| fit_hex_axis(pts, dia, 0)).or_else(|| fit_hex_axis(pts, dia, 1))
}

/// Partition `indices` into connected components where two points connect when within
/// `factor * nn[i]` and `factor * nn[j]` of each other.
fn connected_clusters(at: &[P], indices: &[usize], factor: f64) -> Vec<Vec<usize>> {
    let n = indices.len();
    if n == 0 {
        return Vec::new();
    }
    let mut nn = vec![f64::INFINITY; n];
    for i in 0..n {
        let pi = at[indices[i]];
        for j in i + 1..n {
            let d = dist(pi, at[indices[j]]);
            if d > 1e-6 {
                nn[i] = nn[i].min(d);
                nn[j] = nn[j].min(d);
            }
        }
    }
    let mut visited = vec![false; n];
    let mut clusters = Vec::new();
    let mut stack = Vec::new();
    for start in 0..n {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        stack.push(start);
        let mut comp = Vec::new();
        while let Some(u) = stack.pop() {
            comp.push(indices[u]);
            let pu = at[indices[u]];
            let ru = factor * nn[u];
            for v in 0..n {
                if !visited[v] && dist(pu, at[indices[v]]) <= ru.min(factor * nn[v]) {
                    visited[v] = true;
                    stack.push(v);
                }
            }
        }
        clusters.push(comp);
    }
    clusters
}

/// Partition like holes at `at` into maximal spatially separate certified 2D perforation grids
/// (`Rect` or `Hex`) plus any leftover individual hole indices.
pub(super) fn partition_grids(at: &[P], dia: f64) -> (Vec<(Vec<usize>, HoleGrid)>, Vec<usize>) {
    if at.len() < MIN_GRID_HOLES {
        return (Vec::new(), (0..at.len()).collect());
    }
    let mut grids: Vec<(Vec<usize>, HoleGrid)> = Vec::new();
    let mut remaining: Vec<usize> = (0..at.len()).collect();

    // First pass at 1.55× nearest-neighbour isolates square & hex grilles cleanly even when
    // nearby mounting holes sit 2× pitch away; second pass at 2.15× catches 2:1 aspect rect grids.
    for factor in [1.55_f64, 2.15] {
        if remaining.len() < MIN_GRID_HOLES {
            break;
        }
        let mut next_rem = Vec::new();
        for mut comp in connected_clusters(at, &remaining, factor) {
            if comp.len() >= MIN_GRID_HOLES {
                let pts: Vec<P> = comp.iter().map(|&idx| at[idx]).collect();
                if let Some(grid) = fit_grid(&pts, dia) {
                    comp.sort_unstable();
                    grids.push((comp, grid));
                    continue;
                }
            }
            next_rem.extend(comp);
        }
        remaining = next_rem;
    }

    // Deterministic reading order: left-to-right, bottom-to-top by grid centre.
    grids.sort_by(|a, b| {
        let ax = (a.1.centre[0] * 100.0).round() as i64;
        let bx = (b.1.centre[0] * 100.0).round() as i64;
        let ay = (a.1.centre[1] * 100.0).round() as i64;
        let by = (b.1.centre[1] * 100.0).round() as i64;
        ax.cmp(&bx).then_with(|| ay.cmp(&by))
    });
    remaining.sort_unstable();
    (grids, remaining)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_box(cx: f64, cy: f64, hx: f64, hy: f64, p: f64, hr: f64) -> Vec<P> {
        let dy = p * 0.8660254;
        let n = ((2.0 * (hx - hr)) / p).floor() as i64;
        let rows = ((2.0 * (hy - hr)) / dy).floor() as i64;
        let mut out = Vec::new();
        for j in 0..=rows {
            let m = n - (j % 2);
            for i in 0..=m {
                out.push([cx + p * (i as f64 - 0.5 * m as f64), cy + dy * (j as f64 - 0.5 * rows as f64)]);
            }
        }
        out
    }

    #[test]
    fn detects_6x6_rect_grid_and_formats_clean_callout() {
        let mut pts = Vec::new();
        for i in 0..6 {
            for j in 0..6 {
                pts.push([10.0 + 7.0 * i as f64, 20.0 + 7.0 * j as f64]);
            }
        }
        let (grids, rem) = partition_grids(&pts, 4.5);
        assert!(rem.is_empty());
        assert_eq!(grids.len(), 1);
        let (members, g) = &grids[0];
        assert_eq!(members.len(), 36);
        assert_eq!(g.kind, GridKind::Rect);
        assert_eq!(g.dims, Some((6, 6)));
        assert!((g.pitch_x - 7.0).abs() < 1e-9 && (g.pitch_y - 7.0).abs() < 1e-9);
        assert!((g.centre[0] - 27.5).abs() < 1e-9 && (g.centre[1] - 37.5).abs() < 1e-9);
        assert_eq!(g.callout_line(), "6\u{d7}6 GRID \u{d7} 7 PITCH");
        assert_eq!(g.table_size("\u{d8}4.5 THRU", 36), "6\u{d7}6 GRID \u{d8}4.5 THRU \u{d7} 7 PITCH (CTR)");
    }

    #[test]
    fn an_inch_pitch_grid_prints_the_pitch_that_places_every_hole() {
        // 3/16" = 4.7625 mm: "4.76 PITCH" puts the far holes 0.0175 mm out; three places
        // (4.762 or 4.763, either half a micron a pitch out) place every one within 0.002.
        let p = 4.7625;
        let rect: Vec<P> = (0..8).flat_map(|i| (0..6).map(move |j| [3.0 + p * i as f64, -2.0 + p * j as f64])).collect();
        let hex = hex_box(0.0, 0.0, 30.0, 25.0, p, 1.2);
        for (pts, kind) in [(rect, "8\u{d7}6 GRID"), (hex, "HEX GRID")] {
            let (grids, rem) = partition_grids(&pts, 2.5);
            assert!(rem.is_empty(), "{grids:?}");
            let g = grids[0].1;
            assert!((g.pitch_x - p).abs() <= 5.001e-4 && number(g.pitch_x, 4).len() == 5, "{g:?}");
            assert_eq!(g.callout_line(), format!("{kind} \u{d7} {} PITCH", number(g.pitch_x, 4)));
        }
    }

    #[test]
    fn detects_three_separate_hex_grilles_in_horizontal_and_vertical_orientations() {
        // A cover flat: vertical 57-hole hex grilles either side of a horizontal 105-hole one, and
        // four corner holes of the same size.
        let mut pts = Vec::new();
        for p in hex_box(0.0, 52.0, 42.0, 22.0, 8.5, 2.2) {
            pts.push([-160.0 + (p[1] - 52.0), p[0]]); // vertical hex on left
        }
        pts.extend(hex_box(-16.0, 4.0, 44.0, 42.0, 8.5, 2.2)); // horizontal hex in centre
        for p in hex_box(0.0, 52.0, 42.0, 22.0, 8.5, 2.2) {
            pts.push([160.0 + (p[1] - 52.0), p[0]]); // vertical hex on right
        }
        // Plus 4 distant individual holes of the same diameter.
        pts.extend([[-190.0, -80.0], [190.0, -80.0], [-190.0, 80.0], [190.0, 80.0]]);

        let (grids, rem) = partition_grids(&pts, 4.4);
        assert_eq!(rem.len(), 4, "4 distant individual holes preserved");
        assert_eq!(grids.len(), 3, "3 distinct hex grilles separated: {grids:?}");
        let counts: Vec<usize> = grids.iter().map(|(m, _)| m.len()).collect();
        assert_eq!(counts, [57, 105, 57]);
        for (_, g) in &grids {
            assert_eq!(g.kind, GridKind::Hex);
            assert!((g.pitch_x - 8.5).abs() < 1e-9);
            assert_eq!(g.callout_line(), "HEX GRID \u{d7} 8.5 PITCH");
        }
    }

    #[test]
    fn stagger_comes_from_lattice_parity_even_when_end_sites_are_missing() {
        // Seven rows starting with a short, inset row. Omit an end and an interior site.
        let mut pts = Vec::new();
        for j in 0..7 {
            let inset = j % 2 == 0;
            for i in 0..if inset { 5 } else { 6 } {
                if (i, j) != (0, 1) && (i, j) != (2, 2) {
                    pts.push([8.0 * i as f64 + if inset { 4.0 } else { 0.0 }, j as f64 * 4.0 * 3.0_f64.sqrt()]);
                }
            }
        }
        let g = fit_grid(&pts, 3.0).unwrap();
        assert_eq!(g.notes().collect::<Vec<_>>(), ["ODD ROWS +4 X", "2 OMITTED AS SHOWN"]);
        assert_eq!(g.table_size("Ø3 THRU", pts.len()), "36× Ø3 THRU (HEX GRID × 8 PITCH, ODD ROWS +4 X, 2 OMITTED AS SHOWN, CTR)");
        for p in &mut pts {
            p.swap(0, 1);
        }
        assert_eq!(fit_grid(&pts, 3.0).unwrap().notes().collect::<Vec<_>>(), ["ODD COLS +4 Y", "2 OMITTED AS SHOWN"]);
    }

    #[test]
    fn leaves_small_4_row_grille_and_circular_hex_disc_untouched() {
        // 4-row hex grille (22 holes, like oshcut-enclosure chassis-flat) stays individual.
        let small = hex_box(0.0, 0.0, 20.0, 14.0, 7.0, 2.0);
        assert_eq!(small.len(), 22);
        let (grids, rem) = partition_grids(&small, 4.0);
        assert!(grids.is_empty());
        assert_eq!(rem.len(), 22);

        // Circular hex-disc (corners empty) is not misclassified as a rectangular hex box.
        let disc: Vec<P> = hex_box(0.0, 0.0, 25.0, 25.0, 6.0, 2.0).into_iter().filter(|&p| dist(p, [0.0, 0.0]) <= 23.0).collect();
        assert!(disc.len() >= 45);
        let (grids, rem) = partition_grids(&disc, 4.0);
        assert!(grids.is_empty(), "hex-disc must not collapse as rectangular hex box: {grids:?}");
        assert_eq!(rem.len(), disc.len());
    }
}
