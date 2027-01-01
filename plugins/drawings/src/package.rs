//! Multi-sheet shop-floor drawing package export (`--package DIR` / `--all-parts`) and exact 1:1
//! XY cut-profile DXF extraction.

use crate::drawing::{Drawing, Options, scale_label};
use crate::geom::Prim;
use crate::model::{LoadedPackagePart, Model, PartKind};
use crate::sheet::{Layer, Sheet};
use rayon::prelude::*;
use serde_json::{Value as J, json};
use std::collections::HashSet;
use std::path::Path;

/// How far below the part's bounds, in pitches each way, a cut profile's grid starts when its own
/// start is refused. The slicer's grid starts one whole pitch below the bounds, so a part drawn
/// in whole millimetres has its edges, hole centres and rims exactly on grid corners at 0.12 mm
/// and at every halving of it: the field is nought there, the corner is neither side, and the cut
/// was refused however fine the pitch. A line `a x + b y = c` (whole `a`, `b`; a round `c`) meets
/// a corner of the grid started `p` pitches lower where `a p.0 + b p.1` is a fraction of the
/// pitch's: a 45-degree chamfer, `x + y = c`, where `p.0 + p.1` is. So no two of 1, `p.0` and
/// `p.1` are rationally related: `1 / ρ` and `1 / ρ²` of the plastic number (`ρ³ = ρ + 1`), whose
/// sum is `ρ` itself, put no straight edge of rational slope through a rational point on a corner
/// at any pitch, nor at its halving where the stock faces are sliced. (The golden ratio's two
/// fractional parts did square edges, but sum to one: chamfers stayed on the grid.)
const OFF_GRID: [f64; 2] = [0.754_877_666_246_692_8, 0.569_840_290_998_053_2];

/// Extract verified 1:1 XY cut contours at height `z` (mm) in model coordinates, matching both
/// stock faces and resolving strictly to lines, arcs and circles. On the slicer's own grid
/// first, so what was cut before is cut the same to the byte; where that grid alone is refused
/// (`Cause::Grid`), on one no round coordinate or edge lands on (`OFF_GRID`).
pub(crate) fn cut_profile(model: &Model, z: f64, h: f64) -> Result<(Sheet, usize, f64), Refused> {
    match cut_profile_on(model, z, h, [0.0; 2]) {
        Err(Refused { cause: Cause::Grid, .. }) => cut_profile_on(model, z, h, OFF_GRID),
        done => done,
    }
}

/// What a cut profile's refusal is of, most final first (the first of several is the one told).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Cause {
    /// What was cut, by checks off the section's plane on corners the slicer settled: a blind
    /// slit finer than the pitch, seen at one face where a corner landed in it; a contour leaving
    /// a stock face. Final at any grid and pitch: another would only be another chance to miss it.
    Part,
    /// The section at this pitch: it cuts nothing, or a contour of it does not close. Another grid
    /// at the pitch samples it alike; a finer pitch may not.
    Pitch,
    /// This grid alone: corners of it on the surface, where the field is nought and the slicer
    /// leaves them undecided, or a contour of the section's plane its samples did not fit
    /// (located, closed and on that plane), which a grid started elsewhere samples afresh.
    Grid,
}

/// Why a cut profile was refused, and what of (`cause`).
#[derive(Clone, Debug)]
pub(crate) struct Refused {
    pub cause: Cause,
    pub why: String,
}

impl Refused {
    fn new(cause: Cause, why: impl Into<String>) -> Refused {
        Refused { cause, why: why.into() }
    }
}

/// Cut at each of `pitches` in turn until one cuts, and say at which. A refusal of what was cut
/// (`Cause::Part`) at any pitch is the answer: a finer pitch whose grid misses what a coarser
/// one found (a slit between its faces' columns) is no evidence it is not there.
fn refine<T>(pitches: &[f64], mut cut: impl FnMut(f64) -> Result<T, Refused>) -> Result<(T, f64), String> {
    let mut last = String::new();
    for &p in pitches {
        match cut(p) {
            Ok(done) => return Ok((done, p)),
            Err(r) if r.cause == Cause::Part => return Err(r.why),
            Err(r) => last = r.why,
        }
    }
    Err(last)
}

/// `cut_profile` at `pitch`, then where that is refused for its grid or pitch (a 0.2 mm slit's
/// ends, a tight corner round), at each finer of 0.12, 0.06 and 0.03 mm in turn; never past a
/// refusal of what was cut (`refine`). The cut and the pitch it was made at.
pub(crate) fn cut_profile_refined(model: &Model, z: f64, pitch: f64) -> Result<((Sheet, usize, f64), f64), String> {
    let mut pitches = vec![pitch];
    for fallback in [0.12_f64, 0.06, 0.03] {
        if *pitches.last().unwrap() > fallback + 1e-9 {
            pitches.push(fallback);
        }
    }
    refine(&pitches, |p| cut_profile(model, z, p))
}

/// `cut_profile` with the slicer's grid started `phase` pitches lower each way.
fn cut_profile_on(model: &Model, z: f64, h: f64, phase: [f64; 2]) -> Result<(Sheet, usize, f64), Refused> {
    let [part] = model.parts.as_slice() else { return Err(Refused::new(Cause::Part, "Select one part with --target for a cut profile")) };

    if part.kind == PartKind::Reference {
        return Err(Refused::new(Cause::Part, format!("{} is a reference, select a physical part for a cut profile", part.label)));
    }
    let slice =
        |at: f64, h: f64| ink_kernel::query::slice_checked(&part.tape, &model.ctx, 2, at, [model.lo[0] - phase[0] * h, model.lo[1] - phase[1] * h, model.lo[2]], model.hi, h);
    let (loops, unresolved) = slice(z, h);
    let at = |p: [f64; 2]| format!("({}, {})", mm(p[0]), mm(p[1]));
    if let Some(p) = unresolved.first() {
        let n = unresolved.len();
        let why = format!(
            "Unresolved cut profile at z = {}: {n} grid corner{} on the surface left undecided, first at {}. Try another --pitch.",
            mm(z),
            if n == 1 { "" } else { "s" },
            at([p[0], p[1]])
        );
        return Err(Refused::new(Cause::Grid, why));
    }
    if loops.is_empty() {
        return Err(Refused::new(Cause::Pitch, format!("Empty cut profile: z = {} cuts no material. Check --profile-z.", mm(z))));
    }
    if let Some(l) = loops.iter().find(|l| !l.closed) {
        let (a, b) = (l.pts[0], *l.pts.last().unwrap());
        return Err(Refused::new(
            Cause::Pitch,
            format!("Open cut profile at z = {}: a contour runs from {} to {} and does not close. Check --profile-z and try a smaller --pitch.", mm(z), at(a), at(b)),
        ));
    }
    let extent = model.extent();
    let fit = crate::fit::FitTol { exact: 2e-7 * extent, h };
    // Look for blind cuts and sub-pitch loops at both stock faces. This
    // is a sampled check: changes between the planes can still be missed.
    let faces = [model.lo[2] + 2.0 * fit.exact, model.hi[2] - 2.0 * fit.exact];
    let z_lo = faces[0].min(z) - h;
    let z_hi = faces[1].max(z) + h;
    let loop_count = loops.len();

    // Project, fit, and verify all loops in parallel, beside the fine `h / 2` stock-face slices.
    // A refusal of how this grid's samples of the section's own contour were fitted.
    let sampled = |why: &str| Refused::new(Cause::Grid, why);
    let fit_loops = || {
        loops
            .into_par_iter()
            .map(|mut contour| -> Result<Vec<Prim>, Refused> {
                // Narrow the tape to this loop's padded 3D bounding box so Newton projection and
                // 3-plane surface verification skip all unrelated features on large flat patterns.
                let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
                for &[x, y] in &contour.pts {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
                let pad = 2.0 * h;
                let (bx0, bx1, by0, by1) = (x0 - pad, x1 + pad, y0 - pad, y1 + pad);
                let bx = [ink_core::interval::I::new(bx0, bx1), ink_core::interval::I::new(by0, by1), ink_core::interval::I::new(z_lo, z_hi)];
                let mut ch = vec![ink_core::tape::BOTH; part.tape.len()];
                let _ = ink_core::eval::eval_interval(&part.tape, &model.ctx, bx, Some(&mut ch));
                let local_tape = (!ch.iter().all(|&c| c == ink_core::tape::BOTH)).then(|| part.tape.simplify(&ch));
                let eval_at = |x: f64, y: f64, at: f64| -> [f64; 4] {
                    let tape = match local_tape.as_ref() {
                        Some(t) if x >= bx0 && x <= bx1 && y >= by0 && y <= by1 && at >= z_lo && at <= z_hi => t,
                        _ => &part.tape,
                    };
                    ink_core::eval::eval_grad(tape, &model.ctx, [x, y, at])
                };

                // Marching squares linearly interpolates its crossings. Project them
                // back to the field in this plane before fitting drawing primitives.
                for p in &mut contour.pts {
                    let p0 = *p;
                    for _ in 0..8 {
                        let [f, x, y, _] = eval_at(p[0], p[1], z);
                        let g2 = x * x + y * y;
                        let g = g2.sqrt();
                        if !g.is_normal() {
                            return Err(sampled("Cannot locate the contour in this plane. Check --profile-z or reduce --pitch."));
                        }
                        if f.abs() <= 1e-12 * extent * g {
                            break;
                        }
                        let step = f / g2;
                        let next = [p[0] - x * step, p[1] - y * step];
                        if !(crate::geom::dist(p0, next) <= h) {
                            return Err(sampled("Cannot locate the contour in this plane. Check --profile-z or reduce --pitch."));
                        }
                        *p = next;
                    }
                }
                // Grid vertices lying directly on the boundary produce duplicate or near-zero-length
                // segments in marching squares; drop consecutive duplicates before curve fitting so a
                // 2-point corner cut is never mistaken for a 3-point collinear bevel.
                let dedup_tol = 1e-3 * h;
                let mut clean: Vec<[f64; 2]> = Vec::with_capacity(contour.pts.len());
                for &p in &contour.pts {
                    if clean.last().is_none_or(|&q| crate::geom::dist(p, q) > dedup_tol) {
                        clean.push(p);
                    }
                }
                while clean.len() > 2 && crate::geom::dist(*clean.last().unwrap(), clean[0]) <= dedup_tol {
                    clean.pop();
                }
                contour.pts = clean;
                let curves = crate::fit::fit_chain(&contour.pts, true, &fit);
                if curves.is_empty() || curves.iter().any(|p| matches!(p, Prim::Poly { .. })) || contour.pts.iter().any(|&p| !curves.iter().any(|c| c.distance(p) <= fit.exact)) {
                    return Err(sampled("Cut profile does not resolve to lines, arcs and circles. Try a smaller --pitch or use ink slice for polylines."));
                }
                let mut samples = Vec::new();
                for (i, curve) in curves.iter().enumerate() {
                    // A drawing can tolerate a short open stroke. A cut cannot.
                    if let Some((a, b)) = curve.ends() {
                        let joins = |p, j: usize| curves[j].ends().is_some_and(|(c, d)| crate::geom::dist(p, c).min(crate::geom::dist(p, d)) <= fit.exact);
                        let n = curves.len();
                        let (prev, next) = ((i + n - 1) % n, (i + 1) % n);
                        if n == 1 || !(joins(a, prev) && joins(b, next) || joins(b, prev) && joins(a, next)) {
                            return Err(sampled("Fitted profile is open. Try a smaller --pitch."));
                        }
                    }
                    match *curve {
                        Prim::Line { a, b } => {
                            let n = (curve.length() / h).ceil().max(1.0) as usize;
                            samples.extend((0..=n).map(|j| crate::geom::lerp(a, b, j as f64 / n as f64)));
                        }
                        _ => samples.extend(curve.sampled(h)),
                    }
                }
                // On the section's plane first: a fit that leaves the contour it was fitted to is this
                // grid's (where its samples fell about a tangent point, say). One on it there that
                // leaves either stock face is of the part (a blind pocket, a taper) and final.
                let on = |at: f64| {
                    samples.iter().all(|&[x, y]| {
                        let [f, dx, dy, _] = eval_at(x, y, at);
                        f.abs() <= fit.exact * dx.hypot(dy)
                    })
                };
                if !on(z) {
                    return Err(sampled("Fitted contour leaves the surface in the section's plane. Try a smaller --pitch."));
                }
                if !faces.iter().all(|&at| on(at)) {
                    return Err(Refused::new(Cause::Part, "Fitted contour leaves the surface at a stock face. Check for blind pockets, tapers or unresolved curves."));
                }
                Ok(curves)
            })
            .collect::<Vec<_>>()
    };
    // The stock faces are sliced whatever this grid's fit of the section: its contours are closed
    // on settled corners, so a face that settles to others is of the part, and a grid tried next
    // because this one fitted a contour off its plane (a tangent point) must not lose what this
    // one found at a face (a blind slit on a column of it that the next grid's columns miss).
    let (fitted_loops, stock) = rayon::join(fit_loops, || rayon::join(|| slice(faces[0], h / 2.0), || slice(faces[1], h / 2.0)));
    let stock = [stock.0, stock.1];
    let differs = |(other, _): &(Vec<ink_kernel::query::Loop>, _)| other.len() != loop_count || other.iter().any(|l| !l.closed);
    // A face whose every corner was settled and still differs refuses the cut, whatever the
    // other face's grid left undecided or how the section was fitted.
    let faces_differ = || Refused::new(Cause::Part, "Cut contours differ across the stock or at finer pitch. Check for blind pockets and small features.");
    // The first of the loops' refusals of what was cut, then a face's, then the grid's.
    let fit_refused = fitted_loops.iter().filter_map(|l| l.as_ref().err()).min_by_key(|e| e.cause);
    if let Some(e) = fit_refused.filter(|e| e.cause == Cause::Part) {
        return Err(e.clone());
    }
    if stock.iter().any(|face| face.1.is_empty() && differs(face)) {
        return Err(faces_differ());
    }
    if let Some(e) = fit_refused {
        return Err(e.clone());
    }
    if stock.iter().any(|face| !face.1.is_empty() || differs(face)) {
        return Err(Refused { cause: Cause::Grid, ..faces_differ() });
    }
    let fitted_loops: Vec<Vec<Prim>> = fitted_loops.into_iter().map(|l| l.ok().unwrap()).collect();
    let cut: Vec<&Prim> = fitted_loops.iter().flatten().collect();
    if let Some(p) = unseen_crossing(&part.tape, &model.ctx, z, [model.lo[0], model.lo[1]], [model.hi[0], model.hi[1]], h, &cut) {
        return Err(Refused::new(
            Cause::Pitch,
            format!("Cut profile at z = {} misses a feature narrower than the pitch at {}: the grid's corners pass either side of it. Try a smaller --pitch.", mm(z), at(p)),
        ));
    }

    let mut sheet = Sheet::new("profile", model.hi[0], model.hi[1]);
    for curves in fitted_loops {
        for curve in curves {
            sheet.stroke(curve.to_sheet(1.0, [0.0, sheet.h]), Layer::Visible);
        }
    }
    Ok((sheet, loop_count, fit.exact))
}

/// A point of the plane `z` where the part's surface crosses it on no curve of the cut (`cut`,
/// the section's contours as fitted): a feature narrower than the pitch `h` whose grid corners
/// all fall either side of it (a 0.05 mm through slit at 0.12), out in the open or hard by a
/// contour (a slit a quarter millimetre in from the outline). Where the field's bounds over a
/// cell of the pitch leave its surface possible, the cell is read eight times finer, by bounds
/// and then at the corners of what they leave: a change of sign between them is the surface
/// crossing there, and it is the cut's own where a curve of the cut runs through that finest
/// cell. Bounds are not tight everywhere, so only such a change of sign is told, never a cell its
/// bounds alone could not settle; and a crossing within an eighth of the pitch of a cut curve is
/// taken for that curve.
fn unseen_crossing(tape: &std::sync::Arc<ink_core::tape::Tape>, ctx: &ink_core::eval::Ctx, z: f64, lo: [f64; 2], hi: [f64; 2], h: f64, cut: &[&Prim]) -> Option<[f64; 2]> {
    use ink_core::interval::I;
    use std::collections::HashMap;
    let key = |p: [f64; 2]| ((p[0] / h).floor() as i64, (p[1] / h).floor() as i64);
    // The cut's curves by the cells of the pitch they run through, read every half pitch along.
    let mut through: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (k, curve) in cut.iter().enumerate() {
        let n = (2.0 * curve.length() / h).ceil().max(1.0) as usize;
        for j in 0..=n {
            let t = j as f64 / n as f64;
            let p = match **curve {
                Prim::Line { a, b } => crate::geom::lerp(a, b, t),
                Prim::Arc { c, r, a0, a1 } => crate::geom::polar(c, r, a0 + (a1 - a0) * t),
                Prim::Circle { c, r } => crate::geom::polar(c, r, std::f64::consts::TAU * t),
                Prim::Poly { .. } => unreachable!("a cut is lines, arcs and circles"),
            };
            let cell = through.entry(key(p)).or_default();
            if cell.last() != Some(&k) {
                cell.push(k);
            }
        }
    }
    let bounds = |lo: [f64; 2], hi: [f64; 2], t: &ink_core::tape::Tape| {
        let mut ch = vec![ink_core::tape::BOTH; t.len()];
        let r = ink_core::eval::eval_interval(t, ctx, [I::new(lo[0], hi[0]), I::new(lo[1], hi[1]), I::point(z)], Some(&mut ch));
        (r, ch)
    };
    // The finest cells of a cell of the pitch that its bounds leave open: any whose corners and
    // centre read both signs with none of `known`, the cut's curves near the cell, through it.
    #[allow(clippy::too_many_arguments)]
    fn finer(
        t: &ink_core::tape::Tape,
        ctx: &ink_core::eval::Ctx,
        z: f64,
        lo: [f64; 2],
        hi: [f64; 2],
        depth: u32,
        bounds: &dyn Fn([f64; 2], [f64; 2], &ink_core::tape::Tape) -> (I, Vec<u8>),
        known: &[&Prim],
    ) -> Option<[f64; 2]> {
        let (r, ch) = bounds(lo, hi, t);
        if r.none_inside() || r.all_inside() {
            return None;
        }
        let mid = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])];
        if depth == 0 {
            // A 0 (a corner on a face two pieces meet flush at, which reads with the material
            // round it) says neither.
            let pts = [[lo[0], lo[1]], [hi[0], lo[1]], [hi[0], hi[1]], [lo[0], hi[1]], mid];
            let sides: Vec<f64> = pts.iter().map(|p| ink_core::eval::eval_point(t, ctx, [p[0], p[1], z])).collect();
            let zero = 1e-9 * pts.iter().flatten().fold(1.0f64, |m, v| m.max(v.abs()));
            // The surface crosses within the cell's half diagonal of its centre: a cut curve
            // there, and a little over, is that crossing.
            let reach = 0.75 * (hi[0] - lo[0]).max(hi[1] - lo[1]);
            let crossed = sides.iter().any(|&f| f < -zero) && sides.iter().any(|&f| f > zero);
            return (crossed && !known.iter().any(|c| c.distance(mid) <= reach)).then_some(mid);
        }
        let sub = t.simplify(&ch);
        let quads = [(lo, mid), ([mid[0], lo[1]], [hi[0], mid[1]]), ([lo[0], mid[1]], [mid[0], hi[1]]), (mid, hi)];
        quads.into_iter().find_map(|(a, b)| finer(&sub, ctx, z, a, b, depth - 1, bounds, known))
    }
    fn descend(
        t: &ink_core::tape::Tape,
        lo: [f64; 2],
        hi: [f64; 2],
        h: f64,
        go: &(dyn Fn(&ink_core::tape::Tape, [f64; 2], [f64; 2]) -> Option<[f64; 2]> + Sync),
        bounds: &(dyn Fn([f64; 2], [f64; 2], &ink_core::tape::Tape) -> (I, Vec<u8>) + Sync),
    ) -> Option<[f64; 2]> {
        let (r, ch) = bounds(lo, hi, t);
        if r.none_inside() || r.all_inside() {
            return None;
        }
        if hi[0] - lo[0] <= h && hi[1] - lo[1] <= h {
            return go(t, lo, hi);
        }
        let sub = t.simplify(&ch);
        let mid = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])];
        let (a, b) = if hi[0] - lo[0] >= hi[1] - lo[1] {
            (([lo[0], lo[1]], [mid[0], hi[1]]), ([mid[0], lo[1]], [hi[0], hi[1]]))
        } else {
            (([lo[0], lo[1]], [hi[0], mid[1]]), ([lo[0], mid[1]], [hi[0], hi[1]]))
        };
        let (x, y) = rayon::join(|| descend(&sub, a.0, a.1, h, go, bounds), || descend(&sub, b.0, b.1, h, go, bounds));
        x.or(y)
    }
    let go = |t: &ink_core::tape::Tape, lo: [f64; 2], hi: [f64; 2]| {
        // A curve within reach of this cell, read every half pitch, has a point in the nine
        // cells of the pitch about its centre.
        let (i, j) = key([0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])]);
        let mut known: Vec<usize> = (-1..=1).flat_map(|di| (-1..=1).map(move |dj| (i + di, j + dj))).filter_map(|cell| through.get(&cell)).flatten().copied().collect();
        known.sort_unstable();
        known.dedup();
        let known: Vec<&Prim> = known.into_iter().map(|k| cut[k]).collect();
        finer(t, ctx, z, lo, hi, 3, &bounds, &known)
    };
    let pad = 2.0 * h;
    descend(tape, [lo[0] - pad, lo[1] - pad], [hi[0] + pad, hi[1] + pad], h, &go, &bounds)
}

/// Sanitize a name into a clean lowercase-safe filename slug.
pub(crate) fn sanitize_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_end_matches('-').to_owned()
}

fn unique_slug(raw: &str, used: &mut HashSet<String>) -> String {
    let base = {
        let s = sanitize_slug(raw);
        if s.is_empty() { "part".to_string() } else { s }
    };
    if used.insert(base.clone()) {
        return base;
    }
    for n in 2.. {
        let cand = format!("{base}-{n}");
        if used.insert(cand.clone()) {
            return cand;
        }
    }
    unreachable!()
}

fn write_text(path: &Path, text: String) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// The outputs the package last written in `out_dir` made, as its manifest lists them: each
/// sheet's drawing and cut profile, by its path in the folder. A manifest is a file anyone can
/// edit, so only a PDF, SVG, DXF or PNG path inside the folder is taken (no root, no `..`).
fn owned_outputs(out_dir: &Path) -> Vec<String> {
    let Some(old) = std::fs::read_to_string(out_dir.join("manifest.json")).ok().and_then(|t| serde_json::from_str::<J>(&t).ok()) else { return Vec::new() };
    let listed = |rows: &str, keys: &'static [&'static str]| {
        let rows = old[rows].as_array().cloned().unwrap_or_default();
        rows.into_iter().flat_map(move |r| keys.iter().filter_map(|k| r[*k].as_str().map(str::to_string)).collect::<Vec<_>>())
    };
    let inside = |rel: &String| {
        let path = Path::new(rel);
        matches!(path.extension().and_then(|e| e.to_str()), Some("pdf" | "svg" | "dxf" | "png")) && path.components().all(|c| matches!(c, std::path::Component::Normal(_)))
    };
    let whole = old["pdf"].as_str().map(str::to_string);
    whole.into_iter().chain(listed("sheets", &["svg", "dxf", "png", "cut_profile_dxf"])).chain(listed("cut_profiles", &["dxf"])).filter(inside).collect()
}

fn mm(v: f64) -> f64 {
    (v * 1e3).round() / 1e3 + 0.0
}

/// One generated sheet in a multi-sheet shop-floor package.
#[derive(Clone, Debug)]
pub struct SheetRecord {
    pub sheet_number: usize,
    pub total_sheets: usize,
    pub kind: String,
    pub bom_item: Option<usize>,
    pub qty: Option<usize>,
    pub target: Option<String>,
    pub title: String,
    pub process: Option<String>,
    pub material: Option<String>,
    pub sheet_size: String,
    pub scale: String,
    pub parts: usize,
    pub bom_items: usize,
    pub size_mm: [f64; 3],
    pub mass_g: Option<f64>,
    pub mass_bounds_g: Option<(f64, f64)>,
    pub bends: usize,
    pub hole_table_count: usize,
    /// The holes this sheet calls out none of (`Drawing::uncalled`): it is drawn, and says so in
    /// its notes, but is not one to make the part from.
    pub uncalled_holes: usize,
    /// The bores a keyway, slot or flats break that it calls out none of (`Drawing::cutouts`):
    /// said in its notes, and no reason it does not pass.
    pub uncalled_cutouts: usize,
    /// The openings and bosses it does not dimension whole (`Drawing::undimensioned`): as an uncalled
    /// hole, a reason it does not pass.
    pub undimensioned: usize,
    pub svg: String,
    pub dxf: String,
    pub png: Option<String>,
    pub cut_profile_dxf: Option<String>,
    /// Why its 1:1 cut profile was not written, where it was asked for and refused: the sheet is
    /// drawn and the package goes on, but it is not one to cut the part from.
    pub cut_profile_error: Option<String>,
}

/// One 1:1 flat-pattern cut-profile DXF emitted alongside its drawing sheet.
#[derive(Clone, Debug)]
pub struct CutProfileRecord {
    pub target: String,
    pub dxf: String,
    pub z_mm: f64,
    pub pitch_mm: f64,
    pub loops: usize,
    pub entities: usize,
    pub fit_tolerance_mm: f64,
}

/// Complete package summary, also serialized as `manifest.json`.
#[derive(Clone, Debug)]
pub struct PackageManifest {
    pub model: String,
    pub source: String,
    pub sheet_count: usize,
    /// `first` or `third`: the angle every sheet is laid out in.
    pub projection: &'static str,
    pub sheets: Vec<SheetRecord>,
    pub cut_profiles: Vec<CutProfileRecord>,
}

/// The whole package on paper, in its folder.
const PDF: &str = "drawings.pdf";

impl PackageManifest {
    /// What failed of the package: each sheet's refused cut profile, by its number.
    pub fn failures(&self) -> Vec<String> {
        self.sheets.iter().filter_map(|s| Some(format!("sheet {} of {}: {}", s.sheet_number, s.total_sheets, s.cut_profile_error.as_ref()?))).collect()
    }

    pub fn to_json(&self) -> J {
        let sheets: Vec<J> = self
            .sheets
            .iter()
            .map(|s| {
                let mut o = json!({
                    "sheet_number": s.sheet_number,
                    "total_sheets": s.total_sheets,
                    "kind": s.kind,
                    "target": s.target,
                    "title": s.title,
                    "sheet_size": s.sheet_size,
                    "scale": s.scale,
                    "parts": s.parts,
                    "size_mm": s.size_mm.map(mm),
                    "svg": s.svg,
                    "dxf": s.dxf,
                });
                if let Some(item) = s.bom_item {
                    o["bom_item"] = json!(item);
                }
                if let Some(qty) = s.qty {
                    o["qty"] = json!(qty);
                }
                if s.kind == "assembly" {
                    o["bom_items"] = json!(s.bom_items);
                }
                if let Some(proc) = &s.process {
                    o["process"] = json!(proc);
                }
                if let Some(mat) = &s.material {
                    o["material"] = json!(mat);
                }
                if let Some(m) = s.mass_g {
                    o["mass_g"] = json!(m);
                    o["mass_bounds_g"] = json!(s.mass_bounds_g);
                }
                if s.bends > 0 {
                    o["bends"] = json!(s.bends);
                }
                if s.hole_table_count > 0 {
                    o["hole_table_count"] = json!(s.hole_table_count);
                }
                if s.uncalled_holes > 0 {
                    o["uncalled_holes"] = json!(s.uncalled_holes);
                }
                if s.undimensioned > 0 {
                    o["undimensioned"] = json!(s.undimensioned);
                }
                if s.uncalled_cutouts > 0 {
                    o["uncalled_cutouts"] = json!(s.uncalled_cutouts);
                }
                if let Some(png) = &s.png {
                    o["png"] = json!(png);
                }
                if let Some(cp) = &s.cut_profile_dxf {
                    o["cut_profile_dxf"] = json!(cp);
                }
                if let Some(e) = &s.cut_profile_error {
                    o["cut_profile_error"] = json!(e);
                }
                o
            })
            .collect();
        let cut_profiles: Vec<J> = self
            .cut_profiles
            .iter()
            .map(|c| {
                json!({
                    "target": c.target,
                    "dxf": c.dxf,
                    "scale": "1:1",
                    "units": "mm",
                    "z_mm": mm(c.z_mm),
                    "pitch_mm": c.pitch_mm,
                    "loops": c.loops,
                    "entities": c.entities,
                    "fit_tolerance_mm": c.fit_tolerance_mm,
                })
            })
            .collect();
        json!({
            "model": self.model,
            "source": self.source,
            "sheet_count": self.sheet_count,
            "projection": self.projection,
            "pdf": PDF,
            "sheets": sheets,
            "cut_profiles": cut_profiles,
        })
    }
}

/// Emit a 1:1 cut-profile DXF for a flat XY sheet-metal part at its mid-thickness Z plane.
/// Starts at `pitch` and adaptively refines through finer pitches (`0.12`, `0.06`, `0.03` mm)
/// when tight corner fillets (e.g. R1.0 mm connector cutouts) need finer marching-squares
/// resolution to prove exact line/arc/circle closure across both stock faces; never past a
/// refusal of what was cut (`refine`).
fn export_flat_cut_profile(model: &Model, target: &str, slug: &str, out_dir: &Path, pitch: f64) -> Result<CutProfileRecord, String> {
    let z_mid = 0.5 * (model.lo[2] + model.hi[2]);
    let ((sheet, loops, tol), used_pitch) = cut_profile_refined(model, z_mid, pitch).map_err(|e| format!("1:1 cut profile for '{target}': {e}"))?;
    let rel = format!("dxf/{slug}.dxf");
    let entities = sheet.items.len();
    write_text(&out_dir.join(&rel), sheet.dxf_from(1.0, [model.lo[0], model.lo[1]])?)?;
    Ok(CutProfileRecord { target: target.to_string(), dxf: rel, z_mm: z_mid, pitch_mm: used_pitch, loops, entities, fit_tolerance_mm: tol })
}

struct SheetJob {
    sheet_number: usize,
    total_sheets: usize,
    kind: String,
    bom_item: Option<usize>,
    qty: Option<usize>,
    target: Option<String>,
    process: Option<String>,
    material: Option<String>,
    is_assembly: bool,
    svg_rel: String,
    dxf_rel: String,
    cut_profile: Option<(String, String)>,
    opts: Options,
    model: Model,
}

/// Generate a complete, numbered multi-sheet shop-floor drawing package in `out_dir`:
/// - Sheet 1 of N: assembly drawing with BOM table and non-crossing balloons (`01-assembly.svg` / `.dxf`)
/// - Sheets 2..N: individual dimensioned part drawings for every fabricated part (and paired flat
///   patterns for bent sheet metal), with `SHEET k OF N` populated in every title block
/// - 1:1 cut-profile DXFs under `dxf/` for every flat-pattern sheet-metal part
/// - with a `dpi`, each sheet as a PNG too
/// - `manifest.json` index listing every generated sheet, target, scale, sheet size, and DXF.
pub fn generate_package(
    input: &Path,
    target: Option<&str>,
    params: &[(String, ink_lang::Given)],
    rules: ink_lang::brake::Rules,
    opts: &Options,
    dpi: Option<f64>,
    out_dir: &Path,
) -> Result<PackageManifest, String> {
    let t_pkg = std::time::Instant::now();
    let loaded = Model::load_package_models(input, target, params, rules, opts.simplify_threads)?;
    let t_loaded = t_pkg.elapsed();
    if std::env::var_os("INK_DRAW_TIMING").is_some() {
        eprintln!("pkg load_package_models ({} sheets): {t_loaded:.2?}", 1 + loaded.parts.len());
    }
    let source = input.file_name().and_then(|f| f.to_str()).unwrap_or("model.ink").to_string();
    let file_upper = source.to_uppercase();
    let model_name = loaded.root.name.clone();
    let total_sheets = 1 + loaded.parts.len();
    // A view coordinate belongs to one sheet. Replaying it on each part and
    // its flat pattern can assign the same inspection to unrelated features.
    if total_sheets > 1 && (!opts.gdt.is_empty() || !opts.datums.is_empty()) {
        return Err("--gdt and --datum identify features on one sheet: draw the assembly or --target NAME without --package or --all-parts".into());
    }
    let pad_w = if total_sheets >= 100 { 3 } else { 2 };

    let previous = owned_outputs(out_dir);
    std::fs::create_dir_all(out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;

    let mut used_slugs: HashSet<String> = HashSet::new();
    let mut used_dxf_slugs: HashSet<String> = HashSet::new();
    let mut jobs = Vec::with_capacity(total_sheets);

    // Prepare all sheet jobs deterministically in sheet order before parallel rendering.
    let is_assembly = loaded.root.is_assembly();
    let has_part_sheets = !loaded.parts.is_empty();
    let mut root_opts = opts.clone();
    root_opts.sheet_number = Some((1, total_sheets));
    let root_slug = if is_assembly {
        used_slugs.insert("assembly".to_string());
        "assembly".to_string()
    } else {
        unique_slug(&loaded.root.name, &mut used_slugs)
    };
    let root_prefix = format!("{:0pad_w$}-{root_slug}", 1);
    let root_cut = (!is_assembly && loaded.single_needs_cut_profile).then(|| {
        let dxf_slug = unique_slug(&loaded.root.name, &mut used_dxf_slugs);
        (loaded.root.parts[0].label.clone(), dxf_slug)
    });
    let (root_kind, root_process, root_material) = match loaded.root.parts.as_slice() {
        [p] if p.kind == PartKind::Reference => ("reference", None, p.material.clone()),
        [p] => ("part", p.process.clone(), p.material.clone()),
        _ => ("assembly", None, None),
    };
    let root_target = loaded.root.target.clone();
    jobs.push(SheetJob {
        sheet_number: 1,
        total_sheets,
        kind: root_kind.to_string(),
        bom_item: None,
        qty: None,
        target: root_target,
        process: root_process,
        material: root_material,
        is_assembly,
        svg_rel: format!("{root_prefix}.svg"),
        dxf_rel: format!("{root_prefix}.dxf"),
        cut_profile: root_cut,
        opts: root_opts,
        model: loaded.root,
    });

    for (idx, part) in loaded.parts.into_iter().enumerate() {
        let sheet_number = idx + 2;
        let LoadedPackagePart { bom_item, qty, name, target: part_target, process, material, is_flat_pattern, needs_cut_profile, model } = part;

        let mut part_opts = opts.clone();
        part_opts.sheet_number = Some((sheet_number, total_sheets));
        if let Some(custom_title) = &opts.title {
            part_opts.title = Some(format!("{custom_title} - {name}"));
        }

        let raw_slug = part_target.rsplit('.').next().unwrap_or(&part_target);
        let slug = unique_slug(raw_slug, &mut used_slugs);
        let prefix = format!("{:0pad_w$}-{slug}", sheet_number);
        let cut_profile = needs_cut_profile.then(|| {
            let dxf_slug = unique_slug(raw_slug, &mut used_dxf_slugs);
            (part_target.clone(), dxf_slug)
        });

        jobs.push(SheetJob {
            sheet_number,
            total_sheets,
            kind: if is_flat_pattern { "flat_pattern".to_string() } else { "part".to_string() },
            bom_item: Some(bom_item),
            qty: Some(qty),
            target: Some(part_target),
            process,
            material,
            is_assembly: false,
            svg_rel: format!("{prefix}.svg"),
            dxf_rel: format!("{prefix}.dxf"),
            cut_profile,
            opts: part_opts,
            model,
        });
    }

    if jobs.iter().any(|j| j.cut_profile.is_some()) {
        std::fs::create_dir_all(out_dir.join("dxf")).map_err(|e| format!("{}: {e}", out_dir.join("dxf").display()))?;
    }

    // Render all sheets and 1:1 cut profiles concurrently across the rayon pool; `collect()` on
    // `IndexedParallelIterator` preserves exact 1..=N sheet and manifest ordering deterministically.
    // A refused cut profile fails its sheet's record, never the package: every other sheet and
    // the manifest are still written, and the manifest says which was refused and why.
    let rendered: Vec<(SheetRecord, crate::sheet::Sheet, Option<CutProfileRecord>)> = jobs
        .into_par_iter()
        .map(|job| -> Result<(SheetRecord, crate::sheet::Sheet, Option<CutProfileRecord>), String> {
            let draw = || {
                Drawing::new_with_measure_mode(&job.model, &job.opts, &file_upper, job.is_assembly && has_part_sheets).map_err(|e| match &job.target {
                    Some(t) if job.sheet_number > 1 => format!("sheet {} ({t}): {e}", job.sheet_number),
                    _ => e.to_string(),
                })
            };
            let t_job = std::time::Instant::now();
            let (drawing, cut_rec) = match &job.cut_profile {
                Some((cut_target, dxf_slug)) => {
                    let (d_res, c_res) = rayon::join(draw, || {
                        let tc = std::time::Instant::now();
                        let res = export_flat_cut_profile(&job.model, cut_target, dxf_slug, out_dir, opts.pitch);
                        if std::env::var_os("INK_DRAW_TIMING").is_some() {
                            eprintln!("  cut_profile {cut_target}: {:.2?}", tc.elapsed());
                        }
                        res
                    });
                    (d_res?, Some(c_res))
                }
                None => (draw()?, None),
            };
            if std::env::var_os("INK_DRAW_TIMING").is_some() {
                eprintln!("  sheet {}/{} ({}): {:.2?}", job.sheet_number, job.total_sheets, job.svg_rel, t_job.elapsed());
            }
            let emit = std::time::Instant::now();
            write_text(&out_dir.join(&job.svg_rel), drawing.to_svg())?;
            let svg = emit.elapsed();
            write_text(&out_dir.join(&job.dxf_rel), drawing.to_dxf()?)?;
            let png = dpi.map(|dpi| {
                let rel = Path::new(&job.svg_rel).with_extension("png").display().to_string();
                crate::png::write(&drawing.sheet, dpi, &out_dir.join(&rel)).map(|()| rel)
            });
            let png = png.transpose()?;
            if std::env::var_os("INK_DRAW_TIMING").is_some() {
                eprintln!("  emit {}: SVG {svg:.3?}, DXF {:.3?}, finished {:.3?}", job.sheet_number, emit.elapsed() - svg, t_pkg.elapsed());
            }
            let record = SheetRecord {
                sheet_number: job.sheet_number,
                total_sheets: job.total_sheets,
                kind: job.kind,
                bom_item: job.bom_item,
                qty: job.qty,
                target: job.target,
                title: drawing.title.clone(),
                process: job.process,
                material: job.material,
                sheet_size: drawing.sheet.size.to_string(),
                scale: scale_label(drawing.scale),
                parts: job.model.parts.len(),
                bom_items: if job.is_assembly { drawing.bom.iter().filter(|r| !r.is_reference()).count() } else { 0 },
                size_mm: drawing.size,
                mass_g: job.model.mass(),
                mass_bounds_g: job.model.mass_bounds(),
                bends: drawing.bends.len(),
                hole_table_count: drawing.hole_table.len(),
                uncalled_holes: drawing.uncalled.len(),
                uncalled_cutouts: drawing.cutouts.len(),
                undimensioned: drawing.undimensioned.iter().map(|u| u.count).sum(),
                svg: job.svg_rel,
                dxf: job.dxf_rel,
                png,
                cut_profile_dxf: cut_rec.as_ref().and_then(|c| Some(c.as_ref().ok()?.dxf.clone())),
                cut_profile_error: cut_rec.as_ref().and_then(|c| c.as_ref().err().cloned()),
            };
            Ok((record, drawing.sheet, cut_rec.and_then(Result::ok)))
        })
        .collect::<Result<Vec<_>, String>>()?;

    let mut sheets = Vec::with_capacity(total_sheets);
    let mut cut_profiles = Vec::new();
    let mut pages = Vec::with_capacity(total_sheets);
    for (sheet, page, cut) in rendered {
        sheets.push(sheet);
        pages.push(page);
        if let Some(cp) = cut {
            cut_profiles.push(cp);
        }
    }

    // Every sheet in one file, to send.
    let pdf = out_dir.join(PDF);
    std::fs::write(&pdf, crate::pdf::pdf(&model_name, &pages.iter().collect::<Vec<_>>())).map_err(|e| format!("{}: {e}", pdf.display()))?;

    let manifest = PackageManifest { model: model_name, source, sheet_count: total_sheets, projection: opts.projection.name(), sheets, cut_profiles };
    // What the package last written here made and this one did not (a cut profile refused now,
    // a sheet of a part since removed) is of an earlier revision: a shop copying the folder must
    // not find it. Nothing the last manifest does not list is touched.
    let written: HashSet<&str> =
        manifest.sheets.iter().flat_map(|s| [Some(&s.svg), Some(&s.dxf), s.png.as_ref(), s.cut_profile_dxf.as_ref()]).flatten().map(String::as_str).collect();
    for stale in previous.iter().filter(|p| *p != PDF && !written.contains(p.as_str())) {
        let path = out_dir.join(stale);
        if path.symlink_metadata().is_ok_and(|m| !m.is_dir()) {
            std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    let manifest_json = serde_json::to_string_pretty(&manifest.to_json()).map_err(|e| format!("manifest.json: {e}"))?;
    write_text(&out_dir.join("manifest.json"), format!("{manifest_json}\n"))?;
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Audit P1-09: a refusal of what was cut at a coarse pitch is the answer, though a finer
    /// pitch, whose grid misses what the coarser one found, would cut; one of the grid or the
    /// pitch alone is refined past, and the last of those is told where none cuts.
    #[test]
    fn refinement_stops_at_a_refusal_of_what_was_cut() {
        let tried = std::cell::RefCell::new(Vec::new());
        let at = |answers: Vec<Result<&'static str, Refused>>| {
            tried.borrow_mut().clear();
            let mut answers = answers.into_iter();
            refine(&[0.4, 0.12, 0.06, 0.03], |p| {
                tried.borrow_mut().push(p);
                answers.next().unwrap()
            })
        };
        let refused = |cause, why: &str| Err(Refused::new(cause, why));
        assert_eq!(at(vec![refused(Cause::Part, "slit"), Ok("disc")]), Err("slit".to_string()));
        assert_eq!(*tried.borrow(), [0.4]);
        assert_eq!(at(vec![refused(Cause::Grid, "corner"), refused(Cause::Part, "slit"), Ok("disc")]), Err("slit".to_string()));
        assert_eq!(*tried.borrow(), [0.4, 0.12]);
        assert_eq!(at(vec![refused(Cause::Grid, "corner"), refused(Cause::Pitch, "open"), Ok("disc")]), Ok(("disc", 0.06)));
        let none = vec![refused(Cause::Grid, "a"), refused(Cause::Pitch, "b"), refused(Cause::Grid, "c"), refused(Cause::Pitch, "d")];
        assert_eq!(at(none), Err("d".to_string()));
        assert_eq!(*tried.borrow(), [0.4, 0.12, 0.06, 0.03]);
    }
}
