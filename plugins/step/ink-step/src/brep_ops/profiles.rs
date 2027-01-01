//! 2D planar profiles, loop transforms, scaling, and 2D booleans.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcore_ops::boolean::BooleanOp;
use solidcore_ops::prism;

pub fn circle_2d(r: f64) -> Result<Vec<Region2>, String> {
    if !(r.is_finite() && r > 0.0) {
        return Err(format!("circle-2d radius must be positive, got {r}"));
    }
    Ok(vec![Region2 { outer: Loop2::circle(Vec2::new(0.0, 0.0), r), holes: vec![] }])
}

pub fn rect_2d(sx: f64, sy: f64) -> Result<Vec<Region2>, String> {
    if !(sx > 0.0 && sy > 0.0) {
        return Err(format!("rect-2d sizes must be positive, got ({sx}, {sy})"));
    }
    let hx = sx * 0.5;
    let hy = sy * 0.5;
    Ok(vec![Region2 { outer: Loop2::polygon(&[Vec2::new(-hx, -hy), Vec2::new(hx, -hy), Vec2::new(hx, hy), Vec2::new(-hx, hy)]), holes: vec![] }])
}

pub fn rounded_rect_2d(sx: f64, sy: f64, r: f64) -> Result<Vec<Region2>, String> {
    let hx = sx * 0.5;
    let hy = sy * 0.5;
    if r <= 1e-9 {
        return rect_2d(sx, sy);
    }
    if r > hx.min(hy) + 1e-9 {
        return Err(format!("rounded-rect-2d radius {r} exceeds half-extent ({hx}, {hy})"));
    }
    if (r - hx).abs() < 1e-9 && (r - hy).abs() < 1e-9 {
        return circle_2d(r);
    }
    if (r - hy).abs() < 1e-9 && hx > hy {
        let hl = hx - r;
        return stadium_2d(-hl, 0.0, hl, 0.0, r);
    }
    if (r - hx).abs() < 1e-9 && hy > hx {
        let hl = hy - r;
        return stadium_2d(0.0, -hl, 0.0, hl, r);
    }
    let ix = hx - r;
    let iy = hy - r;
    Ok(vec![Region2 {
        outer: Loop2 {
            segs: vec![
                Seg2::Line { a: Vec2::new(-ix, -hy), b: Vec2::new(ix, -hy) },
                Seg2::Arc { center: Vec2::new(ix, -iy), radius: r, start: -FRAC_PI_2, sweep: FRAC_PI_2 },
                Seg2::Line { a: Vec2::new(hx, -iy), b: Vec2::new(hx, iy) },
                Seg2::Arc { center: Vec2::new(ix, iy), radius: r, start: 0.0, sweep: FRAC_PI_2 },
                Seg2::Line { a: Vec2::new(ix, hy), b: Vec2::new(-ix, hy) },
                Seg2::Arc { center: Vec2::new(-ix, iy), radius: r, start: FRAC_PI_2, sweep: FRAC_PI_2 },
                Seg2::Line { a: Vec2::new(-hx, iy), b: Vec2::new(-hx, -iy) },
                Seg2::Arc { center: Vec2::new(-ix, -iy), radius: r, start: PI, sweep: FRAC_PI_2 },
            ],
        },
        holes: vec![],
    }])
}

pub fn ring_2d(ri: f64, ro: f64) -> Result<Vec<Region2>, String> {
    if ri == 0.0 {
        return circle_2d(ro);
    }
    if !(ri > 0.0 && ro > ri) {
        return Err(format!("ring-2d invalid radii ({ri}, {ro})"));
    }
    Ok(vec![Region2 { outer: Loop2::circle(Vec2::new(0.0, 0.0), ro), holes: vec![reverse_loop2(&Loop2::circle(Vec2::new(0.0, 0.0), ri))] }])
}

/// std's `(hexagon-2d s)`: `s` across flats, flats facing +-x, corners on the y axis
/// (circumradius `s / sqrt 3`), counter-clockwise.
pub fn hexagon_corners(s: f64) -> Vec<[f64; 2]> {
    let r = s / 3f64.sqrt();
    (0..6)
        .map(|i| {
            let a = FRAC_PI_2 + (i as f64) * PI / 3.0;
            [r * a.cos(), r * a.sin()]
        })
        .collect()
}

pub fn hexagon_2d(s: f64) -> Result<Vec<Region2>, String> {
    if !(s > 0.0) {
        return Err(format!("hexagon-2d size must be positive, got {s}"));
    }
    let pts: Vec<Vec2> = hexagon_corners(s).into_iter().map(|p| Vec2::new(p[0], p[1])).collect();
    Ok(vec![Region2 { outer: Loop2::polygon(&pts), holes: vec![] }])
}

pub fn stadium_2d(x0: f64, y0: f64, x1: f64, y1: f64, r: f64) -> Result<Vec<Region2>, String> {
    if !(r > 0.0) {
        return Err(format!("stadium radius must be positive, got {r}"));
    }
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-9 {
        return Ok(transform_regions(&circle_2d(r)?, |p| Vec2::new(p.x + x0, p.y + y0), 0.0, false));
    }
    let ang = dy.atan2(dx);
    let hl = len * 0.5;
    let lp = Loop2 {
        segs: vec![
            Seg2::Line { a: Vec2::new(-hl, -r), b: Vec2::new(hl, -r) },
            Seg2::Arc { center: Vec2::new(hl, 0.0), radius: r, start: -FRAC_PI_2, sweep: PI },
            Seg2::Line { a: Vec2::new(hl, r), b: Vec2::new(-hl, r) },
            Seg2::Arc { center: Vec2::new(-hl, 0.0), radius: r, start: FRAC_PI_2, sweep: PI },
        ],
    };
    let reg = Region2 { outer: lp, holes: vec![] };
    let cx = 0.5 * (x0 + x1);
    let cy = 0.5 * (y0 + y1);
    let (c, s) = (ang.cos(), ang.sin());
    Ok(transform_regions(&[reg], |p| Vec2::new(cx + c * p.x - s * p.y, cy + s * p.x + c * p.y), ang, false))
}

/// Detect when all segments of a closed loop are concentric circular arcs summing to +-2*pi.
pub(super) fn detect_full_circle(segs: &[Seg2]) -> Option<(Vec2, f64)> {
    if segs.is_empty() {
        return None;
    }
    let mut center = Vec2::new(0.0, 0.0);
    let mut radius = 0.0;
    let mut total_sweep = 0.0;
    let mut sign = 0.0;
    for (idx, seg) in segs.iter().enumerate() {
        let Seg2::Arc { center: c, radius: r, sweep, .. } = *seg else {
            return None;
        };
        if idx == 0 {
            center = c;
            radius = r;
            sign = sweep.signum();
        } else {
            let dc = ((c.x - center.x).powi(2) + (c.y - center.y).powi(2)).sqrt();
            if dc > 1e-4 || (r - radius).abs() > 1e-4 || sweep.signum() != sign {
                return None;
            }
        }
        total_sweep += sweep.abs();
    }
    if (total_sweep - TAU).abs() < 1e-4 && radius > 1e-9 { Some((center, radius)) } else { None }
}

/// Build segments and exact 2*signed_area (including circular segment areas) for a polygon with optional bulge arcs.
pub(super) fn build_polygon_segs(verts: &[(f64, f64, f64)]) -> Result<(Vec<Seg2>, f64), String> {
    if verts.len() < 2 {
        return Err("polygon requires at least 2 vertices".into());
    }
    let mut area2 = 0.0;
    let mut segs = Vec::with_capacity(verts.len());
    for i in 0..verts.len() {
        let (x0, y0, bulge) = verts[i];
        let (x1, y1, _) = verts[(i + 1) % verts.len()];
        area2 += x0 * y1 - x1 * y0;
        let dx = x1 - x0;
        let dy = y1 - y0;
        let chord = (dx * dx + dy * dy).sqrt();
        if chord < 1e-9 {
            continue;
        }
        if bulge.abs() < 1e-9 {
            segs.push(Seg2::Line { a: Vec2::new(x0, y0), b: Vec2::new(x1, y1) });
        } else {
            // For b = tan(sweep / 4), the centre's offset along the chord's left
            // normal is chord * (1/b - b)/4. Its sign already flips past a half turn.
            let sweep = 4.0 * bulge.atan();
            let radius = 0.25 * chord * (bulge.recip() + bulge).abs();
            let k = 0.25 * (bulge.recip() - bulge);
            let cx = 0.5 * (x0 + x1) - dy * k;
            let cy = 0.5 * (y0 + y1) + dx * k;
            let start = (y0 - cy).atan2(x0 - cx);
            area2 += radius * radius * (sweep - sweep.sin());
            segs.push(Seg2::Arc { center: Vec2::new(cx, cy), radius, start, sweep });
        }
    }
    if segs.is_empty() || area2.abs() < 1e-12 {
        return Err("polygon is degenerate (zero enclosed area)".into());
    }
    Ok((segs, area2))
}

/// Polygon with optional bulge arcs: each vertex is `[x, y]` or `[x, y, bulge]`.
/// Supports 2-vertex bulge-arc loops (circles, lenses, crescents) as well as N >= 3 polygons.
pub fn polygon_2d(verts: &[(f64, f64, f64)]) -> Result<Vec<Region2>, String> {
    let (segs, area2) = build_polygon_segs(verts)?;
    if let Some((center, radius)) = detect_full_circle(&segs) {
        return Ok(vec![Region2 { outer: Loop2::circle(center, radius), holes: vec![] }]);
    }
    let mut lp = Loop2 { segs };
    if area2 < 0.0 {
        lp = reverse_loop2(&lp);
    }
    Ok(vec![Region2 { outer: lp, holes: vec![] }])
}

pub fn halfspace_2d(nx: f64, ny: f64, offset: f64) -> Result<Vec<Region2>, String> {
    halfspace_2d_with_reach(nx, ny, offset, 0.0)
}

pub fn halfspace_2d_with_reach(nx: f64, ny: f64, offset: f64, radius: f64) -> Result<Vec<Region2>, String> {
    let ([ux, uy, _], o) = crate::math::unit_plane([nx, ny, 0.0], offset)?;
    let (tx, ty) = (-uy, ux);
    let r = (radius + o.abs()).max(2000.0);
    let p0 = Vec2::new(ux * o - tx * r, uy * o - ty * r);
    let p1 = Vec2::new(ux * o + tx * r, uy * o + ty * r);
    let p2 = Vec2::new(ux * (o - r) + tx * r, uy * (o - r) + ty * r);
    let p3 = Vec2::new(ux * (o - r) - tx * r, uy * (o - r) - ty * r);
    let area2 = (p1.x - p0.x) * (p2.y - p0.y) - (p1.y - p0.y) * (p2.x - p0.x);
    let lp = if area2 > 0.0 { Loop2::polygon(&[p0, p1, p2, p3]) } else { Loop2::polygon(&[p3, p2, p1, p0]) };
    Ok(vec![Region2 { outer: lp, holes: vec![] }])
}

pub fn reverse_loop2(lp: &Loop2) -> Loop2 {
    let mut segs = Vec::with_capacity(lp.segs.len());
    for seg in lp.segs.iter().rev() {
        let rev = match *seg {
            Seg2::Line { a, b } => Seg2::Line { a: b, b: a },
            Seg2::Arc { center, radius, start, sweep } => Seg2::Arc { center, radius, start: start + sweep, sweep: -sweep },
            Seg2::Cubic { p0, p1, p2, p3 } => Seg2::Cubic { p0: p3, p1: p2, p2: p1, p3: p0 },
            Seg2::Conic { a, apex, b, w } => Seg2::Conic { a: b, apex, b: a, w },
            other => other,
        };
        segs.push(rev);
    }
    Loop2 { segs }
}

fn map_regions(regs: &[Region2], map_seg: impl Fn(Seg2) -> Seg2, mirror: bool) -> Vec<Region2> {
    let map_loop = |lp: &Loop2| {
        let out = Loop2 { segs: lp.segs.iter().map(|&s| map_seg(s)).collect() };
        if mirror { reverse_loop2(&out) } else { out }
    };
    regs.iter().map(|r| Region2 { outer: map_loop(&r.outer), holes: r.holes.iter().map(map_loop).collect() }).collect()
}

pub fn transform_regions(regs: &[Region2], f: impl Fn(Vec2) -> Vec2 + Copy, rot: f64, mirror: bool) -> Vec<Region2> {
    transform_regions_scaled(regs, f, rot, mirror, 1.0)
}

/// The point map includes the uniform scale. Only arc radii are
/// lengths stored separately from the points they describe.
pub fn transform_regions_scaled(regs: &[Region2], f: impl Fn(Vec2) -> Vec2 + Copy, rot: f64, mirror: bool, scale: f64) -> Vec<Region2> {
    map_regions(
        regs,
        |seg| match seg {
            Seg2::Line { a, b } => Seg2::Line { a: f(a), b: f(b) },
            Seg2::Arc { center, radius, start, sweep } => {
                if mirror {
                    let c = f(center);
                    let ps = f(Vec2::new(center.x + radius * start.cos(), center.y + radius * start.sin()));
                    Seg2::Arc { center: c, radius: radius * scale, start: (ps.y - c.y).atan2(ps.x - c.x), sweep: -sweep }
                } else {
                    Seg2::Arc { center: f(center), radius: radius * scale, start: start + rot, sweep }
                }
            }
            Seg2::Cubic { p0, p1, p2, p3 } => Seg2::Cubic { p0: f(p0), p1: f(p1), p2: f(p2), p3: f(p3) },
            Seg2::Conic { a, apex, b, w } => Seg2::Conic { a: f(a), apex: f(apex), b: f(b), w },
            other => other,
        },
        mirror,
    )
}

pub fn scale_regions(regs: &[Region2], s: f64) -> Vec<Region2> {
    transform_regions_scaled(regs, |p| Vec2::new(p.x * s, p.y * s), 0.0, false, s.abs())
}

/// SolidCore takes a loop for closed, and splits one that all but touches itself, within ten times
/// the tolerance given it, and joins the ends of its own results within 2e-5 mm. So a profile
/// refused at 1e-6, which may be the last boolean's own result, is tried once more at a tenth of
/// that.
pub fn bool_2d(a: &[Region2], b: &[Region2], op: BooleanOp) -> Result<Vec<Region2>, String> {
    let at = |tolerance: f64| prism::planar_regions_boolean(a, b, op, tolerance);
    at(1e-6).or_else(|first| at(2e-6).map_err(|_| first)).map_err(|e| format!("2d boolean {op:?}: {e}"))
}

#[test]
fn bulge_sectors_preserve_the_circle_and_signed_area() {
    for angle in [1e-8, PI, 1.5 * PI, TAU - 1e-8] {
        for sweep in [angle, -angle] {
            // Unit sector symmetric about the x axis. Twice its signed area is its sweep.
            let (y, x) = (0.5 * sweep).sin_cos();
            let b = if angle == PI { sweep.signum() } else { (0.25 * sweep).tan() };
            let (segs, area2) = build_polygon_segs(&[(x, -y, b), (x, y, 0.0), (0.0, 0.0, 0.0)]).unwrap();
            let Seg2::Arc { center, radius, .. } = segs[0] else { panic!("lost arc at {sweep}") };
            assert!(center.x.hypot(center.y) < 1e-12 && (radius - 1.0).abs() < 1e-12, "{sweep}: {segs:?}");
            assert!((area2 - sweep).abs() < 1e-12, "{sweep}: {area2}");
        }
    }
}
