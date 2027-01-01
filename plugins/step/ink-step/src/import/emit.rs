//! A construction as Ink text: named heights, outlines, diameters and positions over a short body.

use std::fmt::Write;

use super::faces::V3;
use super::geom2::{P, Region, Seg, dist};
use super::solve::{Frame, Model, Prim, Rim, Shape};
use crate::math::v2::{cross, dot, sub};
use crate::math::{add3, norm3, scale3, sub3};

/// An outline of more corners than this is a sampled curve nobody would edit.
pub const MAX_CORNERS: usize = 240;

fn num(v: f64) -> String {
    let round = |k: f64| (v * k).round() / k;
    // A micron-clean number where the file's own rounding noise is all that hides one.
    let v = if (v - round(1e4)).abs() < 3e-6 { round(1e4) } else { round(1e6) };
    if v == 0.0 { "0".into() } else { format!("{v}") }
}

fn fine(v: f64) -> String {
    let v = (v * 1e10).round() / 1e10;
    if v == 0.0 { "0".into() } else { format!("{v}") }
}

fn cardinal(w: V3) -> Option<usize> {
    (0..3).find(|&k| w[k] > 1.0 - 1e-12)
}

struct Text {
    defs: String,
    /// Named heights along x, y and z.
    levels: [Vec<(f64, String)>; 3],
    outlines: usize,
    seen: Vec<(String, String)>,
    /// Outlines written where they are used, unnamed: parts of an intersection, which `ink check`
    /// would else remark on for each part that the others hide.
    inline: bool,
    /// Whether to write a 45 degree bevel as std's, which reads better, or as a drafted outline,
    /// which is exact where std reads an outline with arcs a little under its distance.
    std_bevel: bool,
}

impl Text {
    /// Height `v` along world axis `k`: a named level, or one passed by, where it is that.
    fn level(&self, k: usize, v: f64) -> String {
        let near = |d: f64| self.levels[k].iter().find(|l| (l.0 + d - v).abs() < 1e-6).map(|l| &l.1);
        if let Some(l) = near(0.0) {
            return l.clone();
        }
        for d in [1.0, -1.0] {
            if let Some(l) = near(d) {
                return format!("({} {l} 1)", if d > 0.0 { "+" } else { "-" });
            }
        }
        num(v)
    }

    fn outline(&mut self, r: &Region) -> String {
        // Each outline less its own holes: one inside another's hole is an island, not cut by it.
        let (outer, holes) = (r.outlines(), r.holes());
        let within = |a: &Region, b: &Region| a.loops[0].first().is_some_and(|s| b.inside(s.at(0.5)));
        let owner = |h: &Region| (0..outer.len()).filter(|&i| within(h, &outer[i])).min_by(|&i, &j| outer[i].area().total_cmp(&outer[j].area()));
        let whole = |(i, o): (usize, &Region)| {
            let cut: Vec<String> = holes.iter().filter(|h| owner(h) == Some(i)).map(|h| profile(&h.loops[0])).collect();
            let edge = profile(&o.loops[0]);
            if cut.is_empty() { edge } else { format!("(subtract {edge} {})", cut.join(" ")) }
        };
        let all: Vec<String> = outer.iter().enumerate().map(whole).collect();
        let body = if let [one] = all.as_slice() { one.clone() } else { format!("(min {})", all.join(" ")) };
        if body.len() < 40 || self.inline {
            return body;
        }
        if let Some((_, n)) = self.seen.iter().find(|s| s.0 == body) {
            return n.clone();
        }
        self.outlines += 1;
        let name = format!("outline-{}", self.outlines);
        let _ = writeln!(self.defs, "(def {name} {body})");
        self.seen.push((body, name.clone()));
        name
    }

    /// `q` as an expression; `named` gives a round one's diameter by name.
    fn prim(&mut self, q: &Prim, named: Option<&str>) -> String {
        let q = &drawn_from_origin(q);
        let k = cardinal(q.frame.w);
        let half = |r: f64| named.map_or_else(|| num(r), |n| format!("(/ {n} 2)"));
        match &q.shape {
            Shape::Rim { keep, level, top, rim, lo, hi } => {
                // The kept end reaches past the box the other way, so only the broken edge shows.
                let far = if *top { lo[2] - 1.0 } else { hi[2] + 1.0 };
                let (z0, z1) = if *top { (far, *level) } else { (*level, far) };
                let rims = if *top { [Rim::Sharp, *rim] } else { [*rim, Rim::Sharp] };
                let block = [[lo[0], lo[1]], [hi[0], lo[1]], [hi[0], hi[1]], [lo[0], hi[1]]];
                let block = Region { loops: vec![(0..4).map(|i| Seg::line(block[i], block[(i + 1) % 4])).collect()] };
                let block = Prim::new(q.frame, Shape::Prism { region: block, z0: lo[2], z1: hi[2], rims: [Rim::Sharp; 2] });
                let kept = Prim::new(q.frame, Shape::Prism { region: keep.clone(), z0, z1, rims });
                format!("(subtract {} {})", self.prim(&block, None), self.prim(&kept, None))
            }
            Shape::Common(all) => {
                self.inline = true;
                let parts: Vec<String> = all.iter().map(|p| self.prim(p, None)).collect();
                self.inline = false;
                format!("(max {})", parts.join("\n        "))
            }
            Shape::Beyond { n, d } => format!("(half-space {} {} {} {})", fine(-n[0]), fine(-n[1]), fine(-n[2]), num(-d)),
            Shape::Prism { region, z0, z1, rims } => {
                let ends = match k {
                    Some(k) => [self.level(k, *z0), self.level(k, *z1)],
                    None => [num(*z0), num(*z1)],
                };
                let [a, b] = &ends;
                if let (Some(k), [Rim::Sharp, Rim::Sharp]) = (k, rims) {
                    if let Some((c, r)) = region.circle() {
                        return rod(k, &half(r), a, b, c);
                    }
                    if let Some((lo, hi)) = rectangle(region) {
                        let mut e = [String::new(), String::new(), String::new()];
                        e[k] = format!("{a} {b}");
                        for (i, j) in [((k + 1) % 3, 0), ((k + 2) % 3, 1)] {
                            e[i] = format!("{} {}", self.level(i, lo[j]), self.level(i, hi[j]));
                        }
                        return format!("(box-bounds {} {} {})", e[0], e[1], e[2]);
                    }
                }
                let g = match region.circle() {
                    Some((c, r)) if c[0].abs() < 1e-9 && c[1].abs() < 1e-9 => format!("(circle-2d {})", half(r)),
                    Some((c, r)) => format!("(move (circle-2d {}) {} {} 0)", half(r), num(c[0]), num(c[1])),
                    None => self.outline(region),
                };
                let along = |s: String| match k {
                    Some(0) => format!("(warp {s} y z x)"),
                    Some(1) => format!("(warp {s} z x y)"),
                    Some(_) => s,
                    None => format!("(place {s} {})", at(&q.frame)),
                };
                // std's own bevel is 45 degrees and rounds an inside corner; the mitre, and any
                // other angle, is a drafted outline.
                let std_bevel = self.std_bevel;
                let plain = |r: Rim| std_bevel && matches!(r, Rim::Bevel(h, e) if (h - e).abs() < 1e-6 && !region.has_sharp_inside_corner());
                let c = |r: Rim| if let Rim::Bevel(h, _) = r { num(h) } else { "0".into() };
                match *rims {
                    [Rim::Sharp, Rim::Sharp] => match k {
                        Some(k) => format!("(extrude-{} {g} {a} {b})", ["x", "y", "z"][k]),
                        None => along(format!("(extrude-z {g} {a} {b})")),
                    },
                    [Rim::Sharp, r] if plain(r) => along(format!("(extrude-z-chamfer {g} {a} {b} {})", c(r))),
                    [Rim::Sharp, Rim::Round(c)] => along(format!("(extrude-z-round {g} {a} {b} {})", num(c))),
                    [r0, r1] => {
                        let mut parts = Vec::new();
                        if plain(r0) || plain(r1) {
                            let [c0, c1] = [r0, r1].map(|r| if plain(r) { c(r) } else { "0".into() });
                            parts.push(format!("(extrude-z-chamfer-ends {g} {a} {b} {c0} {c1})"));
                        }
                        if let Rim::Round(r) = r1 {
                            parts.push(format!("(extrude-z-round {g} {a} {b} {})", num(r)));
                        }
                        if let Rim::Round(r) = r0 {
                            parts.push(format!("(mirror-z (extrude-z-round {g} (neg {b}) (neg {a}) {}))", num(r)));
                        }
                        let bevels = [(r0, z0, 1.0), (r1, z1, -1.0)];
                        for (r, z, up) in bevels.into_iter().filter(|b| matches!(b.0, Rim::Bevel(..)) && !plain(b.0)) {
                            if parts.is_empty() {
                                parts.push(format!("(slab-z {a} {b})"));
                            }
                            let Rim::Bevel(h, e) = r else { continue };
                            let lean = up * (e / h).atan().to_degrees();
                            let walls: Vec<String> = region
                                .loops
                                .iter()
                                .map(|l| {
                                    let hole = Region { loops: vec![l.clone()] }.area() < 0.0;
                                    let l: Vec<Seg> = if hole { l.iter().rev().map(Seg::rev).collect() } else { l.clone() };
                                    let (sign, lean) = if hole { ("neg ", -lean) } else { ("", lean) };
                                    let span = if up > 0.0 { format!("(neg {}) 0", num(h)) } else { format!("0 {}", num(h)) };
                                    let wall = format!("(polygon {} {} {span})", corners(&l, true), fine(lean));
                                    if hole { format!("({sign}{wall})") } else { wall }
                                })
                                .collect();
                            let walls = if walls.len() == 1 { walls[0].clone() } else { format!("(max {})", walls.join(" ")) };
                            parts.push(format!("(move {walls} 0 0 {})", num(z + up * h)));
                        }
                        along(if parts.len() == 1 { parts.remove(0) } else { format!("(max {})", parts.join(" ")) })
                    }
                }
            }
            Shape::Turned { region } => {
                let o = q.frame.o;
                let (rod_like, lo, hi) = match rectangle(region) {
                    Some((lo, hi)) => (lo[0].abs() < 1e-9, lo, hi),
                    None => (false, [0.0; 2], [0.0; 2]),
                };
                if let (Some(k), true) = (k, rod_like) {
                    let (a, b) = (self.level(k, lo[1]), self.level(k, hi[1]));
                    return rod(k, &half(hi[0]), &a, &b, [o[(k + 1) % 3], o[(k + 2) % 3]]);
                }
                let body = if rod_like {
                    format!("(extrude-z (circle-2d {}) {} {})", half(hi[0]), num(lo[1]), num(hi[1]))
                } else if let Some((r0, r1, z0, z1)) = frustum(region) {
                    format!("(cone-z {} {} {} {})", num(r0), num(r1), num(z0), num(z1))
                } else if let Some((r, z)) = ball(region) {
                    let s = format!("(sphere {})", num(r));
                    if z.abs() < 1e-9 { s } else { format!("(move {s} 0 0 {})", num(z)) }
                } else {
                    format!("(revolve-z {})", self.outline(region))
                };
                let Some(k) = k else { return format!("(place {body} {})", at(&q.frame)) };
                let turned = match k {
                    0 => format!("(warp {body} y z x)"),
                    1 => format!("(warp {body} z x y)"),
                    _ => body,
                };
                if norm3(o) < 1e-9 { turned } else { format!("(move {turned} {} {} {})", num(o[0]), num(o[1]), num(o[2])) }
            }
        }
    }
}

fn rod(k: usize, r: &str, a: &str, b: &str, c: P) -> String {
    // The frame's x and y are the next two world axes round; `rod-y` takes x before z.
    let (p, q) = if k == 1 { (c[1], c[0]) } else { (c[0], c[1]) };
    format!("(rod-{} {r} {a} {b} {} {})", ["x", "y", "z"][k], num(p), num(q))
}

/// Where `f`'s own axes stand, as the turn that takes the world's to them and the move after.
fn at(f: &Frame) -> String {
    let (u, v, w) = (f.u, f.v, f.w);
    let cos = ((u[0] + v[1] + w[2] - 1.0) * 0.5).clamp(-1.0, 1.0);
    let ax = [v[2] - w[1], w[0] - u[2], u[1] - v[0]];
    let sin = 0.5 * norm3(ax);
    let deg = sin.atan2(cos).to_degrees();
    let axis = if sin > 1e-7 {
        scale3(ax, 0.5 / sin)
    } else {
        // Half a turn: the axis is the column of (R + I) that is longest.
        let col = [[u[0] + 1.0, u[1], u[2]], [v[0], v[1] + 1.0, v[2]], [w[0], w[1], w[2] + 1.0]];
        let c = col.into_iter().max_by(|a, b| norm3(*a).total_cmp(&norm3(*b))).unwrap_or([0., 0., 1.]);
        scale3(c, 1.0 / norm3(c).max(1e-12))
    };
    let mut s = String::from("(at");
    if deg > 1e-7 {
        let _ = match (0..3).find(|&k| axis[k].abs() > 1.0 - 1e-12) {
            Some(k) => write!(s, " (rot-{} {})", ["x", "y", "z"][k], fine(deg * axis[k].signum())),
            None => write!(s, " (rot {} {} {} {})", fine(axis[0]), fine(axis[1]), fine(axis[2]), fine(deg)),
        };
    }
    if norm3(f.o) > 1e-9 {
        let _ = write!(s, " (move {} {} {})", num(f.o[0]), num(f.o[1]), num(f.o[2]));
    }
    s + ")"
}

fn rectangle(r: &Region) -> Option<(P, P)> {
    let [l] = r.loops.as_slice() else { return None };
    let flat = |s: &Seg| s.arc.is_none() && ((s.a[0] - s.b[0]).abs() < 1e-6 || (s.a[1] - s.b[1]).abs() < 1e-6);
    (l.len() == 4 && l.iter().all(flat)).then(|| r.bounds())
}

/// A cone or frustum with its axis on x = 0: radii and heights at its two ends.
fn frustum(r: &Region) -> Option<(f64, f64, f64, f64)> {
    let [l] = r.loops.as_slice() else { return None };
    if !(3..=4).contains(&l.len()) || l.iter().any(|s| s.arc.is_some()) {
        return None;
    }
    let (lo, hi) = r.bounds();
    let radius = |z: f64| {
        let at: Vec<f64> = l.iter().filter(|s| (s.a[1] - z).abs() < 1e-7).map(|s| s.a[0]).collect();
        (at.iter().any(|x| x.abs() < 1e-7)).then(|| at.iter().copied().fold(0.0, f64::max))
    };
    let whole = l.iter().all(|s| (s.a[1] - lo[1]).abs() < 1e-7 || (s.a[1] - hi[1]).abs() < 1e-7);
    if !whole { None } else { Some((radius(lo[1])?, radius(hi[1])?, lo[1], hi[1])) }
}

fn ball(r: &Region) -> Option<(f64, f64)> {
    let [l] = r.loops.as_slice() else { return None };
    match l.as_slice() {
        [a, b] => {
            let k = a.arc.or(b.arc)?;
            (a.arc.is_none() != b.arc.is_none() && k.c[0].abs() < 1e-7 && (k.sweep - std::f64::consts::PI).abs() < 1e-6).then_some((k.r, k.c[1]))
        }
        _ => None,
    }
}

/// One closed loop as a 2D profile.
fn profile(l: &[Seg]) -> String {
    if let [Seg { arc: Some(k), .. }] = l {
        let c = format!("(circle-2d {})", num(k.r));
        return if k.c[0].abs() < 1e-9 && k.c[1].abs() < 1e-9 { c } else { format!("(move {c} {} {} 0)", num(k.c[0]), num(k.c[1])) };
    }
    format!("(polygon {})", corners(l, false))
}

/// The points of one closed loop. An arc tangent to the lines either side of it is the rounding
/// of the corner they make, which is how one would draw it; one to be `drafted` stays an arc, whose
/// wall is a cone, and in pieces under a third of a turn.
fn corners(l: &[Seg], drafted: bool) -> String {
    let pieces: Vec<Seg> = l
        .iter()
        .flat_map(|s| {
            let n = s.arc.filter(|_| drafted).map_or(1, |k| (k.sweep.abs() / 2.0).ceil() as usize);
            (0..n).map(move |i| s.part(i as f64 / n as f64, (i + 1) as f64 / n as f64))
        })
        .collect();
    let l = &pieces[..];
    let n = l.len();
    let corner = |i: usize| -> Option<(P, f64)> {
        let (p, s, q) = (&l[(i + n - 1) % n], &l[i], &l[(i + 1) % n]);
        let k = s.arc?;
        if drafted || n < 5 || p.arc.is_some() || q.arc.is_some() || k.sweep.abs() > 2.8 {
            return None;
        }
        let tangent = |a: P, b: P| dot(a, b) > 0.0 && cross(a, b).abs() < 1e-5;
        if !tangent(p.dir(1.0), s.dir(0.0)) || !tangent(s.dir(1.0), q.dir(0.0)) {
            return None;
        }
        let (d, e) = (p.dir(0.5), q.dir(0.5));
        let t = cross(sub(q.a, p.b), e) / cross(d, e);
        t.is_finite().then(|| ([p.b[0] + d[0] * t, p.b[1] + d[1] * t], k.r))
    };
    let corners: Vec<Option<(P, f64)>> = (0..n).map(corner).collect();
    let mut pts = Vec::new();
    for i in 0..n {
        let after_round = corners[(i + n - 1) % n].is_some();
        match corners[i] {
            Some((c, r)) => pts.push(format!("(vec {} {} 0 {})", num(c[0]), num(c[1]), num(r))),
            None if after_round => {}
            None if l[i].arc.is_some() => pts.push(format!("(vec {} {} {})", num(l[i].a[0]), num(l[i].a[1]), fine(l[i].bulge()))),
            None => pts.push(format!("(vec {} {})", num(l[i].a[0]), num(l[i].a[1]))),
        }
    }
    format!("(vec {})", pts.join(" "))
}

/// How far `b` stands from `a`, if it is `a` moved and nothing else.
fn shift(a: &Prim, b: &Prim) -> Option<V3> {
    let same = |p: V3, q: V3| norm3(sub3(p, q)) < 1e-7;
    if !same(a.frame.u, b.frame.u) || !same(a.frame.v, b.frame.v) || !same(a.frame.w, b.frame.w) {
        return None;
    }
    let match_regions = |r: &Region, q: &Region| -> Option<P> {
        let ([l], [m]) = (r.loops.as_slice(), q.loops.as_slice()) else { return None };
        if l.len() != m.len() {
            return None;
        }
        // Loops may start anywhere: line them up by their lowest corner.
        let first = |l: &[Seg]| (0..l.len()).min_by(|&i, &j| (l[i].a[0] + 1e-3 * l[i].a[1]).total_cmp(&(l[j].a[0] + 1e-3 * l[j].a[1]))).unwrap_or(0);
        let (i, j, n) = (first(l), first(m), l.len());
        let circles = r.circle().zip(q.circle());
        let d = circles.map_or_else(|| sub(m[j].a, l[i].a), |(a, b)| sub(b.0, a.0));
        let ok = |t: usize| {
            let (s, o) = (&l[(i + t) % n], &m[(j + t) % n]);
            let mid = s.at(0.5);
            circles.is_some_and(|(a, b)| (a.1 - b.1).abs() < 2e-5) || (dist(sub(o.a, d), s.a) < 2e-5 && dist(sub(o.at(0.5), d), mid) < 2e-5)
        };
        (0..n).all(ok).then_some(d)
    };
    let d = sub3(b.frame.o, a.frame.o);
    match (&a.shape, &b.shape) {
        (Shape::Prism { region: r, z0, z1, rims }, Shape::Prism { region: q, z0: y0, z1: y1, rims: s }) if ((z1 - z0) - (y1 - y0)).abs() < 1e-6 && rims == s => {
            let e = match_regions(r, q)?;
            let f = &a.frame;
            Some(add3(d, add3(scale3(f.u, e[0]), add3(scale3(f.v, e[1]), scale3(f.w, y0 - z0)))))
        }
        (Shape::Turned { region: r }, Shape::Turned { region: q }) => {
            let e = match_regions(r, q)?;
            (e[0].abs() < 1e-6).then(|| add3(d, scale3(a.frame.w, e[1])))
        }
        _ => None,
    }
}

/// The first of `at` and the step to each next, where they stand in a row evenly spaced.
fn row(at: &[V3]) -> Option<(V3, V3)> {
    if at.len() < 3 {
        return None;
    }
    let far = at.iter().max_by(|a, b| norm3(sub3(**a, at[0])).total_cmp(&norm3(sub3(**b, at[0]))))?;
    let d = sub3(*far, at[0]);
    let mut v = at.to_vec();
    v.sort_by(|a, b| crate::math::dot3(*a, d).total_cmp(&crate::math::dot3(*b, d)));
    // Counted the way its largest coordinate grows.
    let k = (0..3).max_by(|&i, &j| d[i].abs().total_cmp(&d[j].abs()))?;
    if d[k] < 0.0 {
        v.reverse();
    }
    let step = scale3(sub3(v[v.len() - 1], v[0]), 1.0 / (v.len() - 1) as f64);
    let even = v.iter().enumerate().all(|(i, p)| norm3(sub3(*p, add3(v[0], scale3(step, i as f64)))) < 2e-5);
    even.then_some((v[0], step))
}

/// A point `q` can be read from: its own centre, so that its copies' positions are theirs.
fn anchor(q: &Prim) -> V3 {
    let c = match &q.shape {
        Shape::Turned { .. } => return q.frame.o,
        Shape::Prism { region, .. } => region.circle().map_or_else(
            || {
                let (lo, hi) = region.bounds();
                [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])]
            },
            |c| c.0,
        ),
        Shape::Rim { .. } | Shape::Beyond { .. } | Shape::Common(_) => return [0.0; 3],
    };
    add3(q.frame.o, add3(scale3(q.frame.u, c[0]), scale3(q.frame.v, c[1])))
}

/// `q` with an outline along a world axis given in the world's own coordinates, which is where
/// `extrude-x`, `-y` and `-z` draw it.
fn drawn_from_origin(q: &Prim) -> Prim {
    let o = q.frame.o;
    if cardinal(q.frame.w).is_none() || norm3(o) == 0.0 || !matches!(q.shape, Shape::Prism { .. }) {
        return q.clone();
    }
    moved(&Prim::new(Frame { o: [0.0; 3], ..q.frame }, q.shape.clone()), o)
}

fn moved(q: &Prim, d: V3) -> Prim {
    let f = &q.frame;
    if cardinal(f.w).is_none() || matches!(q.shape, Shape::Turned { .. }) {
        return Prim::new(Frame { o: add3(f.o, d), ..*f }, q.shape.clone());
    }
    let e = [crate::math::dot3(d, f.u), crate::math::dot3(d, f.v)];
    let up = crate::math::dot3(d, f.w);
    let shift = |p: P| [p[0] + e[0], p[1] + e[1]];
    match &q.shape {
        Shape::Prism { region, z0, z1, rims } => {
            let loops = region
                .loops
                .iter()
                .map(|l| l.iter().map(|s| Seg { a: shift(s.a), b: shift(s.b), arc: s.arc.map(|k| super::geom2::Arc2 { c: shift(k.c), ..k }) }).collect())
                .collect();
            Prim::new(*f, Shape::Prism { region: Region { loops }, z0: z0 + up, z1: z1 + up, rims: *rims })
        }
        s => Prim::new(*f, s.clone()),
    }
}

fn diameter(q: &Prim) -> Option<f64> {
    match &q.shape {
        Shape::Prism { region, .. } => region.circle().map(|c| 2.0 * c.1),
        Shape::Turned { region } => rectangle(region).filter(|r| r.0[0].abs() < 1e-9).map(|r| 2.0 * r.1[0]),
        Shape::Rim { .. } | Shape::Beyond { .. } | Shape::Common(_) => None,
    }
}

/// The body `name` of `model`, or why it is no text to edit.
pub fn body(model: &Model, name: &str, attrs: &str, std_bevel: bool) -> Result<String, String> {
    fn corners(q: &Prim) -> usize {
        match &q.shape {
            Shape::Prism { region, .. } | Shape::Turned { region } | Shape::Rim { keep: region, .. } => region.loops.iter().map(Vec::len).max().unwrap_or(0),
            Shape::Common(all) => all.iter().map(corners).max().unwrap_or(0),
            Shape::Beyond { .. } => 0,
        }
    }
    let corners = model.ops.iter().flat_map(|o| &o.prims).map(corners);
    if let Some(n) = corners.max().filter(|&n| n > MAX_CORNERS) {
        return Err(format!("an outline of {n} corners is a sampled curve, not a drawn one"));
    }
    let mut t = Text { defs: String::new(), levels: Default::default(), outlines: 0, seen: Vec::new(), inline: false, std_bevel };
    let mut heights: [Vec<f64>; 3] = Default::default();
    for q in model.ops.iter().filter(|o| o.add).take(1).flat_map(|o| &o.prims) {
        if let (Some(k), Shape::Prism { z0, z1, .. }) = (cardinal(q.frame.w), &q.shape) {
            heights[k].extend([*z0, *z1]);
        }
    }
    for (k, h) in heights.iter_mut().enumerate() {
        h.sort_by(f64::total_cmp);
        h.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        if h.len() > 12 {
            continue;
        }
        for (i, v) in h.iter().enumerate() {
            let n = format!("{}{i}", ["x", "y", "z"][k]);
            let _ = writeln!(t.defs, "(def {n} {})", num(*v));
            t.levels[k].push((*v, n));
        }
    }
    let mut expr = String::new();
    let (mut n_hole, mut n_boss) = (0, 0);
    for op in &model.ops {
        let mut groups: Vec<(&Prim, Vec<V3>)> = Vec::new();
        for q in &op.prims {
            match groups.iter_mut().find_map(|(g, l)| shift(g, q).map(|d| (l, d))) {
                Some((l, d)) => l.push(d),
                None => groups.push((q, vec![[0.0; 3]])),
            }
        }
        let mut parts = Vec::new();
        for (q, shifts) in groups {
            let many = shifts.len() > 2 || (shifts.len() == 2 && diameter(q).is_some());
            let (kind, count) = if op.add { ("boss", &mut n_boss) } else { ("hole", &mut n_hole) };
            let named = diameter(q).filter(|_| many || !op.add).map(|d| {
                *count += 1;
                let n = format!("{kind}-{count}-d");
                let _ = writeln!(t.defs, "(def {n} {})", num(d));
                n
            });
            if !many {
                for d in shifts {
                    parts.push(t.prim(&moved(q, d), named.as_deref()));
                }
                continue;
            }
            let stem = named.as_ref().map(|n| n.trim_end_matches("-d").to_string());
            if let Some((first, step)) = row(&shifts) {
                // A row: the first of them, how many, and how far apart.
                let one = t.prim(&moved(q, first), named.as_deref());
                let stem = stem.unwrap_or_else(|| {
                    t.outlines += 1;
                    format!("row-{}", t.outlines)
                });
                let k = (0..3).find(|&k| (norm3(step) - step[k].abs()) < 1e-6);
                let _ = writeln!(t.defs, "(def {stem}-n {})", shifts.len());
                let by = match k {
                    Some(k) => {
                        let _ = writeln!(t.defs, "(def {stem}-pitch {})", num(step[k]));
                        (0..3).map(|i| if i == k { format!("{stem}-pitch") } else { "0".into() }).collect::<Vec<_>>().join(" ")
                    }
                    None => step.map(num).join(" "),
                };
                parts.push(format!("(pattern-linear {one} {stem}-n {by})"));
                continue;
            }
            let a = anchor(q);
            let one = t.prim(&moved(q, scale3(a, -1.0)), named.as_deref());
            let pts: Vec<String> = shifts.iter().map(|d| add3(a, *d)).map(|p| format!("(vec {} {} {})", num(p[0]), num(p[1]), num(p[2]))).collect();
            let list = match stem {
                Some(n) => format!("{n}-at"),
                None => {
                    t.outlines += 1;
                    format!("copies-{}-at", t.outlines)
                }
            };
            let _ = writeln!(t.defs, "(def {list} (vec {}))", pts.join(" "));
            parts.push(format!("(at-frames {one} (point-frames {list}))"));
        }
        let list = parts.join("\n      ");
        expr = match (expr.is_empty(), op.add) {
            (true, _) if parts.len() == 1 => list,
            (true, _) => format!("(min\n      {list})"),
            (false, true) => format!("(min\n      {expr}\n      {list})"),
            (false, false) => format!("(subtract\n      {expr}\n      {list})"),
        };
    }
    if expr.is_empty() {
        return Err("no construction found".into());
    }
    Ok(format!("(import \"std\")\n\n{}\n(body {name}\n{attrs}  (shape\n    {expr}))\n", t.defs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outline_drawn_about_a_corner_is_written_where_the_corner_is() {
        // What bounds a corner's blend is drawn about the corner's own axis, along the world's z.
        let frame = Frame { o: [30.0, 7.0, 0.0], u: [1., 0., 0.], v: [0., 1., 0.], w: [0., 0., 1.] };
        let p = [[-1.0, -2.0], [1.0, -2.0], [1.0, 2.0], [-1.0, 2.0]];
        let region = Region { loops: vec![(0..4).map(|i| Seg::line(p[i], p[(i + 1) % 4])).collect()] };
        let mut t = Text { defs: String::new(), levels: Default::default(), outlines: 0, seen: Vec::new(), inline: false, std_bevel: true };
        let q = Prim::new(frame, Shape::Prism { region, z0: 0.0, z1: 4.0, rims: [Rim::Sharp; 2] });
        assert_eq!(t.prim(&q, None), "(box-bounds 29 31 5 9 0 4)");
    }

    #[test]
    fn an_island_in_a_hole_is_not_cut_by_the_hole() {
        let ring = |r: f64, out: bool| {
            let p = [[-r, -r], [r, -r], [r, r], [-r, r]];
            let l: Vec<Seg> = (0..4).map(|i| Seg::line(p[i], p[(i + 1) % 4])).collect();
            if out { l } else { l.iter().rev().map(Seg::rev).collect() }
        };
        let region = Region { loops: vec![ring(9.0, true), ring(8.0, false), ring(2.0, true), ring(1.0, false)] };
        let mut t = Text { defs: String::new(), levels: Default::default(), outlines: 0, seen: Vec::new(), inline: true, std_bevel: true };
        let sq = |r: u32| format!("(polygon (vec (vec -{r} -{r}) (vec {r} -{r}) (vec {r} {r}) (vec -{r} {r})))");
        let cut = |r: u32| format!("(polygon (vec (vec -{r} {r}) (vec {r} {r}) (vec {r} -{r}) (vec -{r} -{r})))");
        let (text, both) = (t.outline(&region), [sq(9), sq(8), sq(2), sq(1), cut(8), cut(1)]);
        assert!(text.starts_with(&format!("(min (subtract {} ", both[0])) && text.contains(&format!(" (subtract {} ", both[2])), "{text}");
    }
}
