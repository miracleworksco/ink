//! Whether the straight way between two points of the material lies in it, and whether two boxes' material can meet.

use super::Box3;
use crate::eval::{Ctx, eval_grads, eval_interval, eval_interval_grad, eval_points};
use crate::tape::Tape;
use ink_core::{V3, interval, v3};
use ink_kernel::mesh::find;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Way {
    /// In the material throughout, or through a seam where two faces of it meet flush.
    Clear,
    /// Through air, here first found.
    Air(V3),
    /// More pieces than a way is read in, none of them shown in air.
    Unshown,
}

/// A point in the material and the field there.
pub(super) type Point = (V3, f64);

/// The most pieces one way is halved into: only one that skims a face takes more.
pub(super) const MOST: usize = 256;
/// Enough pieces to show most ways, but one through a seam, where two pieces meet flush.
pub(super) const FEW: usize = 12;
/// The least piece, of the whole way: a way still not shown in the material there touches its face at a point.
const LEAST: f64 = 1.0 / (1u64 << 26) as f64;
/// The longest piece bounded, of the whole way, where depths come near to showing it: a point tells more for less.
const BOUNDED: f64 = 0.25;
/// Of the field's depth at the deeper end, what rounding may put a seam above 0 by.
const ROUNDING: f64 = 1e-9;

/// The most the field changes by a millimetre in `b`.
pub(super) fn steepness(t: &Tape, ctx: &Ctx, b: Box3, about: &[V3]) -> f64 {
    let steep = interval::lipschitz(&eval_interval_grad(t, ctx, b));
    if steep.is_finite() && steep > 0.0 {
        return steep;
    }
    // Unbounded somewhere in the box (a root at 0): twice the steepest read.
    let read = eval_grads(t, ctx, about).iter().map(|g| v3::norm([g[1], g[2], g[3]])).filter(|s| s.is_finite()).fold(0.0, f64::max);
    if read > 0.0 { 2.0 * read } else { f64::MAX }
}

/// Whether the depths of two points alone show the way between them in the material.
pub(super) fn deep_enough((p, a): Point, (q, c): Point, steep: f64) -> bool {
    let deep = |f: f64| (-f).min(f64::MAX) / steep;
    deep(a) + deep(c) >= v3::norm(v3::sub(q, p))
}

/// What lies along the straight way of each of `lines`, where the field changes by at most `steep` a millimetre. A way
/// through a seam joins what it parts only where the seam is of faces: along an edge two pieces share, or at a corner,
/// a way that happens on it reads 0 there too, and any beside it is in air.
pub(super) fn ways(t: &Tape, ctx: &Ctx, lines: &[(Point, Point)], steep: f64, most: usize) -> Vec<Way> {
    let above: Vec<f64> = lines.iter().map(|((_, a), (_, c))| ROUNDING * a.abs().max(c.abs()).min(f64::MAX)).collect();
    let mut seams = Vec::new();
    let mut way = followed(t, ctx, lines, steep, most, &above, &mut seams);
    for (line, at) in seams {
        if way[line] == Way::Clear
            && let Some(air) = only_an_edge(t, ctx, &lines[line], at, steep, above[line])
        {
            way[line] = Way::Air(air);
        }
    }
    way
}

/// Air beside the way of `line` where it passes the seam `at` (of its length) by an edge or a corner alone: of the
/// ways round `at` a hair to one side and to the other, square to it, neither is clear.
fn only_an_edge(t: &Tape, ctx: &Ctx, line: &(Point, Point), at: f64, steep: f64, above: f64) -> Option<V3> {
    /// How far off the way, of its length, and how far along it either side of the seam.
    const OFF: f64 = 1e-3;
    const ALONG: f64 = 4e-3;
    let ((from, _), (to, _)) = *line;
    let d = v3::sub(to, from);
    let point = |u: f64| v3::add(from, v3::scale(d, u.clamp(0.0, 1.0)));
    let (a, c) = (point(at - ALONG), point(at + ALONG));
    let least = (0..3).min_by(|&i, &j| d[i].abs().total_cmp(&d[j].abs())).unwrap_or(0);
    let e1 = v3::direction(v3::cross(d, std::array::from_fn(|k| f64::from(u8::from(k == least)))))?;
    let e2 = v3::cross(v3::direction(d)?, e1);
    let off = OFF * v3::norm(d);
    [e1, e2].into_iter().find_map(|e| {
        let mut air = None;
        for side in [off, -off] {
            let by = v3::scale(e, side);
            let round = [a, v3::add(a, by), v3::add(c, by), c];
            let mut f = Vec::new();
            eval_points(t, ctx, &round, &mut f);
            if let Some(k) = f.iter().position(|v| !(*v <= above)) {
                air = Some(round[k]);
                continue;
            }
            let lines: Vec<(Point, Point)> = (0..3).map(|k| ((round[k], f[k].min(0.0)), (round[k + 1], f[k + 1].min(0.0)))).collect();
            match followed(t, ctx, &lines, steep, MOST, &[above; 3], &mut Vec::new()).into_iter().find(|w| *w != Way::Clear) {
                None => return None,
                Some(Way::Air(p)) => air = Some(p),
                Some(_) => air = air.or(Some(round[1])),
            }
        }
        air
    })
}

/// `ways`, a way through any seam being clear, with where each such seam lies: the material reaches as far about a
/// point as its depth over `steep`, so a way two depths span is in it, and one neither they nor the field's bounds show
/// in it is halved, into `most` pieces at most. A point reads as material up to `above` its line's.
fn followed(t: &Tape, ctx: &Ctx, lines: &[(Point, Point)], steep: f64, most: usize, above: &[f64], seams: &mut Vec<(usize, f64)>) -> Vec<Way> {
    struct Piece {
        line: usize,
        ends: [(f64, f64); 2],
    }
    let long: Vec<f64> = lines.iter().map(|((p, _), (q, _))| v3::norm(v3::sub(*q, *p))).collect();
    let deep = |f: f64| (-f).min(f64::MAX) / steep;
    let (mut way, mut made) = (vec![Way::Clear; lines.len()], vec![0usize; lines.len()]);
    let mut open: Vec<Piece> = lines.iter().enumerate().map(|(line, ((_, a), (_, c)))| Piece { line, ends: [(0.0, *a), (1.0, *c)] }).collect();
    let (mut pts, mut f) = (Vec::new(), Vec::new());
    loop {
        open.retain(|p| {
            let [(u, a), (v, c)] = p.ends;
            let (reach, need) = (deep(a) + deep(c), (v - u) * long[p.line]);
            if way[p.line] != Way::Clear || reach >= need {
                return false;
            }
            if v - u <= LEAST {
                // (one lies in two pieces where it falls on their end)
                if seams.last().is_none_or(|s| s.0 != p.line || (s.1 - u).abs() > 4.0 * LEAST) {
                    seams.push((p.line, 0.5 * (u + v)));
                }
                return false;
            }
            // A piece the depths do not show, by the field's bounds over it: they tell a union's sides apart, one of
            // which may be far steeper than the other.
            if v - u > BOUNDED && reach > 0.5 * need {
                return true;
            }
            let ((from, _), (to, _)) = lines[p.line];
            let at = |t: f64| v3::add(from, v3::scale(v3::sub(to, from), t));
            let (x, y) = (at(u), at(v));
            !(eval_interval(t, ctx, std::array::from_fn(|k| interval::I::new(x[k].min(y[k]), x[k].max(y[k]))), None).hi < 0.0)
        });
        if open.is_empty() {
            return way;
        }
        pts.clear();
        pts.extend(open.iter().map(|p| {
            let ((from, _), (to, _)) = lines[p.line];
            v3::add(from, v3::scale(v3::sub(to, from), 0.5 * (p.ends[0].0 + p.ends[1].0)))
        }));
        eval_points(t, ctx, &pts, &mut f);
        let mut halves = Vec::with_capacity(2 * open.len());
        for ((p, &m), &at) in open.iter().zip(&f).zip(&pts) {
            made[p.line] += 1;
            // (not a number is no material)
            if !(m <= above[p.line]) {
                way[p.line] = Way::Air(at);
            } else if made[p.line] > most {
                way[p.line] = Way::Unshown;
            }
            let at = (0.5 * (p.ends[0].0 + p.ends[1].0), m.min(0.0));
            halves.extend([Piece { line: p.line, ends: [p.ends[0], at] }, Piece { line: p.line, ends: [at, p.ends[1]] }]);
        }
        open = halves;
    }
}

/// What lies along the straight way between two points; Unshown where they are not both in the material.
pub(super) fn way(t: &Tape, ctx: &Ctx, a: V3, c: V3) -> Way {
    let mut f = Vec::new();
    eval_points(t, ctx, &[a, c], &mut f);
    if f.iter().any(|v| !(*v < 0.0)) {
        return Way::Unshown;
    }
    let b = std::array::from_fn(|k| interval::I::new(a[k].min(c[k]), a[k].max(c[k])));
    ways(t, ctx, &[((a, f[0]), (c, f[1]))], steepness(t, ctx, b, &[a, c]), MOST)[0]
}

pub(super) fn clear(t: &Tape, ctx: &Ctx, a: V3, c: V3) -> bool {
    way(t, ctx, a, c) == Way::Clear
}

/// Points of the material on a grid in a box, and which of them clear ways join.
pub(super) struct Reach {
    side: V3,
    points: Vec<(Point, u32)>,
    steep: f64,
}

impl Reach {
    pub(super) fn of(t: &Tape, ctx: &Ctx, b: Box3) -> Reach {
        const N: usize = 16;
        let side: V3 = std::array::from_fn(|k| (b[k].hi - b[k].lo) / N as f64);
        let place = |i: usize| [i % N, i / N % N, i / (N * N)];
        let pts: Vec<V3> = (0..N * N * N).map(|i| std::array::from_fn(|k| b[k].lo + side[k] * (place(i)[k] as f64 + 0.5))).collect();
        let mut f = Vec::new();
        eval_points(t, ctx, &pts, &mut f);
        let steep = steepness(t, ctx, b, &pts.iter().step_by(37).copied().collect::<Vec<V3>>());
        let edges: Vec<(usize, usize)> = (0..N * N * N)
            .filter(|&i| f[i] < 0.0)
            .flat_map(|i| (0..3).filter(move |&k| place(i)[k] + 1 < N).map(move |k| (i, i + [1, N, N * N][k])))
            .filter(|e| f[e.1] < 0.0)
            .collect();
        let lines: Vec<(Point, Point)> = edges.iter().map(|&(i, j)| ((pts[i], f[i]), (pts[j], f[j]))).collect();
        let mut parent: Vec<u32> = (0..pts.len() as u32).collect();
        for (&(i, j), _) in edges.iter().zip(ways(t, ctx, &lines, steep, MOST)).filter(|x| x.1 == Way::Clear) {
            let (i, j) = (find(&mut parent, i as u32), find(&mut parent, j as u32));
            parent[i.max(j) as usize] = i.min(j);
        }
        let points = (0..pts.len()).filter(|&i| f[i] < 0.0).map(|i| ((pts[i], f[i]), find(&mut parent, i as u32))).collect();
        Reach { side, points, steep }
    }

    /// Whether clear ways join `a` to `c`, both in the material, by way of the points.
    pub(super) fn joins(&self, t: &Tape, ctx: &Ctx, a: V3, c: V3) -> bool {
        let mut f = Vec::new();
        eval_points(t, ctx, &[a, c], &mut f);
        // The pieces of the points a clear way leads to.
        let of = |p: Point| -> Vec<u32> {
            let near: Vec<&(Point, u32)> = self.points.iter().filter(|q| (0..3).all(|k| (p.0[k] - q.0.0[k]).abs() <= 1.5 * self.side[k])).collect();
            let lines: Vec<(Point, Point)> = near.iter().map(|q| (q.0, p)).collect();
            near.iter().zip(ways(t, ctx, &lines, self.steep, MOST)).filter(|x| x.1 == Way::Clear).map(|x| x.0.1).collect()
        };
        let (from, to) = (of((a, f[0])), of((c, f[1])));
        from.iter().any(|x| to.contains(x))
    }
}

/// Whether bounds show that the material in box `x` and the material in box `y`, which touch, do not meet where the
/// boxes do: a layer of one of them just off there holds none.
pub(super) fn held_apart(t: &Tape, ctx: &Ctx, x: &Box3, y: &Box3) -> bool {
    let side = (0..3).map(|a| (x[a].hi - x[a].lo).min(y[a].hi - y[a].lo)).fold(f64::INFINITY, f64::min);
    let (near, far) = (1e-6 * side, 1e-3 * side);
    let off = |b: &Box3, other: &Box3| -> bool {
        let layer: Box3 = std::array::from_fn(|a| {
            let (lo, hi) = (b[a].lo.max(other[a].lo), b[a].hi.min(other[a].hi));
            if hi - lo > far {
                interval::I::new(lo, hi)
            } else if b[a].mid() > other[a].mid() {
                interval::I::new(b[a].lo + near, b[a].lo + far)
            } else {
                interval::I::new(b[a].hi - far, b[a].hi - near)
            }
        });
        eval_interval(t, ctx, layer, None).lo >= 0.0
    };
    off(x, y) || off(y, x)
}
