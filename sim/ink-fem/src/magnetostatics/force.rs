//! The force and torque a source feels from the others: B of the others over the magnet's pole faces
//! (magnetic charge) or along the coil's turns (I dl x B), and a bound on the sum's error.
//!
//! **The bound.** A source is cut into panels, each summed by a Gauss-Legendre rule. On a panel the
//! others' B is analytic, and stays so for places moved off it into complex coordinates by less than D,
//! the distance to where the others' currents (or poles) lie: there, at a displacement of Lie norm q D
//! from the panel's middle, an element of strength S has moved by at most S/D^2 (1/(1-q)^2 - 1), the sum
//! of its parts of degree k, each at most S/D^2 (k+1) q^k (`region`). So on the Bernstein ellipse of
//! parameter rho about a side of the panel the integrand has a known largest size M; a polynomial of
//! degree 2n-1, which the rule sums exactly, is then within 2 M rho^-(2n-1) / (rho-1) of it on the panel,
//! and the rule within 4 times that of its integral over [-1, 1]. Panels are halved until the bounds'
//! sum is small. A magnet's field, by each part of its magnetization along its axes, is its currents' (on the
//! sides along it) or, where the panel is outside it, its poles' (on its ends): whichever nears the panel less.
//!
//! Where one source touches another, or an edge or wire comes as close, no halving gives a bound, and a
//! wire in a magnet's metal feels a push the poles' sum leaves out: the sum is then an estimate, on
//! both, and says so by having no error.
//!
//! All of it is worked out about the source's own origin. A double holds two sources' places about each
//! other only as well as it holds each in the world, and what that may move the field by is added.

use super::kernel::{Element, gauss, length};
use super::overlap::{Stand, stand};
use super::{Body, Frame, Kind, MU0, Rig, SNAP, Source, ULPS, layer_radii, torque_on};
use ink_core::V3;
use ink_core::v3::{add, cross, dot, scale, sub};
use rayon::prelude::*;
use std::f64::consts::TAU;

#[derive(Clone, Copy, Debug)]
pub struct Force {
    /// N, along the world's axes.
    pub force: V3,
    /// N mm, about the source's own origin.
    pub torque: V3,
    /// The most each may be off by, N and N mm, or None where nothing bounds it (`UNBOUNDED`).
    pub error: Option<[f64; 2]>,
    /// The same as a point dipole at its middle would feel: (m . grad) B and m x B. None where the others'
    /// field has no value there, or its own current does not close.
    pub dipole: Option<[V3; 2]>,
}

pub const UNBOUNDED: &str = "a magnet touches another or a coil, a wire runs in a magnet, an edge or wire comes too close, or the parts are too far from the \
     origin for a double to place them, so the sum's error is not bounded. Ask it with a small gap between them (0.01 mm), near the origin";

/// The share of the panels' own forces, adding as if all lay one way, that their errors may come to.
const CLOSE: f64 = 1e-7;
/// Evaluations of an element's field a force may take.
const WORK: usize = 15_000_000;
/// Panels where parts touch, which no number of them bounds.
const TOUCHING: usize = 4000;
/// Points a rule takes on a line, and on each side of a face.
const NODES: [usize; 2] = [16, 8];
/// Bernstein ellipses tried.
const ELLIPSES: [f64; 13] = [1.3, 1.5, 1.8, 2.2, 2.7, 3.4, 4.5, 6.0, 9.0, 15.0, 30.0, 100.0, 1000.0];

/// A piece of a source, over one or two parameters.
#[derive(Clone, Copy)]
enum Shape {
    /// From the first point by the second, over 0 to 1.
    Line(V3, V3),
    /// Over angle.
    Arc(Frame, f64),
    /// Over x and y.
    Rect(Frame),
    /// Over radius and angle.
    Ring(Frame),
    /// A cylinder of this radius, over z and angle.
    Wall(Frame, f64),
}

#[derive(Clone, Copy)]
struct Piece {
    shape: Shape,
    /// N per T mm^2 of pole, or per T mm of current (a wall's, per T mm^2).
    density: f64,
}

#[derive(Clone, Copy)]
struct Panel {
    piece: usize,
    mid: [f64; 2],
    half: [f64; 2],
    /// Bounds on its force's and torque's errors, and about how large each is.
    error: [f64; 2],
    size: [f64; 2],
    /// What the sources' places may move them by, which no halving helps.
    blur: [f64; 2],
    /// The parameter to halve.
    worse: usize,
    /// Its error is no more than rounding's.
    fine: bool,
    /// How near its middle another source's field starts, mm.
    near: f64,
}

impl Piece {
    fn sides(&self) -> usize {
        if matches!(self.shape, Shape::Line(..) | Shape::Arc(..)) { 1 } else { 2 }
    }

    /// The place at parameters `u`, and what times the density the force there is per unit of them for a field `b`.
    fn at(&self, u: [f64; 2]) -> (V3, impl Fn(V3) -> V3 + use<>) {
        let turn = |f: &Frame, r: f64, z: f64, a: f64| {
            let (c, s) = (libm::cos(a), libm::sin(a));
            (f.point([r * c, r * s, z]), scale(f.direction([-s, c, 0.0]), r))
        };
        let (p, way, pole) = match &self.shape {
            Shape::Line(a, l) => (add(*a, scale(*l, u[0])), *l, 0.0),
            Shape::Arc(f, r) => {
                let (p, way) = turn(f, *r, 0.0, u[0]);
                (p, way, 0.0)
            }
            Shape::Rect(f) => (f.point([u[0], u[1], 0.0]), [0.0; 3], 1.0),
            Shape::Ring(f) => (turn(f, u[0], 0.0, u[1]).0, [0.0; 3], u[0]),
            Shape::Wall(f, r) => {
                let (p, way) = turn(f, *r, u[0], u[1]);
                (p, way, 0.0)
            }
        };
        (p, move |b: V3| if pole > 0.0 { scale(b, pole) } else { cross(way, b) })
    }

    /// For parameter `k` moved within `by` of its middle in the complex plane, and the other within its side:
    /// the most the place moves (in Lie norm, a norm that is the length for real places), and the most the
    /// force per unit of the parameters is of the field.
    fn moved(&self, mid: [f64; 2], half: [f64; 2], k: usize, by: f64) -> (f64, f64) {
        // e^(i a) moves by at most e^|a| - 1, and its size is at most e^|a|.
        let round = |r: f64| (r * libm::expm1(by), r * libm::exp(by));
        match self.shape {
            Shape::Line(_, l) => (length(l) * by, length(l)),
            Shape::Arc(_, r) => round(r),
            Shape::Rect(_) => (by + half[1 - k], 1.0),
            Shape::Ring(_) if k == 0 => (by + (mid[0] + half[0]) * half[1], mid[0] + by),
            Shape::Ring(_) => (half[0] + round(mid[0] + half[0]).0, mid[0] + half[0]),
            Shape::Wall(_, r) if k == 0 => (by + r * half[1], r),
            Shape::Wall(_, r) => (half[0] + round(r).0, round(r).1),
        }
    }

    /// How far any of a panel is from its middle, at most.
    fn reach(&self, p: &Panel) -> f64 {
        (0..self.sides()).map(|k| self.moved(p.mid, p.half, k, p.half[k]).0).fold(f64::INFINITY, f64::min)
    }

    /// The most a panel within `a` of its middle reaches from it along unit `d`.
    fn along(&self, a: f64, d: V3) -> f64 {
        match &self.shape {
            Shape::Line(_, l) => a * dot(*l, d).abs() / length(*l),
            Shape::Arc(f, _) | Shape::Rect(f) | Shape::Ring(f) => a * length(cross(f.axes[2], d)),
            Shape::Wall(..) => a,
        }
    }
}

/// Where a source's field starts from.
enum Place {
    Element(Element),
    /// A cylinder's round wall, with this much current times mu0 along it, T.
    Wall(Body, f64),
    /// A ring magnet's end: a disc of the first radius less one of the second, charged, T.
    End(Frame, f64, f64, f64),
}

impl Place {
    fn distance(&self, p: V3) -> f64 {
        match self {
            Place::Element(e) => e.distance(p),
            Place::Wall(b, _) => b.wall_distance(p),
            Place::End(at, r, bore, _) => {
                let [x, y, z] = at.local(p);
                let rho = libm::hypot(x, y);
                libm::hypot((rho - r).max(bore - rho).max(0.0), z)
            }
        }
    }

    /// As `Element::strength`.
    fn strength(&self, d: f64) -> f64 {
        match self {
            Place::Element(e) => e.strength(d),
            Place::Wall(Body::Cylinder { r, half, .. }, b) => b.abs() * (r / d) * (half / d),
            Place::Wall(Body::Block { .. }, _) => f64::INFINITY,
            Place::End(_, r, _, b) => 0.25 * b.abs() * (r / d) * (r / d),
        }
    }
}

/// Another source, by parts whose fields add: each as its currents, and as its poles if it is a magnet's.
struct Other<'a> {
    source: &'a Source,
    parts: Vec<[Vec<Place>; 2]>,
}

impl<'a> Other<'a> {
    fn new(source: &'a Source) -> Other<'a> {
        let parts = match source.kind {
            Kind::BlockMagnet { size, br } => {
                let half = size.map(|s| 0.5 * s);
                let face = |k: usize, side: f64, sigma: f64| {
                    let mut o = [0.0; 3];
                    o[k] = side * half[k];
                    let (i, j) = ((k + 1) % 3, (k + 2) % 3);
                    let x = source.at.axes;
                    Place::Element(Element::Rect { at: Frame { origin: source.own().point(o), axes: [x[i], x[j], x[k]] }, half: [half[i], half[j]], sigma })
                };
                let both = |k: usize, sigma: f64| [1.0, -1.0].map(|side| face(k, side, sigma));
                (0..3).filter(|&k| br[k] != 0.0).map(|k| [both((k + 1) % 3, br[k]).into_iter().chain(both((k + 2) % 3, br[k])).collect(), both(k, br[k]).into()]).collect()
            }
            Kind::CylinderMagnet { r, length, bore, br } => {
                vec![[source.magnetized.iter().map(|(b, _)| Place::Wall(*b, br)).collect(), [-0.5, 0.5].map(|z| Place::End(source.own().along(z * length), r, bore, br)).into()]]
            }
            Kind::Solenoid { .. } => vec![[source.magnetized.iter().map(|(b, m)| Place::Wall(*b, length(*m))).collect(), Vec::new()]],
            _ => vec![[source.elements.iter().map(|e| Place::Element(*e)).collect(), Vec::new()]],
        };
        Other { source, parts }
    }

    /// Whether no part of a panel of `piece` within `a` of `c`, about this magnet's origin, is in its material.
    fn outside(&self, piece: &Piece, c: V3, a: f64) -> bool {
        let on = SNAP * (length(c) + length(self.source.at.origin) + self.source.magnetized[0].0.size());
        let past = |f: &Frame, k: usize, half: f64| f.local(c)[k].abs() - half >= piece.along(a, f.axes[k]) - on;
        match &self.source.magnetized[0].0 {
            Body::Block { at, half } => (0..3).any(|k| past(at, k, half[k])),
            Body::Cylinder { at, r, half } => {
                let [x, y, _] = at.local(c);
                let rho = libm::hypot(x, y);
                let bore = self.source.magnetized.get(1).is_some_and(|(b, _)| matches!(b, Body::Cylinder { r, .. } if rho + a <= *r));
                past(at, 2, *half) || rho - r >= a || bore
            }
        }
    }
}

/// `s` as pieces about its own origin, and the panels they start as.
fn pieces(s: &Source) -> (Vec<Piece>, Vec<Panel>) {
    let mut pieces = Vec::new();
    let mut panels = Vec::new();
    let mut lay = |shape: Shape, density: f64, over: [(f64, f64); 2], cuts: [usize; 2]| {
        if density == 0.0 {
            return;
        }
        let half: [f64; 2] = std::array::from_fn(|k| 0.5 * (over[k].1 - over[k].0) / cuts[k] as f64);
        for i in 0..cuts[0] {
            for j in 0..cuts[1] {
                let mid = std::array::from_fn(|k| over[k].0 + half[k] * (2 * [i, j][k] + 1) as f64);
                panels.push(Panel { piece: pieces.len(), mid, half, error: [0.0; 2], size: [0.0; 2], blur: [0.0; 2], worse: 0, fine: false, near: 0.0 });
            }
        }
        pieces.push(Piece { shape, density });
    };
    // T mm^2 over mu0, and A T mm, in N.
    let (charge, current) = (1e-6 / MU0, 1e-3);
    let turn = (0.0, TAU);
    match s.kind {
        Kind::CylinderMagnet { r, length, bore, br } => {
            for side in [-1.0, 1.0] {
                lay(Shape::Ring(s.own().along(side * 0.5 * length)), side * br * charge, [(bore, r), turn], [1, 8]);
            }
        }
        Kind::Solenoid { inner, outer, length, layers, turns, amps } => {
            for r in layer_radii(inner, outer, layers) {
                lay(Shape::Wall(s.own(), r), turns * amps / layers as f64 / length * current, [(-0.5 * length, 0.5 * length), turn], [1, 8]);
            }
        }
        _ => {
            for e in &s.elements {
                match *e {
                    Element::Rect { at, half: [a, b], sigma } => lay(Shape::Rect(at), sigma * charge, [(-a, a), (-b, b)], [1, 1]),
                    Element::Circle { at, r, amps } => lay(Shape::Arc(at, r), amps * current, [turn, (0.0, 0.0)], [8, 1]),
                    Element::Line { a, b, amps } => lay(Shape::Line(a, sub(b, a)), amps * current, [(0.0, 1.0), (0.0, 0.0)], [1, 1]),
                    Element::Disc { .. } => unreachable!("only a cylinder's"),
                }
            }
        }
    }
    (pieces, panels)
}

impl Rig {
    /// The force on source `i` from every other, or None where it has no finite value (a wire run along another).
    pub fn force(&self, i: usize) -> Option<Force> {
        let source = &self.sources[i];
        let origin = source.at.origin;
        let size = source.extent().1.into_iter().fold(0.0, f64::max);
        let others = || self.sources.iter().enumerate().filter(move |(k, _)| *k != i).map(|(_, s)| s);
        let clear = others().all(|o| stand(source, o) == Stand::Apart);
        // How far off, by the world's coordinates, any other may be from where it is taken to be.
        let blur = SNAP * (length(origin) + others().map(|o| length(o.at.origin)).fold(0.0, f64::max));
        let rest = Rig { sources: others().map(|o| Source { at: Frame { origin: sub(o.at.origin, origin), axes: o.at.axes }, ..o.clone() }).collect() };
        let others: Vec<Other> = rest.sources.iter().map(Other::new).collect();
        let elements: usize = rest.sources.iter().map(|o| o.elements.len()).sum();
        let (pieces, mut panels) = pieces(source);
        let bounded = |p: &Panel| rest.bounded(&pieces[p.piece], p, &others, blur);
        panels = panels.par_iter().map(bounded).collect();
        let points = pieces.first().map_or(1, |p| NODES[p.sides() - 1].pow(p.sides() as u32));
        // Followed down to its nearest spot, a panel is bounded once small beside the gap there: if not by a hundred
        // thousandth of the source, they touch.
        let touches = |p: &Panel| {
            let mut p = *p;
            while !p.error[1].is_finite() {
                if pieces[p.piece].reach(&p) < 1e-5 * size {
                    return true;
                }
                let [a, b] = halves(&p).map(|h| bounded(&h));
                p = if b.near < a.near { b } else { a };
            }
            false
        };
        let room = WORK / (points * elements.max(1));
        let room = if !clear || panels.par_iter().any(touches) { room.min(TOUCHING) } else { room };
        while panels.len() < room {
            let sum = |of: fn(&Panel) -> [f64; 2]| panels.iter().map(of).fold([0.0; 2], |s, x| [s[0] + x[0], s[1] + x[1]]);
            let most = sum(|p| p.size).map(|s| CLOSE * s / panels.len() as f64);
            // First a bound on every one, then a small one, the worst first where there is not room for all.
            let open = panels.iter().any(|p| !p.error[1].is_finite());
            let wide = |p: &Panel| if open { !p.error[1].is_finite() } else { !p.fine && (p.error[0] > most[0] || p.error[1] > most[1]) };
            let (mut halved, mut kept): (Vec<Panel>, Vec<Panel>) = panels.iter().partition(|p| wide(p));
            if halved.is_empty() {
                break;
            }
            halved.sort_by(|a, b| b.error[0].total_cmp(&a.error[0]));
            kept.extend(halved.drain((room - panels.len()).min(halved.len())..));
            panels = halved.par_iter().flat_map_iter(halves).map(|p| bounded(&p)).collect();
            panels.extend(kept);
        }

        let sums: Vec<([V3; 2], [f64; 2])> = panels.par_iter().map(|p| rest.summed(&pieces[p.piece], p)).collect();
        let ([force, torque], mut error) = sums.iter().fold(([[0.0; 3]; 2], [0.0; 2]), |(s, e), (f, r)| ([add(s[0], f[0]), add(s[1], f[1])], [e[0] + r[0], e[1] + r[1]]));
        for p in &panels {
            error = [error[0] + p.error[0] + p.blur[0], error[1] + p.error[1] + p.blur[1]];
        }
        if !force.iter().chain(&torque).all(|v| v.is_finite()) {
            return None;
        }
        let middle = sub(source.extent().0.origin, origin);
        let dipole = rest.field(middle).ok().zip(source.moment()).map(|(f, m)| {
            // grad (m . B), T/mm to T/m.
            let pull = std::array::from_fn(|j| (0..3).map(|k| m[k] * f.gradient[k][j]).sum::<f64>() * 1e3);
            [pull, add(torque_on(m, f.b), cross(middle, pull))]
        });
        Some(Force { force, torque, error: (clear && error.iter().all(|e| e.is_finite())).then_some(error), dipole })
    }

    /// `p` with its bounds, for others that may each be `blur` from where they are taken to be.
    fn bounded(&self, piece: &Piece, p: &Panel, others: &[Other], blur: f64) -> Panel {
        let c = piece.at(p.mid).0;
        let (b, off) = self.b_from(c);
        let (field, arm) = (length(b) + off, length(c));
        let sides = piece.sides();
        let reach = piece.reach(p);
        // Each other source's places, their fields and distances: its currents', and a magnet's poles' where it is outside.
        let near = &|places: &[Place], c: V3| -> Vec<(f64, f64)> { places.iter().map(|w| w.distance(c)).zip(places).map(|(d, w)| (w.strength(d), d)).collect() };
        let ways: Vec<[Vec<(f64, f64)>; 2]> = others
            .iter()
            .flat_map(|o| {
                let c = sub(c, o.source.at.origin);
                let outside = o.source.kind.is_magnet() && o.outside(piece, c, reach);
                o.parts.iter().map(move |[currents, poles]| [near(currents, c), if outside { near(poles, c) } else { Vec::new() }])
            })
            .collect();
        let moved_by = |l: f64| -> f64 {
            let of = |w: &Vec<(f64, f64)>| w.iter().map(|&(s, d)| if l < d { s * ((1.0 - l / d).powi(-2) - 1.0) } else { f64::INFINITY }).sum::<f64>();
            ways.iter().map(|[currents, poles]| if poles.is_empty() { of(currents) } else { of(currents).min(of(poles)) }).sum()
        };
        // The field's slope at most, anywhere on the panel or as near it as the others may be.
        let slope = {
            let of = |w: &Vec<(f64, f64)>| w.iter().map(|&(s, d)| if reach + blur < d { 2.0 * s / d / (1.0 - (reach + blur) / d).powi(3) } else { f64::INFINITY }).sum::<f64>();
            ways.iter().map(|[currents, poles]| if poles.is_empty() { of(currents) } else { of(currents).min(of(poles)) }).sum::<f64>()
        };
        let n = NODES[sides - 1];
        let rule = |k: usize| -> [f64; 2] {
            ELLIPSES
                .iter()
                .map(|&rho| {
                    let (l, weight) = piece.moved(p.mid, p.half, k, p.half[k] * 0.5 * (rho + 1.0 / rho));
                    let most = piece.density.abs() * weight * (field + moved_by(l));
                    let e = 8.0 * most * rho.powi(1 - 2 * n as i32) / (rho - 1.0);
                    [e, e * (arm + l)]
                })
                .filter(|e| e[1].is_finite())
                .min_by(|a, b| a[0].total_cmp(&b[0]))
                .unwrap_or([f64::INFINITY; 2])
        };
        let area = if sides == 1 { p.half[0] } else { 2.0 * p.half[0] * p.half[1] };
        let each: Vec<[f64; 2]> = (0..sides).map(rule).collect();
        let error = std::array::from_fn(|m| area * each.iter().map(|e| e[m]).sum::<f64>());
        let force = 2.0 * area * piece.density.abs() * piece.moved(p.mid, p.half, 0, 0.0).1 * length(b);
        let shaken = if blur > 0.0 { 2.0 * area * piece.density.abs() * piece.moved(p.mid, p.half, 0, p.half[0]).1 * slope * blur } else { 0.0 };
        let all: f64 = ways.iter().flat_map(|[currents, _]| currents).map(|w| w.0).sum();
        let fine = error[0] <= f64::EPSILON * 2.0 * area * piece.density.abs() * piece.moved(p.mid, p.half, 0, 0.0).1 * all;
        let worse = if sides == 1 {
            0
        } else if each[0][0] == each[1][0] {
            // Neither bounded yet: the longer.
            usize::from(piece.moved(p.mid, [0.0; 2], 1, p.half[1]).0 > piece.moved(p.mid, [0.0; 2], 0, p.half[0]).0)
        } else {
            usize::from(each[1][0] > each[0][0])
        };
        let nearest = |w: &Vec<(f64, f64)>| w.iter().map(|w| w.1).fold(f64::INFINITY, f64::min);
        let near = ways.iter().map(|[c, p]| if p.is_empty() { nearest(c) } else { nearest(c).max(nearest(p)) }).fold(f64::INFINITY, f64::min);
        Panel { error, size: [force, force * arm], blur: [shaken, shaken * (arm + reach)], worse, fine, near, ..*p }
    }

    /// The force and torque on a panel, and what rounding may put each off by.
    fn summed(&self, piece: &Piece, p: &Panel) -> ([V3; 2], [f64; 2]) {
        static RULES: [std::sync::OnceLock<Vec<[f64; 2]>>; 2] = [const { std::sync::OnceLock::new() }; 2];
        let sides = piece.sides();
        let rule = RULES[sides - 1].get_or_init(|| gauss(NODES[sides - 1]));
        let (mut sum, mut error) = ([[0.0; 3]; 2], [0.0; 2]);
        for [x, w] in rule {
            for [y, v] in if sides == 1 { &[[0.0, 1.0]][..] } else { &rule[..] } {
                let (at, force) = piece.at([p.mid[0] + x * p.half[0], p.mid[1] + y * p.half[1]]);
                let share = piece.density * w * v * p.half[0] * if sides == 1 { 1.0 } else { p.half[1] };
                let (b, off) = self.b_from(at);
                let f = scale(force(b), share);
                sum = [add(sum[0], f), add(sum[1], cross(at, f))];
                let e = share.abs() * piece.moved([p.mid[0] + p.half[0]; 2], p.half, 0, 0.0).1 * (off + ULPS * length(b));
                error = [error[0] + e, error[1] + e * length(at)];
            }
        }
        (sum, error)
    }
}

fn halves(p: &Panel) -> [Panel; 2] {
    [-1.0, 1.0].map(|s| {
        let mut q = *p;
        q.half[p.worse] *= 0.5;
        q.mid[p.worse] += s * q.half[p.worse];
        q
    })
}
