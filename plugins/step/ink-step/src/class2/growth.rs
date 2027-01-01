//! A raw polygon is a lattice of half-planes, not a distance.
//! At distance t beyond either end of the slab, emax(p, t) <= d means
//! p <= sqrt(d² - t²) up to t=d. Inside the slab the section stays p <= d.
//! Distribute that test through Ink's own min/max tree. Each half-plane
//! turns into a quarter cylinder at the cap. At a mitre
//! the two cylinders trim each other directly. No ball fills the corner.
use super::*;
use crate::ink_cli::PolygonRegion::{self, *};

struct Growth {
    lo: f64,
    hi: f64,
    d: f64,
    reach: f64,
}

impl Growth {
    fn build(&self, term: &PolygonRegion, neg: bool) -> Result<Body, String> {
        let Self { lo, hi, d, reach } = *self;
        match term {
            Not(t) => self.build(t, !neg),
            All(v) | Any(v) => {
                let union = matches!(term, Any(_)) != neg;
                let op = if union { BooleanOp::Union } else { BooleanOp::Intersect };
                let mut it = v.iter();
                let first = self.build(it.next().ok_or("empty polygon term")?, neg)?;
                it.try_fold(first, |a, t| {
                    let b = self.build(t, neg)?;
                    ops::boolean_past_rims(&a, &b, op)?.ok_or_else(|| "empty polygon branch".into())
                })
            }
            &HalfPlane { normal: [x, y], offset } => {
                let sign = if neg { -1. } else { 1. };
                let (x, y, k) = (sign * x, sign * y, sign * offset);
                if (x.hypot(y) - 1.).abs() > 1e-12 || k <= -reach {
                    return Err("invalid polygon wall".into());
                }
                // Extrude in the tangent direction. The opposite side and
                // both ends of the tool lie strictly outside Ink's bounds.
                let profile = ops::rounded_rect_2d(hi - lo + 2. * d, k + reach + 2. * d, d)?;
                let b = ops::extrude_regions(&profile, 'y', -reach, reach)?;
                let m = [[x, y, 0., 0.], [-y, x, 0., 0.], [0., 0., 1., 0.], [x * (k - reach) * 0.5, y * (k - reach) * 0.5, (lo + hi) * 0.5, 1.]];
                b.transform(&m).map_err(|e| e.to_string())?;
                Ok(b)
            }
            Disc { .. } => Err("growing a polygon with arcs is not supported".into()),
        }
    }
}

pub(crate) fn grow_polygon(vertices: &[[f64; 3]], lo: f64, hi: f64, d: f64) -> Result<Body, String> {
    let crate::ink_cli::PolygonLevel { bounds: [[x0, y0], [x1, y1]], region } = crate::ink_cli::polygon_level(vertices, 0.)?;
    // The kernel rebuilds some orthogonal polygons as a union of
    // maximal rectangles. Each gets its Euclidean distance independently,
    // including in a raw shift. The polygon bounds are not part of this tree.
    if let Any(boxes) = &region {
        let mut result = None;
        for rect in boxes {
            let All(v) = rect else { return Err("unsupported polygon union".into()) };
            let [
                HalfPlane { normal: [1., 0.], offset: x1 },
                HalfPlane { normal: [-1., 0.], offset: x0 },
                HalfPlane { normal: [0., 1.], offset: y1 },
                HalfPlane { normal: [0., -1.], offset: y0 },
            ] = v.as_slice()
            else {
                return Err("unsupported polygon cell".into());
            };
            let b = box_level([x1 + x0, y1 + y0, hi - lo], d)?;
            b.transform(&ops::mat_translate((x1 - x0) * 0.5, (y1 - y0) * 0.5, (lo + hi) * 0.5)).map_err(|e| e.to_string())?;
            result = Some(match result {
                None => b,
                Some(a) => ops::boolean_past_rims(&a, &b, BooleanOp::Union)?.ok_or("empty rectangle union")?,
            });
        }
        return result.ok_or_else(|| "empty polygon".into());
    }
    let reach = 2. * (x0.abs().max(x1.abs()).hypot(y0.abs().max(y1.abs())) + 2. * d + 1.);
    let g = Growth { lo, hi, d, reach };
    let bounds = [([1., 0.], x1), ([-1., 0.], -x0), ([0., 1.], y1), ([0., -1.], -y0)];
    let All(mut terms) = region else { return Err("unexpected polygon tree".into()) };
    terms.extend(bounds.map(|(normal, offset)| HalfPlane { normal, offset }));
    g.build(&All(terms), false)
}
