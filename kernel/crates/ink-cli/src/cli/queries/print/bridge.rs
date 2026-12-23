//! Which overhangs are bridges: ceilings a printer strings from wall to wall.
//!
//! A face's angle cannot tell a 3 mm slot's roof from a ledge: both face straight down. What holds the
//! roof up is what its strands land on. So a ceiling is crossed by parallel lines a bead apart, each cut
//! exactly where the ceiling starts and stops, and read as it prints: on the planes the part is sliced at,
//! half a layer over the bed and every layer up from there (`ink::mesh::printability`'s, which finds the
//! islands). On each, material comes in from both walls as far as the ceiling is under the plane. One layer
//! closes what is left, and must land at both ends on the layer below; until then no layer may reach far
//! past the last. A roof that slopes or crowns through a plane hangs a layer out over air, however sound the
//! walls it starts from and however little it rises.

use super::Welded;
use crate::{HashMap, V3};
use ink::mesh::printability::PrintCheckOpts;

/// A ceiling is flat this far past vertical, deg, as `ink verify dfm` reads one.
const FLAT_DEG: f64 = 80.0;
/// How much of a ceiling must be level, and of each strand's run from wall to wall closed by one layer. The
/// rest is a slot's rounded corners. Where the curve is more, the roof is an arch, an overhang still (a round hole's).
const FLAT_SHARE: f64 = 0.75;
/// How far one layer of a rounded corner may reach past the layer under it, in beads: every bead over air
/// then lies against one at least half on that layer.
const CORNER_STEP: f64 = 1.5;
/// Layers in a rounded corner, strands' pieces in all, and lines across: past these a ceiling is left an
/// overhang. A bead or a layer of a nanometre is taken as asked, and would otherwise fill memory.
const MAX_CORNER: i64 = 64;
const MAX_CUTS: usize = 1 << 20;
const MAX_LINES: f64 = 65_536.0;
/// mm: facets that share an edge meet to rounding. A slit is far wider.
const JOINED: f64 = 1e-6;
/// mm: a ceiling this near a plane is on it, and material there, as a slicer reads a surface (`f <= 0`).
/// Far over a mesh's rounding, and a part this much shallower or deeper is the same print.
const ON_PLANE: f64 = 1e-5;
/// Strands whose landings are read at once.
const BATCH: usize = 1 << 12;
/// Directions tried from the ceiling's own edges, longest first, past one every 5 degrees.
const EDGE_WAYS: usize = 16;

/// A line across the ceiling, from where it starts to where it stops: how far along, and its point there.
type Strand = Vec<(f64, V3)>;

/// The longest strand, mm, of the direction that crosses the ceiling `facets` with the shortest one:
/// every strand held at both ends and at most `max_bridge` long. None where no direction does, a ledge, an
/// arch or too wide a ceiling. `lean` is each facet's outward normal as the surface it stands for, `res` the
/// mesh's: it holds nothing finer, so lines go no closer than a quarter of it. `z_min` is the bed.
pub(super) fn span(local: &ink::octree::Local, w: &Welded, facets: &[usize], lean: &[V3], res: f64, z_min: f64, o: &PrintCheckOpts) -> Option<f64> {
    if !(o.max_bridge > 0.0) {
        return None;
    }
    let level = -FLAT_DEG.to_radians().sin();
    let faces: Vec<[V3; 3]> = facets.iter().map(|&i| w.corners(i)).collect();
    // Seen from below, as the strands cross it. Most round roofs stop here, before any line is cut.
    let (flat, all) = faces.iter().zip(facets).fold((0.0, 0.0), |(flat, all), (t, &i)| {
        let a = seen(t);
        (flat + if lean[i][2] <= level { a } else { 0.0 }, all + a)
    });
    if !(flat >= FLAT_SHARE * all && all > 0.0) {
        return None;
    }
    let layers = Layers { z_min, h: o.layer_h, on: ON_PLANE.min(0.01 * o.layer_h) };
    directions(w, facets).into_iter().filter_map(|u| along(local, &faces, u, o.nozzle_w.max(0.25 * res), &layers, o)).min_by(f64::total_cmp)
}

/// The area of `t` in plan.
fn seen(t: &[V3; 3]) -> f64 {
    0.5 * ((t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[1][1] - t[0][1]) * (t[2][0] - t[0][0])).abs()
}

/// Square to the ceiling's longest edges, where a slot is narrowest, and every 5 degrees.
fn directions(w: &Welded, facets: &[usize]) -> Vec<[f64; 2]> {
    let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
    for &i in facets {
        let [a, b, c] = w.tris[i];
        for (a, b) in [(a, b), (b, c), (c, a)] {
            *edges.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    // Edges by the way they run, to a tenth of a degree: a wall is many mesh edges in line.
    let mut ways: HashMap<i64, (f64, [f64; 2], f64)> = HashMap::new();
    for (&(a, b), _) in edges.iter().filter(|(_, n)| **n == 1) {
        let (p, q) = (w.pts[a as usize], w.pts[b as usize]);
        let l = (q[0] - p[0]).hypot(q[1] - p[1]);
        if !(l > JOINED) {
            continue;
        }
        let across = [-(q[1] - p[1]) / l, (q[0] - p[0]) / l];
        let deg = across[1].atan2(across[0]).to_degrees().rem_euclid(180.0);
        let way = ways.entry((10.0 * deg).round() as i64 % 1800).or_insert((0.0, across, 0.0));
        way.0 += l;
        if l > way.2 {
            (way.1, way.2) = (across, l);
        }
    }
    let mut ways: Vec<(i64, (f64, [f64; 2], f64))> = ways.into_iter().collect();
    ways.sort_by(|(i, a), (j, b)| b.0.total_cmp(&a.0).then(i.cmp(j)));
    let grid = (0..36).map(|k| {
        let (s, c) = (5.0 * k as f64).to_radians().sin_cos();
        [c, s]
    });
    ways.into_iter().take(EDGE_WAYS).map(|(_, w)| w.1).chain(grid).collect()
}

/// The planes a part is sliced at: `printability::layers`' own.
struct Layers {
    z_min: f64,
    h: f64,
    on: f64,
}

impl Layers {
    fn z(&self, k: i64) -> f64 {
        self.z_min + (k as f64 + 0.5) * self.h
    }
    /// The first layer with material over a ceiling at `z`.
    fn over(&self, z: f64) -> i64 {
        let mut k = ((z - self.on - self.z_min) / self.h - 0.5).ceil() as i64;
        // The division rounds. The planes decide.
        while z > self.z(k) + self.on {
            k += 1;
        }
        while z <= self.z(k - 1) + self.on {
            k -= 1;
        }
        k
    }
}

/// Where the layer that closes a strand lands, at one end: the ceiling's own end, and as far as the layer
/// below has come from there, on that layer's plane.
struct Landing {
    wall: V3,
    held: V3,
    plane: f64,
    /// How far behind `held` that layer may start: a wall at the limit has leaned back by this much.
    behind: f64,
}

/// The longest strand along `u` where the ceiling prints as a bridge that way, else None. Strands that
/// miss may cover less than the smallest overhang reported, one bead square.
fn along(local: &ink::octree::Local, faces: &[[V3; 3]], u: [f64; 2], step: f64, layers: &Layers, o: &PrintCheckOpts) -> Option<f64> {
    let (strands, pitch) = strands(faces, u, step)?;
    let least = o.nozzle_w * o.nozzle_w;
    let (mut loose, mut longest): (f64, f64) = (0.0, 0.0);
    // Under a wall at the limit, half what it has dropped by there, at most half a layer.
    let drop = |out: f64| (0.5 * out / o.max_angle_deg.to_radians().tan()).min(0.5 * o.layer_h);
    let shares = [0.25, 0.75].map(|share| share * o.nozzle_w);
    for some in strands.chunks(BATCH) {
        let (mut spans, mut points) = (Vec::new(), Vec::new());
        for s in some {
            let span = s[s.len() - 1].0 - s[0].0;
            if span > o.max_bridge + JOINED {
                return None;
            }
            let Some(ends) = closed(s, layers, o) else {
                loose += span * pitch;
                if loose >= least {
                    return None;
                }
                continue;
            };
            spans.push(span);
            // Past each by a quarter and three quarters of a bead.
            for (e, way) in ends.iter().zip([-1.0, 1.0]) {
                let past = |p: V3, out: f64, z: f64| [p[0] + way * out * u[0], p[1] + way * out * u[1], z];
                points.extend(shares.map(|out| past(e.wall, out, e.wall[2] - drop(out))));
                points.extend((0..BEHIND).flat_map(|i| shares.map(|out| past(e.held, e.behind * i as f64 / (BEHIND - 1) as f64 + out, e.plane))));
            }
        }
        let solid = local.grads(&points);
        let inside = |g: &[[f64; 4]]| g.iter().all(|g| g[0] < 0.0);
        let lands = |g: &[[f64; 4]]| inside(&g[..2]) && g[2..].chunks_exact(2).any(inside);
        for (&span, at) in spans.iter().zip(solid.chunks_exact(4 * (1 + BEHIND))) {
            if at.chunks_exact(2 * (1 + BEHIND)).all(lands) {
                longest = longest.max(span);
            } else {
                loose += span * pitch;
            }
        }
        if loose >= least {
            return None;
        }
    }
    (longest > 0.0).then_some(longest)
}

/// How many places behind a wall's foot the layer below is looked for.
const BEHIND: usize = 5;

/// Both landings of the layer that closes `s`. None unless every layer before it comes from the walls, none
/// reaching too far past the one under it, and what they leave is nearly all of `s`.
fn closed(s: &Strand, layers: &Layers, o: &PrintCheckOpts) -> Option<[Landing; 2]> {
    let over: Vec<i64> = s.iter().map(|p| layers.over(p.1[2])).collect();
    let last = *over.iter().max()?;
    // Down and up again is material a layer starts in mid-air.
    let top = over.iter().position(|&k| k == last)?;
    if !over[..=top].is_sorted() || !over[top..].iter().rev().is_sorted() {
        return None;
    }
    let from = corner(s.iter().copied().zip(over.iter().copied()), last, layers, o)?;
    let to = corner(s.iter().copied().zip(over.iter().copied()).rev(), last, layers, o)?;
    (to.0 - from.0 >= FLAT_SHARE * (s[s.len() - 1].0 - s[0].0)).then_some([from.1, to.1])
}

/// How far material has come from the wall `s` starts at, on the plane under layer `last`, and its landing.
fn corner(mut s: impl Iterator<Item = ((f64, V3), i64)>, last: i64, layers: &Layers, o: &PrintCheckOpts) -> Option<(f64, Landing)> {
    let (wall, first) = s.next()?;
    if last - first > MAX_CORNER {
        return None;
    }
    // The layer under the ceiling's end stops at the wall, which leans back from there by the limit at most.
    let lean = o.max_angle_deg.to_radians().tan();
    let mut behind = (wall.1[2] - layers.z(first - 1)).max(0.0) * lean;
    let (mut at, mut next) = (wall, Some((wall, first)));
    let mut held = wall;
    for k in first..last {
        while let Some((p, _)) = next.filter(|n| n.1 <= k) {
            at = p;
            next = s.next();
        }
        let (to, _) = next?;
        let f = ((layers.z(k) - at.1[2]) / (to.1[2] - at.1[2])).clamp(0.0, 1.0);
        let reach = (at.0 + f * (to.0 - at.0), std::array::from_fn(|d| at.1[d] + f * (to.1[d] - at.1[d])));
        if !((reach.0 - held.0).abs() + behind <= CORNER_STEP * o.nozzle_w) {
            return None;
        }
        (held, behind) = (reach, 0.0);
    }
    Some((held.0, Landing { wall: wall.1, held: held.1, plane: layers.z(last - 1), behind }))
}

/// The ceiling cut along `u` by lines at most `step` apart, and how far apart they are. None past the
/// most lines or pieces of them kept.
fn strands(faces: &[[V3; 3]], u: [f64; 2], step: f64) -> Option<(Vec<Strand>, f64)> {
    let side = |p: V3| u[0] * p[1] - u[1] * p[0];
    let ahead = |p: V3| u[0] * p[0] + u[1] * p[1];
    let (lo, hi) = faces.iter().flatten().map(|&p| side(p)).fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), s| (a.min(s), b.max(s)));
    let lines = ((hi - lo) / step).ceil().max(1.0);
    if !(hi > lo && lines <= MAX_LINES) {
        return None;
    }
    let pitch = (hi - lo) / lines;
    let mut rows: Vec<Vec<[(f64, V3); 2]>> = vec![vec![]; lines as usize];
    let mut cuts = 0;
    for t in faces {
        let s = t.map(side);
        let (a, b) = (s[0].min(s[1]).min(s[2]), s[0].max(s[1]).max(s[2]));
        let first = ((a - lo) / pitch - 0.5).floor().max(0.0) as usize;
        for (k, row) in rows.iter_mut().enumerate().skip(first) {
            let at = lo + (k as f64 + 0.5) * pitch;
            if at > b {
                break;
            }
            let mut cut = (0..3).filter_map(|i| {
                let j = (i + 1) % 3;
                ((s[i] <= at) != (s[j] <= at)).then(|| {
                    let f = (at - s[i]) / (s[j] - s[i]);
                    let p = std::array::from_fn(|d| t[i][d] + f * (t[j][d] - t[i][d]));
                    (ahead(p), p)
                })
            });
            if let (Some(p), Some(q)) = (cut.next(), cut.next()) {
                cuts += 1;
                if cuts > MAX_CUTS {
                    return None;
                }
                row.push(if p.0 <= q.0 { [p, q] } else { [q, p] });
            }
        }
    }
    let mut out: Vec<Strand> = Vec::new();
    for mut row in rows {
        row.sort_by(|a, b| a[0].0.total_cmp(&b[0].0));
        let from = out.len();
        for [p, q] in row {
            match out[from..].last_mut() {
                Some(s) if p.0 <= s[s.len() - 1].0 + JOINED => s.extend([p, q]),
                _ => out.push(vec![p, q]),
            }
        }
        // Two faces of one ceiling over the same line, one above the other: no one strand to follow.
        if out[from..].iter().any(|s| s.windows(2).any(|w| w[1].0 < w[0].0 - JOINED)) {
            return None;
        }
    }
    Some((out, pitch))
}
