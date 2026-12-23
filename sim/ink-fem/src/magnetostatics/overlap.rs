//! How a magnet stands to another, or to a coil's wires: apart, touching, or sharing space.
//!
//! Most pairs are told at once, by the widest gap along an axis between them or by one lying in the
//! other's bore or winding. The rest are searched: a magnet's depth changes no faster than distance,
//! so a box, or a stretch of wire, whose middle is out of it by more than its half diagonal holds no
//! shared point. All of it is about the first one's origin: how far off the world's is only blurs
//! where the two are, and what is nearer than that blur is not called apart.

use super::kernel::length;
use super::{Body, Element, Frame, Kind, Rig, SNAP, Source, layer_radii};
use ink_core::V3;
use ink_core::v3::{add, cross, dot, scale, sub};

/// Two sources that share space, or that a search could not show apart.
#[derive(Clone, Debug, PartialEq)]
pub struct Overlap<'a> {
    pub names: [&'a str; 2],
    /// How deep in a magnet a point of the other is, mm. None: not shown to share space, nor to be apart.
    pub depth: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Stand {
    /// With room between them.
    Apart,
    /// Against each other, or nearer than their places are known.
    Touching,
    /// This deep, mm, or deeper.
    Sharing(f64),
    /// Not settled by the search.
    Unsure,
}

/// Boxes a search looks at.
const BOXES: usize = 300_000;
/// The share of the thinnest wall or side by which one is in the other for the search to say so.
const SLIVER: f64 = 1e-3;

impl Body {
    /// How far it reaches from its middle along unit `d`.
    fn along(&self, d: V3) -> f64 {
        match self {
            Body::Cylinder { at, r, half } => half * dot(at.axes[2], d).abs() + r * length(cross(at.axes[2], d)),
            Body::Block { at, half } => (0..3).map(|k| half[k] * dot(at.axes[k], d).abs()).sum(),
        }
    }

    /// At most how far any of it, moved by `by`, is from the line through `o` along `z`.
    fn off_axis(&self, by: V3, o: V3, z: V3) -> f64 {
        let off = |p: V3| length(cross(sub(add(p, by), o), z));
        match self {
            Body::Cylinder { at, r, half } => off(at.origin) + half * length(cross(at.axes[2], z)) + r,
            Body::Block { at, half } => (0..8).map(|i| off(at.point(std::array::from_fn(|k| if i >> k & 1 == 0 { half[k] } else { -half[k] })))).fold(0.0, f64::max),
        }
    }

    fn at(&self) -> &Frame {
        match self {
            Body::Cylinder { at, .. } | Body::Block { at, .. } => at,
        }
    }
}

/// A magnet's outside, its bore if it has one, and its thinnest wall or side.
fn metal(s: &Source) -> (Body, Option<(Frame, f64)>, f64) {
    let hull = s.magnetized[0].0;
    let bore = s.magnetized.get(1).and_then(|(b, _)| if let Body::Cylinder { at, r, .. } = b { Some((*at, *r)) } else { None });
    let thin = match (hull, bore) {
        (Body::Cylinder { r, half, .. }, Some((_, bore))) => (r - bore).min(2.0 * half),
        (Body::Cylinder { r, half, .. }, None) => 2.0 * r.min(half),
        (Body::Block { half, .. }, _) => 2.0 * half.into_iter().fold(f64::INFINITY, f64::min),
    };
    (hull, bore, thin)
}

/// A coil's wires and windings, each a cylinder's round wall: a loop's of no height, a straight wire's of no radius.
fn windings(s: &Source) -> Vec<Body> {
    match s.kind {
        Kind::Solenoid { inner, outer, length, layers, .. } => layer_radii(inner, outer, layers).map(|r| Body::Cylinder { at: s.own(), r, half: 0.5 * length }).collect(),
        _ => (s.elements.iter())
            .filter_map(|e| match *e {
                Element::Circle { at, r, .. } => Some(Body::Cylinder { at, r, half: 0.0 }),
                Element::Line { a, b, .. } => {
                    let l = sub(b, a);
                    let z = scale(l, 1.0 / length(l));
                    let k = (0..3).min_by(|&i, &j| z[i].abs().total_cmp(&z[j].abs())).expect("three");
                    let x = cross(Frame::WORLD.axes[k], z);
                    let x = scale(x, 1.0 / length(x));
                    Some(Body::Cylinder { at: Frame { origin: add(a, scale(l, 0.5)), axes: [x, cross(z, x), z] }, r: 0.0, half: 0.5 * length(l) })
                }
                _ => None,
            })
            .collect(),
    }
}

/// The most room any way of telling finds between `p` and `q`, `q` moved by `by`: below 0, how far they are
/// from being told apart.
fn room(p: &Body, q: &Body, by: V3, holes: &[(bool, Frame, f64)]) -> f64 {
    let from = sub(add(q.at().origin, by), p.at().origin);
    let (x, y) = (p.at().axes, q.at().axes);
    let square = |z: V3| sub(from, scale(z, dot(from, z)));
    let crossed = x.into_iter().flat_map(|u| y.map(|v| cross(u, v))).filter(|d| length(*d) > 1e-9);
    let between = [from, square(x[2]), square(y[2])].into_iter().filter(|d| length(*d) > 0.0);
    let ways = x.into_iter().chain(y).chain(crossed).chain(between).map(|d| scale(d, 1.0 / length(d)));
    let along = ways.map(|d| dot(from, d).abs() - p.along(d) - q.along(d)).fold(f64::NEG_INFINITY, f64::max);
    // A hole of the first holds the second, or one of the second the first.
    holes.iter().map(|(first, f, r)| r - if *first { q.off_axis(by, f.origin, f.axes[2]) } else { p.off_axis(scale(by, -1.0), f.origin, f.axes[2]) }).fold(along, f64::max)
}

/// Searches boxes of half sides `half` about 0, `out` giving at a place how far it is out of being shared:
/// for one shared by more than `sliver`, then for all of them being out by more than `blur`.
fn search(half: V3, sliver: f64, blur: f64, out: impl Fn(V3) -> f64) -> Stand {
    match pass(half, sliver, 0.0, &out) {
        Stand::Apart if blur > 0.0 => pass(half, sliver, blur, &out),
        found => found,
    }
}

fn pass(half: V3, sliver: f64, room: f64, out: &impl Fn(V3) -> f64) -> Stand {
    let mut boxes = vec![([0.0; 3], half)];
    let (mut looked, mut close) = (0, false);
    while !boxes.is_empty() {
        looked += boxes.len();
        if looked > BOXES {
            return Stand::Unsure;
        }
        let mut next = Vec::new();
        for (c, h) in boxes {
            let (g, reach) = (out(c), length(h));
            if g < -sliver {
                return Stand::Sharing(-g);
            }
            if g - reach > room {
                continue;
            }
            if reach < sliver {
                close = true;
                continue;
            }
            let k = (0..3).max_by(|&i, &j| h[i].total_cmp(&h[j])).expect("three");
            let mut h = h;
            h[k] *= 0.5;
            next.extend([-1.0, 1.0].map(|s| {
                let mut c = c;
                c[k] += s * h[k];
                (c, h)
            }));
        }
        boxes = next;
    }
    if close { Stand::Unsure } else { Stand::Apart }
}

/// How `a` and `b` stand, where one at least is a magnet; coils may cross each other.
pub(super) fn stand(a: &Source, b: &Source) -> Stand {
    let (a, b) = if a.kind.is_magnet() { (a, b) } else { (b, a) };
    if !a.kind.is_magnet() {
        return Stand::Apart;
    }
    // Where b is about a, and how well a double holds that.
    let by = sub(b.at.origin, a.at.origin);
    let blur = SNAP * (length(a.at.origin) + length(b.at.origin));
    let (hull, bore, thin) = metal(a);
    let told = |room: f64, size: f64| match 1e-9 * size {
        slack if room > slack + blur => Some(Stand::Apart),
        slack if room >= -slack => Some(Stand::Touching),
        _ => None,
    };
    let depth = |s: &Source, p: V3| s.depth(p).unwrap_or(f64::INFINITY);
    if b.kind.is_magnet() {
        let (other, hole, thin_too) = metal(b);
        let holes: Vec<_> = bore.iter().map(|(f, r)| (true, *f, *r)).chain(hole.iter().map(|(f, r)| (false, *f, *r))).collect();
        return told(room(&hull, &other, by, &holes), hull.size().max(other.size())).unwrap_or_else(|| {
            let sliver = SLIVER * thin.min(thin_too);
            // Over the smaller one's box.
            if length(a.extent().1) <= length(b.extent().1) {
                search(a.extent().1, sliver, blur, |q| {
                    let p = a.own().point(q);
                    depth(a, p).max(depth(b, sub(p, by)))
                })
            } else {
                search(b.extent().1, sliver, blur, |q| {
                    let p = b.own().point(q);
                    depth(b, p).max(depth(a, add(p, by)))
                })
            }
        });
    }
    let stands = windings(b).into_iter().map(|w| {
        let Body::Cylinder { at, r, half } = w else { unreachable!("a winding is a cylinder's wall") };
        let holes: Vec<_> = bore.iter().map(|(f, r)| (true, *f, *r)).chain((r > 0.0).then_some((false, at, r))).collect();
        told(room(&hull, &w, by, &holes), hull.size().max(w.size())).unwrap_or_else(|| {
            // Along it, and round it by arc: no two places are nearer that way than they are.
            search([half, std::f64::consts::PI * r, 0.0], SLIVER * thin, blur, |[z, arc, _]| {
                let turn = if r > 0.0 { arc / r } else { 0.0 };
                depth(a, add(at.point([r * libm::cos(turn), r * libm::sin(turn), z]), by))
            })
        })
    });
    let rank = |s: &Stand| match s {
        Stand::Apart => 0,
        Stand::Touching => 1,
        Stand::Unsure => 2,
        Stand::Sharing(_) => 3,
    };
    stands.max_by_key(rank).unwrap_or(Stand::Apart)
}

impl Rig {
    /// Two sources that share space, a magnet and another or a magnet and a wire (what either feels is then not
    /// what is asked of it), else two not shown apart.
    pub fn overlaps(&self) -> Option<Overlap<'_>> {
        let mut unsure = None;
        for (i, a) in self.sources.iter().enumerate() {
            for b in &self.sources[i + 1..] {
                let names = [a.name.as_str(), b.name.as_str()];
                match stand(a, b) {
                    Stand::Apart | Stand::Touching => {}
                    Stand::Sharing(deep) => return Some(Overlap { names, depth: Some(deep) }),
                    Stand::Unsure => unsure = unsure.or(Some(Overlap { names, depth: None })),
                }
            }
        }
        unsure
    }
}
