//! Exact line + arc rounding of straight-edged profiles: Ink's per-corner `polygon` rounds
//! `(vec u v 0 r)` and the morphological opening `(opening-2d f r)` of a straight-edged profile.
//!
//! Opening by r is the union of every disc of radius r inside the profile. Where each convex
//! corner's tangent arc fits its edges and every disc tangent to the rounded outline stays
//! inside the profile, that union is exactly the profile with each convex corner rounded to r
//! and each concave corner kept sharp. [`opening_2d`] builds that outline and refuses every
//! other case (necks, spikes or slots narrower than 2r, which the opening removes or reshapes).

use cad_values::{Loop2, Region2, Seg2, Vec2};

use crate::math::v2::{P, add, cross, dot, left, mul, norm, sub, unit};

fn point_seg_dist(p: P, a: P, b: P) -> f64 {
    let ab = sub(b, a);
    let l2 = dot(ab, ab);
    let t = if l2 > 0.0 { (dot(sub(p, a), ab) / l2).clamp(0.0, 1.0) } else { 0.0 };
    norm(sub(p, add(a, mul(ab, t))))
}

fn seg_seg_dist(a: P, b: P, c: P, d: P) -> f64 {
    let (ab, cd) = (sub(b, a), sub(d, c));
    let den = cross(ab, cd);
    if den.abs() > 0.0 {
        let t = cross(sub(c, a), cd) / den;
        let u = cross(sub(c, a), ab) / den;
        if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
            return 0.0;
        }
    }
    point_seg_dist(a, c, d).min(point_seg_dist(b, c, d)).min(point_seg_dist(c, a, b)).min(point_seg_dist(d, a, b))
}

/// The corners of an all-line loop, in order, with corners exactly on the line between their
/// neighbours dropped (as Ink drops them). `None` when the loop has any curved segment.
pub fn loop_corners(lp: &Loop2) -> Option<Vec<P>> {
    let mut pts = Vec::with_capacity(lp.segs.len());
    for s in &lp.segs {
        match s {
            Seg2::Line { a, .. } => pts.push([a.x, a.y]),
            _ => return None,
        }
    }
    Some(drop_straight(pts))
}

fn drop_straight(mut pts: Vec<P>) -> Vec<P> {
    loop {
        let n = pts.len();
        if n < 3 {
            return pts;
        }
        let drop = (0..n).find(|&i| {
            let (a, b, c) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
            let (u, v) = (sub(b, a), sub(c, b));
            norm(u) == 0.0 || (cross(u, v) == 0.0 && dot(u, v) > 0.0)
        });
        match drop {
            Some(i) => {
                pts.remove(i);
            }
            None => return pts,
        }
    }
}

/// A corner of a closed straight loop and its round: 0 keeps it sharp.
#[derive(Clone, Copy, Debug)]
pub struct Corner {
    pub p: P,
    pub r: f64,
}

/// One rounded corner: where the arc meets its incoming and outgoing edges, its centre and turn.
struct Round {
    entry: P,
    exit: P,
    center: P,
    turn: f64,
    r: f64,
}

/// Each corner's round (the arc tangent to both its edges), checking that rounds sharing an
/// edge fit on it.
fn rounds(corners: &[Corner]) -> Result<Vec<Round>, String> {
    let n = corners.len();
    if n < 3 {
        return Err("a rounded profile needs at least 3 corners".into());
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (a, b, c) = (corners[(i + n - 1) % n].p, corners[i].p, corners[(i + 1) % n].p);
        if norm(sub(b, a)) == 0.0 || norm(sub(c, b)) == 0.0 {
            return Err(format!("corner ({}, {}) is repeated", b[0], b[1]));
        }
        let (u_in, u_out) = (unit(sub(b, a)), unit(sub(c, b)));
        let turn = cross(u_in, u_out).atan2(dot(u_in, u_out));
        let r = corners[i].r;
        if r < 0.0 || !r.is_finite() {
            return Err(format!("corner ({}, {}) has an invalid round {r}", b[0], b[1]));
        }
        let t = if r > 0.0 && turn != 0.0 { r * (0.5 * turn.abs()).tan() } else { 0.0 };
        let entry = sub(b, mul(u_in, t));
        let center = add(entry, mul(left(u_in), turn.signum() * r));
        out.push(Round { entry, exit: add(b, mul(u_out, t)), center, turn, r: if t > 0.0 { r } else { 0.0 } });
    }
    for i in 0..n {
        let j = (i + 1) % n;
        let (a, b) = (corners[i].p, corners[j].p);
        let len = norm(sub(b, a));
        let used = norm(sub(out[i].exit, a)) + norm(sub(out[j].entry, b));
        if used > len * (1.0 + 1e-12) {
            return Err(format!("the rounds at corners ({}, {}) and ({}, {}) need {used:.6} mm of a {len:.6} mm edge", a[0], a[1], b[0], b[1]));
        }
    }
    Ok(out)
}

fn rounded_loop(rs: &[Round], scale: f64) -> Loop2 {
    let n = rs.len();
    let v = |p: P| Vec2::new(p[0], p[1]);
    let mut segs = Vec::with_capacity(2 * n);
    for i in 0..n {
        let rd = &rs[i];
        if rd.r > 0.0 {
            let d = sub(rd.entry, rd.center);
            segs.push(Seg2::Arc { center: v(rd.center), radius: rd.r, start: d[1].atan2(d[0]), sweep: rd.turn });
        }
        let next = rs[(i + 1) % n].entry;
        if norm(sub(next, rd.exit)) > 1e-12 * scale {
            segs.push(Seg2::Line { a: v(rd.exit), b: v(next) });
        }
    }
    Loop2 { segs }
}

fn loop_scale(pts: &[P]) -> f64 {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in pts {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    norm(sub(hi, lo)).max(1e-9)
}

/// A closed straight loop with each corner rounded to its radius (Ink's `(polygon pts)` with
/// `(vec u v 0 r)` corners): the arc tangent to both edges, whichever way the corner turns.
pub fn round_loop(corners: &[Corner]) -> Result<Loop2, String> {
    let pts: Vec<P> = corners.iter().map(|c| c.p).collect();
    Ok(rounded_loop(&rounds(corners)?, loop_scale(&pts)))
}

/// The exact opening of a straight-edged profile by `r`, with each loop's corners and the round
/// each takes (`r` where it turns towards the material, 0 elsewhere), outer loop first.
pub struct Opening {
    pub regions: Vec<Region2>,
    pub corners: Vec<Vec<Vec<Corner>>>,
}

/// The opening of `regs` by a disc of radius `r > 0`: each convex corner rounded to `r`, each
/// concave corner kept, refused unless that is exactly the union of discs of radius `r` inside.
pub fn opening_2d(regs: &[Region2], r: f64) -> Result<Opening, String> {
    if !(r > 0.0 && r.is_finite()) {
        return Err(format!("opening radius {r} must be positive"));
    }
    let mut loops: Vec<Vec<Vec<P>>> = Vec::with_capacity(regs.len());
    for reg in regs {
        let mut ls = Vec::new();
        for lp in reg.loops() {
            let pts = loop_corners(lp)
                .ok_or("opening-2d is replayed exactly for straight-edged profiles (polygons, rects, their unions and differences); this profile has curved edges")?;
            if pts.len() < 3 {
                return Err("opening-2d profile has a degenerate loop".into());
            }
            ls.push(pts);
        }
        loops.push(ls);
    }
    let all: Vec<P> = loops.iter().flatten().flatten().copied().collect();
    let scale = loop_scale(&all);
    let tol = 1e-9 * scale.max(r);
    let edges: Vec<(P, P)> = loops.iter().flatten().flat_map(|pts| (0..pts.len()).map(move |i| (pts[i], pts[(i + 1) % pts.len()]))).collect();
    let clearance = |a: P, b: P| edges.iter().map(|&(c, d)| seg_seg_dist(a, b, c, d)).fold(f64::INFINITY, f64::min);
    let refuse = |p: P| {
        format!(
            "opening-2d by {r} removes or reshapes a feature narrower than {} mm near ({:.4}, {:.4}); only the case where it rounds convex corners is replayed exactly",
            2.0 * r,
            p[0],
            p[1]
        )
    };

    let mut out = Opening { regions: Vec::with_capacity(regs.len()), corners: Vec::with_capacity(regs.len()) };
    for ls in &loops {
        let mut built = Vec::with_capacity(ls.len());
        let mut cs_all = Vec::with_capacity(ls.len());
        for pts in ls {
            let n = pts.len();
            let cs: Vec<Corner> = (0..n)
                .map(|i| {
                    let turn = cross(sub(pts[i], pts[(i + n - 1) % n]), sub(pts[(i + 1) % n], pts[i]));
                    Corner { p: pts[i], r: if turn > 0.0 { r } else { 0.0 } }
                })
                .collect();
            let rs = rounds(&cs).map_err(|e| format!("{} ({e})", refuse(pts[0])))?;
            // Every disc of radius r tangent to the rounded outline must lie inside the profile:
            // each round's centre and each straight run moved r inward clear every edge by r.
            for (i, rd) in rs.iter().enumerate() {
                if rd.r > 0.0 && clearance(rd.center, rd.center) < r - tol {
                    return Err(refuse(pts[i]));
                }
                let j = (i + 1) % n;
                let inward = mul(left(unit(sub(pts[j], pts[i]))), r);
                let (a, b) = (add(rd.exit, inward), add(rs[j].entry, inward));
                if clearance(a, b) < r - tol {
                    return Err(refuse(pts[i]));
                }
            }
            built.push(rounded_loop(&rs, scale));
            cs_all.push(cs);
        }
        let mut it = built.into_iter();
        let outer = it.next().unwrap_or_default();
        out.regions.push(Region2 { outer, holes: it.collect() });
        out.corners.push(cs_all);
    }
    Ok(out)
}

/// The cell Ink's std `opening` samples a 2D profile of extent `dx` x `dy` on for radius `r`
/// (`opening-cell` of the slab `opening-2d` makes): r/8, or extent/128 if finer, never under
/// 1e-4 of the extent, grown until 8 million samples cover the box.
pub fn ink_opening_cell(dx: f64, dy: f64, r: f64) -> f64 {
    let d = [dx, dy, 2.0 * (2.0 * r + 2.0)];
    let most = d.iter().copied().fold(0.0, f64::max);
    let samples = |h: f64| d.iter().fold(1.0, |n, x| n * (x / h + 7.0));
    let mut h = (r / 8.0).min(most / 128.0).max(most * 1e-4);
    for _ in 0..64 {
        if samples(h) > 8e6 {
            h *= 1.25;
        }
    }
    h
}

/// Ink source for `corners` (per region, per loop, outer first) as straight polygons with
/// `(vec u v 0 r)` rounds: holes subtracted, regions unioned.
pub fn ink_rounded_polygons(corners: &[Vec<Vec<Corner>>]) -> String {
    let poly = |cs: &Vec<Corner>| {
        let pts: Vec<String> =
            cs.iter().map(|c| if c.r > 0.0 { format!("(vec {:?} {:?} 0 {:?})", c.p[0], c.p[1], c.r) } else { format!("(vec {:?} {:?})", c.p[0], c.p[1]) }).collect();
        format!("(polygon (vec {}))", pts.join(" "))
    };
    let regions: Vec<String> = corners
        .iter()
        .map(|ls| match ls.as_slice() {
            [outer] => poly(outer),
            [outer, holes @ ..] => {
                let hs: Vec<String> = holes.iter().map(poly).collect();
                format!("(subtract {} {})", poly(outer), hs.join(" "))
            }
            [] => String::new(),
        })
        .collect();
    if regions.len() == 1 { regions.into_iter().next().unwrap_or_default() } else { format!("(min {})", regions.join(" ")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Region2 {
        Region2 { outer: Loop2::polygon(&[Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)]), holes: vec![] }
    }

    fn area(lp: &Loop2) -> f64 {
        // Exact signed area of a line + arc loop (shoelace plus each arc's circular segment).
        let mut a2 = 0.0;
        for s in &lp.segs {
            match *s {
                Seg2::Line { a, b } => a2 += a.x * b.y - b.x * a.y,
                Seg2::Arc { center, radius, start, sweep } => {
                    let (p0, p1) = (
                        [center.x + radius * start.cos(), center.y + radius * start.sin()],
                        [center.x + radius * (start + sweep).cos(), center.y + radius * (start + sweep).sin()],
                    );
                    a2 += p0[0] * p1[1] - p1[0] * p0[1] + radius * radius * (sweep - sweep.sin());
                }
                _ => unreachable!(),
            }
        }
        0.5 * a2
    }

    #[test]
    fn opening_of_a_rect_is_the_rounded_rect() {
        let o = opening_2d(&[rect(0.0, 0.0, 40.0, 30.0)], 5.0).unwrap();
        let want = 40.0 * 30.0 - (4.0 - std::f64::consts::PI) * 25.0;
        assert!((area(&o.regions[0].outer) - want).abs() < 1e-9, "{}", area(&o.regions[0].outer));
    }

    #[test]
    fn opening_keeps_concave_corners_sharp() {
        // An L: five convex corners rounded, the concave one at (10, 10) kept.
        let pts = [[0.0, 0.0], [30.0, 0.0], [30.0, 10.0], [10.0, 10.0], [10.0, 30.0], [0.0, 30.0]];
        let lp = Loop2::polygon(&pts.map(|p| Vec2::new(p[0], p[1])));
        let o = opening_2d(&[Region2 { outer: lp, holes: vec![] }], 2.0).unwrap();
        let radii: Vec<f64> = o.corners[0][0].iter().map(|c| c.r).collect();
        assert_eq!(radii, vec![2.0, 2.0, 2.0, 0.0, 2.0, 2.0]);
        let want = 500.0 - 5.0 * (4.0 - std::f64::consts::PI);
        assert!((area(&o.regions[0].outer) - want).abs() < 1e-9);
    }

    #[test]
    fn opening_refuses_necks_and_spikes() {
        // A 3 mm wide slot arm opened by 2: the arm (narrower than 4) vanishes.
        let pts = [[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [11.5, 20.0], [11.5, 40.0], [8.5, 40.0], [8.5, 20.0], [0.0, 20.0]];
        let lp = Loop2::polygon(&pts.map(|p| Vec2::new(p[0], p[1])));
        assert!(opening_2d(&[Region2 { outer: lp, holes: vec![] }], 2.0).is_err());
        // A dumbbell: two 20 mm squares joined by a 2 mm neck, opened by 2.
        let pts = [[0.0, 0.0], [20.0, 0.0], [20.0, 9.0], [40.0, 9.0], [40.0, 0.0], [60.0, 0.0], [60.0, 20.0], [40.0, 20.0], [40.0, 11.0], [20.0, 11.0], [20.0, 20.0], [0.0, 20.0]];
        let lp = Loop2::polygon(&pts.map(|p| Vec2::new(p[0], p[1])));
        assert!(opening_2d(&[Region2 { outer: lp, holes: vec![] }], 2.0).is_err());
        // A rect too small for the disc.
        assert!(opening_2d(&[rect(0.0, 0.0, 3.0, 30.0)], 2.0).is_err());
    }

    #[test]
    fn opening_of_a_plate_with_a_square_hole() {
        let mut reg = rect(0.0, 0.0, 50.0, 40.0);
        reg.holes.push(Loop2::polygon(&[Vec2::new(20.0, 15.0), Vec2::new(20.0, 25.0), Vec2::new(30.0, 25.0), Vec2::new(30.0, 15.0)]));
        let o = opening_2d(&[reg], 3.0).unwrap();
        // The hole's corners are concave for the plate: kept.
        assert!(o.corners[0][1].iter().all(|c| c.r == 0.0));
        assert!(o.corners[0][0].iter().all(|c| c.r == 3.0));
        assert!(ink_rounded_polygons(&o.corners).starts_with("(subtract (polygon"));
    }

    #[test]
    fn ink_cell_matches_std() {
        // 210 x 76 mm profile opened by 6: r/8.
        assert!((ink_opening_cell(210.0, 76.0, 6.0) - 0.75).abs() < 1e-12);
    }
}
