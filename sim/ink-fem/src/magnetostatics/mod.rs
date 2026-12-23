//! Magnetostatics of permanent magnets and currents in free space: the flux density B, its gradient,
//! its range over a region, and the force and torque each source feels from the others.
//!
//! No grid. Each source is a sum of elements whose fields are known (`kernel`), so B at a point is
//! right to rounding, near a source and far from it. Magnets are ideal: magnetized uniformly, and as
//! much whatever field they are in (a recoil permeability of 1; a real rare-earth magnet's is about
//! 1.05). Nothing else is magnetic: no iron, no eddy currents.
//!
//! Lengths are mm, currents A, B T, moments A m^2, forces N and torques N mm.

mod force;
mod kernel;
mod overlap;
mod region;
#[cfg(test)]
mod tests;

pub use force::{Force, UNBOUNDED};
pub use kernel::{Frame, MU0, length};
pub use overlap::Overlap;
pub use region::{Ranged, Region, Uniformity};

use ink_core::V3;
use ink_core::v3::{add, cross, scale, sub};
use kernel::{Dual, Element, Num, PER_AMP, SNAP, Sum};
use rayon::prelude::*;

/// Terms are summed each to a few ulps: the sums' errors are within this many ulps of their terms' sizes.
const ULPS: f64 = 16.0 * f64::EPSILON;

#[derive(Clone, Copy, Debug)]
enum Body {
    /// Round the frame's z, its middle at the origin.
    Cylinder {
        at: Frame,
        r: f64,
        half: f64,
    },
    Block {
        at: Frame,
        half: V3,
    },
}

impl Body {
    /// Signed distance-like depth of `p`: negative inside, its size right near the surface.
    fn depth(&self, p: V3) -> f64 {
        match self {
            Body::Cylinder { at, r, half } => {
                let [x, y, z] = at.local(p);
                (libm::hypot(x, y) - r).max(z.abs() - half)
            }
            Body::Block { at, half } => {
                let q = at.local(p);
                (0..3).map(|k| q[k].abs() - half[k]).fold(f64::NEG_INFINITY, f64::max)
            }
        }
    }

    /// How far `p` is from its side (a cylinder's round wall).
    fn wall_distance(&self, p: V3) -> f64 {
        match self {
            Body::Cylinder { at, r, half } => {
                let [x, y, z] = at.local(p);
                libm::hypot(libm::hypot(x, y) - r, (z.abs() - half).max(0.0))
            }
            Body::Block { .. } => self.depth(p).abs(),
        }
    }

    fn size(&self) -> f64 {
        match self {
            Body::Cylinder { r, half, .. } => r.max(*half),
            Body::Block { half, .. } => half.iter().copied().fold(0.0, f64::max),
        }
    }
}

/// What a source is made of, as its author states it.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// Magnetized along its frame's z: `br` T, its remanence (negative: its north pole is at -z). `bore` 0 for none.
    CylinderMagnet { r: f64, length: f64, bore: f64, br: f64 },
    /// Magnetized along `br`, T, in its frame's axes.
    BlockMagnet { size: V3, br: V3 },
    /// `turns` round its frame's z, all at radius `r`.
    Loop { r: f64, turns: f64, amps: f64 },
    /// `turns` round its frame's z, spread evenly along `length`, in `layers` evenly from radius `inner` to `outer`.
    /// Each layer is a sheet of current.
    Solenoid { inner: f64, outer: f64, length: f64, layers: usize, turns: f64, amps: f64 },
    /// Two loops of `turns` each, r apart, their currents alike: the most uniform field two loops make.
    Helmholtz { r: f64, turns: f64, amps: f64 },
    /// Two loops of `turns` each, sqrt(3) r apart, their currents opposed (the loop at +z as `amps`): the most uniform gradient.
    Maxwell { r: f64, turns: f64, amps: f64 },
    /// A line of current through these points, in its frame, `turns` times.
    Path { points: Vec<V3>, turns: f64, amps: f64 },
}

impl Kind {
    pub fn is_magnet(&self) -> bool {
        matches!(self, Kind::CylinderMagnet { .. } | Kind::BlockMagnet { .. })
    }

    pub fn name(&self) -> &'static str {
        match self {
            Kind::CylinderMagnet { bore: 0.0, .. } => "a cylinder magnet",
            Kind::CylinderMagnet { .. } => "a ring magnet",
            Kind::BlockMagnet { .. } => "a block magnet",
            Kind::Loop { .. } => "a loop",
            Kind::Solenoid { .. } => "a solenoid",
            Kind::Helmholtz { .. } => "a Helmholtz pair",
            Kind::Maxwell { .. } => "a Maxwell pair",
            Kind::Path { .. } => "a current's path",
        }
    }

    /// Why no such source can be, or None.
    pub fn refusal(&self) -> Option<String> {
        let positive = |what: &str, v: f64| (!(v > 0.0 && v.is_finite())).then(|| format!("{what} must be above 0 (got {v})"));
        let finite = |what: &str, v: f64| (!v.is_finite()).then(|| format!("{what} must be finite (got {v})"));
        let coil = |turns: &f64, amps: &f64| positive("turns", *turns).or_else(|| finite("current", *amps));
        match self {
            Kind::CylinderMagnet { r, length, bore, br } => positive("a magnet's radius", *r)
                .or_else(|| positive("a magnet's length", *length))
                .or_else(|| (!(*bore >= 0.0 && bore < r)).then(|| format!("a magnet's bore radius must be from 0 to under its radius {r} (got {bore})")))
                .or_else(|| finite("remanence", *br)),
            Kind::BlockMagnet { size, br } => size.iter().find_map(|s| positive("a block magnet's side", *s)).or_else(|| br.iter().find_map(|b| finite("remanence", *b))),
            Kind::Loop { r, turns, amps } | Kind::Helmholtz { r, turns, amps } | Kind::Maxwell { r, turns, amps } => positive("a coil's radius", *r).or_else(|| coil(turns, amps)),
            Kind::Solenoid { inner, outer, length, layers, turns, amps } => positive("a coil's radius", *inner)
                .or_else(|| positive("a coil's length", *length))
                .or_else(|| match (*layers, outer == inner) {
                    (0, _) => Some("a solenoid has at least 1 layer".to_string()),
                    (1, false) => Some("a solenoid of one layer has one radius".to_string()),
                    (2.., _) if !(outer > inner && outer.is_finite()) => Some(format!("a solenoid's outer layer must lie outside its inner one, {inner} (got {outer})")),
                    _ => None,
                })
                .or_else(|| coil(turns, amps)),
            Kind::Path { points, turns, amps } => (points.len() < 2)
                .then(|| "a current's path has at least 2 points".to_string())
                .or_else(|| points.iter().flatten().find_map(|v| finite("a path's coordinate", *v)))
                .or_else(|| points.windows(2).position(|w| w[0] == w[1]).map(|i| format!("a path's points {i} and {} (from 0) are the same", i + 1)))
                .or_else(|| coil(turns, amps)),
        }
    }
}

/// One placed magnet or coil.
#[derive(Clone, Debug)]
pub struct Source {
    pub name: String,
    pub kind: Kind,
    pub at: Frame,
    // What follows is about its own origin, along the world's axes: as fine as its sizes, wherever it is.
    elements: Vec<Element>,
    /// Where it is magnetized, and by how much (T, world): a bore is a cylinder magnetized the other way.
    magnetized: Vec<(Body, V3)>,
    /// The surfaces its field jumps across, its magnets' and its solenoids' ends' among them.
    sheets: Vec<Body>,
}

impl Source {
    pub fn new(name: &str, mut kind: Kind, at: Frame) -> Result<Source, String> {
        if let Some(why) = kind.refusal() {
            return Err(why);
        }
        if let Kind::BlockMagnet { br, .. } = &mut kind {
            // What rounding leaves of a turned magnet's cos(90 deg) is no pole of its own.
            let least = 8.0 * f64::EPSILON * length(*br);
            *br = br.map(|b| if b.abs() <= least { 0.0 } else { b });
        }
        let mut s = Source { name: name.to_string(), kind: kind.clone(), at, elements: Vec::new(), magnetized: Vec::new(), sheets: Vec::new() };
        let at = s.own();
        match kind {
            Kind::CylinderMagnet { r, length, bore, br } => {
                s.magnetize_cylinder(r, length, br);
                if bore > 0.0 {
                    s.magnetize_cylinder(bore, length, -br);
                }
            }
            Kind::BlockMagnet { size, br } => {
                let half = size.map(|v| 0.5 * v);
                let z = at.axes;
                for (k, &m) in br.iter().enumerate().filter(|(_, m)| **m != 0.0) {
                    let (i, j) = ((k + 1) % 3, (k + 2) % 3);
                    for side in [1.0, -1.0] {
                        // Its +z out of the block, right-handed on both sides.
                        let axes = [scale(z[i], side), z[j], scale(z[k], side)];
                        let mut o = [0.0; 3];
                        o[k] = side * half[k];
                        s.elements.push(Element::Rect { at: Frame { origin: at.point(o), axes }, half: [half[i], half[j]], sigma: side * m });
                    }
                }
                let body = Body::Block { at, half };
                s.magnetized.push((body, at.direction(br)));
                s.sheets.push(body);
            }
            Kind::Loop { r, turns, amps } => s.elements.push(Element::Circle { at, r, amps: turns * amps }),
            Kind::Helmholtz { r, turns, amps } => {
                s.elements.extend([-0.5, 0.5].map(|z| Element::Circle { at: at.along(z * r), r, amps: turns * amps }));
            }
            Kind::Maxwell { r, turns, amps } => {
                s.elements.extend([-0.5, 0.5].map(|z| Element::Circle { at: at.along(z * r * 3f64.sqrt()), r, amps: 2.0 * z * turns * amps }));
            }
            Kind::Solenoid { inner, outer, length, layers, turns, amps } => {
                for r in layer_radii(inner, outer, layers) {
                    // A sheet of current round a cylinder has the B of a magnet that fills it.
                    s.magnetize_cylinder(r, length, 4.0 * std::f64::consts::PI * PER_AMP * turns * amps / layers as f64 / length);
                }
            }
            Kind::Path { points, turns, amps } => {
                let points: Vec<V3> = points.iter().map(|p| at.point(*p)).collect();
                s.elements.extend(points.windows(2).map(|w| Element::Line { a: w[0], b: w[1], amps: turns * amps }));
            }
        }
        Ok(s)
    }

    /// Its frame about its own origin.
    fn own(&self) -> Frame {
        Frame { origin: [0.0; 3], axes: self.at.axes }
    }

    fn magnetize_cylinder(&mut self, r: f64, length: f64, br: f64) {
        let (at, half) = (self.own(), 0.5 * length);
        let down = Frame { origin: [0.0; 3], axes: [at.axes[0], scale(at.axes[1], -1.0), scale(at.axes[2], -1.0)] };
        self.elements.push(Element::Disc { at: at.along(half), r, sigma: br });
        self.elements.push(Element::Disc { at: down.along(half), r, sigma: -br });
        let body = Body::Cylinder { at, r, half };
        self.magnetized.push((body, scale(at.axes[2], br)));
        self.sheets.push(body);
    }

    /// The magnetized shape its author drew: negative inside (a magnet's; None for a coil).
    pub fn magnet_depth(&self, p: V3) -> Option<f64> {
        self.depth(sub(p, self.at.origin))
    }

    /// `magnet_depth` at `p` about its own origin.
    fn depth(&self, p: V3) -> Option<f64> {
        if !self.kind.is_magnet() {
            return None;
        }
        // Out of a bore's wall, and not of its ends, which are no surface.
        let bore = match self.magnetized.get(1) {
            Some((Body::Cylinder { at, r, .. }, _)) => {
                let [x, y, _] = at.local(p);
                r - libm::hypot(x, y)
            }
            _ => f64::NEG_INFINITY,
        };
        Some(self.magnetized[0].0.depth(p).max(bore))
    }

    /// Its magnetic moment, A m^2, or None for a path of current that does not close: it has no one moment.
    pub fn moment(&self) -> Option<V3> {
        if self.open_by().is_some() {
            return None;
        }
        let magnetized = self.magnetized.iter().map(|(b, m)| {
            let volume = match b {
                Body::Cylinder { r, half, .. } => 2.0 * std::f64::consts::PI * r * r * half,
                Body::Block { half, .. } => 8.0 * half[0] * half[1] * half[2],
            };
            scale(*m, volume * 1e-9 / MU0)
        });
        Some(self.elements.iter().map(|e| e.moment([0.0; 3])).chain(magnetized).fold([0.0; 3], add))
    }

    /// How far apart its path's ends are, mm, where they do not meet: the current's way back is left out.
    pub fn open_by(&self) -> Option<f64> {
        let Kind::Path { points, .. } = &self.kind else { return None };
        let gap = length(sub(points[0], points[points.len() - 1]));
        (gap > 0.0).then_some(gap)
    }

    /// A box about it, along its own axes: its frame and half sides (its solids, its coils' turns).
    pub fn extent(&self) -> (Frame, V3) {
        let centred = |half: V3| (self.at, half);
        match &self.kind {
            Kind::CylinderMagnet { r, length, .. } => centred([*r, *r, 0.5 * length]),
            Kind::BlockMagnet { size, .. } => centred(size.map(|v| 0.5 * v)),
            Kind::Loop { r, .. } => centred([*r, *r, 0.0]),
            Kind::Solenoid { outer, length, .. } => centred([*outer, *outer, 0.5 * length]),
            Kind::Helmholtz { r, .. } => centred([*r, *r, 0.5 * r]),
            Kind::Maxwell { r, .. } => centred([*r, *r, 0.5 * r * 3f64.sqrt()]),
            Kind::Path { points, .. } => {
                let (lo, hi) = points
                    .iter()
                    .fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(lo, hi), p| (std::array::from_fn(|k| lo[k].min(p[k])), std::array::from_fn(|k| hi[k].max(p[k]))));
                (Frame { origin: self.at.point(ink_core::v3::mid(lo, hi)), axes: self.at.axes }, std::array::from_fn(|k| 0.5 * (hi[k] - lo[k])))
            }
        }
    }

    /// Adds its field at `at`, whose value is the world's `p`.
    fn add<S: Num>(&self, p: V3, at: [S; 3], sum: &mut Sum<S>) {
        let o = self.at.origin;
        let placed = length(p) + length(o);
        let at: [S; 3] = std::array::from_fn(|k| at[k] - S::of(o[k]));
        self.elements.iter().for_each(|e| e.add(at, placed, sum));
        let p = sub(p, o);
        for (body, m) in &self.magnetized {
            // On its surface by rounding is outside, as the poles' `above` has it.
            if body.depth(p) < -SNAP * (length(p) + placed + body.size()) {
                sum.add_constant(*m);
            }
        }
    }

    /// Why its field has no one value at `p`, or None.
    fn refuses(&self, p: V3) -> Option<Refused> {
        let placed = length(p) + length(self.at.origin);
        let p = sub(p, self.at.origin);
        if let Some(e) = self.elements.iter().find(|e| !(e.edge_distance(p) > e.too_near())) {
            let (what, real) = match e {
                Element::Circle { .. } | Element::Line { .. } => ("a wire of no thickness", "a real wire has one"),
                _ if self.kind.is_magnet() => ("a sharp edge", "a real edge is rounded"),
                _ => ("the end of a winding", "a real winding has a thickness"),
            };
            return Some(Refused {
                source: self.name.clone(),
                why: format!("the point is {:.3e} mm from {what}, where the ideal field grows without bound ({real})", e.edge_distance(p)),
                hint: format!("ask more than {:.3e} mm from it", e.too_near()),
            });
        }
        let b = self.sheets.iter().find(|b| b.depth(p).abs() <= 1e-9 * b.size() + SNAP * placed)?;
        let what = if self.kind.is_magnet() { "its surface" } else { "its winding" };
        Some(Refused {
            source: self.name.clone(),
            why: format!("the point is on {what}, where the field steps from its value inside to its value outside"),
            hint: format!("ask {:.1e} mm or more to either side", 1e-6 * b.size()),
        })
    }
}

fn layer_radii(inner: f64, outer: f64, layers: usize) -> impl Iterator<Item = f64> {
    (0..layers).map(move |i| if layers == 1 { inner } else { inner + (outer - inner) * i as f64 / (layers - 1) as f64 })
}

/// A field asked where it has no value.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    pub source: String,
    pub why: String,
    pub hint: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}; {}", self.source, self.why, self.hint)
    }
}

/// B at a point.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    /// T.
    pub b: V3,
    /// `gradient[i][j]`: dBi/dxj, T/mm.
    pub gradient: [V3; 3],
    /// What rounding, of the point's and the sources' places too, may put `b` off by, T, and each of `gradient`, T/mm.
    pub error: [f64; 2],
}

/// Every source, placed.
#[derive(Clone, Debug, Default)]
pub struct Rig {
    pub sources: Vec<Source>,
}

impl Rig {
    pub fn refuses(&self, p: V3) -> Option<Refused> {
        self.sources.iter().find_map(|s| s.refuses(p))
    }

    /// B and its gradient at `p`.
    pub fn field(&self, p: V3) -> Result<Field, Refused> {
        if let Some(r) = self.refuses(p) {
            return Err(r);
        }
        let mut sum = Sum::zero();
        let at: [Dual; 3] = std::array::from_fn(|k| Dual(p[k], Frame::WORLD.axes[k]));
        self.sources.iter().for_each(|s| s.add(p, at, &mut sum));
        if !sum.terms.iter().all(|t| t.is_finite()) {
            return Err(self.past_range());
        }
        Ok(Field { b: sum.b.map(|c| c.0), gradient: sum.b.map(|c| c.1), error: sum.terms.map(|t| ULPS * t) })
    }

    /// B at `p` and its error, T.
    pub fn b(&self, p: V3) -> Result<(V3, f64), Refused> {
        if let Some(r) = self.refuses(p) {
            return Err(r);
        }
        Some(self.b_from(p)).filter(|b| b.1.is_finite()).ok_or_else(|| self.past_range())
    }

    fn past_range(&self) -> Refused {
        Refused {
            source: self.sources.first().map_or(String::new(), |s| s.name.clone()),
            why: "the field there, or a step in working it out, is past a double's range or digits".to_string(),
            hint: "give sizes and currents nearer 1, and places nearer the origin".to_string(),
        }
    }

    /// B at each point, T, None where it is refused.
    pub fn each(&self, at: Vec<V3>) -> Vec<Option<V3>> {
        at.into_par_iter().map(|p| self.b(p).ok().map(|b| b.0)).collect()
    }

    /// B at `p`, unchecked, and its error, T: infinite where it has no bound.
    fn b_from(&self, p: V3) -> (V3, f64) {
        let mut sum = Sum::zero();
        self.sources.iter().for_each(|s| s.add(p, p, &mut sum));
        (sum.b, ULPS * sum.terms[0])
    }

    /// The magnet `p` is in, and how far it is from the nearest conductor, mm (infinite with none): for a picture.
    pub fn drawn(&self, p: V3) -> (Option<usize>, f64) {
        let wire = |s: &Source| {
            let p = sub(p, s.at.origin);
            let wires = s.elements.iter().filter(|e| matches!(e, Element::Circle { .. } | Element::Line { .. })).map(|e| e.edge_distance(p));
            let windings = s.sheets.iter().filter(|_| !s.kind.is_magnet()).map(|b| b.wall_distance(p));
            wires.chain(windings).fold(f64::INFINITY, f64::min)
        };
        (self.sources.iter().position(|s| s.magnet_depth(p).is_some_and(|d| d < 0.0)), self.sources.iter().map(wire).fold(f64::INFINITY, f64::min))
    }
}

/// `m x b`, N mm, for a moment in A m^2.
fn torque_on(m: V3, b: V3) -> V3 {
    scale(cross(m, b), 1e3)
}
