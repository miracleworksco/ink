//! A section: the model cut by a plane square to a view, seen from the plane on. The cut face
//! is where rays start inside material; it is hatched by rays run in the plane itself, each
//! hatch line ending exactly where it leaves the material, and its area is measured the same way.
//!
//! Anchoring the hatch so no line runs through a corner follows SolidCraft's
//! `section_reach::hatch_origin` (MIT OR Apache-2.0; README.md).

use crate::edges::{NONE, Scan};
use crate::geom::*;
use crate::model::Model;
use crate::trace::{Camera, Tracer};
use crate::view::View;
use rayon::prelude::*;
use std::collections::BTreeSet;

pub struct Section {
    /// The model's axis the cutting plane is square to, and where along it the plane is.
    pub axis: usize,
    pub at: f64,
    pub view: View,
    /// Hatch strokes in the view's millimetres, with their part.
    pub hatch: Vec<(P, P, u16)>,
    /// The cut face's area of each part, mm^2.
    pub area: Vec<f64>,
}

/// A camera whose rays run in a section's plane along `e` (a unit direction of the section's
/// picture): its picture's x is across them in the plane, its y the section's depth.
fn in_plane(cam: &Camera, e: P) -> Camera {
    let world = |p: P| -> [f64; 3] { std::array::from_fn(|k| p[0] * cam.u[k] + p[1] * cam.v[k]) };
    Camera { u: world(perp(e)), v: cam.d, d: world(e) }
}

/// The stretches of material along lines in the cutting plane: lines along `e`, `offsets` across
/// it, each stretch as its two ends in the section's picture and its part.
fn stretches(model: &Model, cam: &Camera, t0: f64, e: P, offsets: &[f64], tile: f64, parts: &[u16]) -> Vec<(P, P, u16)> {
    let Some((lo, hi)) = offsets.iter().fold(None, |b: Option<(f64, f64)>, &c| Some(b.map_or((c, c), |(l, h)| (l.min(c), h.max(c))))) else { return Vec::new() };
    let ext = model.extent();
    let across = in_plane(cam, e);
    let tracer = Tracer::of(model, across, ([lo - tile, t0 - 1e-6 * ext], [hi + tile, t0 + 1e-6 * ext]), tile, None, false, Some(parts));
    offsets
        .par_iter()
        .flat_map_iter(|&c| {
            let hits = tracer.cast([c, t0]);
            let at = |tau: f64| add(mul(perp(e), c), mul(e, tau));
            parts.iter().flat_map(|&k| hits.material(k).into_iter().map(move |(a, b)| (a, b, k))).map(|(a, b, k)| (at(a), at(b), k)).collect::<Vec<_>>()
        })
        .collect()
}

/// A stretch of the cut between two flat faces square to one of the picture's axes: a wall's
/// thickness, or the gap between two.
#[derive(Clone, Copy, Debug)]
pub struct Flat {
    /// The way it is measured: 0 the picture's x, 1 its y; and its ends.
    pub axis: usize,
    pub lo: f64,
    pub hi: f64,
    /// Material, else a gap in it.
    pub solid: bool,
    /// Where across the measure its faces are, on average, and how long they run.
    pub mid: f64,
    pub long: f64,
}

/// The flat walls and gaps of a part's cut face at depth `t0`, the picture running from `lo` to
/// `hi`. A face is flat, and square to the cut, where cuts a little either side of it meet it at
/// the same places: a bore's or a turned part's does not, and its size is a diameter.
pub fn flats(model: &Model, cam: &Camera, t0: f64, (lo, hi): (P, P)) -> Vec<Flat> {
    flats_for(model, cam, t0, (lo, hi), &Default::default())
}

pub(crate) fn flats_for(model: &Model, cam: &Camera, t0: f64, (lo, hi): (P, P), precision: &crate::drawing::Precision) -> Vec<Flat> {
    const ROWS: usize = 1024;
    let ext = model.extent();
    let tol = 1e-5 * ext;
    let deep = |p: [f64; 3]| cam.project(p).1;
    let (near, far) = (deep(model.lo).min(deep(model.hi)), deep(model.lo).max(deep(model.hi)));
    let aside = (0.01 * ext).min(0.2 * (t0 - near).min(far - t0));
    if aside <= 1e-4 * ext {
        return Vec::new();
    }
    let mut found: Vec<Flat> = Vec::new();
    for axis in 0..2 {
        let (e, across) = if axis == 0 { ([1.0, 0.0], 1) } else { ([0.0, 1.0], 0) };
        let step = (hi[across] - lo[across]) / ROWS as f64;
        let rows: Vec<f64> = (0..ROWS).map(|i| lo[across] + (i as f64 + 0.5) * step).collect();
        // Offsets are along `perp(e)`: +y for lines along x, -x for lines along y.
        let offsets: Vec<f64> = rows.iter().map(|r| r * perp(e)[across]).collect();
        // Each cut's stretches of material and the gaps between them, by row.
        let cut = |t: f64| {
            let mut by_row: Vec<Vec<(f64, f64)>> = vec![Vec::new(); ROWS];
            for (a, b, _) in stretches(model, cam, t, e, &offsets, ext / 256.0, &[0]) {
                let row = (((a[across] - lo[across]) / step - 0.5).round() as usize).min(ROWS - 1);
                by_row[row].push((a[axis], b[axis]));
            }
            by_row
                .into_iter()
                .map(|mut runs| {
                    runs.sort_by(|a, b| a.0.total_cmp(&b.0));
                    runs.dedup_by(|b, a| {
                        b.0 - a.1 <= tol && {
                            a.1 = a.1.max(b.1);
                            true
                        }
                    });
                    let gaps: Vec<_> = runs.windows(2).map(|w| (w[0].1, w[1].0, false)).collect();
                    runs.into_iter().map(|(a, b)| (a, b, true)).chain(gaps).collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        let [here, before, after] = [t0, t0 - aside, t0 + aside].map(cut);
        let alike = |a: &(f64, f64, bool), b: &(f64, f64, bool)| {
            // A corner row can pass the flatness test before the wall starts.
            // For a candidate fit require repeated crossings at the same faces.
            let tol = if precision.near(false, a.1 - a.0) || precision.near(false, b.1 - b.0) { precision.tol } else { tol };
            a.2 == b.2 && (a.0 - b.0).abs() <= tol && (a.1 - b.1).abs() <= tol
        };
        let first = found.len();
        for (row, runs) in here.iter().enumerate() {
            for run in runs.iter().filter(|r| r.1 - r.0 > 10.0 * tol && before[row].iter().any(|o| alike(r, o)) && after[row].iter().any(|o| alike(r, o))) {
                match found[first..].iter_mut().find(|f| alike(&(f.lo, f.hi, f.solid), run)) {
                    // `mid` holds the sum of the rows until all are in.
                    Some(f) => (f.mid, f.long) = (f.mid + rows[row] * step, f.long + step),
                    None => found.push(Flat { axis, lo: run.0, hi: run.1, solid: run.2, mid: rows[row] * step, long: step }),
                }
            }
        }
        // Faces a couple of rows long are a corner's, not a wall's.
        let mut i = 0;
        found.retain(|f| {
            i += 1;
            i <= first || f.long >= (3.0 * step).max(0.2 * (f.hi - f.lo))
        });
        found[first..].iter_mut().for_each(|f| f.mid /= f.long);
    }
    found
}

/// Keep the usual alternating hatch unless a neighbour already uses it. The section scan
/// shows which parts meet on paper (including across gaps too fine for the view to resolve).
fn hatch_patterns(model: &Model, scan: &Scan, area: &[f64]) -> Vec<Option<usize>> {
    let mut patterns = vec![None; model.parts.len()];
    let mut hatched = 0;
    for (k, part) in model.parts.iter().enumerate() {
        if area[k] > 0.0 && part.hatch_in_section(model.is_assembly()) {
            patterns[k] = Some(hatched % 6);
            hatched += 1;
        }
    }
    if hatched <= 6 {
        return patterns;
    }

    // Read the existing rays across and down. Only the later part needs to check each pair.
    let mut earlier = vec![BTreeSet::new(); patterns.len()];
    let mut pair = |a: u16, b: u16| {
        if a != b && a != NONE && b != NONE {
            earlier[a.max(b) as usize].insert(a.min(b) as usize);
        }
    };
    for row in scan.seen.chunks_exact(scan.nx) {
        for w in row.windows(2) {
            pair(w[0], w[1]);
        }
    }
    for (&a, &b) in scan.seen.iter().zip(&scan.seen[scan.nx..]) {
        pair(a, b);
    }
    for (k, neighbours) in earlier.iter().enumerate() {
        if let Some(preferred) = patterns[k] {
            // Try reversing the lean at the same pitch before changing the pitch.
            patterns[k] = [preferred, preferred ^ 1].into_iter().chain(0..).find(|p| neighbours.iter().all(|&i| patterns[i] != Some(*p)));
        }
    }
    patterns
}

impl Section {
    /// The model cut at `at` along `axis`, seen through `cam` (which looks along that axis), with
    /// rays `h` apart and hatch lines `spacing` apart (model mm).
    pub fn new(model: &Model, cam: Camera, axis: usize, at: f64, h: f64, spacing: f64) -> Section {
        Self::draw(model, None, cam, axis, at, h, spacing)
    }

    pub(crate) fn draw(actual: &Model, display: Option<&crate::thread_display::Display>, cam: Camera, axis: usize, at: f64, h: f64, spacing: f64) -> Section {
        let display = display.filter(|d| d.can_section(axis, at));
        let model = display.map_or(actual, |d| &d.crests);
        // Depth along the camera at the plane.
        let t0 = at * cam.d[axis];
        let clock = std::time::Instant::now();
        let mut view = View::new(model, cam, Some(t0), false, h, None, false);
        if let Some(d) = display {
            d.add_roots(&mut view, false);
        }
        let viewed = clock.elapsed();
        let parts: Vec<u16> = (0..model.parts.len() as u16).collect();
        let ext = model.extent();
        let (lo, hi) = (view.lo, view.hi);
        // Area: chords of the cut face along the picture's x, sixteen thousand of them.
        let n = 16384;
        let dv = (hi[1] - lo[1]) / n as f64;
        let rows: Vec<f64> = (0..n).map(|i| lo[1] + (i as f64 + 0.5) * dv).collect();
        // Lines along +x are offset across by -y (perp of x is +y; offsets are along perp).
        // Tiles a 256th of the model: a plate's chords, all in one tile a 64th wide, ran through
        // slabs that each held several holes.
        let chords = stretches(actual, &cam, t0, [1.0, 0.0], &rows, ext / 256.0, &parts);
        let mut area = vec![0.0; model.parts.len()];
        for (a, b, k) in &chords {
            area[*k as usize] += dist(*a, *b) * dv;
        }
        let measured = clock.elapsed();
        let corners: Vec<P> = view.curves.iter().filter_map(|c| c.prim.ends()).flat_map(|(a, b)| [a, b]).collect();
        let mut hatch = Vec::new();
        for (&k, pattern) in parts.iter().zip(hatch_patterns(model, &view.scan, &area)) {
            let Some(pattern) = pattern else { continue };
            let lean = if pattern.is_multiple_of(2) { 45f64 } else { 135f64 }.to_radians();
            // Only widen beyond the usual three pitches if all six patterns border this part.
            let gap = match pattern / 2 {
                0 => spacing,
                1 => spacing * 1.5,
                2 => spacing * 0.7,
                n => spacing * 0.5 * (n + 1) as f64,
            };
            let e = [lean.cos(), lean.sin()];
            let nrm = perp(e);
            let phase = hatch_phase(nrm, &corners, gap);
            let reach = [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]].iter().map(|p| dot(*p, nrm)).fold((f64::INFINITY, f64::NEG_INFINITY), |b, c| (b.0.min(c), b.1.max(c)));
            let first = ((reach.0 - phase) / gap).floor() as i64;
            let last = ((reach.1 - phase) / gap).ceil() as i64;
            let offsets: Vec<f64> = (first..=last).map(|i| phase + i as f64 * gap).collect();
            let strokes = stretches(model, &cam, t0, e, &offsets, gap.max(ext / 256.0), &[k]);
            // A bearing's balls and rollers are cut but not hatched (ISO 128-50, ASME Y14.3), unless
            // the model says to hatch the part: a stroke is theirs where its middle's material is.
            let part = &model.parts[k as usize];
            let rolling = |(a, b, _): &(P, P, u16)| {
                let w = cam.point(mul(add(*a, *b), 0.5), t0);
                ink_core::eval::provenance(&part.tape, &model.ctx, w).iter().any(|t| part.rolling.contains(t))
            };
            hatch.extend(strokes.into_iter().filter(|s| part.rolling.is_empty() || part.hatch_override.is_some() || !rolling(s)));
        }
        if std::env::var_os("INK_DRAW_TIMING").is_some() {
            eprintln!("section: view {viewed:.2?}, area {:.2?}, hatch {:.2?}", measured - viewed, clock.elapsed() - measured);
        }
        Section { axis, at, view, hatch, area }
    }
}

/// Where hatch lines square to `nrm`, `gap` apart, are anchored so none runs through a corner:
/// the middle of the widest gap between the corners' heights across the lines, modulo the gap.
pub fn hatch_phase(nrm: P, corners: &[P], gap: f64) -> f64 {
    let mut heights: Vec<f64> = corners.iter().map(|p| dot(*p, nrm).rem_euclid(gap)).filter(|h| h.is_finite()).collect();
    heights.sort_by(f64::total_cmp);
    heights.dedup_by(|a, b| (*a - *b).abs() < 1e-9 * gap);
    let Some(&first) = heights.first() else { return 0.0 };
    let next = heights.iter().copied().skip(1).chain(std::iter::once(first + gap));
    heights.iter().copied().zip(next).max_by(|(a, b), (c, d)| (b - a).total_cmp(&(d - c))).map_or(0.0, |(a, b)| (0.5 * (a + b)).rem_euclid(gap))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_from_a_bare_face_into_a_flush_seam_ask_the_kernel_little() {
        // Blocks joined face to face at x = 0 and cut there: two alike (seam all along each
        // chord), and a smaller one beside the first (the chord runs along its bare face into the
        // seam), across the chords and along them. Where face became seam each chord was halved
        // to, the kernel asked at each step: 57 zeros judged a chord where the smaller block is
        // across the chords, against 2 for the blocks alike (`Tracer::seam_edge`).
        use crate::trace::JUDGED;
        for (other, area) in [("20 20 20", 400.0), ("20 10 20", 200.0), ("20 20 10", 200.0)] {
            let src = format!("(import \"std\") (body blocks (shape (min (move (box 20 20 20) -10 0 0) (move (box {other}) 10 0 0))))");
            let model = Model::of(&src);
            let n = 512;
            let rows: Vec<f64> = (0..n).map(|i| -10.0 + (i as f64 + 0.5) * 20.0 / n as f64).collect();
            // On one thread, which counts what it judges.
            let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
            let (chords, judged) = pool.install(|| {
                let before = JUDGED.with(|n| n.get());
                let chords = stretches(&model, &Camera::RIGHT, 0.0, [1.0, 0.0], &rows, model.extent() / 256.0, &[0]);
                (chords, JUDGED.with(|n| n.get()) - before)
            });
            let cut: f64 = chords.iter().map(|(a, b, _)| dist(*a, *b) * 20.0 / n as f64).sum();
            assert!((cut - area).abs() < 1e-6, "{other}: {cut}");
            assert!(judged <= 3 * n, "{other}: {judged} zeros judged for {n} chords");
        }
    }

    #[test]
    fn a_bar_touching_six_tiles_has_a_distinct_hatch_from_each() {
        // All six usual patterns border the last part, along both axes of the cut.
        let model = Model::of(
            "(import \"std\")
             (body tile (shape (box 16 16 16)))
             (body bar (shape (box 16 48 16)))
             (assembly root
               (instance a tile (at (move 0 -32 0)))
               (instance b tile (at (move 0 0 16)))
               (instance c tile (at (move 0 32 0)))
               (instance d tile (at (move 0 -16 -16)))
               (instance e tile (at (move 0 0 -16)))
               (instance f tile (at (move 0 16 -16)))
               (instance g bar))",
        );
        let cut = Section::new(&model, Camera::RIGHT, 0, 0.0, 0.3, 3.0);
        // Measure the step perpendicular to the strokes. Its direction gives the lean, its length the pitch.
        let step = |part| {
            let mut strokes = cut.hatch.iter().filter(|s| s.2 == part);
            let &(a, b, _) = strokes.next().unwrap();
            let &(c, _, _) = strokes.next().unwrap();
            let normal = perp(unit(sub(b, a)));
            mul(normal, dot(normal, sub(c, a)))
        };
        for k in 0..6 {
            assert!(dist(step(k), step(6)) > 1e-6, "tile {k} and bar both step by {:?}", step(k));
        }
    }

    #[test]
    fn hatch_lines_keep_clear_of_corners() {
        // Corners at heights 0, 1 and 1.2 across lines 3 apart: the widest gap is 1.2 .. 3.
        let corners = [[0.0, 0.0], [5.0, 1.0], [9.0, 4.2]];
        let phase = hatch_phase([0.0, 1.0], &corners, 3.0);
        assert!((phase - 2.1).abs() < 1e-12, "{phase}");
        assert_eq!(hatch_phase([0.0, 1.0], &[], 3.0), 0.0);
    }

    #[test]
    fn rays_in_the_plane_run_along_the_hatch() {
        let e = [0.6, 0.8];
        let cam = in_plane(&Camera::RIGHT, e);
        // Right-handed, and its depth is the hatch direction in the model: 0.6 y + 0.8 z.
        let n = ink_core::v3::cross(cam.u, cam.v);
        for k in 0..3 {
            assert!((n[k] + cam.d[k]).abs() < 1e-12);
        }
        assert_eq!(cam.d, [0.0, 0.6, 0.8]);
        // A picture point (c, t0) at depth tau is the section's picture point c perp(e) + tau e.
        let w = cam.point([2.0, -7.0], 3.0);
        let (p, t) = Camera::RIGHT.project(w);
        let want = add(mul(perp(e), 2.0), mul(e, 3.0));
        assert!(dist(p, want) < 1e-12 && (t + 7.0).abs() < 1e-12);
    }
}
