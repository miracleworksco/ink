//! Exact 2D outlines of std's timing pulley teeth and synchronous belts.
//!
//! std writes both as fields that fold the plane into sectors or path pieces (`atan2`, `mod`):
//! `timing-teeth-2d` reads each point in the frame of its nearest groove, `belt-along-pieces`
//! places each belt tooth whole and unbent at its station. Every piece of either is a rigid
//! copy of a line + arc outline, so the result is a line + arc profile built here from the
//! same numbers, exactly as std draws it.

use std::f64::consts::{PI, TAU};

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcore_ops::boolean::BooleanOp;

use crate::brep_ops as ops;

/// Twice the signed area a segment adds to its loop's (`∮ x dy − y dx`).
fn seg_area2(s: &Seg2) -> f64 {
    match *s {
        Seg2::Line { a, b } => a.x * b.y - a.y * b.x,
        Seg2::Arc { center: c, radius: r, start, sweep } => {
            let e = start + sweep;
            r * c.x * (e.sin() - start.sin()) - r * c.y * (e.cos() - start.cos()) + r * r * sweep
        }
        _ => 0.0,
    }
}

fn loop_area(l: &Loop2) -> f64 {
    0.5 * l.segs.iter().map(seg_area2).sum::<f64>()
}

/// `l` turned counter-clockwise (`ccw`) or clockwise.
fn oriented(l: Loop2, ccw: bool) -> Loop2 {
    if (loop_area(&l) > 0.0) == ccw { l } else { ops::reverse_loop2(&l) }
}

fn v(x: f64, y: f64) -> Vec2 {
    Vec2::new(x, y)
}

/// The arc about `c` from `a` to `b`, turning counter-clockwise if `ccw` (less than a turn).
fn arc(c: Vec2, a: Vec2, b: Vec2, ccw: bool) -> Seg2 {
    let s = (a.y - c.y).atan2(a.x - c.x);
    let e = (b.y - c.y).atan2(b.x - c.x);
    let mut sweep = e - s;
    if ccw {
        while sweep <= 0.0 {
            sweep += TAU;
        }
    } else {
        while sweep >= 0.0 {
            sweep -= TAU;
        }
    }
    let radius = 0.5 * ((a.x - c.x).hypot(a.y - c.y) + (b.x - c.x).hypot(b.y - c.y));
    Seg2::Arc { center: c, radius, start: s, sweep }
}

/// Places a profile: `(x, y)` goes to `o + x·ex + y·ey`, `ex` and `ey` orthonormal.
fn place(regs: &[Region2], o: [f64; 2], ex: [f64; 2], ey: [f64; 2]) -> Vec<Region2> {
    let mirror = ex[0] * ey[1] - ex[1] * ey[0] < 0.0;
    let rot = ex[1].atan2(ex[0]);
    ops::transform_regions(regs, move |p: Vec2| v(o[0] + p.x * ex[0] + p.y * ey[0], o[1] + p.x * ex[1] + p.y * ey[1]), rot, mirror)
}

/// Every point where a segment of `regs` comes closest to the origin, the least distance.
fn min_dist_to_origin(regs: &[Region2]) -> f64 {
    let mut best = f64::INFINITY;
    for r in regs {
        for l in r.loops() {
            for s in &l.segs {
                let d = match *s {
                    Seg2::Line { a, b } => {
                        let (dx, dy) = (b.x - a.x, b.y - a.y);
                        let t = (-(a.x * dx + a.y * dy) / (dx * dx + dy * dy).max(1e-300)).clamp(0.0, 1.0);
                        (a.x + t * dx).hypot(a.y + t * dy)
                    }
                    Seg2::Arc { center: c, radius, start, sweep } => {
                        let ends = [start, start + sweep].map(|t| (c.x + radius * t.cos()).hypot(c.y + radius * t.sin()));
                        let mut d = ends[0].min(ends[1]);
                        // The nearest point of the whole circle, where the arc holds it.
                        let toward = (-c.y).atan2(-c.x);
                        let (lo, hi) = if sweep >= 0.0 { (start, start + sweep) } else { (start + sweep, start) };
                        let k = ((lo - toward) / TAU).ceil();
                        if toward + k * TAU <= hi {
                            d = d.min((c.x.hypot(c.y) - radius).abs());
                        }
                        d
                    }
                    _ => 0.0,
                };
                best = best.min(d);
            }
        }
    }
    best
}

/// std's `(timing-teeth-2d n tip root groove turn)`: `n` copies of `groove` (x across, y inward
/// from `tip`), each folded into its own sector, cut into the disc of radius `tip`, and the disc
/// of radius `root` added back. Groove k is centred at `turn + (2k + 1)·180/n` degrees; std reads
/// a point at angle δ from it at `(−r sin δ, tip − r cos δ)`, a rigid (mirroring) placement.
pub fn timing_teeth_2d(n: f64, tip: f64, root: f64, groove: &[Region2], turn_deg: f64) -> Result<Vec<Region2>, String> {
    if !(n >= 3.0 && n == n.floor() && n <= 1000.0) {
        return Err(format!("timing-teeth-2d of {n} teeth is not replayed: only a whole number of at least 3"));
    }
    if !(tip > 0.0 && root >= 0.0 && root <= tip) {
        return Err(format!("timing-teeth-2d needs 0 <= root <= tip, got root {root}, tip {tip}"));
    }
    let k_n = n as usize;
    let half = PI / n;
    let turn = turn_deg.to_radians();
    let far = 3.0 * tip / half.cos();
    let mut cuts: Vec<Region2> = Vec::new();
    for k in 0..k_n {
        let th = turn + (2 * k + 1) as f64 * half;
        let (e, t) = ([th.cos(), th.sin()], [-th.sin(), th.cos()]);
        // (u, v) -> (tip − v)·e − u·t
        let g = place(groove, [tip * e[0], tip * e[1]], [-t[0], -t[1]], [-e[0], -e[1]]);
        let (a0, a1) = (th - half, th + half);
        let wedge = vec![Region2 { outer: Loop2::polygon(&[v(0.0, 0.0), v(far * a0.cos(), far * a0.sin()), v(far * a1.cos(), far * a1.sin())]), holes: vec![] }];
        cuts.extend(ops::bool_2d(&g, &wedge, BooleanOp::Intersect)?);
    }
    let disc = ops::circle_2d(tip)?;
    let mut teeth = disc;
    for c in &cuts {
        teeth = ops::bool_2d(&teeth, std::slice::from_ref(c), BooleanOp::Subtract)?;
    }
    // The root disc: where no groove reaches into it (a flat groove floor touches it at one
    // point), it is already inside, and adding it would only make a tangency.
    if min_dist_to_origin(&cuts) < root - 1e-9 {
        teeth = ops::bool_2d(&teeth, &ops::circle_2d(root)?, BooleanOp::Union)?;
    }
    Ok(teeth)
}

// ============================================================ belts

/// One piece of a planar std path (`path-line` / `path-arc`), in the plane z = `z`.
#[derive(Clone, Debug)]
pub enum Piece {
    Line {
        a: [f64; 2],
        b: [f64; 2],
    },
    /// Centre, radius, start direction (unit), sweep (signed, about +z) and stations per radian.
    Arc {
        c: [f64; 2],
        r: f64,
        f: [f64; 2],
        sweep: f64,
        rho: f64,
    },
}

impl Piece {
    pub fn length(&self) -> f64 {
        match self {
            Piece::Line { a, b } => (b[0] - a[0]).hypot(b[1] - a[1]),
            Piece::Arc { sweep, rho, .. } => rho * sweep.abs(),
        }
    }
}

/// The level set of std's three-arc GT tooth. A positive level moves the two
/// horizontal switches as well as the circles. In the overlap the flank disc
/// contains the crown disc and lies outside the root disc (the two tangencies
/// survive the radius changes). The lower side therefore wins up to h + gap.
/// Keep the resulting short horizontal steps and the root's return to u0 + gap.
pub fn timing_tooth_2d(segs: &[[f64; 5]], height: f64, back: f64, gap: f64) -> Result<Vec<Region2>, String> {
    let &[[_, h1, rt, tx, ty], [_, h2, rf, fx, fy], [u, y, rr, rx, ry]] = segs else {
        return Err("only three-arc GT timing teeth are replayed".into());
    };
    let close = |a: f64, b: f64| (a - b).abs() < 1e-12;
    if !(tx == 0.0
        && fx < 0.0
        && rx == u
        && y == 0.0
        && ry == -rr
        && back > 0.0
        && rt > 0.0
        && rf > rt
        && rr < 0.0
        && u > ry
        && close(height, ty + rt)
        && close(fx.hypot(fy - ty), rf - rt)
        && close((rx - fx).hypot(ry - fy), rf - rr)
        && fx + rf <= u
        && h1 > h2
        && h2 > 0.0)
    {
        return Err("expected a GT crown tangent inside the flank and an exterior root round".into());
    }
    let (top, flank, root) = (rt + gap, rf + gap, -rr - gap);
    let (a, b) = (h1 + gap, h2 + gap);
    let dx = |r: f64, dy: f64| ((r - dy) * (r + dy)).sqrt();
    if !(gap >= 0.0 && root >= 0.0 && a < height + gap && a > ty && b > fy && fx + dx(flank, a - fy) > 0.0) {
        return Err("timing tooth level leaves the three-arc GT profile".into());
    }
    let crown_end = v(dx(top, a - ty), a);
    let flank_start = v(fx + dx(flank, a - fy), a);
    let flank_end = v(fx + dx(flank, b - fy), b);
    let mut right = vec![arc(v(tx, ty), v(0.0, height + gap), crown_end, false)];
    if !close(crown_end.x, flank_start.x) {
        right.push(Seg2::Line { a: crown_end, b: flank_start });
    }
    right.push(arc(v(fx, fy), flank_start, flank_end, false));
    // std's root branch admits x <= u + gap outside the shrinking root disc up to y = b.
    // Its bottom is y = gap, exactly where the backing ends. Once the disc fits strictly
    // inside the wall and below b, it leaves a hole. At gap = ry it disappears entirely.
    if gap > root && b > ry + root {
        let end = v(u + gap, b);
        right.push(Seg2::Line { a: flank_end, b: end });
        let mut tooth = close_tooth(right, end, -0.5 * back - gap);
        if root > 0.0 {
            for x in [-rx, rx] {
                tooth[0].holes.push(ops::reverse_loop2(&Loop2::circle(v(x, ry), root)));
            }
        }
        return Ok(tooth);
    }
    // The disc can open through the horizontal switch, through the outer
    // wall, or both. Tangency gives a point contact, not a manifold solid.
    if gap == root || b >= ry + root || b <= ry - root {
        return Err(format!("GT root round of radius {root} mm touches or leaves the tooth at clearance {gap} mm"));
    }
    let half = dx(root, b - ry);
    let root_start = v(rx - half, b);
    if !close(flank_end.x, root_start.x) {
        right.push(Seg2::Line { a: flank_end, b: root_start });
    }
    let center = v(rx, ry);
    let upper = v(rx + half, b);
    let corner = v(u + gap, b);
    if gap > root {
        // Both ends of the round lie on the switch. Follow the long arc
        // below it and keep the small horizontal return to the wall.
        right.push(arc(center, root_start, upper, true));
        right.push(Seg2::Line { a: upper, b: corner });
        return Ok(close_tooth(right, corner, -0.5 * back - gap));
    }
    let rise = dx(root, gap);
    if b <= ry - rise {
        return Err("GT root switch below the wall intersection".into());
    }
    let end = v(u + gap, ry - rise);
    right.push(arc(center, root_start, end, true));
    if b > ry + rise {
        // A separate island on each side between the wall and the switch.
        let wall = v(u + gap, ry + rise);
        let cap = Loop2 { segs: vec![Seg2::Line { a: upper, b: corner }, Seg2::Line { a: corner, b: wall }, arc(center, wall, upper, true)] };
        let island = Region2 { outer: oriented(cap, true), holes: vec![] };
        let mut tooth = close_tooth(right, end, -0.5 * back - gap);
        tooth.extend(place(std::slice::from_ref(&island), [0., 0.], [-1., 0.], [0., 1.]));
        tooth.push(island);
        return Ok(tooth);
    }
    Ok(close_tooth(right, end, -0.5 * back - gap))
}

/// A tooth's right half from its tip `(0, height)` down to the land, std's `(u v r cu cv)`
/// segments: each ends at (u, v), an arc of radius |r| about (cu, cv) (r > 0 the tooth inside,
/// r < 0 a root round) or a line (r = 0). Below the land it runs `back / 2` into the band.
pub fn belt_tooth_2d(segs: &[[f64; 5]], height: f64, back: f64) -> Result<Vec<Region2>, String> {
    let Some(last) = segs.last() else { return Err("belt tooth with no segments".into()) };
    let u0 = last[0];
    if !(u0 > 0.0 && last[1].abs() < 1e-9 && height > 0.0 && back > 0.0) {
        return Err("belt tooth must end on the land (v = 0) right of its axis".into());
    }
    // Right side downward, then the bottom, then the left side upward: clockwise.
    let mut right: Vec<Seg2> = Vec::new();
    let mut prev = v(0.0, height);
    for s in segs {
        let end = v(s[0], s[1]);
        if s[1] > prev.y + 1e-9 {
            return Err("belt tooth's segments must run down from its tip".into());
        }
        if s[2] == 0.0 {
            right.push(Seg2::Line { a: prev, b: end });
        } else {
            let c = v(s[3], s[4]);
            let r = s[2].abs();
            for p in [prev, end] {
                if ((p.x - c.x).hypot(p.y - c.y) - r).abs() > 1e-6 {
                    return Err(format!("belt tooth arc of radius {r} about ({}, {}) does not reach ({}, {})", c.x, c.y, p.x, p.y));
                }
            }
            right.push(arc(c, prev, end, s[2] < 0.0));
        }
        prev = end;
    }
    Ok(close_tooth(right, v(u0, 0.0), -0.5 * back))
}

fn close_tooth(right: Vec<Seg2>, end: Vec2, y0: f64) -> Vec<Region2> {
    let u0 = end.x;
    let mirror = |s: &Seg2| -> Seg2 {
        match *s {
            Seg2::Line { a, b } => Seg2::Line { a: v(-b.x, b.y), b: v(-a.x, a.y) },
            Seg2::Arc { center, radius, start, sweep } => {
                // Reflect in x = 0 and run backward: the end reflected is the new start.
                let e = start + sweep;
                Seg2::Arc { center: v(-center.x, center.y), radius, start: PI - e, sweep }
            }
            other => other,
        }
    };
    let mut segs2 = right.clone();
    segs2.push(Seg2::Line { a: end, b: v(u0, y0) });
    segs2.push(Seg2::Line { a: v(u0, y0), b: v(-u0, y0) });
    segs2.push(Seg2::Line { a: v(-u0, y0), b: v(-u0, end.y) });
    segs2.extend(right.iter().rev().map(mirror));
    let outer = oriented(Loop2 { segs: segs2 }, true);
    vec![Region2 { outer, holes: vec![] }]
}

/// The closed curve `n` across a closed path (left of travel positive), as one loop.
fn offset_loop(pieces: &[Piece], n: f64) -> Result<Loop2, String> {
    let mut segs = Vec::new();
    for p in pieces {
        match p {
            Piece::Line { a, b } => {
                let l = (b[0] - a[0]).hypot(b[1] - a[1]);
                let (tx, ty) = ((b[0] - a[0]) / l, (b[1] - a[1]) / l);
                let (nx, ny) = (-ty, tx);
                segs.push(Seg2::Line { a: v(a[0] + n * nx, a[1] + n * ny), b: v(b[0] + n * nx, b[1] + n * ny) });
            }
            Piece::Arc { c, r, f, sweep, .. } => {
                // Left of travel is toward the centre on a counter-clockwise arc.
                let radius = r - n * sweep.signum();
                if radius <= 1e-9 {
                    return Err(format!("belt band reaches past the centre of an arc of radius {r}"));
                }
                segs.push(Seg2::Arc { center: v(c[0], c[1]), radius, start: f[1].atan2(f[0]), sweep: *sweep });
            }
        }
    }
    Ok(Loop2 { segs })
}

fn seg_endpoints(s: &Seg2) -> Option<(Vec2, Vec2)> {
    match *s {
        Seg2::Line { a, b } => Some((a, b)),
        Seg2::Arc { center, radius, start, sweep } => {
            let a = v(center.x + radius * start.cos(), center.y + radius * start.sin());
            let e = start + sweep;
            let b = v(center.x + radius * e.cos(), center.y + radius * e.sin());
            Some((a, b))
        }
        _ => None,
    }
}

fn piece_end(p: &Piece, at_end: bool) -> Result<([f64; 2], [f64; 2]), String> {
    match *p {
        Piece::Line { a, b } => {
            let l = (b[0] - a[0]).hypot(b[1] - a[1]);
            if l <= 1e-12 {
                return Err("zero-length belt path line piece".into());
            }
            let t = [(b[0] - a[0]) / l, (b[1] - a[1]) / l];
            Ok((if at_end { b } else { a }, t))
        }
        Piece::Arc { c, r, f, sweep, .. } => {
            let th = f[1].atan2(f[0]) + if at_end { sweep } else { 0.0 };
            let s = sweep.signum();
            Ok(([c[0] + r * th.cos(), c[1] + r * th.sin()], [-s * th.sin(), s * th.cos()]))
        }
    }
}

/// Extract the upper tooth cap from `(-u0, 0)` across the tip to `(+u0, 0)` from a closed
/// tooth region built by `belt_tooth_2d` (dropping the 3 rectangular lines below `y = 0`).
fn extract_tooth_cap(tooth: &[Region2], u0: f64) -> Option<Vec<Seg2>> {
    if tooth.len() != 1 || !tooth[0].holes.is_empty() {
        return None;
    }
    let cw = ops::reverse_loop2(&tooth[0].outer);
    let below = |s: &Seg2| match seg_endpoints(s) {
        Some((a, b)) => a.y < -1e-6 || b.y < -1e-6,
        None => false,
    };
    let n = cw.segs.len();
    let mut cap = Vec::new();
    // Find the transition from below-y0 back to y=0 at (-u0, 0).
    let start_idx = (0..n).find(|&i| !below(&cw.segs[i]) && below(&cw.segs[(i + n - 1) % n]))?;
    for step in 0..n {
        let s = cw.segs[(start_idx + step) % n];
        if below(&s) {
            break;
        }
        cap.push(s);
    }
    let (first_a, _) = seg_endpoints(cap.first()?)?;
    let (_, last_b) = seg_endpoints(cap.last()?)?;
    if (first_a.x + u0).abs() < 1e-6 && first_a.y.abs() < 1e-6 && (last_b.x - u0).abs() < 1e-6 && last_b.y.abs() < 1e-6 { Some(cap) } else { None }
}

/// Place a tooth cap from `(-u0, 0)` to `(+u0, 0)` onto a straight line piece along `t`,
/// with tooth tips pointing toward `ey = side * nrm` (preserving forward traversal along `t`).
fn place_cap_on_line(cap: &[Seg2], o: [f64; 2], t: [f64; 2], ey: [f64; 2], flip: bool) -> Vec<Seg2> {
    let pt = |p: Vec2| v(o[0] + p.x * t[0] + p.y * ey[0], o[1] + p.x * t[1] + p.y * ey[1]);
    cap.iter()
        .map(|&s| match s {
            Seg2::Line { a, b } => Seg2::Line { a: pt(a), b: pt(b) },
            Seg2::Arc { center, radius, start, sweep } => {
                let c = pt(center);
                let ps = pt(v(center.x + radius * start.cos(), center.y + radius * start.sin()));
                Seg2::Arc { center: c, radius, start: (ps.y - c.y).atan2(ps.x - c.x), sweep: if flip { -sweep } else { sweep } }
            }
            other => other,
        })
        .collect()
}

/// Splice interior straight-run tooth caps into the collinear line segments of `regions`
/// after the 2D union with arc/join teeth (so `planar_regions_boolean` never sees hundreds
/// of interior straight-run teeth or degenerate line-arc tangencies).
fn splice_straight_teeth_into_regions(
    regions: Vec<Region2>,
    pieces: &[Piece],
    n_tooth: f64,
    side: f64,
    cap: &[Seg2],
    u0: f64,
    spliced_per_piece: &[Vec<f64>],
) -> Result<Vec<Region2>, String> {
    let expected: usize = spliced_per_piece.iter().map(Vec::len).sum();
    if expected == 0 {
        return Ok(regions);
    }
    struct LineTrack {
        p0: [f64; 2],
        t: [f64; 2],
        nrm: [f64; 2],
        len: f64,
        alongs: Vec<f64>,
    }
    let mut tracks = Vec::new();
    for (i, p) in pieces.iter().enumerate() {
        if spliced_per_piece[i].is_empty() {
            continue;
        }
        if let Piece::Line { a, b } = *p {
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            let t = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
            let nrm = [-t[1], t[0]];
            let p0 = [a[0] + n_tooth * nrm[0], a[1] + n_tooth * nrm[1]];
            tracks.push(LineTrack { p0, t, nrm, len, alongs: spliced_per_piece[i].clone() });
        }
    }
    let mut spliced_count = 0usize;
    let mut splice_loop = |lp: Loop2| -> Loop2 {
        let mut out_segs = Vec::with_capacity(lp.segs.len() + expected * cap.len());
        for seg in lp.segs {
            let Seg2::Line { a, b } = seg else {
                out_segs.push(seg);
                continue;
            };
            let mut matched = false;
            for tr in &tracks {
                let da = [a.x - tr.p0[0], a.y - tr.p0[1]];
                let db = [b.x - tr.p0[0], b.y - tr.p0[1]];
                let na = da[0] * tr.nrm[0] + da[1] * tr.nrm[1];
                let nb = db[0] * tr.nrm[0] + db[1] * tr.nrm[1];
                if na.abs() > 1e-5 || nb.abs() > 1e-5 {
                    continue;
                }
                let sa = da[0] * tr.t[0] + da[1] * tr.t[1];
                let sb = db[0] * tr.t[0] + db[1] * tr.t[1];
                let (s_lo, s_hi) = if sa <= sb { (sa, sb) } else { (sb, sa) };
                if s_lo < -1e-4 || s_hi > tr.len + 1e-4 {
                    continue;
                }
                let hits: Vec<f64> = tr.alongs.iter().copied().filter(|&along| along - u0 >= s_lo - 1e-6 && along + u0 <= s_hi + 1e-6).collect();
                if hits.is_empty() {
                    continue;
                }
                matched = true;
                spliced_count += hits.len();
                let pt_at = |s: f64| v(tr.p0[0] + s * tr.t[0], tr.p0[1] + s * tr.t[1]);
                let ey = [side * tr.nrm[0], side * tr.nrm[1]];
                let flip = side < 0.0;
                if sb >= sa {
                    let mut cursor_pt = a;
                    let mut cursor_s = sa;
                    for along in hits {
                        let s0 = along - u0;
                        let s1 = along + u0;
                        if s0 > cursor_s + 1e-9 {
                            out_segs.push(Seg2::Line { a: cursor_pt, b: pt_at(s0) });
                        }
                        let o = [tr.p0[0] + along * tr.t[0], tr.p0[1] + along * tr.t[1]];
                        out_segs.extend(place_cap_on_line(cap, o, tr.t, ey, flip));
                        cursor_s = s1;
                        cursor_pt = pt_at(s1);
                    }
                    if sb > cursor_s + 1e-9 {
                        out_segs.push(Seg2::Line { a: cursor_pt, b });
                    }
                } else {
                    let mut cursor_pt = a;
                    let mut cursor_s = sa;
                    for along in hits.into_iter().rev() {
                        let s0 = along + u0;
                        let s1 = along - u0;
                        if s0 < cursor_s - 1e-9 {
                            out_segs.push(Seg2::Line { a: cursor_pt, b: pt_at(s0) });
                        }
                        let o = [tr.p0[0] + along * tr.t[0], tr.p0[1] + along * tr.t[1]];
                        out_segs.extend(place_cap_on_line(cap, o, [-tr.t[0], -tr.t[1]], ey, !flip));
                        cursor_s = s1;
                        cursor_pt = pt_at(s1);
                    }
                    if sb < cursor_s - 1e-9 {
                        out_segs.push(Seg2::Line { a: cursor_pt, b });
                    }
                }
                break;
            }
            if !matched {
                out_segs.push(seg);
            }
        }
        Loop2 { segs: out_segs }
    };
    let out: Vec<Region2> = regions.into_iter().map(|r| Region2 { outer: splice_loop(r.outer), holes: r.holes.into_iter().map(&mut splice_loop).collect() }).collect();
    if spliced_count != expected {
        return Err(format!("belt straight-run tooth splice mismatch: spliced {spliced_count} of {expected} teeth"));
    }
    Ok(out)
}

/// std's `(belt-along-pieces b pitches P width side shift)` for a planar loop or open path
/// `pieces` (up +z) with start stations `s0`: the band `n` in `[n_lo, n_hi]` across the path
/// and every tooth, placed whole at its station on the piece owning it (and cut square to the
/// path at the two ends of an open belt), as one profile.
///
/// std grows each piece's band 0.2 mm past its ends so pieces overlap with no crack; a line
/// there stands off its tangent arc by at most `0.2² / 2ρ`. The band here is the smooth one
/// those pieces approximate; `band_dev` returns that bound for the receipt.
#[allow(clippy::too_many_arguments)]
pub fn belt_along_pieces(
    tooth: &[Region2],
    tooth_half_width: f64,
    pitch: f64,
    pld: f64,
    back: f64,
    pitches: &[f64],
    pieces: &[Piece],
    s0: &[f64],
    side: f64,
    shift: f64,
    closed: bool,
    end_phase: Option<f64>,
) -> Result<(Vec<Region2>, f64), String> {
    let np = pieces.len();
    if np == 0 || pitches.len() != np || s0.len() != np {
        return Err("belt path pieces, pitches and stations disagree".into());
    }
    if side.abs() != 1.0 {
        return Err(format!("belt side must be 1 or -1, got {side}"));
    }
    if tooth_half_width >= 0.5 * pitch {
        return Err("belt tooth reaches half a pitch from its station".into());
    }
    let (n_lo, n_hi) = if side > 0.0 { (pld - back, pld) } else { (-pld, back - pld) };
    let mut rho_min = f64::INFINITY;
    for p in pieces {
        if let Piece::Arc { r, sweep, .. } = p {
            for n in [n_lo, n_hi] {
                rho_min = rho_min.min(r - n * sweep.signum());
            }
        }
    }
    let band_dev = if rho_min.is_finite() { 0.04 / (2.0 * rho_min) } else { 0.0 };

    let reach = pieces.iter().fold(100.0_f64, |acc, p| match *p {
        Piece::Line { a, b } => acc.max(a[0].abs()).max(a[1].abs()).max(b[0].abs()).max(b[1].abs()),
        Piece::Arc { c, r, .. } => acc.max(c[0].abs() + r).max(c[1].abs() + r),
    }) + 100.0;

    let (start_clip, end_clip) = if closed {
        (None, None)
    } else {
        let (p0, t0) = piece_end(&pieces[0], false)?;
        let (p1, t1) = piece_end(&pieces[np - 1], true)?;
        let sc = ops::halfspace_2d_with_reach(-t0[0], -t0[1], -(p0[0] * t0[0] + p0[1] * t0[1]), reach)?;
        let ec = ops::halfspace_2d_with_reach(t1[0], t1[1], p1[0] * t1[0] + p1[1] * t1[1], reach)?;
        (Some(sc), Some(ec))
    };

    // Teeth: piece i's features are `q_i` apart from shift_i, and it owns those in [s0, s0 + L).
    // On an open belt, an end piece also owns any tooth overhanging its free end, cut square there.
    // Interior teeth on straight runs are spliced directly into the post-union tooth-side offset
    // line segments to avoid degenerate line-arc tangencies and O(N²) planar boolean work.
    let cap = extract_tooth_cap(tooth, tooth_half_width);
    let mut spliced_per_piece: Vec<Vec<f64>> = vec![Vec::new(); np];
    let mut u0 = vec![0.0; np];
    for i in 1..np {
        u0[i] = u0[i - 1] + pitch * (pieces[i - 1].length() / pitches[i - 1]);
    }
    let mut teeth: Vec<Region2> = Vec::new();
    for (i, p) in pieces.iter().enumerate() {
        let q = pitches[i];
        if !(q > 2.0 * tooth_half_width) {
            return Err(format!("belt pitch {q} on piece {i} is too short for its teeth"));
        }
        let sh = s0[i] + (q / pitch) * (shift + 0.5 * pitch - u0[i]);
        let len = p.length();
        // std belt-parts picks the gap between teeth once in material
        // coordinates. Rounding the two tangents separately can lose a tooth.
        let cut = |j: usize| {
            end_phase.map_or(0., |end| {
                let join = u0.get(j).copied().unwrap_or(end);
                (shift + 0.5 * pitch - join).rem_euclid(pitch) - 0.5 * pitch
            })
        };
        let lo_bound = if !closed && i == 0 { s0[i] - tooth_half_width } else { s0[i] + q / pitch * cut(i) };
        let hi_bound = if !closed && i == np - 1 { s0[i] + len + tooth_half_width } else { s0[i] + len + q / pitch * cut(i + 1) };
        let mut k = ((lo_bound - sh) / q).ceil();
        loop {
            let sigma = sh + k * q;
            if sigma >= hi_bound {
                break;
            }
            if sigma >= lo_bound {
                let along = sigma - s0[i];
                if cap.is_some() && matches!(p, Piece::Line { .. }) && along - tooth_half_width > 1e-4 && along + tooth_half_width < len - 1e-4 {
                    spliced_per_piece[i].push(along);
                    k += 1.0;
                    continue;
                }
                // The tooth's frame: x along the path (it is symmetric), y = side·n − pld.
                let (o, ex, ey) = match p {
                    Piece::Line { a, b } => {
                        let (tx, ty) = ((b[0] - a[0]) / len, (b[1] - a[1]) / len);
                        let nrm = [-ty, tx];
                        let at = [a[0] + along * tx, a[1] + along * ty];
                        // n = side·(y + pld)
                        let o = [at[0] + side * pld * nrm[0], at[1] + side * pld * nrm[1]];
                        ([o[0], o[1]], [tx, ty], [side * nrm[0], side * nrm[1]])
                    }
                    Piece::Arc { c, r, f, sweep, rho } => {
                        let th = f[1].atan2(f[0]) + sweep.signum() * along / rho;
                        let e = [th.cos(), th.sin()];
                        let d = sweep.signum();
                        // n = d·(r − ρ) across; ρ = r − d·n
                        let o_n = side * pld;
                        let rr = r - d * o_n;
                        let o = [c[0] + rr * e[0], c[1] + rr * e[1]];
                        // y grows with n, toward the centre by d·side
                        let ey = [-d * side * e[0], -d * side * e[1]];
                        ([o[0], o[1]], [-e[1], e[0]], ey)
                    }
                };
                let ex = if ex[0] * ey[1] - ex[1] * ey[0] < 0.0 { [-ex[0], -ex[1]] } else { ex };
                let mut placed = place(tooth, o, ex, ey);
                if let Some(sc) = &start_clip
                    && i == 0
                    && sigma < s0[i] + tooth_half_width
                {
                    placed = ops::bool_2d(&placed, sc, BooleanOp::Intersect)?;
                }
                if let Some(ec) = &end_clip
                    && i == np - 1
                    && sigma > s0[i] + len - tooth_half_width
                {
                    placed = ops::bool_2d(&placed, ec, BooleanOp::Intersect)?;
                }
                // Avoid a sub-micron grazing sliver when a straight-run tooth's root corner
                // overhangs a curving-away arc join by a few microns (sagitta ~1e-6 mm).
                if let Piece::Line { a, b } = *p {
                    let t = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
                    if i + 1 < np || closed {
                        let next_p = &pieces[(i + 1) % np];
                        let dx = (along + tooth_half_width) - len;
                        if dx > 0.0
                            && let Piece::Arc { r, sweep, .. } = *next_p
                            && side * sweep.signum() < 0.0
                            && dx * dx / (2.0 * r) < 5e-6
                        {
                            let clip = ops::halfspace_2d_with_reach(t[0], t[1], b[0] * t[0] + b[1] * t[1], reach)?;
                            placed = ops::bool_2d(&placed, &clip, BooleanOp::Intersect)?;
                        }
                    }
                    if i > 0 || closed {
                        let prev_p = &pieces[(i + np - 1) % np];
                        let dx = tooth_half_width - along;
                        if dx > 0.0
                            && let Piece::Arc { r, sweep, .. } = *prev_p
                            && side * sweep.signum() < 0.0
                            && dx * dx / (2.0 * r) < 5e-6
                        {
                            let clip = ops::halfspace_2d_with_reach(-t[0], -t[1], -(a[0] * t[0] + a[1] * t[1]), reach)?;
                            placed = ops::bool_2d(&placed, &clip, BooleanOp::Intersect)?;
                        }
                    }
                }
                teeth.extend(placed);
            }
            k += 1.0;
        }
    }

    let lo_l = offset_loop(pieces, n_lo)?;
    let hi_l = offset_loop(pieces, n_hi)?;
    let band = if closed {
        let probe = offset_loop(pieces, 0.0)?;
        let ccw = loop_area(&probe) > 0.0;
        let (outer, hole) = if ccw { (lo_l, hi_l) } else { (hi_l, lo_l) };
        vec![Region2 { outer: oriented(outer, true), holes: vec![oriented(hole, false)] }]
    } else {
        let (Some((lo_a, _)), Some((_, lo_b)), Some((hi_a, _)), Some((_, hi_b))) = (
            lo_l.segs.first().and_then(seg_endpoints),
            lo_l.segs.last().and_then(seg_endpoints),
            hi_l.segs.first().and_then(seg_endpoints),
            hi_l.segs.last().and_then(seg_endpoints),
        ) else {
            return Err("open belt band has no segments".into());
        };
        let mut segs = lo_l.segs;
        segs.push(Seg2::Line { a: lo_b, b: hi_b });
        segs.extend(ops::reverse_loop2(&hi_l).segs);
        segs.push(Seg2::Line { a: hi_a, b: lo_a });
        vec![Region2 { outer: oriented(Loop2 { segs }, true), holes: vec![] }]
    };

    let out =
        if teeth.is_empty() { band } else { solidcore_ops::prism::planar_regions_boolean(&band, &teeth, BooleanOp::Union, 1e-7).map_err(|e| format!("2d boolean Union: {e}"))? };
    let out = if let Some(cap_segs) = cap.as_deref() {
        let n_tooth = if side > 0.0 { n_hi } else { n_lo };
        splice_straight_teeth_into_regions(out, pieces, n_tooth, side, cap_segs, tooth_half_width, &spliced_per_piece)?
    } else {
        out
    };
    Ok((out, band_dev))
}

/// Split a single path piece at `along` in `(0, piece.length())` into `(first, second)`
/// and return the cut point and unit forward tangent at `along`.
fn split_piece_at(p: &Piece, along: f64) -> Result<(Piece, Piece, [f64; 2], [f64; 2]), String> {
    let len = p.length();
    if !(along > 1e-6 && along < len - 1e-6) {
        return Err(format!("belt split {along} out of piece range (0, {len})"));
    }
    match *p {
        Piece::Line { a, b } => {
            let t = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
            let m = [a[0] + along * t[0], a[1] + along * t[1]];
            Ok((Piece::Line { a, b: m }, Piece::Line { a: m, b }, m, t))
        }
        Piece::Arc { c, r, f, sweep, rho } => {
            let d = sweep.signum();
            let sweep1 = d * (along / rho);
            let sweep2 = sweep - sweep1;
            let th0 = f[1].atan2(f[0]);
            let th_m = th0 + sweep1;
            let fm = [th_m.cos(), th_m.sin()];
            let m = [c[0] + r * fm[0], c[1] + r * fm[1]];
            let t = [-d * fm[1], d * fm[0]];
            Ok((Piece::Arc { c, r, f, sweep: sweep1, rho }, Piece::Arc { c, r, f: fm, sweep: sweep2, rho }, m, t))
        }
    }
}

/// Find the planar cut face(s) of an extruded belt chunk lying on the given transverse cut
/// planes `(cut_pt, cut_tangent)` (within `cut_radius` of `cut_pt`).
fn find_chunk_cut_faces(body: &solidcore_ops::Body, cuts: &[([f64; 2], [f64; 2])], cut_radius: f64) -> Result<(solidcore_ops::Order, Vec<usize>), String> {
    let (rec, order) = body.to_record().map_err(|e| format!("belt chunk to_record: {e}"))?;
    let mut found = Vec::with_capacity(cuts.len());
    for &(pt, t) in cuts {
        let mut matched: Option<usize> = None;
        for (fi, f) in rec.faces.iter().enumerate() {
            if f.loops.len() != 1 {
                continue;
            }
            let solidcore_record::brep::Loop::Edges { edges } = &f.loops[0] else {
                continue;
            };
            if edges.is_empty() {
                continue;
            }
            let on_cut = edges.iter().all(|oe| {
                let e = &rec.edges[oe.edge as usize];
                e.vertices.iter().all(|&vi| {
                    let vp = rec.vertices[vi as usize].point;
                    let dx = vp[0] - pt[0];
                    let dy = vp[1] - pt[1];
                    let along = (dx * t[0] + dy * t[1]).abs();
                    let across = dx.hypot(dy);
                    along < 1e-4 && across <= cut_radius
                })
            });
            if on_cut {
                if matched.is_some() {
                    return Err("belt chunk matched multiple faces on one cut plane".into());
                }
                matched = Some(fi);
            }
        }
        let Some(fi) = matched else {
            return Err("belt chunk missing expected cut face".into());
        };
        found.push(fi);
    }
    Ok((order, found))
}

/// Extrude a synchronous belt along `pieces` into one single closed, watertight solid.
///
/// SolidCore's certified `loop_area_sign` has a fixed `CELL_BUDGET = 4096` per planar face loop;
/// a long belt (~800 teeth -> ~6,000 segments) overflows that budget if extruded with a single
/// cap face. When a belt exceeds `MAX_CHUNK_TEETH`, split the path at clean mid-land stations
/// between teeth, extrude each chunk, remove only the internal transverse cut faces, and sew
/// the open-ended shells into one single closed 2-manifold solid whose split coplanar cap faces
/// stay well within the loop-area budget (both on creation and on STEP readback).
#[allow(clippy::too_many_arguments)]
pub fn extrude_belt_along_pieces(
    tooth: &[Region2],
    tooth_half_width: f64,
    pitch: f64,
    pld: f64,
    back: f64,
    pitches: &[f64],
    pieces: &[Piece],
    s0: &[f64],
    side: f64,
    shift: f64,
    closed: bool,
    end_phase: Option<f64>,
    z0: f64,
    z1: f64,
) -> Result<(solidcore_ops::Body, Option<Vec<Region2>>, f64), String> {
    const MAX_CHUNK_TEETH: f64 = 100.0;
    let total_teeth: f64 = pieces.iter().enumerate().map(|(i, p)| p.length() / pitches[i]).sum();
    if total_teeth <= MAX_CHUNK_TEETH {
        let (regions, dev) = belt_along_pieces(tooth, tooth_half_width, pitch, pld, back, pitches, pieces, s0, side, shift, closed, end_phase)?;
        let body = ops::extrude_regions(&regions, 'z', z0, z1)?;
        return Ok((body, Some(regions), dev));
    }

    let np = pieces.len();
    let mut u0 = vec![0.0; np];
    for i in 1..np {
        u0[i] = u0[i - 1] + pitch * (pieces[i - 1].length() / pitches[i - 1]);
    }

    // Collect every clean mid-land split candidate `(piece_idx, along_in_piece, global_u)`
    // strictly clear of both adjacent teeth and piece endpoints.
    let margin = tooth_half_width + 0.15;
    let mut candidates: Vec<(usize, f64, f64)> = Vec::new();
    for (i, p) in pieces.iter().enumerate() {
        let len = p.length();
        let q = pitches[i];
        if len <= 2.0 * margin {
            continue;
        }
        let sh = s0[i] + (q / pitch) * (shift + 0.5 * pitch - u0[i]);
        // Mid-land stations sit at `sh + (k - 0.5) * q`.
        let k_start = ((s0[i] + margin - (sh - 0.5 * q)) / q).ceil();
        let mut k = k_start;
        loop {
            let sigma = sh + (k - 0.5) * q;
            let along = sigma - s0[i];
            if along >= len - margin {
                break;
            }
            if along > margin {
                let u = u0[i] + pitch * along / q;
                candidates.push((i, along, u));
            }
            k += 1.0;
        }
    }

    // Greedily pick split points spaced by at most `MAX_CHUNK_TEETH * pitch` of belt material.
    let total_u = u0[np - 1] + pitch * pieces[np - 1].length() / pitches[np - 1];
    let target_span_u = MAX_CHUNK_TEETH * pitch;
    let mut splits: Vec<(usize, f64, f64)> = Vec::new();
    if closed {
        // For a closed belt, start at the first candidate and place splits around the loop.
        let Some(&first) = candidates.first() else {
            return Err("long closed belt has no clean mid-land split location".into());
        };
        splits.push(first);
        let mut last_u = first.2;
        for &c in &candidates[1..] {
            if c.2 - last_u >= target_span_u {
                splits.push(c);
                last_u = c.2;
            }
        }
        // Ensure the wrap-around span from last split back to first split also fits.
        while total_u - last_u + first.2 > target_span_u * 1.15 {
            if let Some(&c) = candidates.iter().rev().find(|c| c.2 > last_u + 0.25 * target_span_u && total_u - c.2 + first.2 <= target_span_u) {
                splits.push(c);
                last_u = c.2;
            } else {
                break;
            }
        }
        if splits.len() < 2 {
            // Pick a second split roughly halfway around the loop.
            let mid_target = (first.2 + 0.5 * total_u) % total_u;
            if let Some(&second) = candidates.iter().filter(|c| (c.2 - first.2).abs() > pitch).min_by(|a, b| (a.2 - mid_target).abs().total_cmp(&(b.2 - mid_target).abs())) {
                splits.push(second);
                splits.sort_by(|a, b| a.2.total_cmp(&b.2));
            } else {
                return Err("long closed belt needs at least two clean mid-land split locations".into());
            }
        }
    } else {
        let mut last_u = 0.0;
        let mut best_under: Option<(usize, f64, f64)> = None;
        for &c in &candidates {
            if c.2 - last_u <= target_span_u {
                best_under = Some(c);
            } else if let Some(pick) = best_under.take() {
                splits.push(pick);
                last_u = pick.2;
                if c.2 - last_u <= target_span_u {
                    best_under = Some(c);
                }
            } else {
                // Single gap exceeded target_span_u; split as soon as possible.
                splits.push(c);
                last_u = c.2;
            }
        }
        if total_u - last_u > target_span_u
            && let Some(pick) = best_under
        {
            splits.push(pick);
        }
        if splits.is_empty() {
            return Err("long open belt has no clean mid-land split location".into());
        }
    }

    // Sub-divide `pieces` at every chosen split point to build contiguous open chunks.
    struct ChunkSpec {
        pieces: Vec<Piece>,
        pitches: Vec<f64>,
        u_start: f64,
        cuts: Vec<([f64; 2], [f64; 2])>,
    }

    // First split the flat piece list at every chosen `(piece_idx, along)` in ascending order.
    let mut sub_pieces: Vec<Piece> = Vec::new();
    let mut sub_pitches: Vec<f64> = Vec::new();
    let mut sub_u_starts: Vec<f64> = Vec::new();
    // Map each split index in `splits` to `(sub_piece_start_idx_of_right_side, cut_pt, cut_t)`.
    let mut split_boundaries: Vec<(usize, [f64; 2], [f64; 2])> = Vec::new();
    let mut sp_cursor = 0usize;
    for i in 0..np {
        let mut cur_piece = pieces[i].clone();
        let mut consumed = 0.0;
        while sp_cursor < splits.len() && splits[sp_cursor].0 == i {
            let local_along = splits[sp_cursor].1 - consumed;
            let (left, right, cut_pt, cut_t) = split_piece_at(&cur_piece, local_along)?;
            sub_pieces.push(left);
            sub_pitches.push(pitches[i]);
            sub_u_starts.push(u0[i] + pitch * consumed / pitches[i]);
            split_boundaries.push((sub_pieces.len(), cut_pt, cut_t));
            consumed = splits[sp_cursor].1;
            cur_piece = right;
            sp_cursor += 1;
        }
        sub_pieces.push(cur_piece);
        sub_pitches.push(pitches[i]);
        sub_u_starts.push(u0[i] + pitch * consumed / pitches[i]);
    }

    let mut chunks: Vec<ChunkSpec> = Vec::new();
    if closed {
        let k_cnt = split_boundaries.len();
        for ci in 0..k_cnt {
            let (start_idx, start_pt, start_t) = split_boundaries[ci];
            let (end_idx, end_pt, end_t) = split_boundaries[(ci + 1) % k_cnt];
            let mut cp = Vec::new();
            let mut cq = Vec::new();
            if start_idx < end_idx {
                cp.extend_from_slice(&sub_pieces[start_idx..end_idx]);
                cq.extend_from_slice(&sub_pitches[start_idx..end_idx]);
            } else {
                cp.extend_from_slice(&sub_pieces[start_idx..]);
                cq.extend_from_slice(&sub_pitches[start_idx..]);
                cp.extend_from_slice(&sub_pieces[..end_idx]);
                cq.extend_from_slice(&sub_pitches[..end_idx]);
            }
            chunks.push(ChunkSpec { pieces: cp, pitches: cq, u_start: sub_u_starts[start_idx], cuts: vec![(start_pt, start_t), (end_pt, end_t)] });
        }
    } else {
        let mut start_idx = 0usize;
        let mut start_cut: Option<([f64; 2], [f64; 2])> = None;
        for &(end_idx, end_pt, end_t) in &split_boundaries {
            let mut cuts = Vec::new();
            if let Some(sc) = start_cut {
                cuts.push(sc);
            }
            cuts.push((end_pt, end_t));
            chunks.push(ChunkSpec { pieces: sub_pieces[start_idx..end_idx].to_vec(), pitches: sub_pitches[start_idx..end_idx].to_vec(), u_start: sub_u_starts[start_idx], cuts });
            start_idx = end_idx;
            start_cut = Some((end_pt, end_t));
        }
        let mut cuts = Vec::new();
        if let Some(sc) = start_cut {
            cuts.push(sc);
        }
        chunks.push(ChunkSpec { pieces: sub_pieces[start_idx..].to_vec(), pitches: sub_pitches[start_idx..].to_vec(), u_start: sub_u_starts[start_idx], cuts });
    }

    let cut_radius = back.max(pld) + pld + 0.5;
    let build_chunk = |chunk: &ChunkSpec| -> Result<(solidcore_ops::Body, f64), String> {
        let mut cs0 = Vec::with_capacity(chunk.pieces.len());
        let mut acc = 0.0;
        for p in &chunk.pieces {
            cs0.push(acc);
            acc += p.length();
        }
        let chunk_shift = shift - chunk.u_start;
        let (regions, dev) = belt_along_pieces(tooth, tooth_half_width, pitch, pld, back, &chunk.pitches, &chunk.pieces, &cs0, side, chunk_shift, false, end_phase)?;
        let solid = ops::extrude_regions(&regions, 'z', z0, z1)?;
        let (order, cut_faces) = find_chunk_cut_faces(&solid, &chunk.cuts, cut_radius)?;
        let open = solidcore_ops::trim::remove_faces(&solid, &order, &cut_faces).map_err(|e| format!("belt chunk remove_faces: {e}"))?;
        Ok((open, dev))
    };
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(chunks.len()).min(8);
    let results: Vec<Result<(solidcore_ops::Body, f64), String>> = if workers <= 1 {
        chunks.iter().map(build_chunk).collect()
    } else {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let next = AtomicUsize::new(0);
        let slots: Vec<Mutex<Option<Result<(solidcore_ops::Body, f64), String>>>> = (0..chunks.len()).map(|_| Mutex::new(None)).collect();
        std::thread::scope(|s| {
            let run = || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= chunks.len() {
                        break;
                    }
                    let res = build_chunk(&chunks[i]);
                    *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
                }
            };
            let handles: Vec<_> = (1..workers).map_while(|_| std::thread::Builder::new().spawn_scoped(s, run).ok()).collect();
            run();
            for h in handles {
                let _ = h.join();
            }
        });
        slots.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()).unwrap_or_else(|| Err("belt chunk worker did not complete".into()))).collect()
    };
    let mut open_shells: Vec<solidcore_ops::Body> = Vec::with_capacity(chunks.len());
    let mut max_dev = 0.0_f64;
    for res in results {
        let (open, dev) = res?;
        max_dev = max_dev.max(dev);
        open_shells.push(open);
    }

    let refs: Vec<&solidcore_ops::Body> = open_shells.iter().collect();
    let sewn = solidcore_ops::stitch::sew(&refs, 1e-6).map_err(|e| format!("belt chunk stitch::sew: {e}"))?;
    if !sewn.closed || !sewn.open_edges.is_empty() {
        return Err(format!("belt chunk stitch did not close solid (closed={}, open_edges={})", sewn.closed, sewn.open_edges.len()));
    }
    Ok((sewn.body, None, max_dev))
}
