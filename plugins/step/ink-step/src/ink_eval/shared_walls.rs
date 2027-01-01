//! A prism cut by a turned part drawn on the same walls: hex stock with its corners, bore or ends
//! on the turned part's own cylinders and planes, each written with numbers rounded apart. The
//! two copies of a wall stand nanometres from each other, where SolidCore cannot intersect them.
//! The turned part cuts those walls alone, so the prism is drawn past them.

use cad_values::{Region2, Seg2, Vec2};

use super::*;

/// What a solid was made as, in the frame it was made in.
#[derive(Clone, Debug)]
pub enum Made {
    /// A profile extruded along z over `[z0, z1]`.
    Prism(Vec<Region2>, f64, f64),
    /// A profile turned about z: the radii and heights it lies within.
    Turned { r: [f64; 2], z: [f64; 2] },
}

/// How far apart two copies of a wall may stand and be one, mm. Certification measures the
/// result as it does any other.
const SAME_WALL: f64 = 1e-3;

/// What meets as solids `a` and `b` (each with how it was made) do, where one is a prism and the
/// other a turned part on its walls: the prism redrawn past every wall they share, and the turned
/// part stood on the prism's own axis. `None` where they share no wall.
pub(super) fn past_shared_walls(a: (&(Made, Mat4), &Body), b: (&(Made, Mat4), &Body)) -> Option<(Body, Body)> {
    let (prism, turned) = if matches!(a.0.0, Made::Prism(..)) { (a.0, b) } else { (b.0, a) };
    let ((Made::Prism(regions, z0, z1), at), ((Made::Turned { r, z }, turned_at), turned)) = (prism, turned) else {
        return None;
    };
    let same = |p: f64, q: f64| (p - q).abs() <= SAME_WALL;
    // The turned part's axis in the prism's frame.
    let m = ops::mat_mul(turned_at, &ops::mat_inverse(at).ok()?);
    let ends = z.map(|h| ops::apply_point(&m, [0.0, 0.0, h]));
    // Stood upright, nothing of it may move further than that: along its axis or at its rim.
    let lean = m[2][0].hypot(m[2][1]);
    if !same(ends[0][0], ends[1][0]) || !same(ends[0][1], ends[1][1]) || lean * r[1] > SAME_WALL {
        return None;
    }
    let c = Vec2::new(0.5 * (ends[0][0] + ends[1][0]), 0.5 * (ends[0][1] + ends[1][1]));
    let on = |s: &Seg2, radius: f64| match s {
        Seg2::Arc { center, radius: own, start, sweep } => {
            [0.0, 0.25, 0.5, 0.75, 1.0].iter().all(|k| same((center.x + own * (start + k * sweep).cos() - c.x).hypot(center.y + own * (start + k * sweep).sin() - c.y), radius))
        }
        _ => false,
    };
    let mut moved = false;
    let mut out = Vec::with_capacity(regions.len());
    for region in regions {
        let mut region = region.clone();
        let holes = region.holes.len();
        region.holes.retain(|h| !h.segs.iter().all(|s| on(s, r[0])));
        moved |= region.holes.len() < holes;
        let segs = &region.outer.segs;
        if segs.iter().all(|s| on(s, r[1])) {
            region.outer = ops::transform_regions(&ops::circle_2d(r[1] + 1.0).ok()?, |p| Vec2::new(p.x + c.x, p.y + c.y), 0.0, false).pop()?.outer;
            moved = true;
        } else {
            let n = segs.len();
            // Which way round the outline runs: an outward corner turns the same way.
            let ends: Vec<Vec2> = segs.iter().map(seg_start).collect();
            let round = (0..n).map(|i| ends[i].x * ends[(i + 1) % n].y - ends[i].y * ends[(i + 1) % n].x).sum::<f64>().signum();
            // Each rounded corner on the turned part's rim as the corner its two flats meet at, where
            // both run on away from the rim to get there.
            let corner = |i: usize| match (&segs[(i + n - 1) % n], &segs[i], &segs[(i + 1) % n]) {
                (Seg2::Line { a, b }, arc @ Seg2::Arc { sweep, .. }, Seg2::Line { a: p, b: q }) if on(arc, r[1]) => {
                    let (u, v) = (Vec2::new(b.x - a.x, b.y - a.y), Vec2::new(q.x - p.x, q.y - p.y));
                    let cross = u.x * v.y - u.y * v.x;
                    let t = ((p.x - b.x) * v.y - (p.y - b.y) * v.x) / cross;
                    let x = Vec2::new(b.x + t * u.x, b.y + t * u.y);
                    let behind = (p.x - x.x) * v.x + (p.y - x.y) * v.y;
                    let outward = u.x * (b.x - c.x) + u.y * (b.y - c.y) >= 0.0 && v.x * (p.x - c.x) + v.y * (p.y - c.y) <= 0.0;
                    let reach = (x.x - c.x).hypot(x.y - c.y);
                    (sweep * round > 0.0 && cross * round > 0.0 && t > 0.0 && behind > 0.0 && outward && reach > r[1] && reach < 2.0 * r[1]).then_some(x)
                }
                _ => None,
            };
            let corners: Vec<Option<Vec2>> = (0..n).map(corner).collect();
            let mut sharp = Vec::with_capacity(n);
            for (i, s) in segs.iter().enumerate() {
                match s {
                    _ if corners[i].is_some() => moved = true,
                    Seg2::Line { a, b } => sharp.push(Seg2::Line { a: corners[(i + n - 1) % n].unwrap_or(*a), b: corners[(i + 1) % n].unwrap_or(*b) }),
                    other => sharp.push(*other),
                }
            }
            region.outer.segs = sharp;
        }
        out.push(region);
    }
    let (w0, w1) = (ends[0][2].min(ends[1][2]), ends[0][2].max(ends[1][2]));
    let (z0, z1) = (if same(*z0, w0) { z0 - 1.0 } else { *z0 }, if same(*z1, w1) { z1 + 1.0 } else { *z1 });
    if !moved {
        return None;
    }
    let body = ops::extrude_regions(&out, 'z', z0, z1).ok()?;
    body.transform(at).ok()?;
    // The turned part's frame with its axis along the prism's: turned about its own axis, it is
    // the same part.
    let up = m[2][2].signum();
    let upright = [[1.0, 0.0, 0.0, 0.0], [0.0, up, 0.0, 0.0], [0.0, 0.0, up, 0.0], [c.x, c.y, m[3][2], 1.0]];
    let turned = turned.copy().ok()?;
    turned.transform(&ops::mat_mul(&ops::mat_mul(&ops::mat_inverse(turned_at).ok()?, &upright), at)).ok()?;
    Some((body, turned))
}

fn seg_start(s: &Seg2) -> Vec2 {
    match s {
        Seg2::Line { a, .. } => *a,
        Seg2::Arc { center, radius, start, .. } => Vec2::new(center.x + radius * start.cos(), center.y + radius * start.sin()),
        _ => Vec2::new(f64::NAN, f64::NAN),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How much of a square bar 80 across with a bore of 2 at `(0, dy)`, 10 high, is left where a
    /// ring of radii 2 to 50, leant `lean` degrees, meets it by way of `past_shared_walls`.
    fn meets(dy: f64, lean: f64) -> Option<f64> {
        let hole = ops::transform_regions(&ops::circle_2d(2.0).unwrap(), |p| Vec2::new(p.x, p.y + dy), 0.0, false);
        let bar = ops::bool_2d(&ops::rect_2d(80.0, 80.0).unwrap(), &hole, BooleanOp::Subtract).unwrap();
        let ring = ops::transform_regions(&ops::rect_2d(48.0, 1.0).unwrap(), |p| Vec2::new(p.x + 26.0, p.y + 0.5), 0.0, false);
        let at = ops::mat_rotate_axis([1.0, 0.0, 0.0], lean).unwrap();
        let turned = ops::revolve_z_regions(&ring).unwrap();
        turned.transform(&at).unwrap();
        let prism = ops::extrude_regions(&bar, 'z', -5.0, 5.0).unwrap();
        let (a, b) = ((Made::Prism(bar, -5.0, 5.0), IDENTITY), (Made::Turned { r: [2.0, 50.0], z: [0.0, 1.0] }, at));
        let (prism, turned) = past_shared_walls((&a, &prism), (&b, &turned))?;
        boolean::boolean(prism, turned, BooleanOp::Intersect).unwrap().map(|b| b.volume(1e-9).unwrap())
    }

    #[test]
    fn a_wall_is_shared_only_where_nothing_moves_a_micron() {
        // The ring 2 to 50, less what of it lies outside the square.
        let (r, h) = (50.0f64, 40.0f64);
        let segment = r * r * (h / r).acos() - h * (r * r - h * h).sqrt();
        let want = std::f64::consts::PI * (r * r - 4.0) - 4.0 * segment;
        assert!((meets(0.0, 0.0).unwrap() - want).abs() < 1e-6 * want);
        assert!((meets(0.0, 1e-6).unwrap() - want).abs() < 1e-6 * want);
        // Leant 0.05 degrees the rim is 0.04 mm out of place; the bore a hair off its middle is another bore.
        assert_eq!((meets(0.0, 0.05), meets(0.06, 0.0)), (None, None));
    }
}
