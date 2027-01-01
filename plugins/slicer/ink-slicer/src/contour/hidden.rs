//! Features narrower than the contouring grid. Dual contouring decides a cell by its four
//! corners, so a slit of air running between solid corners (on `C_0`), or a strip of wall region
//! squeezed between two offsets (on a wall iso-level), is bridged or dropped, and the walls run
//! across real air or stop short of where they belong. A per-cell search finds such features
//! inside uniform-cornered cells, across the uncrossed edges of the others and past a vertex that
//! missed the contour, and the loops
//! around them are re-extracted on finer grids until the search comes back empty.

use super::ContourLoop;
use super::field_iso::CUT_TOL;
use super::geom::point_in_loop;

/// Features shallower than this (the contour tolerance) are left to the grid: strips or slits
/// thinner than about twice it, such as grazing contacts where two faces barely touch.
pub(super) const HIDDEN_DEPTH_MM: f64 = CUT_TOL;

/// Finest search cell and re-extraction step.
pub(super) const MIN_STEP_MM: f64 = 0.003;

/// What a probe of one square proved.
pub(super) enum Probe {
    /// No feature deeper than [`HIDDEN_DEPTH_MM`] anywhere in the square.
    Clear,
    /// A point of one.
    Hit([f64; 2]),
    Unsure,
}

/// A point of a hidden feature in the `w`-square at `lo`, searched by quadrants down to
/// [`MIN_STEP_MM`] wherever `probe` can neither clear the square nor hit the feature.
pub(super) fn search_square(
    lo: [f64; 2],
    w: f64,
    probe: &dyn Fn([f64; 2], f64) -> Probe,
) -> Option<[f64; 2]> {
    match probe(lo, w) {
        Probe::Clear => None,
        Probe::Hit(p) => Some(p),
        Probe::Unsure if w <= MIN_STEP_MM => None,
        Probe::Unsure => {
            let half = 0.5 * w;
            [[0.0, 0.0], [half, 0.0], [0.0, half], [half, half]]
                .into_iter()
                .find_map(|[dx, dy]| search_square([lo[0] + dx, lo[1] + dy], half, probe))
        }
    }
}

/// Whether `loops` (outers and holes, nested by parity) put `p` inside the extracted region.
pub(super) fn inside(loops: &[ContourLoop], p: [f64; 2]) -> bool {
    loops.iter().filter(|l| point_in_loop(p, &l.pts)).count() % 2 == 1
}

type Bbox = ([f64; 2], [f64; 2]);

fn bbox_overlaps(a: Bbox, b: Bbox) -> bool {
    a.0[0] <= b.1[0] && b.0[0] <= a.1[0] && a.0[1] <= b.1[1] && b.0[1] <= a.1[1]
}

fn bbox_inside(inner: Bbox, outer: Bbox) -> bool {
    inner.0[0] >= outer.0[0]
        && inner.0[1] >= outer.0[1]
        && inner.1[0] <= outer.1[0]
        && inner.1[1] <= outer.1[1]
}

fn expand(lo: [f64; 2], hi: [f64; 2], pad: f64) -> Bbox {
    ([lo[0] - pad, lo[1] - pad], [hi[0] + pad, hi[1] + pad])
}

/// Re-extract `loops` (extracted on an `h` grid) around `hidden`, points of hidden features
/// (truly inside the region when `hidden_inside`, truly outside it otherwise), on grids from
/// `first_step` halving until a re-extraction reports no hidden feature the loops still get
/// wrong, or reaches [`MIN_STEP_MM`]. `extract(window, step, found)` extracts every loop of the
/// window on a `step` grid and pushes the hidden-feature points it finds. Each cluster of points
/// gets one window, grown until every old loop touching it lies `2h` inside it and no new loop
/// straddles it; every old loop inside is replaced by the new loops inside, so a slit that splits
/// one loop in two, or a strip that joins or adds one, comes out as the loops it really is.
pub(super) fn resolve_hidden(
    h: f64,
    first_step: f64,
    mut loops: Vec<ContourLoop>,
    hidden: Vec<[f64; 2]>,
    hidden_inside: bool,
    mut extract: impl FnMut(Bbox, f64, &mut Vec<[f64; 2]>) -> Vec<ContourLoop>,
) -> Vec<ContourLoop> {
    let wrong = |loops: &[ContourLoop], p: [f64; 2]| inside(loops, p) != hidden_inside;
    let mut pending: Vec<[f64; 2]> = hidden.into_iter().filter(|&p| wrong(&loops, p)).collect();
    let (pad, margin) = (6.0 * h, 2.0 * h);
    let mut step = first_step.max(MIN_STEP_MM);
    while !pending.is_empty() {
        let mut next = Vec::new();
        while let Some(&seed) = pending.first() {
            let (mut lo, mut hi) = (seed, seed);
            let boxes: Vec<Bbox> = loops.iter().map(ContourLoop::bbox).collect();
            let grow = |lo: &mut [f64; 2], hi: &mut [f64; 2], b: Bbox| {
                *lo = [lo[0].min(b.0[0]), lo[1].min(b.0[1])];
                *hi = [hi[0].max(b.1[0]), hi[1].max(b.1[1])];
            };
            let (win, refined, found) = loop {
                loop {
                    let (win, inner) = (expand(lo, hi, pad), expand(lo, hi, pad - margin));
                    let straddling: Vec<Bbox> = boxes
                        .iter()
                        .copied()
                        .filter(|&b| bbox_overlaps(b, win) && !bbox_inside(b, inner))
                        .collect();
                    if straddling.is_empty() {
                        break;
                    }
                    for b in straddling {
                        grow(&mut lo, &mut hi, b);
                    }
                }
                let win = expand(lo, hi, pad);
                let mut found = Vec::new();
                let refined = extract(win, step, &mut found);
                // A new loop reaching past the window (a tip the coarse grid clipped): take it in.
                let straddling: Vec<Bbox> = refined
                    .iter()
                    .map(ContourLoop::bbox)
                    .filter(|&b| bbox_overlaps(b, win) && !bbox_inside(b, win))
                    .collect();
                if straddling.is_empty() {
                    break (win, refined, found);
                }
                for b in straddling {
                    grow(&mut lo, &mut hi, b);
                }
            };
            loops.retain(|l| !bbox_inside(l.bbox(), win));
            loops.extend(refined.into_iter().filter(|l| bbox_inside(l.bbox(), win)));
            pending.retain(|&p| !bbox_inside((p, p), win));
            next.extend(found);
        }
        if step <= MIN_STEP_MM {
            break;
        }
        step = (0.5 * step).max(MIN_STEP_MM);
        pending = next.into_iter().filter(|&p| wrong(&loops, p)).collect();
    }
    loops
}
