use super::*;
use crate::v2::{P, add, cross, dot, mul, norm, sub};
use ink_core::interval::I;
use walls::Walls;

mod cache;
mod edges;
mod lower;
mod piece;
mod polygon;
mod revolve;
mod stored;

use cache::*;
pub(crate) use cache::{Solved, polygon_box_cached, remember};
use piece::*;
#[cfg(test)]
pub(crate) use polygon::polygon;
use polygon::*;
pub(crate) use polygon::{Cut, Def, Loop, Normal, Ob, T, To, Trace};

mod curve;
mod walls;

#[cfg(test)]
mod tests;

/// A raw level of a flat polygon, with its arcs split as in the field graph.
/// A half-plane reads `normal · p <= offset`. A disc of negative radius is empty.
/// Operations are regularized on closed regions. In particular `Not` keeps
/// the boundary of the region it complements (the closure of its exterior).
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PolygonLevel {
    HalfPlane { normal: [f64; 2], offset: f64 },
    Disc { center: [f64; 2], radius: f64 },
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
}

/// The regularized closed region where a flat bulge polygon reads at most `level`,
/// clipped to the returned box. This reads the raw field, before any distance
/// rewrite. Its chords and pocket cuts can matter even for tangent arcs.
pub fn arc_polygon_level(input: &[[f64; 3]], level: f64) -> Result<([[f64; 2]; 2], PolygonLevel), String> {
    fn at(t: &T, level: f64) -> PolygonLevel {
        match t {
            &T::Lin(a, b, c, _) => {
                let k = ink_core::interval::inv_norm_down(&[a, b]).min(1.0);
                PolygonLevel::HalfPlane { normal: [a, b], offset: level / k - c }
            }
            &T::Disc(x, y, r, _) => PolygonLevel::Disc { center: [x, y], radius: r + level },
            &T::Round { c, r, n0, n1, .. } => {
                let hp = |n: P, d: f64| {
                    let k = if n[0] == 0.0 && n[1].abs() == 1.0 || n[1] == 0.0 && n[0].abs() == 1.0 { 1.0 } else { ink_core::interval::inv_norm_down(&n).min(1.0) };
                    PolygonLevel::HalfPlane { normal: n, offset: dot(n, c) + d / k }
                };
                let l = r + level;
                if l <= 0.0 {
                    PolygonLevel::All(vec![hp(n0, l), hp(n1, l)])
                } else {
                    let (e0, e1) = if dot(n0, n1).abs() <= 1e-12 { (n0, n1) } else { ([-n0[1], n0[0]], [n1[1], -n1[0]]) };
                    PolygonLevel::All(vec![hp(n0, l), hp(n1, l), PolygonLevel::Any(vec![hp(e0, 0.0), hp(e1, 0.0), PolygonLevel::Disc { center: c, radius: l }])])
                }
            }
            T::Max(v) => PolygonLevel::All(v.iter().map(|a| at(a, level)).collect()),
            T::Min(v) => PolygonLevel::Any(v.iter().map(|a| at(a, level)).collect()),
            T::Neg(a) => PolygonLevel::Not(Box::new(at(a, -level))),
        }
    }
    if !level.is_finite() || input.iter().flatten().any(|x| !x.is_finite()) {
        return Err("a polygon needs finite coordinates, bulges and level".into());
    }
    let (t, lp, _) = build(input, allowance(input))?;
    // At zero, STEP needs the raw half-plane tree to build a grown extrusion.
    // A positive 2D level could require Euclidean corners on rebuilt rectangles.
    if !lower::has_disc(&t) && level > 0.0 {
        return Err("expected a polygon with circular arcs".into());
    }
    let rebuilt = if exact_on_axes(&t, input) { None } else { rectangles(input).filter(|q| exact_on_axes(q, input)) };
    let tree = rebuilt.as_ref().unwrap_or(&t);
    let (lo, hi) = lp.extent();
    Ok(([lo.map(|a| a - level), hi.map(|a| a + level)], at(tree, level)))
}
