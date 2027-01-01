//! Chains of exact edge points made into drawn curves: true lines, arcs and circles where the
//! points lie on one to a tight tolerance, a polyline through the points elsewhere (an ellipse,
//! an involute). Corners are the meeting of the two curves either side, not a pixel's cut across
//! them, and pieces of one line or circle found apart are joined again.
//!
//! How a round-jointed stroke is cut into runs at its sharp turns, how a polyline is thinned, how
//! strokes are extended and cut to meet, and how arcs of one circle are told to span it follow
//! SolidCraft's `feature-drawing` (`stroke_runs`, `polyline_thin`, `paper_gaps`, `arc_span`; MIT
//! OR Apache-2.0), rewritten here for curves traced from a field (README.md).

use crate::edges::Chain;
use crate::geom::*;
use rayon::prelude::*;
use std::f64::consts::TAU;

/// A drawn curve of a view, in the view's own millimetres.
#[derive(Clone, Debug)]
pub struct Curve {
    pub prim: Prim,
    pub visible: bool,
    pub part: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct FitTol {
    /// How far a point may lie from the line or circle it is said to be on.
    pub exact: f64,
    /// The pitch of the rays the points came from.
    pub h: f64,
}

impl FitTol {
    pub(crate) fn line_tolerance(ext: f64) -> f64 {
        2e-7 * ext
    }

    const LINE_JOIN: f64 = 20.0;
    pub(crate) fn line_band(ext: f64) -> f64 {
        Self::LINE_JOIN * Self::line_tolerance(ext)
    }
}

pub(crate) const MIN_LINE: usize = 3;
const MIN_ARC: usize = 7;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Line,
    Arc,
    Free,
}

#[derive(Clone, Copy, Debug)]
struct Piece {
    kind: Kind,
    i0: usize,
    i1: usize,
}

impl Piece {
    /// The way the piece runs at its start, or at its end.
    fn heading(&self, pts: &[P], tol: &FitTol, start: bool) -> P {
        let (at, next) = if start { (self.i0, self.i0 + 1) } else { (self.i1, self.i1 - 1) };
        let chord = unit(if start { sub(pts[next], pts[at]) } else { sub(pts[at], pts[next]) });
        match (self.kind, arc_of(pts, self.i0, self.i1, tol)) {
            (Kind::Arc, Some((c, _))) => {
                let t = unit(perp(sub(pts[at], c)));
                if dot(t, chord) >= 0.0 { t } else { mul(t, -1.0) }
            }
            _ => chord,
        }
    }
}

/// The largest `j` up to `last` with `ok(j)`, given `ok(start)`: galloping, then bisection.
fn grow(start: usize, last: usize, ok: impl Fn(usize) -> bool) -> usize {
    let (mut lo, mut step) = (start, 1);
    while lo < last {
        let j = (lo + step).min(last);
        if ok(j) {
            (lo, step) = (j, step * 2);
        } else {
            let (mut a, mut b) = (lo, j);
            while b - a > 1 {
                let m = (a + b) / 2;
                if ok(m) { a = m } else { b = m }
            }
            return a;
        }
    }
    lo
}

fn line_ok(pts: &[P], i: usize, j: usize, tol: f64) -> bool {
    let d = sub(pts[j], pts[i]);
    let l = len(d);
    l > 0.0 && pts[i + 1..j].iter().all(|p| (cross(sub(*p, pts[i]), d) / l).abs() <= tol)
}

fn arc_of(pts: &[P], i: usize, j: usize, tol: &FitTol) -> Option<(P, f64)> {
    let (c, r) = circle_through(pts[i], pts[(i + j) / 2], pts[j])?;
    (r <= 2e4 * tol.h && pts[i..=j].iter().all(|p| (dist(*p, c) - r).abs() <= tol.exact)).then_some((c, r))
}

/// An open run of points cut into lines, arcs and what is neither.
fn pieces(pts: &[P], tol: &FitTol, closed: bool) -> Vec<Piece> {
    let last = pts.len() - 1;
    let (mut out, mut i): (Vec<Piece>, usize) = (Vec::new(), 0);
    while i < last {
        let jl = grow(i + 1, last, |j| line_ok(pts, i, j, tol.exact));
        let mut ja = if i + MIN_ARC - 1 <= last && arc_of(pts, i, i + MIN_ARC - 1, tol).is_some() { grow(i + MIN_ARC - 1, last, |j| arc_of(pts, i, j, tol).is_some()) } else { i };
        let mut line_wins = jl + 1 - i >= MIN_LINE && jl + 2 > ja;
        if i + 1 < last {
            // At a line-to-arc junction, the last point of the line can either poison `arc_of(i, ..)`
            // or form a tiny 3-point chord with the first two arc samples (`jl <= i + 3`) while the
            // true arc starts at `i + 1`. If skipping that single junction point unlocks a strictly
            // longer exact arc, emit a 1-segment transition so the next iteration fits the full arc.
            if (i == 0 || out.last().is_some_and(|p| p.kind == Kind::Line)) && (!line_wins || jl - i <= 3) && i + MIN_ARC <= last && arc_of(pts, i + 1, i + MIN_ARC, tol).is_some()
            {
                let ja1 = grow(i + MIN_ARC, last, |j| arc_of(pts, i + 1, j, tol).is_some());
                if ja1 >= ja + 2 && (!line_wins || ja1 >= jl + 2) {
                    ja = i;
                    line_wins = false;
                }
            }
            // At an arc-to-line tangent junction, the last point of the arc lies just off the
            // straight line so `line_ok(i, ..)` fails, letting a huge-radius arc swallow several
            // collinear points of the line. If skipping that single junction point unlocks a
            // strictly longer straight line, emit a 1-segment transition instead.
            if !line_wins && ja > i && (i == 0 || out.last().is_some_and(|p| p.kind == Kind::Arc)) && i + MIN_LINE <= last {
                let jl1 = grow(i + 2, last, |j| line_ok(pts, i + 1, j, tol.exact));
                if jl1 >= i + MIN_LINE && jl1 > ja {
                    ja = i;
                }
            }
        }
        let piece = if line_wins {
            Piece { kind: Kind::Line, i0: i, i1: jl }
        } else if ja > i {
            Piece { kind: Kind::Arc, i0: i, i1: ja }
        } else {
            Piece { kind: Kind::Free, i0: i, i1: i + 1 }
        };
        i = piece.i1;
        out.push(piece);
    }
    // Arcs that run on into one another without a corner are no arcs: a curve that is neither
    // line nor circle (an ellipse, an involute), matched a stretch at a time. Two pieces that
    // together lie on one exact circle (e.g. a circular arc split near tangency) stay arcs.
    let smooth = |a: &Piece, b: &Piece| dot(a.heading(pts, tol, false), b.heading(pts, tol, true)) > 6f64.to_radians().cos();
    let on_one_circle = |a: &Piece, b: &Piece| -> bool {
        let (lo, hi) = (a.i0.min(b.i0), a.i1.max(b.i1));
        let near = 20.0 * tol.exact;
        circle_fit(&pts[lo..=hi]).is_some_and(|(c, r)| r <= 2e4 * tol.h && pts[lo..=hi].iter().all(|p| (dist(*p, c) - r).abs() <= near))
    };
    // On a closed loop whose silhouette is >= 95% one exact circle with only a tiny tangent-junction
    // deviation (<= 0.25 * tol.h, e.g. a cam lobe meeting a cylinder at G1 tangency), protect the
    // circle's true arcs from domino-demotion while leaving ellipses and helical thread projections
    // completely untouched.
    let n = out.len();
    let mut free: Vec<bool> = out.iter().map(|p| p.kind == Kind::Free).collect();
    let mut protected = vec![false; n];
    if closed
        && pts.len() >= 60
        && let Some((c, r)) = out.iter().filter(|p| p.kind == Kind::Arc && p.i1 - p.i0 >= 20).max_by_key(|p| p.i1 - p.i0).and_then(|p| circle_fit(&pts[p.i0..=p.i1]))
        && r > 1e-9
        && r <= 2e4 * tol.h
    {
        let near = 20.0 * tol.exact;
        let on_circle = pts.iter().filter(|&&p| (dist(p, c) - r).abs() <= near).count();
        let max_dev = pts.iter().map(|&p| (dist(p, c) - r).abs()).fold(0.0_f64, f64::max);
        if on_circle * 100 >= 95 * pts.len() && max_dev <= 0.25 * tol.h {
            for (k, p) in out.iter().enumerate() {
                if p.kind == Kind::Arc && pts[p.i0..=p.i1].iter().all(|&q| (dist(q, c) - r).abs() <= near) {
                    protected[k] = true;
                }
            }
        }
    }
    for k in 0..n {
        if out[k].kind != Kind::Arc {
            continue;
        }
        // The next curve after it, past a pixel's cut across a junction.
        let next = (k + 1..n).find(|&m| !(out[m].kind == Kind::Free && out[m].i1 == out[m].i0 + 1));
        let joined = |m: usize| out[m].kind == Kind::Arc || (out[m].kind == Kind::Free && out[m].i1 > out[m].i0 + 1);
        if let Some(m) = next
            && joined(m)
            && smooth(&out[k], &out[m])
            && !on_one_circle(&out[k], &out[m])
        {
            // A short transition piece bridging an exact arc into a tangent straight line or into
            // another arc on the exact same circle is a junction glitch, not an ellipse/involute:
            // keep the true circular arc(s) and demote only the transition piece.
            let line_after = m + 1 < n && out[m + 1].kind == Kind::Line;
            let line_before = k > 0 && out[k - 1].kind == Kind::Line;
            let short_free_after = out[m].kind == Kind::Free && out[m].i1 - out[m].i0 <= 4 && line_after;
            if protected[k] || (out[k].i1 - out[k].i0 >= 20 && out[m].i1 - out[m].i0 <= 12 && line_after) || short_free_after {
                (k + 1..=m).filter(|&x| !protected[x]).for_each(|x| free[x] = true);
            } else if out[m].kind == Kind::Arc && (protected[m] || (out[m].i1 - out[m].i0 >= 20 && out[k].i1 - out[k].i0 <= 12 && line_before)) {
                (k..m).filter(|&x| !protected[x]).for_each(|x| free[x] = true);
            } else {
                (k..=m).filter(|&x| !protected[x]).for_each(|x| free[x] = true);
            }
        }
        let short_free_from_line = k >= 2 && out[k - 1].kind == Kind::Free && out[k - 1].i1 - out[k - 1].i0 <= 4 && out[k - 2].kind == Kind::Line;
        if k > 0
            && !protected[k]
            && out[k - 1].kind == Kind::Free
            && out[k - 1].i1 > out[k - 1].i0 + 1
            && !short_free_from_line
            && smooth(&out[k - 1], &out[k])
            && !on_one_circle(&out[k], &out[k - 1])
        {
            free[k] = true;
        }
    }
    let mut merged: Vec<Piece> = Vec::new();
    for (piece, free) in out.into_iter().zip(free) {
        let piece = if free { Piece { kind: Kind::Free, ..piece } } else { piece };
        match merged.last_mut() {
            Some(prev) if prev.kind == Kind::Free && piece.kind == Kind::Free => prev.i1 = piece.i1,
            _ => merged.push(piece),
        }
    }
    merged
}

/// A curve in the order its chain runs.
#[derive(Clone, Debug)]
struct Seg {
    prim: Prim,
    /// An arc run clockwise: from its `a1` to its `a0`.
    rev: bool,
}

impl Seg {
    /// Move the curve's start (or its end) to a point of its carrier. False where it cannot.
    fn set(&mut self, start: bool, p: P) -> bool {
        match &mut self.prim {
            Prim::Line { a, b } => {
                *(if start { a } else { b }) = p;
                true
            }
            Prim::Arc { c, a0, a1, .. } => {
                let (ang, sweep) = (angle_of(*c, p), *a1 - *a0);
                // The end moved is the arc's a0 or its a1; keep the sweep nearest what it was.
                let low = start != self.rev;
                let mut s = if low { (*a1 - ang).rem_euclid(TAU) } else { (ang - *a0).rem_euclid(TAU) };
                if s - sweep > TAU / 2.0 {
                    s -= TAU;
                } else if sweep - s > TAU / 2.0 {
                    s += TAU;
                }
                if !(s > 1e-9 && s <= TAU) {
                    return false;
                }
                if low {
                    *a0 = *a1 - s
                } else {
                    *a1 = *a0 + s
                }
                true
            }
            Prim::Poly { pts, .. } => {
                if start {
                    pts.insert(0, p)
                } else {
                    pts.push(p)
                }
                true
            }
            Prim::Circle { .. } => false,
        }
    }
}

fn seg_of(pts: &[P], piece: &Piece) -> Seg {
    let run = &pts[piece.i0..=piece.i1];
    let (a, b) = (run[0], run[run.len() - 1]);
    match piece.kind {
        Kind::Line => Seg { prim: Prim::Line { a, b }, rev: false },
        Kind::Free => Seg { prim: Prim::Poly { pts: run.to_vec(), closed: false }, rev: false },
        Kind::Arc => {
            let (c, r) = circle_fit(run).or_else(|| circle_through(a, run[run.len() / 2], b)).expect("an arc's points are not in line");
            let ccw = cross(sub(run[run.len() / 2], a), sub(b, run[run.len() / 2])) > 0.0;
            let on = |p: P| Carrier::Circle { c, r }.foot(p);
            Seg { prim: Prim::arc(c, r, on(a), on(b), ccw), rev: !ccw }
        }
    }
}

/// One chain as curves in order, corners made exact.
pub fn fit_chain(pts: &[P], closed: bool, tol: &FitTol) -> Vec<Prim> {
    if pts.len() < 2 {
        return Vec::new();
    }
    if closed
        && pts.len() >= MIN_ARC
        && let Some((c, r)) = circle_fit(pts)
        && pts.iter().all(|p| (dist(*p, c) - r).abs() <= tol.exact)
    {
        return vec![Prim::Circle { c, r }];
    }
    let mut run = pts.to_vec();
    if closed {
        // Start a loop where its first curve ends, so no curve is cut by the start.
        let first = pieces(&run, tol, true).first().map_or(0, |p| p.i1).min(run.len() - 1);
        run.rotate_left(first);
        run.push(run[0]);
    }
    let found = pieces(&run, tol, closed);
    let mut segs: Vec<Option<Seg>> = found.iter().map(|p| Some(seg_of(&run, p))).collect();
    // A short free piece between two fitted curves is either a two-point pixel cut across a sharp
    // corner, or a demoted line-arc tangent transition whose points already lie on the two
    // extended curves once they meet.
    let n = segs.len();
    let reach = 2.5 * tol.h;
    for k in 0..n {
        let (before, after) = if closed { ((k + n - 1) % n, (k + 1) % n) } else { (k.wrapping_sub(1), k + 1) };
        if found[k].kind != Kind::Free || before >= n || after >= n || before == after || before == k {
            continue;
        }
        let is_corner_cut = found[k].i1 == found[k].i0 + 1;
        if !is_corner_cut && found[k].i1 - found[k].i0 > 12 {
            continue;
        }
        let (Some(a), Some(b)) = (&segs[before], &segs[after]) else { continue };
        let (Some(ca), Some(cb)) = (a.prim.carrier(), b.prim.carrier()) else { continue };
        let (p, q) = (run[found[k].i0], run[found[k].i1]);
        let Some(x) = ca.meet(&cb, lerp(p, q, 0.5), 50.0 * tol.exact) else { continue };
        let near = if is_corner_cut { dist(x, p) <= reach && dist(x, q) <= reach } else { dist(x, p) <= 12.0 * tol.h && dist(x, q) <= 12.0 * tol.h };
        if near {
            let (mut a, mut b) = (a.clone(), b.clone());
            if a.set(false, x) && b.set(true, x) && (is_corner_cut || run[found[k].i0..=found[k].i1].iter().all(|&pt| a.prim.distance(pt).min(b.prim.distance(pt)) <= tol.exact)) {
                (segs[before], segs[after], segs[k]) = (Some(a), Some(b), None);
            }
        }
    }
    segs.into_iter().flatten().map(|s| s.prim).collect()
}

/// Every chain fitted, loose ends drawn on to the curve they stop short of, and pieces of one
/// line or one circle joined.
pub fn vectorize(chains: &[Chain], tol: &FitTol) -> Vec<Curve> {
    let mut curves: Vec<Curve> =
        chains.par_iter().flat_map_iter(|c| fit_chain(&c.pts, c.closed, tol).into_iter().map(|prim| Curve { prim, visible: c.visible, part: c.part })).collect();
    snap_ends(&mut curves, tol);
    let mut out = merge_lines(&curves, tol);
    out.extend(merge_arcs(&curves, tol));
    for c in curves {
        if let Prim::Poly { pts, closed } = &c.prim {
            // Specks: a couple of points with nothing either side.
            if c.prim.length() < 1.2 * tol.h {
                continue;
            }
            let keep = thinned(pts, 0.02 * tol.h);
            out.push(Curve { prim: Prim::Poly { pts: keep.into_iter().map(|i| pts[i]).collect(), closed: *closed }, ..c });
        }
    }
    out
}

/// Every tangent-edge chain fitted, loose ends snapped cleanly onto visible object edges, and
/// tiny specks or curves already covered by a visible object edge dropped.
pub fn vectorize_tangents(chains: &[Chain], object_curves: &[Curve], tol: &FitTol) -> Vec<Curve> {
    if chains.is_empty() {
        return Vec::new();
    }
    let mut curves = vectorize(chains, tol);
    let visible: Vec<&Curve> = object_curves.iter().filter(|c| c.visible).collect();
    let vis_boxes: Vec<(P, P)> = visible.iter().map(|c| c.prim.bbox()).collect();
    let reach = 3.0 * tol.h;
    // Snap loose ends of tangent lines/arcs onto visible object edges they stop just short of.
    for c in &mut curves {
        let (Some(carrier), Some((a, b))) = (c.prim.carrier(), c.prim.ends()) else { continue };
        for (start, e) in [(true, a), (false, b)] {
            let mut best: Option<(f64, P)> = None;
            for (j, other) in visible.iter().enumerate() {
                let (lo, hi) = vis_boxes[j];
                if e[0] < lo[0] - reach || e[0] > hi[0] + reach || e[1] < lo[1] - reach || e[1] > hi[1] + reach {
                    continue;
                }
                if other.prim.ends().is_some_and(|(p, q)| dist(p, e) < 1e-9 || dist(q, e) < 1e-9) {
                    best = Some((0.0, e));
                    break;
                }
                let Some(x) = other.prim.carrier().and_then(|oc| carrier.meet(&oc, e, 50.0 * tol.exact)) else { continue };
                let d = dist(x, e);
                if d <= reach && other.prim.spans(x, tol.h) && best.is_none_or(|b| d < b.0) {
                    best = Some((d, x));
                }
            }
            if let Some((d, x)) = best
                && d > 0.0
            {
                let (a, b) = c.prim.ends().unwrap();
                if dist(x, if start { b } else { a }) >= tol.h {
                    let mut seg = Seg { prim: c.prim.clone(), rev: false };
                    if seg.set(start, x) {
                        c.prim = seg.prim;
                    }
                }
            }
        }
    }
    let cover_tol = 0.5 * tol.h;
    let covered = |p: P| visible.iter().any(|v| v.prim.distance(p) <= cover_tol);
    curves.retain(|c| {
        if c.prim.length() < 2.0 * tol.h {
            return false;
        }
        // Drop any tangent curve lying entirely on top of an already-drawn visible object edge.
        let samples: Vec<P> = match &c.prim {
            Prim::Line { a, b } => vec![*a, lerp(*a, *b, 0.25), lerp(*a, *b, 0.5), lerp(*a, *b, 0.75), *b],
            Prim::Arc { c: o, r, a0, a1 } => [0.0, 0.25, 0.5, 0.75, 1.0].into_iter().map(|t| polar(*o, *r, a0 + t * (a1 - a0))).collect(),
            Prim::Circle { c: o, r } => (0..8).map(|k| polar(*o, *r, TAU * k as f64 / 8.0)).collect(),
            Prim::Poly { pts, .. } => {
                if pts.len() <= 5 {
                    pts.clone()
                } else {
                    [0, pts.len() / 4, pts.len() / 2, (3 * pts.len()) / 4, pts.len() - 1].into_iter().map(|i| pts[i]).collect()
                }
            }
        };
        !samples.iter().all(|&p| covered(p))
    });
    curves
}

/// A fitted curve whose end stops within a couple of pixels of another curve (a T, a corner
/// three edges share) is extended or trimmed to where their carriers meet.
fn snap_ends(curves: &mut [Curve], tol: &FitTol) {
    let reach = 2.5 * tol.h;
    let boxes: Vec<(P, P)> = curves.iter().map(|c| c.prim.bbox()).collect();
    let moves: Vec<(usize, bool, P)> = (0..curves.len())
        .into_par_iter()
        .flat_map_iter(|i| {
            let mut found = Vec::new();
            let (Some(carrier), Some((a, b))) = (curves[i].prim.carrier(), curves[i].prim.ends()) else { return found };
            for (start, e) in [(true, a), (false, b)] {
                let mut best: Option<(f64, P)> = None;
                for j in 0..curves.len() {
                    let (lo, hi) = boxes[j];
                    let far = 12.0 * tol.h;
                    if j == i || e[0] < lo[0] - far || e[0] > hi[0] + far || e[1] < lo[1] - far || e[1] > hi[1] + far {
                        continue;
                    }
                    let other = &curves[j].prim;
                    // Already met: an end shared with a neighbour.
                    if other.ends().is_some_and(|(p, q)| dist(p, e) < 1e-9 || dist(q, e) < 1e-9) {
                        best = Some((0.0, e));
                        break;
                    }
                    let Some(x) = other.carrier().and_then(|c| carrier.meet(&c, e, 50.0 * tol.exact)) else { continue };
                    let d = dist(x, e);
                    // An arc running tangent into an edge is lost under it for longer than a
                    // corner is: while the two are within a pixel, rays see one edge. It is
                    // drawn on as far as that can be.
                    let near = if other.distance(e) <= 1.5 * tol.h { 12.0 * tol.h } else { reach };
                    if d <= near && other.spans(x, tol.h) && best.is_none_or(|b| d < b.0) {
                        best = Some((d, x));
                    }
                }
                if let Some((d, x)) = best
                    && d > 0.0
                {
                    found.push((i, start, x));
                }
            }
            found
        })
        .collect();
    for (i, start, x) in moves {
        let (a, b) = curves[i].prim.ends().unwrap();
        // Never fold a curve onto itself.
        if dist(x, if start { b } else { a }) < tol.h {
            continue;
        }
        // An arc's prim runs counter-clockwise from its start.
        let mut seg = Seg { prim: curves[i].prim.clone(), rev: false };
        if seg.set(start, x) {
            curves[i].prim = seg.prim;
        }
    }
}

/// Lines on one carrier joined where they touch or lie within a pixel and a half; a hidden line
/// gives way where a visible one covers it.
// A NaN direction is not folded, as `contains` would fold it.
#[allow(clippy::manual_range_contains)]
fn merge_lines(curves: &[Curve], tol: &FitTol) -> Vec<Curve> {
    struct L {
        theta: f64,
        rho: f64,
        t: (f64, f64),
        visible: bool,
        part: u16,
    }
    let mut lines: Vec<L> = curves
        .iter()
        .filter_map(|c| {
            let Prim::Line { a, b } = c.prim else { return None };
            let mut d = unit(sub(b, a));
            let mut theta = d[1].atan2(d[0]);
            // Directions fold to [0, pi), with those a hair under pi folded to 0.
            if theta < -1e-7 || theta >= std::f64::consts::PI - 1e-7 {
                d = mul(d, -1.0);
                theta = d[1].atan2(d[0]);
            }
            let (ta, tb) = (dot(a, d), dot(b, d));
            (dist(a, b) > 1e-9).then(|| L { theta, rho: cross(d, a), t: (ta.min(tb), ta.max(tb)), visible: c.visible, part: c.part })
        })
        .collect();
    lines.sort_by(|a, b| a.theta.total_cmp(&b.theta));
    let join = 1.5 * tol.h;
    let near = FitTol::LINE_JOIN * tol.exact;
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        // Lines of one direction, then of one offset.
        let mut j = i + 1;
        while j < lines.len() && lines[j].theta - lines[j - 1].theta <= 1e-6 {
            j += 1;
        }
        let group = &mut lines[i..j];
        group.sort_by(|a, b| a.rho.total_cmp(&b.rho));
        let mut k = 0;
        while k < group.len() {
            let mut m = k + 1;
            while m < group.len() && group[m].rho - group[m - 1].rho <= near {
                m += 1;
            }
            let same = &group[k..m];
            let (theta, rho) = (same[0].theta, same.iter().map(|l| l.rho).sum::<f64>() / same.len() as f64);
            let d = [theta.cos(), theta.sin()];
            let at = |t: f64| add(mul(d, t), mul(perp(d), rho));
            let spans = |visible: bool| -> Vec<(f64, f64, u16)> {
                let mut s: Vec<(f64, f64, u16)> = same.iter().filter(|l| l.visible == visible).map(|l| (l.t.0, l.t.1, l.part)).collect();
                s.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut merged: Vec<(f64, f64, u16)> = Vec::new();
                for x in s {
                    match merged.last_mut() {
                        Some(last) if x.0 <= last.1 + join => last.1 = last.1.max(x.1),
                        _ => merged.push(x),
                    }
                }
                merged
            };
            let seen = spans(true);
            for &(a, b, part) in &seen {
                out.push(Curve { prim: Prim::Line { a: at(a), b: at(b) }, visible: true, part });
            }
            for (mut a, b, part) in spans(false) {
                for &(x, y, _) in &seen {
                    if y <= a || x >= b {
                        continue;
                    }
                    if x - a > join {
                        out.push(Curve { prim: Prim::Line { a: at(a), b: at(x) }, visible: false, part });
                    }
                    a = y;
                }
                if b - a > join {
                    out.push(Curve { prim: Prim::Line { a: at(a), b: at(b) }, visible: false, part });
                }
            }
            k = m;
        }
        i = j;
    }
    out
}

/// Arcs of one circle joined where they touch or nearly do; arcs that together go all the way
/// round become the circle.
fn merge_arcs(curves: &[Curve], tol: &FitTol) -> Vec<Curve> {
    let mut arcs: Vec<(P, f64, f64, f64, bool, u16)> = Vec::new();
    let mut out = Vec::new();
    for c in curves {
        match c.prim {
            Prim::Arc { c: o, r, a0, a1 } => arcs.push((o, r, a0, a1, c.visible, c.part)),
            Prim::Circle { .. } => out.push(c.clone()),
            _ => {}
        }
    }
    // Longest first: the longest arc of a circle knows it best.
    arcs.sort_by(|a, b| (b.1 * (b.3 - b.2)).total_cmp(&(a.1 * (a.3 - a.2))));
    let near = 20.0 * tol.exact;
    let mut used = vec![false; arcs.len()];
    for i in 0..arcs.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let (o, r, _, _, visible, part) = arcs[i];
        let join = 1.5 * tol.h / r;
        let mut spans = vec![(arcs[i].2, arcs[i].3)];
        for j in i + 1..arcs.len() {
            let (c2, r2, b0, b1, v2, _) = arcs[j];
            if used[j] || v2 != visible || (r2 - r).abs() > r * 0.05 + near {
                continue;
            }
            // On the same circle: its ends and its middle lie on it.
            let on = [b0, 0.5 * (b0 + b1), b1].iter().all(|&a| (dist(polar(c2, r2, a), o) - r).abs() <= near);
            if on {
                used[j] = true;
                let p = polar(c2, r2, b0);
                let s = angle_of(o, p);
                spans.push((s, s + (b1 - b0)));
            }
        }
        // Angles about the first arc's start, merged round the circle.
        let base = spans[0].0;
        let flat = spans.iter().map(|&(a, b)| ((a - base).rem_euclid(TAU), (a - base).rem_euclid(TAU) + (b - a))).collect();
        let mut merged = union_spans(flat, join);
        // The last span may run on past a turn into the first.
        if merged.len() > 1 && merged[merged.len() - 1].1 + join >= TAU + merged[0].0 {
            let last = merged.pop().unwrap();
            merged[0].0 = last.0 - TAU;
        }
        for (a, b) in merged {
            let prim = if b - a >= TAU - join { Prim::Circle { c: o, r } } else { Prim::Arc { c: o, r, a0: base + a, a1: base + b.min(a + TAU) } };
            out.push(Curve { prim, visible, part });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOL: FitTol = FitTol { exact: 1e-6, h: 0.2 };

    /// Points where a curve's stretches cross the lines of a grid `h` apart, in order: what a
    /// scan gives.
    fn crossings(path: &[Prim], h: f64) -> Vec<P> {
        let mut out: Vec<P> = Vec::new();
        for prim in path {
            let fine: Vec<P> = match prim {
                Prim::Line { a, b } => {
                    let n = (dist(*a, *b) / 1e-3).ceil() as usize;
                    (0..=n).map(|i| lerp(*a, *b, i as f64 / n as f64)).collect()
                }
                _ => prim.sampled(1e-3),
            };
            for w in fine.windows(2) {
                for k in 0..2 {
                    let (a, b) = (w[0][k] / h + 0.317, w[1][k] / h + 0.317);
                    if a.floor() != b.floor() {
                        let line = (a.max(b).floor() - 0.317) * h;
                        let t = (line - w[0][k]) / (w[1][k] - w[0][k]);
                        // The crossing on the exact curve, not on its fine chord.
                        let p = lerp(w[0], w[1], t);
                        out.push(prim.carrier().map_or(p, |c| c.foot(p)));
                    }
                }
            }
        }
        out
    }

    #[test]
    fn a_rectangle_is_four_lines_with_exact_corners() {
        let corners = [[0.03, 0.01], [30.03, 0.01], [30.03, 12.01], [0.03, 12.01]];
        let sides: Vec<Prim> = (0..4).map(|i| Prim::Line { a: corners[i], b: corners[(i + 1) % 4] }).collect();
        let pts = crossings(&sides, TOL.h);
        let fitted = fit_chain(&pts, true, &TOL);
        assert_eq!(fitted.len(), 4, "{fitted:?}");
        for prim in &fitted {
            let Prim::Line { a, b } = prim else { panic!("{prim:?}") };
            for end in [a, b] {
                assert!(corners.iter().any(|c| dist(*c, *end) < 1e-9), "{end:?} is no corner");
            }
        }
    }

    #[test]
    fn a_circle_is_a_circle_and_a_slot_is_two_lines_and_two_arcs() {
        let circle = [Prim::Circle { c: [4.2, -1.3], r: 2.75 }];
        let fitted = fit_chain(&crossings(&circle, TOL.h), true, &TOL);
        let [Prim::Circle { c, r }] = fitted[..] else { panic!("{fitted:?}") };
        assert!(dist(c, [4.2, -1.3]) < 1e-9 && (r - 2.75).abs() < 1e-9);

        let slot = [
            Prim::Line { a: [0.0, -3.0], b: [20.0, -3.0] },
            Prim::arc([20.0, 0.0], 3.0, [20.0, -3.0], [20.0, 3.0], true),
            Prim::Line { a: [20.0, 3.0], b: [0.0, 3.0] },
            Prim::arc([0.0, 0.0], 3.0, [0.0, 3.0], [0.0, -3.0], true),
        ];
        let fitted = fit_chain(&crossings(&slot, TOL.h), true, &TOL);
        let lines = fitted.iter().filter(|p| matches!(p, Prim::Line { .. })).count();
        let arcs: Vec<(P, f64, f64)> = fitted.iter().filter_map(|p| if let Prim::Arc { c, r, a0, a1 } = p { Some((*c, *r, a1 - a0)) } else { None }).collect();
        assert_eq!((lines, arcs.len()), (2, 2), "{fitted:?}");
        for (c, r, sweep) in arcs {
            assert!((r - 3.0).abs() < 1e-6 && c[1].abs() < 1e-6 && (sweep - TAU / 2.0).abs() < 1e-3, "{c:?} {r} {sweep}");
        }
        let total: f64 = fitted.iter().map(Prim::length).sum();
        assert!((total - (40.0 + TAU * 3.0)).abs() < 1e-3, "{total}");
    }

    #[test]
    fn an_ellipse_stays_a_polyline_through_its_points() {
        let pts: Vec<P> = (0..400).map(|i| [10.0 * (TAU * i as f64 / 400.0).cos(), 4.0 * (TAU * i as f64 / 400.0).sin()]).collect();
        let fitted = fit_chain(&pts, true, &TOL);
        assert!(fitted.iter().all(|p| !matches!(p, Prim::Circle { .. })));
        let total: f64 = fitted.iter().map(Prim::length).sum();
        // Ramanujan's perimeter of the 10 x 4 ellipse.
        let (a, b) = (10.0f64, 4.0f64);
        let ram = std::f64::consts::PI * (3.0 * (a + b) - ((3.0 * a + b) * (a + 3.0 * b)).sqrt());
        assert!((total - ram).abs() < 0.02, "{total} vs {ram}");
    }

    #[test]
    fn pieces_of_one_line_and_one_circle_are_joined_and_a_t_is_closed() {
        let chain = |pts: Vec<P>, visible: bool| Chain { pts, closed: false, visible, part: 0 };
        let dots = |a: P, b: P| -> Vec<P> { (0..=40).map(|i| lerp(a, b, i as f64 / 40.0)).collect() };
        let arc = |a0: f64, a1: f64| -> Vec<P> { (0..=60).map(|i| polar([50.0, 50.0], 6.0, a0 + (a1 - a0) * i as f64 / 60.0)).collect() };
        let chains = [
            // A bar in two pieces a fifth of a millimetre apart, and a stem that stops short of it.
            chain(dots([0.0, 0.0], [9.9, 0.0]), true),
            chain(dots([10.1, 0.0], [20.0, 0.0]), true),
            chain(dots([10.0, 0.3], [10.0, 8.0]), true),
            // A circle found as three arcs.
            chain(arc(0.0, 2.0), true),
            chain(arc(2.0, 4.5), true),
            chain(arc(4.5, TAU), true),
        ];
        let curves = vectorize(&chains, &TOL);
        let lines: Vec<(P, P)> = curves.iter().filter_map(|c| if let Prim::Line { a, b } = c.prim { Some((a, b)) } else { None }).collect();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines.iter().any(|(a, b)| dist(*a, [0.0, 0.0]) < 1e-9 && dist(*b, [20.0, 0.0]) < 1e-9));
        assert!(lines.iter().any(|(a, b)| dist(*a, [10.0, 0.0]) < 1e-9 && dist(*b, [10.0, 8.0]) < 1e-9), "{lines:?}");
        let circles: Vec<&Curve> = curves.iter().filter(|c| matches!(c.prim, Prim::Circle { .. })).collect();
        assert_eq!(circles.len(), 1);
    }

    #[test]
    fn a_hidden_line_gives_way_under_a_visible_one() {
        let dots = |a: P, b: P| -> Vec<P> { (0..=40).map(|i| lerp(a, b, i as f64 / 40.0)).collect() };
        let chains = [
            Chain { pts: dots([0.0, 0.0], [30.0, 0.0]), closed: false, visible: false, part: 0 },
            Chain { pts: dots([10.0, 0.0], [20.0, 0.0]), closed: false, visible: true, part: 0 },
        ];
        let curves = vectorize(&chains, &TOL);
        let hidden: Vec<(P, P)> = curves.iter().filter(|c| !c.visible).filter_map(|c| c.prim.ends()).collect();
        assert_eq!(hidden.len(), 2, "{hidden:?}");
        assert!(hidden.iter().any(|(a, b)| a[0].abs() < 1e-9 && (b[0] - 10.0).abs() < 1e-9));
        assert!(hidden.iter().any(|(a, b)| (a[0] - 20.0).abs() < 1e-9 && (b[0] - 30.0).abs() < 1e-9));
    }

    #[test]
    fn small_fillet_rounded_rect_resolves_to_exact_lines_and_arcs_across_pitches() {
        // Mirrors the 47.4 x 28.4 R1.0 IEC C14 cutout in 07-mains-power-junction-box: an arc-to-line
        // tangent junction point barely off the straight wall used to let a huge-radius fake arc
        // swallow collinear line samples and demote the R1.0 corner arc to a polyline.
        let (hx, hy, r) = (23.7_f64, 14.2_f64, 1.0_f64);
        let rrect = [
            Prim::Line { a: [-hx + r, -hy], b: [hx - r, -hy] },
            Prim::arc([hx - r, -hy + r], r, [hx - r, -hy], [hx, -hy + r], true),
            Prim::Line { a: [hx, -hy + r], b: [hx, hy - r] },
            Prim::arc([hx - r, hy - r], r, [hx, hy - r], [hx - r, hy], true),
            Prim::Line { a: [hx - r, hy], b: [-hx + r, hy] },
            Prim::arc([-hx + r, hy - r], r, [-hx + r, hy], [-hx, hy - r], true),
            Prim::Line { a: [-hx, hy - r], b: [-hx, -hy + r] },
            Prim::arc([-hx + r, -hy + r], r, [-hx, -hy + r], [-hx + r, -hy], true),
        ];
        for h in [0.12_f64, 0.16, 0.20, 0.24] {
            let tol = FitTol { exact: 2e-7 * 290.0, h };
            let pts = crossings(&rrect, h);
            let fitted = fit_chain(&pts, true, &tol);
            let lines = fitted.iter().filter(|p| matches!(p, Prim::Line { .. })).count();
            let arcs: Vec<f64> = fitted.iter().filter_map(|p| if let Prim::Arc { r, .. } = p { Some(*r) } else { None }).collect();
            let polys = fitted.iter().filter(|p| matches!(p, Prim::Poly { .. })).count();
            assert_eq!((lines, arcs.len(), polys), (4, 4, 0), "h={h}: {fitted:?}");
            for ar in arcs {
                assert!((ar - r).abs() < 1e-4, "h={h}: r={ar}");
            }
        }
    }
}
