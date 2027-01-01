//! The exact morphological opening `(opening-2d f r)` of a profile of lines and circular arcs.
//!
//! Opening by r is the union of every disc of radius r inside the profile. Walking each loop
//! with the material on its left, an element is *good* if a disc of radius r rolls along it
//! inside: a line, a concave arc, or a convex arc of radius at least r. A *run* is what lies
//! between two good elements and turns too tightly for the disc: convex corners and convex
//! arcs of radius under r, chained by smooth joints. The opening replaces each run by the arc
//! of radius r tangent to the good elements on either side (its centre where their offsets by
//! r meet), and keeps everything else, concave corners sharp.
//!
//! That is the whole opening only where every such disc fits: [`opening_2d`] checks, with exact
//! segment / arc distances, that each run's disc and each disc rolled along a kept element
//! (its centre on the element's offset by r) clear the whole profile by r, and refuses
//! otherwise (a neck, slot or spike narrower than 2r, or a loop the disc cannot enter).

use cad_values::{Loop2, Region2, Seg2, Vec2};
use std::f64::consts::TAU;

use crate::math::v2::{P, add, cross, dot, left, mul, norm, sub, unit};

fn polar(c: P, r: f64, a: f64) -> P {
    [c[0] + r * a.cos(), c[1] + r * a.sin()]
}

/// A loop element: a segment, or an arc from angle `a0` sweeping `sw` (positive CCW).
#[derive(Clone, Copy, Debug)]
pub enum El {
    Line { a: P, b: P },
    Arc { c: P, r: f64, a0: f64, sw: f64 },
}

impl El {
    fn of(s: &Seg2) -> Option<El> {
        match *s {
            Seg2::Line { a, b } => Some(El::Line { a: [a.x, a.y], b: [b.x, b.y] }),
            Seg2::Arc { center, radius, start, sweep } => Some(El::Arc { c: [center.x, center.y], r: radius, a0: start, sw: sweep }),
            _ => None,
        }
    }

    fn seg(&self) -> Seg2 {
        match *self {
            El::Line { a, b } => Seg2::Line { a: Vec2::new(a[0], a[1]), b: Vec2::new(b[0], b[1]) },
            El::Arc { c, r, a0, sw } => Seg2::Arc { center: Vec2::new(c[0], c[1]), radius: r, start: a0, sweep: sw },
        }
    }

    fn at(&self, t: f64) -> P {
        match *self {
            El::Line { a, b } => add(a, mul(sub(b, a), t)),
            El::Arc { c, r, a0, sw } => polar(c, r, a0 + sw * t),
        }
    }

    fn start(&self) -> P {
        self.at(0.0)
    }

    fn end(&self) -> P {
        self.at(1.0)
    }

    /// The unit tangent at `t`, along the loop.
    fn tangent(&self, t: f64) -> P {
        match *self {
            El::Line { a, b } => unit(sub(b, a)),
            El::Arc { a0, sw, .. } => {
                let th = a0 + sw * t;
                mul([-th.sin(), th.cos()], sw.signum())
            }
        }
    }

    fn len(&self) -> f64 {
        match *self {
            El::Line { a, b } => norm(sub(b, a)),
            El::Arc { r, sw, .. } => r * sw.abs(),
        }
    }

    fn reversed(&self) -> El {
        match *self {
            El::Line { a, b } => El::Line { a: b, b: a },
            El::Arc { c, r, a0, sw } => El::Arc { c, r, a0: a0 + sw, sw: -sw },
        }
    }

    /// The part from `t0` to `t1`.
    fn part(&self, t0: f64, t1: f64) -> El {
        match *self {
            El::Line { .. } => El::Line { a: self.at(t0), b: self.at(t1) },
            El::Arc { c, r, a0, sw } => El::Arc { c, r, a0: a0 + sw * t0, sw: sw * (t1 - t0) },
        }
    }

    /// The parameter of the point of the element's line or circle nearest `p`: along a line
    /// unclamped, and on an arc its angle from the start along the sweep in [-slack, 2π - slack)
    /// over the sweep, so a point just before the start reads just below 0.
    fn param(&self, p: P) -> f64 {
        match *self {
            El::Line { a, b } => {
                let ab = sub(b, a);
                dot(sub(p, a), ab) / dot(ab, ab)
            }
            El::Arc { c, a0, sw, .. } => {
                let d = sub(p, c);
                let ang = d[1].atan2(d[0]);
                let mut delta = (ang - a0) * sw.signum();
                delta = delta.rem_euclid(TAU);
                // Read a point within a hair before the start as before it, not a turn later.
                if delta > TAU - 1e-9 {
                    delta -= TAU;
                }
                delta / sw.abs()
            }
        }
    }

    fn dist_point(&self, q: P) -> f64 {
        match *self {
            El::Line { a, b } => {
                let t = self.param(q).clamp(0.0, 1.0);
                if a == b {
                    return norm(sub(q, a));
                }
                norm(sub(q, self.at(t)))
            }
            El::Arc { c, r, .. } => {
                let d = norm(sub(q, c));
                let t = if d > 0.0 { self.param(q) } else { 0.0 };
                if (0.0..=1.0).contains(&t) || d == 0.0 { (d - r).abs() } else { norm(sub(q, self.start())).min(norm(sub(q, self.end()))) }
            }
        }
    }

    fn contains_angle_of(&self, q: P) -> bool {
        (0.0..=1.0).contains(&self.param(q))
    }
}

/// The points where the lines or circles of `x` and `y` meet.
fn meets(x: &El, y: &El) -> Vec<P> {
    match (*x, *y) {
        (El::Line { a, b }, El::Line { a: c, b: d }) => {
            let (ab, cd) = (sub(b, a), sub(d, c));
            let den = cross(ab, cd);
            if den == 0.0 {
                return vec![];
            }
            vec![add(a, mul(ab, cross(sub(c, a), cd) / den))]
        }
        (El::Line { a, b }, El::Arc { c, r, .. }) | (El::Arc { c, r, .. }, El::Line { a, b }) => line_circle(a, unit(sub(b, a)), c, r),
        (El::Arc { c: c1, r: r1, .. }, El::Arc { c: c2, r: r2, .. }) => circle_circle(c1, r1, c2, r2),
    }
}

fn line_circle(p: P, u: P, c: P, r: f64) -> Vec<P> {
    let f = add(p, mul(u, dot(sub(c, p), u)));
    let h2 = r * r - dot(sub(f, c), sub(f, c));
    if h2 < 0.0 {
        return vec![];
    }
    let h = h2.sqrt();
    vec![add(f, mul(u, h)), sub(f, mul(u, h))]
}

fn circle_circle(c1: P, r1: f64, c2: P, r2: f64) -> Vec<P> {
    let d = norm(sub(c2, c1));
    if d == 0.0 || d > r1 + r2 || d < (r1 - r2).abs() {
        return vec![];
    }
    let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
    let h = (r1 * r1 - a * a).max(0.0).sqrt();
    let u = unit(sub(c2, c1));
    let m = add(c1, mul(u, a));
    vec![add(m, mul(left(u), h)), sub(m, mul(left(u), h))]
}

/// The least distance between two elements: their crossings, their ends, and the critical
/// points of a circle against a line (along the perpendicular from its centre) or another
/// circle (along the line of centres).
fn el_dist(x: &El, y: &El) -> f64 {
    let on = |e: &El, p: P| match e {
        El::Line { .. } => (-1e-12..=1.0 + 1e-12).contains(&e.param(p)),
        El::Arc { .. } => e.contains_angle_of(p),
    };
    if meets(x, y).into_iter().any(|p| on(x, p) && on(y, p)) {
        return 0.0;
    }
    let mut m = y.dist_point(x.start()).min(y.dist_point(x.end())).min(x.dist_point(y.start())).min(x.dist_point(y.end()));
    let mut circle_points = |circle: &El, other: &El| {
        let El::Arc { c, r, .. } = *circle else { return };
        let dir = match *other {
            El::Line { a, b } => {
                let u = unit(sub(b, a));
                let f = add(a, mul(u, dot(sub(c, a), u)));
                let d = sub(f, c);
                if norm(d) > 0.0 { unit(d) } else { left(u) }
            }
            El::Arc { c: c2, .. } => {
                let d = sub(c2, c);
                if norm(d) > 0.0 { unit(d) } else { [1.0, 0.0] }
            }
        };
        for q in [add(c, mul(dir, r)), sub(c, mul(dir, r))] {
            if circle.contains_angle_of(q) {
                m = m.min(other.dist_point(q));
            }
        }
    };
    circle_points(x, y);
    circle_points(y, x);
    // Concentric arcs whose spans overlap are their radii apart.
    if let (El::Arc { c: c1, r: r1, .. }, El::Arc { c: c2, r: r2, .. }) = (x, y)
        && c1 == c2
        && (y.contains_angle_of(x.start()) || x.contains_angle_of(y.start()))
    {
        m = m.min((r1 - r2).abs());
    }
    m
}

/// The curve a disc of radius `r` rolled inside along `e` has its centre on: a line moved r to
/// the left, or a concentric circle (radius R - r for a convex arc, R + r for a concave one).
fn offset(e: &El, r: f64) -> El {
    match *e {
        El::Line { a, b } => {
            let n = mul(left(unit(sub(b, a))), r);
            El::Line { a: add(a, n), b: add(b, n) }
        }
        El::Arc { c, r: rr, a0, sw } => El::Arc { c, r: if sw > 0.0 { rr - r } else { rr + r }, a0, sw },
    }
}

/// The opening of a profile by `r`, its regions and the Ink source of the exact result.
pub struct Opening {
    pub regions: Vec<Region2>,
    pub ink: String,
}

fn signed_area(els: &[El]) -> f64 {
    let mut a2 = 0.0;
    for e in els {
        match *e {
            El::Line { a, b } => a2 += cross(a, b),
            El::Arc { r, sw, .. } => {
                let (p0, p1) = (e.start(), e.end());
                a2 += cross(p0, p1) + r * r * (sw - sw.sin());
            }
        }
    }
    0.5 * a2
}

/// The opening of `regs` (lines and arcs) by a disc of radius `r > 0`; refused where it is not
/// what [`opening_2d`]'s construction gives (see the module docs).
pub fn opening_2d(regs: &[Region2], r: f64) -> Result<Opening, String> {
    if !(r > 0.0 && r.is_finite()) {
        return Err(format!("opening radius {r} must be positive"));
    }
    // Each loop with its material on the left (outer loops counter-clockwise, holes clockwise),
    // and whether it was turned to be so.
    let mut loops: Vec<Vec<(Vec<El>, bool)>> = Vec::with_capacity(regs.len());
    for reg in regs {
        let mut ls = Vec::new();
        for (k, lp) in reg.loops().enumerate() {
            let mut els: Vec<El> = lp
                .segs
                .iter()
                .map(El::of)
                .collect::<Option<_>>()
                .ok_or("opening-2d is replayed exactly for profiles of lines and circular arcs; this one has a spline or conic edge")?;
            els.retain(|e| e.len() > 0.0);
            if els.is_empty() {
                return Err("opening-2d profile has a degenerate loop".into());
            }
            let ccw = signed_area(&els) > 0.0;
            let turned = ccw != (k == 0);
            if turned {
                els = els.iter().rev().map(El::reversed).collect();
            }
            ls.push((els, turned));
        }
        loops.push(ls);
    }
    let all: Vec<El> = loops.iter().flatten().flat_map(|(e, _)| e.iter().copied()).collect();
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for e in &all {
        for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let p = e.at(t);
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    let scale = norm(sub(hi, lo)).max(r);
    let tol = 1e-9 * scale;
    let refuse = |p: P, why: &str| {
        format!("opening-2d by {r} {why} near ({:.4}, {:.4}); only the opening that rounds convex corners and tight convex arcs to r is replayed exactly", p[0], p[1])
    };
    // The least distance from an element, or a point, to the profile's boundary.
    let clearance = |e: &El| all.iter().map(|o| el_dist(e, o)).fold(f64::INFINITY, f64::min);
    let point_clearance = |p: P| all.iter().map(|o| o.dist_point(p)).fold(f64::INFINITY, f64::min);
    // Where the centre of a disc rolled along `e` runs clears the boundary by r.
    let path_clear = |e: &El| match offset(e, r) {
        El::Arc { c, r: pr, .. } if pr <= 1e3 * tol => point_clearance(c),
        path => clearance(&path),
    } >= r - 1e3 * tol;

    let mut out_regions = Vec::with_capacity(loops.len());
    let mut out_loops: Vec<Vec<Vec<El>>> = Vec::with_capacity(loops.len());
    for ls in &loops {
        let mut built: Vec<Vec<El>> = Vec::with_capacity(ls.len());
        for (els, turned) in ls {
            let n = els.len();
            let good = |e: &El| match e {
                El::Line { .. } => true,
                El::Arc { r: rr, sw, .. } => *sw < 0.0 || *rr >= r - tol,
            };
            // The turn at the joint after element k (positive: towards the material, convex).
            let turn = |k: usize| {
                let (u, v) = (els[k].tangent(1.0), els[(k + 1) % n].tangent(0.0));
                cross(u, v).atan2(dot(u, v))
            };
            let joint_in_run = |k: usize| turn(k) > 1e-7 || !good(&els[k]) || !good(&els[(k + 1) % n]);
            let Some(first) = (0..n).find(|&k| good(&els[k])) else {
                return Err(refuse(els[0].start(), "removes a loop (every edge of it turns tighter than r)"));
            };
            // Each good element's kept parameter range, and the fillets after them.
            let mut keep: Vec<(f64, f64)> = vec![(0.0, 1.0); n];
            let mut fillet_after: Vec<Option<El>> = vec![None; n];
            let mut k = first;
            for _ in 0..n {
                if good(&els[k]) && joint_in_run(k) {
                    // The run after element k, up to the next good element.
                    let mut j = (k + 1) % n;
                    let mut steps = 0;
                    while !good(&els[j]) {
                        if turn((j + n - 1) % n) < -1e-7 || turn(j) < -1e-7 {
                            return Err(refuse(els[j].start(), "reshapes a tight arc beside a concave corner"));
                        }
                        j = (j + 1) % n;
                        steps += 1;
                        if steps > n {
                            break;
                        }
                    }
                    if j == k {
                        return Err(refuse(els[k].start(), "reshapes a loop with one edge it keeps"));
                    }
                    let (a, b) = (&els[k], &els[j]);
                    let (oa, ob) = (offset(a, r), offset(b, r));
                    // Candidate centres: where the offsets meet (a convex arc of radius r has
                    // its centre as its offset).
                    let mut centres = Vec::new();
                    match (oa, ob) {
                        (El::Arc { c, r: ra, .. }, _) if ra.abs() <= tol => centres.push(c),
                        (_, El::Arc { c, r: rb, .. }) if rb.abs() <= tol => centres.push(c),
                        _ => centres = meets(&oa, &ob),
                    }
                    // The tangent points are the centre's feet on the edges, at the same parameter.
                    let best = centres
                        .into_iter()
                        .map(|p| (p, a.param(p), b.param(p)))
                        .filter(|&(_, ta, tb)| ta >= keep[k].0 - 1e-9 && ta <= 1.0 + 1e-9 && (-1e-9..=1.0 + 1e-9).contains(&tb))
                        .min_by(|x, y| {
                            let cost = |v: &(P, f64, f64)| (1.0 - v.1) * a.len() + v.2 * b.len();
                            cost(x).total_cmp(&cost(y))
                        });
                    let Some((p, ta, tb)) = best else {
                        return Err(refuse(a.end(), "has no disc of radius r tangent to the edges around a corner"));
                    };
                    let (ta, tb) = (ta.min(1.0), tb.max(0.0));
                    let (pa, pb) = (a.at(ta), b.at(tb));
                    let (s0, s1) = (sub(pa, p), sub(pb, p));
                    let mut sweep = (s1[1].atan2(s1[0]) - s0[1].atan2(s0[0])).rem_euclid(TAU);
                    if sweep < 1e-12 {
                        sweep = 0.0;
                    }
                    keep[k].1 = ta;
                    keep[j].0 = tb;
                    if sweep > 0.0 {
                        fillet_after[k] = Some(El::Arc { c: p, r, a0: s0[1].atan2(s0[0]), sw: sweep });
                    }
                    if point_clearance(p) < r - 1e3 * tol {
                        return Err(refuse(p, "removes or reshapes a feature narrower than 2r"));
                    }
                }
                k = (k + 1) % n;
            }
            // The kept elements and fillets, in order, from the first good element.
            let mut loop_els = Vec::new();
            for step in 0..n {
                let k = (first + step) % n;
                if !good(&els[k]) {
                    continue;
                }
                let (t0, t1) = keep[k];
                if t0 > t1 + 1e-9 {
                    return Err(refuse(els[k].start(), "rounds two corners that overlap on one edge"));
                }
                if t1 > t0 {
                    let kept = els[k].part(t0, t1);
                    // Every disc rolled along what is kept stays inside.
                    if !path_clear(&kept) {
                        return Err(refuse(kept.at(0.5), "removes or reshapes a feature narrower than 2r"));
                    }
                    if kept.len() > tol {
                        loop_els.push(kept);
                    }
                }
                if let Some(f) = fillet_after[k] {
                    loop_els.push(f);
                }
            }
            if loop_els.is_empty() {
                return Err(refuse(els[0].start(), "removes a loop"));
            }
            if *turned {
                loop_els = loop_els.iter().rev().map(El::reversed).collect();
            }
            built.push(loop_els);
        }
        let mut it = built.iter().map(|els| Loop2 { segs: els.iter().map(El::seg).collect() });
        let outer = it.next().unwrap_or_default();
        out_regions.push(Region2 { outer, holes: it.collect() });
        out_loops.push(built);
    }
    Ok(Opening { regions: out_regions, ink: ink_source(&out_loops) })
}

/// How far Ink's own opening of a profile by `r`, sampled on cells of `h`, can stand from the
/// exact opening `regions` (two-way, as a field value at the exact boundary).
///
/// Ink opens as `(- (redistance (+ (redistance f h) q) h) q)`, `q = r - min(h, r/2)`. Each
/// redistance is the distance to a polyline through the boundary, sampled h apart and read back
/// bilinearly, and beyond the box it sampled (its shape's bounds grown by 3h, or more: Ink's
/// bounds are conservative) as the value at the nearest box point plus the distance to it.
/// - Bilinear interpolation of a distance is exact where it is linear, off by `h²/(4ρ)` where it
///   curves with radius ρ, and under by up to `(h/2)·sin(γ/2)` at a kink where two gradients
///   meet at γ: the first redistance's ridge at a convex corner, γ = the turn φ of its round.
///   So Ink's erosion E holds the exact one by `q + e_k` and lies in the one by `q - h²/(4q)`.
/// - Above (the exact boundary outside Ink's): each exact boundary point p has `g = p - (q + e_k)·n`
///   in E (an r-disc of the opening touches p), so Ink's field at p is at most
///   `|c - g| + |p - c| - q + h²/(4·3h)`, c being p clamped to Ink's box. That box holds `g`'s
///   box grown by 3h and may be larger; the sum is convex in c, so its worst is at c clamped to
///   that least box, or at either mixed corner between it and p.
/// - Below (Ink's boundary outside the exact): Ink's ball is h smaller and its erosion up to
///   `h²/(4q)` larger; a round of turn φ moves with them by `sec(φ/2) - 1` times the change.
pub fn sampled_tolerance(h: f64, r: f64, regions: &[Region2]) -> f64 {
    let shrink = h.min(0.5 * r);
    let q = r - shrink;
    let (mut stretch, mut kink) = (0.0f64, 0.0f64);
    // Boundary points and their outward normals, each p and g moving under h/16 between samples.
    let mut samples: Vec<(P, P)> = Vec::new();
    for reg in regions {
        for (k, lp) in reg.loops().enumerate() {
            let mut els: Vec<El> = lp.segs.iter().filter_map(El::of).collect();
            if (signed_area(&els) > 0.0) != (k == 0) {
                els = els.iter().rev().map(El::reversed).collect();
            }
            for e in &els {
                let mut rate = 1.0;
                if let El::Arc { r: ra, sw, .. } = *e {
                    // Material on the left: a convex arc turns left. The opening's own rounds are
                    // its arcs of radius r under half a turn.
                    if sw > 0.0 && (ra - r).abs() <= 1e-9 * r.max(1.0) && sw < std::f64::consts::PI - 1e-9 {
                        stretch = stretch.max(1.0 / (0.5 * sw).cos() - 1.0);
                        kink = kink.max((0.5 * sw).sin());
                    }
                    if sw < 0.0 {
                        rate = (ra + r) / ra;
                    }
                }
                let n = (e.len() * rate / (h / 16.0)).ceil().max(1.0) as usize;
                for i in 0..=n {
                    let t = i as f64 / n as f64;
                    let tan = e.tangent(t);
                    samples.push((e.at(t), [tan[1], -tan[0]]));
                }
            }
        }
    }
    let e_k = 0.5 * h * kink;
    let curve_in = h * h / (4.0 * q);
    let curve_out = h * h / (4.0 * q.min(3.0 * h));
    let gs: Vec<P> = samples.iter().map(|(p, n)| sub(*p, mul(*n, q + e_k))).collect();
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for g in &gs {
        for k in 0..2 {
            lo[k] = lo[k].min(g[k] - 3.0 * h);
            hi[k] = hi[k].max(g[k] + 3.0 * h);
        }
    }
    let mut above = 0.0f64;
    for ((p, _), g) in samples.iter().zip(&gs) {
        let c0 = [p[0].clamp(lo[0], hi[0]), p[1].clamp(lo[1], hi[1])];
        for c in [c0, [c0[0], p[1]], [p[0], c0[1]]] {
            above = above.max(norm(sub(c, *g)) + norm(sub(*p, c)) - q);
        }
    }
    // Between samples p and g move under h/16, so the sum moves under h/4: h/8 off its peak.
    let above = above + curve_out + h / 8.0;
    let below = (shrink + curve_in) * stretch + curve_in + e_k;
    above.max(below)
}

/// Ink source for loops of lines and arcs (per region, outer first): polygons with bulge
/// arcs (each under half a turn, so Ink builds them exactly), holes subtracted, regions united.
fn ink_source(regions: &[Vec<Vec<El>>]) -> String {
    let poly = |els: &Vec<El>| {
        let mut pts = Vec::new();
        for e in els {
            match *e {
                El::Line { a, .. } => pts.push(format!("(vec {:?} {:?})", a[0], a[1])),
                El::Arc { sw, .. } => {
                    let pieces = (sw.abs() / (0.45 * TAU)).ceil().max(1.0) as usize;
                    for i in 0..pieces {
                        let piece = e.part(i as f64 / pieces as f64, (i + 1) as f64 / pieces as f64);
                        let El::Arc { sw: psw, .. } = piece else { continue };
                        let p = piece.start();
                        pts.push(format!("(vec {:?} {:?} {:?})", p[0], p[1], (psw / 4.0).tan()));
                    }
                }
            }
        }
        format!("(polygon (vec {}))", pts.join(" "))
    };
    let regs: Vec<String> = regions
        .iter()
        .map(|ls| match ls.as_slice() {
            [outer] => poly(outer),
            [outer, holes @ ..] => format!("(subtract {} {})", poly(outer), holes.iter().map(poly).collect::<Vec<_>>().join(" ")),
            [] => String::new(),
        })
        .collect();
    if regs.len() == 1 { regs.into_iter().next().unwrap_or_default() } else { format!("(min {})", regs.join(" ")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn area(rs: &[Region2]) -> f64 {
        rs.iter()
            .map(|r| {
                let a = |lp: &Loop2| signed_area(&lp.segs.iter().filter_map(El::of).collect::<Vec<_>>()).abs();
                a(&r.outer) - r.holes.iter().map(a).sum::<f64>()
            })
            .sum()
    }

    fn rounded_rect(w: f64, h: f64, rc: f64) -> Region2 {
        let (x, y) = (w / 2.0, h / 2.0);
        let v = |p: [f64; 2]| Vec2::new(p[0], p[1]);
        let arc = |c: [f64; 2], a0: f64| Seg2::Arc { center: v(c), radius: rc, start: a0, sweep: PI / 2.0 };
        Region2 {
            outer: Loop2 {
                segs: vec![
                    Seg2::Line { a: v([-x + rc, -y]), b: v([x - rc, -y]) },
                    arc([x - rc, -y + rc], -PI / 2.0),
                    Seg2::Line { a: v([x, -y + rc]), b: v([x, y - rc]) },
                    arc([x - rc, y - rc], 0.0),
                    Seg2::Line { a: v([x - rc, y]), b: v([-x + rc, y]) },
                    arc([-x + rc, y - rc], PI / 2.0),
                    Seg2::Line { a: v([-x, y - rc]), b: v([-x, -y + rc]) },
                    arc([-x + rc, -y + rc], PI),
                ],
            },
            holes: vec![],
        }
    }

    #[test]
    fn sampled_tolerance_holds_inks_measured_error_and_not_a_sharp_corner() {
        // Measured with the real `ink`: a 40 x 30 rect opened by 5 on Ink's own cell (0.3125)
        // stands up to 0.522 mm off the exact rounded rect. A corner left sharp stands
        // 5 (√2 - 1) = 2.07 mm off it, and must still fail.
        let t = sampled_tolerance(0.3125, 5.0, &[rounded_rect(40.0, 30.0, 5.0)]);
        assert!(t > 0.522 && t < 5.0 * (2f64.sqrt() - 1.0), "{t}");
    }

    #[test]
    fn tight_rounds_open_to_r_and_wide_ones_stay() {
        // A 40 x 30 rect rounded 1, opened by 5: the rounded rect of radius 5.
        let o = opening_2d(&[rounded_rect(40.0, 30.0, 1.0)], 5.0).unwrap();
        let want = 40.0 * 30.0 - (4.0 - PI) * 25.0;
        assert!((area(&o.regions) - want).abs() < 1e-9, "{}", area(&o.regions));
        assert!(o.ink.starts_with("(polygon"), "{}", o.ink);
        // Rounded 6, opened by 5: unchanged.
        let o = opening_2d(&[rounded_rect(40.0, 30.0, 6.0)], 5.0).unwrap();
        assert!((area(&o.regions) - (1200.0 - (4.0 - PI) * 36.0)).abs() < 1e-9);
    }

    #[test]
    fn a_round_hole_stays_and_a_disc_smaller_than_r_refuses() {
        let mut reg = rounded_rect(40.0, 30.0, 1.0);
        reg.holes.push(Loop2 { segs: vec![Seg2::Arc { center: Vec2::new(0.0, 0.0), radius: 4.0, start: 0.0, sweep: -TAU }] });
        let o = opening_2d(&[reg], 3.0).unwrap();
        let want = 1200.0 - (4.0 - PI) * 9.0 - PI * 16.0;
        assert!((area(&o.regions) - want).abs() < 1e-9, "{}", area(&o.regions));
        assert!(o.ink.contains("(subtract (polygon"), "{}", o.ink);
        // A disc of radius 2 opened by 3 vanishes: refused.
        let disc = Region2 { outer: Loop2::circle(Vec2::new(0.0, 0.0), 2.0), holes: vec![] };
        assert!(opening_2d(&[disc], 3.0).is_err());
        // A 4 mm wide stadium opened by 3 (wider than 2r is 6 needed): refused.
        let thin = rounded_rect(40.0, 4.0, 2.0);
        assert!(opening_2d(&[thin], 3.0).is_err());
    }

    #[test]
    fn a_d_shape_rounds_its_corners_against_the_arc() {
        // Half disc of radius 10 (arc over the top, flat bottom), opened by 2: two corners where
        // the flat meets the arc round to 2, each tangent to the line and inside the arc.
        let v = |x: f64, y: f64| Vec2::new(x, y);
        let reg = Region2 {
            outer: Loop2 { segs: vec![Seg2::Line { a: v(-10.0, 0.0), b: v(10.0, 0.0) }, Seg2::Arc { center: v(0.0, 0.0), radius: 10.0, start: 0.0, sweep: PI }] },
            holes: vec![],
        };
        let o = opening_2d(&[reg], 2.0).unwrap();
        // Each corner's fillet centre is 2 above the line and 8 from the arc's centre.
        let fillets: Vec<El> = o.regions[0].outer.segs.iter().filter_map(El::of).filter(|e| matches!(e, El::Arc { r, .. } if (*r - 2.0).abs() < 1e-12)).collect();
        assert_eq!(fillets.len(), 2);
        for f in fillets {
            let El::Arc { c, .. } = f else { unreachable!() };
            assert!((c[1] - 2.0).abs() < 1e-12 && (norm(c) - 8.0).abs() < 1e-12, "{c:?}");
        }
        assert!(area(&o.regions) < 50.0 * PI && area(&o.regions) > 50.0 * PI - 4.0);
    }
}
