//! Bolts, nuts and washers drawn in the design itself, read from their shapes.
//!
//! A catalog fastener says what it is in its record. One drawn by hand says nothing, and is often one body of every bolt
//! in the design. Such a body is written as a union, so its pieces are read apart from its operands, and each that is
//! shaped as a bolt, a nut or a washer becomes a part of its own, in a fastener's own frame. What is called a fastener and
//! is not shaped as one is kept in [`AssemblyScene::unread_fasteners`], so a check can say it was not measured.
//!
//! A spacer is shaped as a washer, a hexagon standoff as a nut and a flanged shaft as a bolt, so a shape alone is no
//! fastener. A nut or a washer is one where its body is called hardware, or holds bolts and nuts. A bolt is one there too, or
//! where a thread holds it: any other is kept in [`AssemblyScene::shaped_as_bolts`].

use super::{AssemblyScene, FastenerDrive, LocalShape, PartRole, PlacedPart, ThreadedReceiverKind};
use crate::fastener::{FastenerKind, FastenerSpec};
use crate::fields::placed;
use crate::joints::screw::{Bite, Thread, helix_at_with};
use crate::rigid::RigidTransform;
use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::{BinOp, Graph, Node, NodeId};
use ink_core::tape::Tape;
use ink_kernel::query::bounds_quick;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// Operands one body is read apart into, at most.
const OPERANDS: usize = 4096;
/// The longest and the widest a bolt is taken to be, mm.
const LONGEST_MM: f64 = 400.0;
const WIDEST_MM: f64 = 80.0;
/// Pieces whose boxes come this close are one, mm.
const TOUCH_MM: f64 = 1e-6;
/// Directions round an axis, and steps out along each, that a section is read at.
const ROUND: usize = 48;
const OUT: usize = 24;
const BISECTIONS: usize = 12;
/// Sections along an axis.
const ALONG: usize = 41;

/// Operands read apart in a body nothing calls a fastener, and in one piece of it, at most: a gear is a union of its teeth.
const UNCALLED: usize = 256;
const TOUCHING: usize = 16;
/// Instructions of all of them together, and of any one, at most: a bolt is a few dozen, and a threaded one a few hundred.
const PLAIN_OPS: usize = 8192;
const EACH_OPS: usize = 1024;

/// A thread size: its diameter, its coarse and its fine pitch, and how wide its nuts are across flats, mm.
struct Size {
    d: f64,
    coarse: f64,
    fine: f64,
    nuts: [f64; 2],
}

const fn size(d: f64, coarse: f64, fine: f64, nut: f64) -> Size {
    sized(d, coarse, fine, [nut, nut])
}

const fn sized(d: f64, coarse: f64, fine: f64, nuts: [f64; 2]) -> Size {
    Size { d, coarse, fine, nuts }
}

/// ISO 261 with ISO 4032's nuts and DIN 934's, and UNC and UNF from #4 to 1 in with ASME B18.2.2's and B18.6.3's.
const SIZES: [Size; 32] = [
    size(1.6, 0.35, 0.2, 3.2),
    size(2.0, 0.4, 0.25, 4.0),
    size(2.5, 0.45, 0.35, 5.0),
    size(3.0, 0.5, 0.35, 5.5),
    size(3.5, 0.6, 0.35, 6.0),
    size(4.0, 0.7, 0.5, 7.0),
    size(5.0, 0.8, 0.5, 8.0),
    size(6.0, 1.0, 0.75, 10.0),
    size(8.0, 1.25, 1.0, 13.0),
    sized(10.0, 1.5, 1.25, [16.0, 17.0]),
    sized(12.0, 1.75, 1.25, [18.0, 19.0]),
    sized(14.0, 2.0, 1.5, [21.0, 22.0]),
    size(16.0, 2.0, 1.5, 24.0),
    size(18.0, 2.5, 1.5, 27.0),
    size(20.0, 2.5, 1.5, 30.0),
    sized(22.0, 2.5, 1.5, [34.0, 32.0]),
    size(24.0, 3.0, 2.0, 36.0),
    size(27.0, 3.0, 2.0, 41.0),
    size(30.0, 3.5, 2.0, 46.0),
    size(36.0, 4.0, 3.0, 55.0),
    size(2.8448, 0.635, 0.529_167, 6.35),
    size(3.5052, 0.79375, 0.635, 7.9375),
    size(4.1656, 0.79375, 0.705_556, 8.73125),
    size(4.826, 1.058_333, 0.79375, 9.525),
    size(6.35, 1.27, 0.907_143, 11.1125),
    size(7.9375, 1.411_111, 1.058_333, 12.7),
    size(9.525, 1.5875, 1.058_333, 14.2875),
    size(11.1125, 1.814_286, 1.27, 17.4625),
    size(12.7, 1.953_846, 1.27, 19.05),
    size(15.875, 2.309_091, 1.411_111, 23.8125),
    size(19.05, 2.54, 1.5875, 28.575),
    size(25.4, 3.175, 2.116_667, 38.1),
];

/// Is the thing called by this name a fastener (`bolts-all`, `m8_nuts`, `lid-screw-3`, `m8x30`), not one for them (`nut-guard`),
/// nor one that drives (`lead-screw`)?
fn names_fastener(name: &str) -> bool {
    const ARE: [&str; 16] =
        ["bolt", "screw", "nut", "washer", "locknut", "capscrew", "setscrew", "stud", "shcs", "bhcs", "fhcs", "thumbscrew", "grubscrew", "woodscrew", "machinescrew", "eyebolt"];
    const DRIVE: [&str; 7] = ["lead", "ball", "jack", "power", "acme", "trapezoidal", "worm"];
    const AFTER: [&str; 20] =
        ["all", "set", "group", "row", "grid", "pattern", "left", "right", "top", "bottom", "front", "rear", "back", "upper", "lower", "inner", "outer", "body", "part", "pair"];
    let words: Vec<String> = name.split(|c: char| !c.is_ascii_alphanumeric()).map(str::to_ascii_lowercase).collect();
    let is = |w: &str| {
        let w = w.trim_end_matches(|c: char| c.is_ascii_digit());
        ARE.iter().chain(&GENERIC).any(|a| w == *a || w.strip_suffix('s') == Some(a))
    };
    // A size, a count or a letter says which: `bolt-m8`, `nut-2`, `screw-a`.
    let says = |w: &&String| is(w) || w.len() > 1 && !w.contains(|c: char| c.is_ascii_digit()) && !AFTER.contains(&w.as_str());
    let mut last = words.iter().rev().filter(says);
    match last.next() {
        Some(w) => is(w) && !((w.starts_with("screw") || w.starts_with("nut")) && last.next().is_some_and(|w| DRIVE.contains(&w.as_str()))),
        // A thread by a length is a bolt's name.
        None => words.iter().any(|w| w.strip_prefix('m').and_then(|w| w.split_once('x')).is_some_and(|(d, l)| [d, l].iter().all(|n| n.parse::<u32>().is_ok()))),
    }
}

/// Words for any fastener. A file of them is called so too, whatever else is in it.
const GENERIC: [&str; 4] = ["hardware", "hw", "fixing", "fastener"];

/// The operands of a union, one cut out of all of them taken out of each, where there are no more than `most`.
fn operands(g: &mut Graph, shape: NodeId, most: usize) -> Option<Vec<NodeId>> {
    let (mut parts, mut open) = (Vec::new(), vec![shape]);
    while let Some(f) = open.pop() {
        if parts.len() + open.len() > most {
            return None;
        }
        let peeled = |g: &Graph, n: NodeId| matches!(g.nodes[g.peel_tags(n) as usize], Node::Bin(BinOp::Min, ..));
        match g.nodes[f as usize] {
            Node::Tag(_, a) => open.push(a),
            Node::Bin(BinOp::Min, a, b) => open.extend([b, a]),
            Node::Bin(op @ (BinOp::Max | BinOp::Emax), a, b) if peeled(g, a) || peeled(g, b) => {
                let (of, cut) = if peeled(g, a) { (a, b) } else { (b, a) };
                let Node::Bin(_, x, y) = g.nodes[g.peel_tags(of) as usize] else { unreachable!("it is a union") };
                open.extend([y, x].map(|n| g.bin(op, n, cut)));
            }
            _ => parts.push(f),
        }
    }
    Some(parts)
}

/// Some of a body, in the body's frame.
#[derive(Clone, Copy)]
struct Piece {
    node: NodeId,
    aabb: Aabb,
}

/// What is round an axis at one height: how far out its material starts and ends, over all directions.
#[derive(Clone, Copy)]
struct Section {
    inner: (f64, f64),
    outer: (f64, f64),
}

/// A shape about one of the axes of its frame, `z` along it from `from` to `to`.
struct About<'a> {
    shape: &'a LocalShape,
    ctx: &'a Ctx,
    frame: RigidTransform,
    from: f64,
    to: f64,
    out: f64,
}

impl About<'_> {
    fn solid(&self, p: V3) -> bool {
        self.shape.is_solid_local(self.frame.apply_point(p), self.ctx)
    }

    fn at(&self, f: f64) -> f64 {
        self.from + f * (self.to - self.from)
    }

    fn section(&self, z: f64) -> Option<Section> {
        let mut found = Section { inner: (f64::INFINITY, 0.0), outer: (f64::INFINITY, 0.0) };
        for (inner, outer) in self.rays(z)? {
            found.inner = (found.inner.0.min(inner), found.inner.1.max(inner));
            found.outer = (found.outer.0.min(outer), found.outer.1.max(outer));
        }
        Some(found)
    }

    /// How far out the material at `z` starts and ends each way round, none where a ray out of the axis passes more than one
    /// stretch of it, or none.
    fn rays(&self, z: f64) -> Option<Vec<(f64, f64)>> {
        let mut found = Vec::with_capacity(ROUND);
        for k in 0..ROUND {
            let (s, c) = (std::f64::consts::TAU * k as f64 / ROUND as f64).sin_cos();
            let solid = |r: f64| self.solid([r * c, r * s, z]);
            let step = self.out / OUT as f64;
            let edge = |mut lo: f64, mut hi: f64, is: bool| {
                for _ in 0..BISECTIONS {
                    let mid = 0.5 * (lo + hi);
                    if solid(mid) == is { lo = mid } else { hi = mid }
                }
                0.5 * (lo + hi)
            };
            let mut was = solid(0.0);
            let (mut inner, mut outer) = (was.then_some(0.0), None);
            for i in 1..=OUT + 1 {
                let (r, is) = (i as f64 * step, solid(i as f64 * step));
                if is && !was {
                    if inner.is_some() {
                        return None;
                    }
                    inner = Some(edge(r - step, r, false));
                } else if was && !is {
                    outer = Some(edge(r - step, r, true));
                }
                was = is;
            }
            found.push((inner?, outer?));
        }
        Some(found)
    }

    /// The same, its axis in the middle of what is there: a box round a shape is not even all round.
    fn centred(mut self) -> Self {
        let step = self.out / OUT as f64;
        for _ in 0..2 {
            // From outside in, along both of the other axes and both ways.
            let edge = |z: f64, k: usize, way: f64| {
                let solid = |r: f64| {
                    self.solid(std::array::from_fn(|i| {
                        if i == k {
                            way * r
                        } else if i == 2 {
                            z
                        } else {
                            0.0
                        }
                    }))
                };
                let i = (0..=OUT + 2).rev().find(|&i| solid(i as f64 * step))?;
                let (mut lo, mut hi) = (i as f64 * step, (i + 1) as f64 * step);
                for _ in 0..20 {
                    let mid = 0.5 * (lo + hi);
                    if solid(mid) { lo = mid } else { hi = mid }
                }
                Some(lo)
            };
            // Where it is widest: a head is round its axis, and a thread is not the same all round at any one height.
            let wide = |z: f64| Some([edge(z, 0, 1.0)?, edge(z, 0, -1.0)?, edge(z, 1, 1.0)?, edge(z, 1, -1.0)?]);
            let widest =
                [0.5, 0.2, 0.8, 0.05, 0.95].iter().filter_map(|&f| wide(self.at(f))).reduce(|a, b| if b.iter().sum::<f64>() > 1.001 * a.iter().sum::<f64>() { b } else { a });
            let Some([x, y]) = widest.map(|e| [0.5 * (e[0] - e[1]), 0.5 * (e[2] - e[3])]) else { return self };
            self.frame = self.frame.compose(&RigidTransform::from_translation([x, y, 0.0]));
        }
        self
    }

    /// How wide across its flats the section at `z` is, if it is a hexagon outside, its corners clipped or not.
    fn hex(&self, z: f64) -> Option<f64> {
        let out: Vec<f64> = self.rays(z)?.into_iter().map(|r| r.1).collect();
        let (flat, corner) = out.iter().fold((f64::INFINITY, 0.0f64), |(lo, hi), &r| (lo.min(r), hi.max(r)));
        // The same again a sixth of a turn on, and not a twelfth: 0.866 is a hexagon's flat over its corner.
        let again = |turn: usize| (0..ROUND).map(|k| (out[k] - out[(k + turn) % ROUND]).abs()).fold(0.0, f64::max);
        if !(0.85..0.97).contains(&(flat / corner)) || again(ROUND / 6) > 0.01 * corner || again(ROUND / 12) < 0.5 * (corner - flat) {
            return None;
        }
        let across = 2.0 * flat;
        // The spanner it is made for: to half a millimetre, or a sixteenth of an inch.
        let made = [0.5, 25.4 / 16.0].map(|step| (across / step).round() * step).into_iter().min_by(|a, b| (a - across).abs().total_cmp(&(b - across).abs()));
        let across = made.filter(|made| (made / across - 1.0).abs() < 0.01).unwrap_or(across);
        Some(across)
    }
}

/// What a piece is, in the frame of a catalog fastener of its kind.
struct Read {
    frame: RigidTransform,
    spec: FastenerSpec,
    drive: Option<FastenerDrive>,
}

fn spec(kind: FastenerKind, size: Option<(f64, f64)>, length: f64, bearing: f64, planar: bool) -> FastenerSpec {
    FastenerSpec {
        kind,
        thread_diameter_mm: size.map(|s| s.0),
        thread_pitch_mm: size.map(|s| s.1),
        length_mm: length,
        thread_length_mm: if kind == FastenerKind::Washer { 0.0 } else { length },
        bearing_radius_mm: bearing,
        underhead_fillet_mm: 0.0,
        has_planar_seat: planar,
        has_nylon_insert: false,
        is_self_tapping: false,
        property_class: None,
        is_set_screw: false,
    }
}

/// Frames with `z` along either way of an axis of `aabb`, its origin in the middle of it, where it may be round that axis.
fn frames(aabb: &Aabb) -> impl Iterator<Item = (RigidTransform, f64, f64)> {
    let (e, c) = (aabb.extents(), aabb.center());
    let round = move |k: usize| {
        let (a, b) = (e[(k + 1) % 3], e[(k + 2) % 3]);
        // A hexagon is 0.87 as wide one way as the other, and its box is padded.
        a.min(b) > 0.7 * a.max(b) && a.max(b) <= WIDEST_MM && e[k] <= LONGEST_MM
    };
    (0..3).filter(move |&k| round(k)).flat_map(move |k| {
        [1.0, -1.0].map(|s| {
            let (mut x, mut z) = ([0.0; 3], [0.0; 3]);
            (x[(k + 1) % 3], z[k]) = (1.0, s);
            let y = ink::v3::cross(z, x);
            let r = std::array::from_fn(|i| [x[i], y[i], z[i]]);
            (RigidTransform::from_rt(r, c), 0.5 * e[k], 0.5 * e[(k + 1) % 3].hypot(e[(k + 2) % 3]))
        })
    })
}

impl LocalShape {
    /// Axis and sampled outside radii at mid-length. An enclosure's centre and
    /// width can both be off the real shaft by more than the play of its fit.
    pub(crate) fn shaft_section(&self, ctx: &Ctx) -> Option<(RigidTransform, Vec<f64>)> {
        let b = self.local_aabb;
        let d = b.extents();
        let z = (0..3).max_by(|&i, &j| d[i].total_cmp(&d[j]))?;
        let (x, y) = ((z + 1) % 3, (z + 2) % 3);
        if d[z] <= d[x].max(d[y]) {
            return None;
        }
        let frame = RigidTransform::from_rt(std::array::from_fn(|i| [x, y, z].map(|j| f64::from(i == j))), b.center());
        let about = About { shape: self, ctx, frame, from: -0.5 * d[z], to: 0.5 * d[z], out: 0.5 * d[x].hypot(d[y]) }.centred();

        // Use the outside end of the final interval, so a nominal fit is never
        // mistaken for running clearance by a rounding error in the radius.
        let step = about.out / OUT as f64;
        let error = step / (1 << BISECTIONS) as f64;
        Some((about.frame, about.rays(0.)?.into_iter().map(|(_, r)| r + error).collect()))
    }

    pub(crate) fn round_section(&self, ctx: &Ctx, gap: f64) -> Option<(RigidTransform, f64)> {
        let (frame, radii) = self.shaft_section(ctx)?;
        let hi = radii.iter().copied().fold(0., f64::max);
        radii.iter().all(|r| hi - r < gap).then_some((frame, hi))
    }
}

/// The bolt `shape` is, or, where `any`, the nut, about an axis it could be round.
fn read(shape: &LocalShape, ctx: &Ctx, named: bool, any: bool) -> Option<Read> {
    frames(&shape.local_aabb).find_map(|(frame, half, out)| {
        let about = About { shape, ctx, frame, from: -half, to: half, out }.centred();
        // A nut has nothing on its axis and is a hexagon, either way up. A bolt is solid there, and round near its point. Asked first,
        // as nearly all there is is neither.
        let open = !about.solid([0.0; 3]);
        // Its head is wider than that all round, and so is its box. Less a little, as a thread is not as wide at every height.
        let within = about.frame.inverse().apply_aabb(&shape.local_aabb);
        let room = (0..2).map(|i| within.hi[i].min(-within.lo[i])).fold(f64::INFINITY, f64::min);
        let round = |s: Section| s.inner.1 == 0.0 && s.outer.0 > 0.7 * s.outer.1 && room > 1.1 * s.outer.1;
        if open && (!any || frame.r.iter().flatten().any(|x| *x < 0.0) || about.hex(0.0).is_none()) || !open && !about.section(about.at(0.15)).is_some_and(round) {
            return None;
        }
        // The box is padded: its ends are where material starts.
        let core = |z: f64| about.section(z).is_some();
        let end = |from: f64, to: f64| {
            let (mut out, mut inside) = (from, (1..=ALONG).map(|i| from + (to - from) * i as f64 / (2 * ALONG) as f64).find(|&z| core(z))?);
            for _ in 0..16 {
                let mid = 0.5 * (out + inside);
                if core(mid) { inside = mid } else { out = mid }
            }
            Some(inside)
        };
        let (from, to) = (end(-half, half)?, end(half, -half)?);
        let about = About { from, to, ..about };
        if open { nut(&about) } else { screw(&about, named) }
    })
}

/// A bolt with its tip at `about.from`.
fn screw(about: &About<'_>, named: bool) -> Option<Read> {
    let length = about.to - about.from;
    let stations: Vec<(f64, Section)> = (0..ALONG).map(|i| about.at((i as f64 + 0.5) / ALONG as f64)).map(|z| Some((z, about.section(z)?))).collect::<Option<_>>()?;
    // A point may be chamfered, so the shank is what is there a little way in.
    let r = stations.iter().take(ALONG / 4).map(|s| s.1.outer.1).fold(0.0, f64::max);
    let head = stations.iter().position(|(_, s)| s.outer.0 > 1.15 * r)?;
    // A countersunk head, or a fillet under one, starts before it is that wide.
    let shank = &stations[..stations.iter().position(|(_, s)| s.outer.1 > 1.02 * r)?.min(head)];
    if stations[head].0 - shank.last()?.0 > 0.5 * r + 2.0 * length / ALONG as f64 {
        return None;
    }
    let threaded = shank.iter().any(|(_, s)| s.outer.1 - s.outer.0 > 0.02 * r);
    // Solid through, and round, or cut no deeper than a thread.
    if shank.iter().any(|(_, s)| s.inner.1 > 0.0) || shank.iter().skip(ALONG / 8).any(|(_, s)| s.outer.0 < 0.75 * r) {
        return None;
    }
    let (mut lo, mut hi) = (shank.last()?.0, stations[head].0);
    for _ in 0..16 {
        let mid = 0.5 * (lo + hi);
        if about.section(mid).is_some_and(|s| s.outer.0 > 1.15 * r) { hi = mid } else { lo = mid }
    }
    let planar = about.section(hi + 0.04 * r)?.outer.0 > 1.3 * r;
    let (d, tall) = (2.0 * r, about.to - hi);
    let widest = stations[head..].iter().map(|s| s.1.outer.1).fold(0.0, f64::max);
    let hex = about.hex(hi + 0.5 * tall).filter(|_| planar);
    // The shortest there are are half as long as they are thick.
    let least = if named || hex.is_some() { 0.45 * d } else { d };
    if !(length - tall >= least && (0.2 * d..=1.4 * d).contains(&tall) && widest >= 1.35 * r) {
        return None;
    }
    // A round hole there is a centre, or a plunger's bore: a socket has corners.
    let socket = about.section(about.to - 0.1 * tall).is_some_and(|s| s.inner.0 > 0.0 && s.inner.0 < 0.95 * s.inner.1);
    if !(named || hex.is_some() || socket || threaded) {
        return None;
    }
    let mut sizes: Vec<&Size> = SIZES.iter().filter(|s| (s.d / d - 1.0).abs() < 0.03).collect();
    sizes.sort_by(|a, b| (a.d / d - 1.0).abs().total_cmp(&(b.d / d - 1.0).abs()));
    // A drawn thread says its pitch, which tells an M5 drawn a little under size from a #10; else its size's coarse one.
    let threads = shank.iter().filter(|(_, s)| s.outer.1 - s.outer.0 > 0.02 * r).map(|s| s.0).collect::<Vec<_>>();
    let turns = |p: f64| {
        let at = r - 0.15 * p;
        let ring = |z: f64| (0..ROUND).map(|k| (std::f64::consts::TAU * k as f64 / ROUND as f64).sin_cos()).map(|(s, c)| about.solid([at * c, at * s, z])).collect::<Vec<_>>();
        // The same again a turn on: a helix alone reads as one of nearly any pitch.
        let again = |z: f64| ring(z).iter().zip(ring(z + p)).filter(|(a, b)| *a != b).count() <= 2;
        threads.get(threads.len() / 2).is_some_and(|&z| helix_at_with(|q| about.solid(q), at, p, z) && again(z))
    };
    // No thread is cut from a rod thicker than its size.
    let cut = || sizes.iter().filter(|s| s.d > 0.998 * d).flat_map(|s| [(s.d, s.coarse), (s.d, s.fine)]).find(|&(_, p)| turns(p));
    let size = cut().or_else(|| sizes.first().map(|s| (s.d, s.coarse)))?;
    // A screw's origin is on its seat, or on top of a countersunk head.
    let origin = if planar { hi } else { about.to };
    Some(Read {
        frame: about.frame.compose(&RigidTransform::from_translation([0.0, 0.0, origin])),
        spec: spec(FastenerKind::Screw, Some(size), origin - about.from, widest, planar),
        drive: hex.map(|mm| FastenerDrive::ExternalHex { mm, base: None }),
    })
}

/// A hexagon with a round hole through it, on its lower face.
fn nut(about: &About<'_>) -> Option<Read> {
    let tall = about.to - about.from;
    let across = about.hex(about.at(0.5))?;
    let within: Vec<Section> = [0.2, 0.35, 0.5, 0.65, 0.8].iter().map(|&f| about.section(about.at(f))).collect::<Option<_>>()?;
    let bore = 2.0 * within.iter().map(|s| s.inner.1).fold(0.0, f64::max);
    let least = 2.0 * within.iter().map(|s| s.inner.0).fold(f64::INFINITY, f64::min);
    // Drawn as wide as its screw or a little more, or as its tap drill, or with its thread: which of them, its flats say.
    let off = |s: &Size| s.nuts.iter().map(|nut| (across / nut - 1.0).abs()).fold(f64::INFINITY, f64::min);
    let fits = |s: &&Size| bore <= 1.06 * s.d && bore >= s.d - 1.15 * s.coarse && least >= s.d - 1.3 * s.coarse && off(s) < 0.12 && (0.25..3.6).contains(&(tall / s.d));
    let mut fit: Vec<&Size> = SIZES.iter().filter(fits).collect();
    fit.sort_by(|a, b| off(a).total_cmp(&off(b)));
    let best = *fit.first()?;
    // Flats that are no size's, round a bore that may be any of two: it is a nut, and of what thread is not known.
    let size = (off(best) < 0.03 || fit.len() == 1).then_some((best.d, best.coarse));
    Some(Read {
        frame: about.frame.compose(&RigidTransform::from_translation([0.0, 0.0, about.from])),
        spec: spec(FastenerKind::Nut, size, tall, 0.5 * across, true),
        drive: Some(FastenerDrive::ExternalHex { mm: across, base: None }),
    })
}

/// A flat round ring.
fn washer(shape: &LocalShape, ctx: &Ctx) -> Option<Read> {
    frames(&shape.local_aabb).find_map(|(frame, half, out)| {
        let about = About { shape, ctx, frame, from: -half, to: half, out }.centred();
        if about.solid([0.0; 3]) {
            return None;
        }
        let s = about.section(0.0)?;
        let round = |(a, b): (f64, f64)| b - a < 0.02 * b;
        let edge = |way: f64| {
            let r = 0.5 * (s.inner.1 + s.outer.0);
            let (mut lo, mut hi) = (0.0, 1.01 * half + 1e-6);
            for _ in 0..24 {
                let mid = 0.5 * (lo + hi);
                if about.solid([r, 0.0, way * mid]) { lo = mid } else { hi = mid }
            }
            lo
        };
        let (down, up) = (edge(-1.0), edge(1.0));
        let thick = down + up;
        (s.inner.0 > 0.0 && round(s.inner) && round(s.outer) && s.outer.0 > 1.3 * s.inner.1 && thick < 0.35 * s.outer.0).then(|| {
            let frame = about.frame.compose(&RigidTransform::from_translation([0.0, 0.0, -down]));
            Read { frame, spec: spec(FastenerKind::Washer, None, thick, s.outer.1, true), drive: None }
        })
    })
}

/// One body read apart: its fasteners, and what is left of it.
#[derive(Default)]
struct Body {
    fasteners: Vec<(Piece, Read)>,
    rest: Vec<Piece>,
}

impl Body {
    /// Nuts and washers count where the body is called hardware, or holds both bolts and nuts.
    fn counted(mut self, named: bool) -> Self {
        let has = |kind: FastenerKind| self.fasteners.iter().any(|f| f.1.spec.kind == kind);
        if !(named || has(FastenerKind::Screw) && has(FastenerKind::Nut)) {
            let (screws, others): (Vec<_>, Vec<_>) = self.fasteners.into_iter().partition(|f| f.1.spec.kind == FastenerKind::Screw);
            self.fasteners = screws;
            self.rest.extend(others.into_iter().map(|f| f.0));
        }
        self
    }
}

impl PlacedPart {
    /// Drawn in the design, and read as a nut from its shape alone.
    pub(crate) fn is_drawn_nut(&self) -> bool {
        self.drawn_from.is_some() && self.fastener.as_ref().is_some_and(|f| f.kind == FastenerKind::Nut)
    }
}

impl AssemblyScene {
    /// This scene with each fastener drawn in the design a part of its own, named for its body and its place in it.
    /// Contacts and drives a design states of such a body stay with the first of its pieces.
    pub fn with_drawn_fasteners(mut self) -> Self {
        self.identify_fasteners();
        self
    }

    pub(super) fn identify_fasteners(&mut self) {
        let Some(fields) = &self.fields else { return };
        let mut graph = fields.graph.lock().unwrap_or_else(|e| e.into_inner());
        let g = &mut *graph;
        let named = |p: &PlacedPart| {
            let file = |n: &str| names_fastener(n) && !GENERIC.iter().any(|w| n.to_ascii_lowercase().contains(w));
            p.declared_fastener || names_fastener(p.name.rsplit('/').next().unwrap_or_default()) || p.catalog_name.as_deref().is_some_and(file)
        };
        let drawn = |p: &PlacedPart| {
            let known = p.fastener.is_some() || p.is_catalog || p.heat_set.is_some() || p.bearing.is_some() || p.receiver_kind.is_some();
            !known && p.role != PartRole::Reference && !p.flexible_cable && p.link_of.is_none() && !self.shapes[p.shape_id].depends_on_t
        };
        // A shape that changes as the model runs is not read, whatever it is called.
        let mut unread: Vec<usize> = self
            .parts
            .iter()
            .filter(|p| p.fastener.is_none() && !p.is_catalog && p.role != PartRole::Reference && self.shapes[p.shape_id].depends_on_t && named(p))
            .map(|p| p.id)
            .collect();
        // Whether each part is to be read, and is called a fastener.
        let parts: Vec<Option<bool>> = self.parts.iter().map(|p| drawn(p).then(|| named(p))).collect();
        let mut asked: FxHashMap<usize, bool> = FxHashMap::default();
        for (p, named) in self.parts.iter().zip(&parts) {
            if let Some(named) = named {
                *asked.entry(p.shape_id).or_default() |= named;
            }
        }
        let mut open: Vec<(usize, bool, Option<Vec<NodeId>>)> =
            asked.into_iter().map(|(sid, named)| (sid, named, operands(g, fields.shapes[sid], if named { OPERANDS } else { UNCALLED }))).collect();
        open.sort_unstable_by_key(|o| o.0);
        // A body to a core: most are one piece, or a few, and nearly all of them are no fastener.
        let pieces: Vec<Vec<Piece>> = {
            let g = &*g;
            open.par_iter().map(|(sid, named, parts)| parts.as_ref().map_or_else(Vec::new, |parts| pieces(g, &self.ctx, &self.shapes[*sid], parts, *named))).collect()
        };
        let sets: Vec<Set> = pieces
            .into_iter()
            .enumerate()
            .flat_map(|(n, pieces)| touching(pieces).into_iter().map(move |of| (n, of)))
            .map(|(n, of)| Set { body: n, whole: merged(g, &of), of })
            .collect();
        let mut alone = vec![0; open.len()];
        sets.iter().for_each(|s| alone[s.body] += s.of.len());
        let found: Vec<(Option<Read>, Vec<bool>)> = {
            let g = &*g;
            // Of a body that is one piece, and nothing calls a fastener, only a bolt is one.
            sets.par_iter()
                .map(|s| {
                    let named = open[s.body].1;
                    let found = is(g, &self.ctx, &s.whole, named, named || alone[s.body] > 1);
                    let ends = if found.is_none() { ends(g, &self.ctx, &s.of, named) } else { Vec::new() };
                    (found, ends)
                })
                .collect()
        };
        let mut bodies: Vec<Body> = open.iter().map(|_| Body::default()).collect();
        for (set, found) in sets.into_iter().zip(found) {
            let n = set.body;
            sort(&mut bodies[n], g, &self.ctx, set, found, open[n].1);
        }
        let read: Vec<(usize, Body)> = open.iter().zip(bodies).map(|((sid, named, _), body)| (*sid, body.counted(*named))).collect();
        // What each new shape is, by the part it takes the place of: its fasteners, and the rest of it where there is any.
        let mut nodes: Vec<(NodeId, Aabb)> = Vec::new();
        let mut placed_as = |g: &mut Graph, p: &Piece, frame: &RigidTransform| {
            let back = frame.inverse();
            let (r, t) = (back.r.map(|row| row.map(|x| g.constant(x))), back.t.map(|x| g.constant(x)));
            nodes.push((placed(g, p.node, r, t), back.apply_aabb(&p.aabb)));
        };
        let mut split: Vec<(usize, Vec<Read>, bool)> = Vec::new();
        for (sid, body) in read.into_iter().filter(|(_, body)| !body.fasteners.is_empty()) {
            body.fasteners.iter().for_each(|(p, read)| placed_as(g, p, &read.frame));
            if !body.rest.is_empty() {
                let rest = merged(g, &body.rest);
                placed_as(g, &rest, &RigidTransform::IDENTITY);
            }
            split.push((sid, body.fasteners.into_iter().map(|f| f.1).collect(), !body.rest.is_empty()));
        }
        type Made = (Arc<Tape>, Aabb, bool);
        let made: Vec<Made> = {
            let g = &*g;
            let made = |(node, within): (NodeId, Aabb)| {
                let tape = Arc::new(Tape::new(g, node));
                let aabb = bounds_quick(&tape, &self.ctx, within.lo, within.hi).map_or(within, |(lo, hi, _)| Aabb::new(lo, hi));
                (tape, aabb, true)
            };
            nodes.into_par_iter().map(made).collect()
        };
        let mut made = made.into_iter();
        let bodies: FxHashMap<usize, (Vec<(Made, Read)>, Option<Made>)> = split
            .into_iter()
            .map(|(sid, read, rest)| {
                let fasteners = read.into_iter().map(|read| (made.next().expect("one was made of each"), read)).collect();
                (sid, (fasteners, rest.then(|| made.next().expect("and one of the rest"))))
            })
            .collect();
        drop(graph);

        // Each part's pieces after its first, by the part. A body of bolts alone that nothing calls one is only taken for them.
        let mut added: Vec<(usize, PlacedPart)> = Vec::new();
        let mut guessed: Vec<PlacedPart> = Vec::new();
        let mut ids: FxHashMap<(usize, usize), usize> = FxHashMap::default();
        for k in 0..self.parts.len() {
            let Some(named) = parts[k] else { continue };
            let part = self.parts[k].clone();
            let Some((fasteners, rest)) = bodies.get(&part.shape_id) else {
                if named {
                    unread.push(k);
                }
                continue;
            };
            if named && rest.is_some() {
                unread.push(k);
            }
            if !named && fasteners.iter().all(|f| f.1.spec.kind == FastenerKind::Screw) {
                guessed.push(part.clone());
            }
            // What each piece is, where it is known, and the frame it is drawn in.
            let pieces: Vec<(&Made, Option<&Read>)> = rest.iter().map(|m| (m, None)).chain(fasteners.iter().map(|(m, r)| (m, Some(r)))).collect();
            let alone = pieces.len() == 1;
            for (n, ((tape, aabb, proven), read)) in pieces.into_iter().enumerate() {
                let shape_id = *ids.entry((part.shape_id, n)).or_insert_with(|| {
                    self.shapes.push(LocalShape::new(self.shapes.len(), part.name.clone(), tape.clone(), *aabb, *proven, false));
                    self.shapes.len() - 1
                });
                let mut p = PlacedPart { shape_id, ..part.clone() };
                if let Some(read) = read {
                    if !alone {
                        p.name = format!("{}[{}]", part.name, n + usize::from(rest.is_none()));
                    }
                    p.pose = part.pose.compose(&read.frame);
                    p.time_xf = part.time_xf.clone().map(|xf| xf.then(&read.frame));
                    p.sheet = None;
                    let own = read.frame.inverse();
                    p.taps.iter_mut().for_each(|t| (t.mouth, t.out) = (own.apply_point(t.mouth), own.apply_vec(t.out)));
                    (p.fastener, p.drive) = (Some(read.spec.clone()), read.drive);
                    p.receiver_kind = (read.spec.kind == FastenerKind::Nut).then_some(ThreadedReceiverKind::Nut);
                    p.drawn_from = Some(part.name.clone());
                }
                p.world_aabb = p.pose.apply_aabb(aabb);
                if n == 0 {
                    self.parts[k] = p;
                } else {
                    added.push((k, p));
                }
            }
        }
        let own = self.parts.len();
        let place = |scene: &mut Self, added: Vec<(usize, PlacedPart)>| {
            scene.parts.truncate(own);
            let from: Vec<usize> = (0..own).chain(added.iter().map(|a| a.0)).collect();
            scene.parts.extend(added.into_iter().map(|a| a.1));
            scene.parts.iter_mut().enumerate().for_each(|(id, p)| p.id = id);
            scene.joints = Default::default();
            from
        };
        let from = place(self, added.clone());
        let asked: Vec<usize> = (0..from.len()).filter(|&k| self.parts[k].drawn_from.is_some() && guessed.iter().any(|p| p.id == from[k])).collect();
        let reach: Vec<Aabb> = asked.iter().map(|&k| self.parts[k].world_aabb.expand(2.5)).collect();
        self.prebuild_octrees(self.parts.iter().filter(|p| reach.iter().any(|r| r.intersect(&p.world_aabb).is_some())).map(|p| p.shape_id));
        // One in a nut is a bolt too, though whether the nut is threaded is not said.
        let nutted = |t: &Thread| t.bite == Bite::Unread && self.parts[t.part].is_drawn_nut();
        let held: Vec<usize> = asked.into_par_iter().filter(|&k| self.screw(k).is_some_and(|s| s.holds() == Some(true) || s.thread.is_some_and(nutted))).map(|k| from[k]).collect();
        guessed.retain(|part| !held.contains(&part.id));
        if !guessed.is_empty() {
            added.retain(|(k, _)| guessed.iter().all(|p| p.id != *k));
            self.shaped_as_bolts = guessed.iter().map(|p| p.id).collect();
            for part in guessed {
                let k = part.id;
                self.parts[k] = part;
            }
            place(self, added);
        }
        for p in &self.parts {
            self.name_to_index.insert(p.name.clone(), p.id);
        }
        self.unread_fasteners = unread;
    }

    /// Parts called fasteners that are drawn, whole or in part, as none that can be read.
    pub fn unread(&self) -> impl Iterator<Item = &str> {
        self.unread_fasteners.iter().map(|&k| self.parts[k].name.as_str())
    }

    /// Parts shaped as bolts that nothing calls one, and no thread holds.
    pub fn shaped_as_bolts(&self) -> impl Iterator<Item = &str> {
        self.shaped_as_bolts.iter().map(|&k| self.parts[k].name.as_str())
    }

    /// The parts one name asks for: a drawn body's every fastener, or the part it names.
    pub fn find_parts(&self, name: &str) -> Result<Vec<usize>, String> {
        let of = |ends: &dyn Fn(&str) -> bool| -> Vec<usize> { self.parts.iter().filter(|p| p.drawn_from.as_deref().is_some_and(ends)).map(|p| p.id).collect() };
        let exact = of(&|from| from == name);
        let suffix = format!("/{name}");
        match (exact.is_empty(), self.find_part(name)) {
            (false, _) => Ok(exact),
            (true, Err(e)) => Some(of(&|from| from.ends_with(&suffix))).filter(|found| !found.is_empty()).ok_or(e),
            (true, Ok(k)) => Ok(vec![k]),
        }
    }
}

/// Pieces of one body whose boxes meet, and all of them as one.
struct Set {
    body: usize,
    whole: Piece,
    of: Vec<Piece>,
}

/// `parts`, the operands of `whole`, each with its box; none where it is not looked through.
fn pieces(g: &Graph, ctx: &Ctx, whole: &LocalShape, parts: &[NodeId], named: bool) -> Vec<Piece> {
    if !whole.bounds_proven {
        return Vec::new();
    }
    // A gear or an extrusion is a union of much more than a bolt is: where nothing calls it a fastener it is not looked through.
    let plain = |ops: &[usize]| named || ops.iter().sum::<usize>() <= PLAIN_OPS && ops.iter().all(|n| *n <= EACH_OPS);
    if let [node] = parts {
        return if plain(&[whole.tape.len()]) { vec![Piece { node: *node, aabb: whole.local_aabb }] } else { Vec::new() };
    }
    let tapes: Vec<Arc<Tape>> = parts.par_iter().map(|&node| Arc::new(Tape::new(g, node))).collect();
    if !plain(&tapes.iter().map(|t| t.len()).collect::<Vec<_>>()) {
        return Vec::new();
    }
    // No operand of a union reaches out of it, and one cut away to nothing has no box.
    let within = &whole.local_aabb;
    let bound = |(&node, tape): (&NodeId, &Arc<Tape>)| bounds_quick(tape, ctx, within.lo, within.hi).map(|(lo, hi, _)| Piece { node, aabb: Aabb::new(lo, hi) });
    parts.par_iter().zip(&tapes).filter_map(bound).collect()
}

/// What `p` is, if it is shaped as a bolt, or, where `any`, as a nut or a washer.
fn is(g: &Graph, ctx: &Ctx, p: &Piece, named: bool, any: bool) -> Option<Read> {
    frames(&p.aabb).next()?;
    let shape = LocalShape::new(0, String::new(), Arc::new(Tape::new(g, p.node)), p.aabb, true, false);
    read(&shape, ctx, named, any).or_else(|| any.then(|| washer(&shape, ctx))?)
}

/// Which of the operands of a piece that is no fastener are nuts or washers: one drawn in one body with its bolt touches it, so
/// each is read alone. None where there are too many to be that.
fn ends(g: &Graph, ctx: &Ctx, of: &[Piece], named: bool) -> Vec<bool> {
    if of.len() < 2 || !named && of.len() > TOUCHING {
        return Vec::new();
    }
    of.par_iter().map(|p| is(g, ctx, p, named, true).is_some_and(|r| r.spec.kind != FastenerKind::Screw)).collect()
}

/// Puts `set`, read as `found`, in its body: as the fastener it is, or as those that are drawn in it, touching, and the rest.
fn sort(body: &mut Body, g: &mut Graph, ctx: &Ctx, set: Set, (found, ends): (Option<Read>, Vec<bool>), named: bool) {
    let Set { whole, of, .. } = set;
    if let Some(read) = found {
        return body.fasteners.push((whole, read));
    }
    if !ends.contains(&true) {
        return body.rest.push(whole);
    }
    let (alone, others): (Vec<_>, Vec<_>) = of.into_iter().zip(ends).partition(|p| p.1);
    let mut pieces: Vec<Vec<Piece>> = touching(others.into_iter().map(|p| p.0).collect());
    pieces.extend(alone.into_iter().map(|p| vec![p.0]));
    let made: Vec<Piece> = pieces.iter().map(|of| merged(g, of)).collect();
    let read: Vec<_> = {
        let g = &*g;
        made.par_iter().map(|p| is(g, ctx, p, named, true)).collect()
    };
    for (p, read) in made.into_iter().zip(read) {
        match read {
            Some(read) => body.fasteners.push((p, read)),
            None => body.rest.push(p),
        }
    }
}

/// Pieces made one.
fn merged(g: &mut Graph, of: &[Piece]) -> Piece {
    of.iter().copied().reduce(|a, b| Piece { node: g.min(a.node, b.node), aabb: a.aabb.union(&b.aabb) }).expect("a piece has parts")
}

/// Pieces dealt into sets whose boxes meet.
fn touching(parts: Vec<Piece>) -> Vec<Vec<Piece>> {
    let mut found: Vec<(Aabb, Vec<Piece>)> = Vec::new();
    for piece in parts {
        let mut set = (piece.aabb, vec![piece]);
        // Joining can bring a grown box to one it stood clear of.
        while let Some(k) = found.iter().position(|p| p.0.expand(TOUCH_MM).intersect(&set.0).is_some()) {
            let (aabb, mut near) = found.remove(k);
            near.append(&mut set.1);
            set = (aabb.union(&set.0), near);
        }
        found.push(set);
    }
    found.into_iter().map(|f| f.1).collect()
}

#[test]
fn a_fastener_is_told_by_the_last_word_that_says_what_it_is() {
    for name in [
        "hardware",
        "hw",
        "fixings-2",
        "bolts-all",
        "m8-bolt",
        "bolt-m8",
        "nut-2",
        "lid-screw-3",
        "washers_top",
        "screws",
        "bolt1",
        "fasteners",
        "corner-bolts",
        "m8x30",
        "m5x12-left",
        "lid-thumbscrews",
    ] {
        assert!(names_fastener(name), "{name}");
    }
    for name in [
        "nut-guard",
        "bolt-plate",
        "screwdriver",
        "donut",
        "washer-tray",
        "studio",
        "lid",
        "lead-screw",
        "ball_screws",
        "jack-screw-2",
        "lead-nut",
        "plate-m8x30-holes",
        "max2",
        "leadscrew",
        "deadbolt",
        "usb-thunderbolt4",
        "T8leadscrew",
    ] {
        assert!(!names_fastener(name), "{name}");
    }
}
