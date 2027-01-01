//! Openings cut in from an edge: a connector's notch in a wall's rim, a slot open at a plate's side.
//! A floor drawn between two walls says where one may be. Rays say whether it is: air between the
//! walls, material behind all three, nothing past the mouth, and an edge that runs on beside the mouth
//! for as far as the plate is thick, which the gap between teeth, fins or flanges lacks.

use super::rounds::less;
use crate::geom::*;
use crate::trace::Tracer;
use crate::view::View;
use rayon::prelude::*;

/// An opening a view looks square into, in the view's millimetres.
#[derive(Clone, Copy, Debug)]
pub struct Notch {
    /// The middle of its floor, where it is deepest, and of its mouth.
    pub floor: P,
    pub mouth: P,
    pub width: f64,
    /// The view's depths it runs between, and whether it is open at the nearer and the further.
    pub span: (f64, f64),
    pub near: bool,
    pub far: bool,
    /// Its mouth is square to its walls, and what closes it in depth is flat: it has one size.
    pub square: bool,
}

impl Notch {
    /// Unit, square to its walls.
    pub fn across(&self) -> P {
        perp(unit(sub(self.floor, self.mouth)))
    }

    pub fn depth(&self) -> f64 {
        dist(self.floor, self.mouth)
    }

    pub fn centre(&self) -> P {
        lerp(self.floor, self.mouth, 0.5)
    }

    /// The middles of its walls.
    pub fn walls(&self) -> [P; 2] {
        [-0.5, 0.5].map(|f| add(self.centre(), mul(self.across(), f * self.width)))
    }
}

/// Where a floor may be: `level` along `up`, drawn over `run` along `perp(up)`.
struct Floor {
    up: P,
    level: f64,
    run: (f64, f64),
}

/// A wall standing on a floor: where along the floor, how high its corner is, and a span of depth it
/// stands over, with whether its material ends at each end of that.
#[derive(Clone, Copy)]
struct Wall {
    x: f64,
    foot: f64,
    span: (f64, f64),
    ends: [bool; 2],
}

const PART: u16 = 0;

/// The openings of a lone part's view.
pub fn notches(view: &View, tracer: &Tracer, ext: f64) -> Vec<Notch> {
    let (by, tol, h) = (2e-5 * ext, 1e-4 * ext, view.h);
    let curves: Vec<&Prim> = view.curves.iter().filter(|c| c.part == PART).map(|c| &c.prim).collect();
    let ends: Vec<(P, P)> = curves.iter().filter_map(|c| c.ends()).flat_map(|(a, b)| [(a, b), (b, a)]).collect();
    let lines: Vec<(P, P)> = curves.iter().filter_map(|c| if let Prim::Line { a, b } = c { Some((*a, *b)) } else { None }).filter(|(a, b)| dist(*a, *b) > h).collect();
    let mut floors: Vec<Floor> = Vec::new();
    for &(a, b) in &lines {
        // One way for a line and its like, whatever the last digits of their ends say.
        let up = perp(unit(sub(b, a))).map(|x| if x.abs() < 1e-6 { 0.0 } else { x });
        let up = if up[0] < 0.0 || (up[0] == 0.0 && up[1] < 0.0) { mul(up, -1.0) } else { up };
        let (x, y, level) = (dot(a, perp(up)), dot(b, perp(up)), dot(a, up));
        let run = (x.min(y), x.max(y));
        // Drawn in pieces, where something nearer hides some of it.
        match floors.iter_mut().find(|f| dist(f.up, up) < 1e-6 && (f.level - level).abs() <= tol && f.run.0 <= run.1 + tol && run.0 <= f.run.1 + tol) {
            Some(f) => f.run = (f.run.0.min(run.0), f.run.1.max(run.1)),
            None => floors.push(Floor { up, level, run }),
        }
    }
    // One that deeper openings part is one floor, over the next of its pieces or over all.
    let parted = |a: &Floor| {
        let on = || floors.iter().filter(|b| dist(a.up, b.up) < 1e-6 && (a.level - b.level).abs() <= tol && b.run.0 > a.run.1 + tol).map(|b| b.run);
        let (next, last) = (on().min_by(|b, c| b.0.total_cmp(&c.0)), on().max_by(|b, c| b.1.total_cmp(&c.1)));
        [next, last.filter(|l| next.is_some_and(|n| l.1 > n.1 + tol))].into_iter().flatten().map(|b| Floor { up: a.up, level: a.level, run: (a.run.0, b.1) }).collect::<Vec<_>>()
    };
    let parted: Vec<Floor> = floors.iter().flat_map(parted).collect();
    floors.extend(parted);
    let turned: Vec<Floor> = floors.iter().map(|f| Floor { up: mul(f.up, -1.0), level: -f.level, run: (-f.run.1, -f.run.0) }).collect();
    floors.extend(turned);
    // A full round's floor is its deepest point.
    floors.extend(curves.iter().filter_map(|p| match p {
        Prim::Arc { c, r, a0, a1 } if (a1 - a0 - std::f64::consts::PI).abs() < 0.05 => {
            let up = polar([0.0; 2], -1.0, 0.5 * (a0 + a1)).map(|x| if x.abs() < 1e-3 { 0.0 } else { x });
            let x = dot(*c, perp(up));
            Some(Floor { up, level: dot(*c, up) - r, run: (x, x) })
        }
        _ => None,
    }));

    let find = |f: &Floor| -> Vec<(Notch, bool)> {
        let e = perp(f.up);
        let at = |x: f64, t: f64| add(mul(e, x), mul(f.up, t));
        let material = |x: f64, t: f64| tracer.cast(at(x, t)).material(PART);
        // Those with air on the way `e` goes, and those with it behind them.
        let mut walls: [Vec<Wall>; 2] = Default::default();
        for (a, b) in &lines {
            let (x, lo, hi) = (dot(*a, e), dot(*a, f.up).min(dot(*b, f.up)), dot(*a, f.up).max(dot(*b, f.up)));
            let foot = f.level + (f.run.0 - x).max(x - f.run.1).max(0.0);
            if (dot(*b, e) - x).abs() > 0.1 * tol || lo > foot + tol || hi <= foot + h {
                continue;
            }
            let sides = [-by, by].map(|d| material(x + d, foot + h));
            for (i, side) in walls.iter_mut().enumerate() {
                let solid = &sides[i];
                side.extend(less(solid, &sides[1 - i]).into_iter().filter(|s| s.1 - s.0 > 20.0 * by).map(|span| Wall {
                    x,
                    foot,
                    span,
                    ends: [solid.iter().any(|s| (s.0 - span.0).abs() <= tol), solid.iter().any(|s| (s.1 - span.1).abs() <= tol)],
                }));
            }
        }
        walls[1].sort_by(|a, b| a.x.total_cmp(&b.x));
        let over = |a: &Wall, b: &Wall| (a.span.0.max(b.span.0), a.span.1.min(b.span.1));
        let pairs = walls[0].iter().filter_map(|a| walls[1].iter().find(|b| b.x > a.x + 2.0 * h && over(a, b).1 - over(a, b).0 > 20.0 * by).map(|b| (a, b)));
        pairs
            .filter_map(|(a, b)| {
                let (span, foot, width, middle) = (over(a, b), a.foot.max(b.foot), b.x - a.x, 0.5 * (a.x + b.x));
                let (mid, thick) = (0.5 * (span.0 + span.1), span.1 - span.0);
                let solid = |x: f64, t: f64| material(x, t).into_iter().find(|s| s.0 < mid && mid < s.1);
                let clear = |t: f64| [0.3, 0.5, 0.7].iter().all(|f| solid(a.x + f * width, t).is_none());
                // Under it, there is material: at its middle, or both sides of a deeper opening there.
                let below = |part: f64| solid(a.x + part * width, f.level - by);
                let under = below(0.5).or_else(|| below(0.02).and(below(0.98)))?;
                if f.run.0 > middle + tol || f.run.1 < middle - tol || foot - f.level > 0.5 * width + tol || !clear(foot + h) {
                    return None;
                }
                let level = |x: f64, y: f64| (x - y).abs() <= tol;
                let near = [a, b].iter().all(|w| w.ends[0] && level(w.span.0, span.0));
                let far = [a, b].iter().all(|w| w.ends[1] && level(w.span.1, span.1));
                // Where each wall ends: of one through a rim all of it, for a lip leaves less of it on either
                // side of its middle. Past a chamfer or a round there, that is the corner it leads out to.
                let rim = near && far;
                let wall = |x: f64, t: f64| if rim { material(x, t).into_iter().find(|s| s.0 < span.1 - tol && s.1 > span.0 + tol) } else { solid(x, t) };
                let top = |x: f64, out: f64| {
                    let mut on: Vec<(f64, P)> = ends.iter().filter(|(p, _)| (dot(*p, e) - x).abs() <= tol).map(|(p, q)| (dot(*p, f.up), *q)).filter(|m| m.0 > foot + h).collect();
                    on.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let leads = |t: f64| {
                        let lead = on.iter().filter(|m| (m.0 - t).abs() <= tol).map(|m| (out * (dot(m.1, e) - x), dot(m.1, f.up) - t));
                        lead.into_iter().find(|(over, on)| *over > tol && *on > tol && over.max(*on) < 0.5 * width).unwrap_or((0.0, 0.0))
                    };
                    on.iter().find(|m| wall(x + out * by, m.0 + 4.0 * by).is_none()).map(|m| (m.0, leads(m.0))).map(|(t, (over, rise))| (x + out * over, t + rise))
                };
                let (left, right) = (top(a.x, -1.0)?, top(b.x, 1.0)?);
                let mouth = left.1.max(right.1);
                let brink = [[view.lo[0], view.lo[1]], [view.lo[0], view.hi[1]], [view.hi[0], view.lo[1]], view.hi].iter().map(|p| dot(*p, f.up)).fold(f64::NEG_INFINITY, f64::max);
                let past = (0..=((brink - mouth) / h) as usize).map(|i| mouth + 4.0 * by + i as f64 * h);
                // What closes it nearer and further, down three rays: none where a wall ends with it.
                let columns = [0.5, 0.3, 0.7].map(|f| material(a.x + f * width, foot + 0.25 * (mouth - foot)));
                let close = |far: bool| columns.each_ref().map(|m| if far { m.iter().map(|s| s.0).find(|t| *t > mid) } else { m.iter().rev().map(|s| s.1).find(|t| *t < mid) });
                // Where a wall runs on past the other and nothing closes it, it is a gap between two things.
                let reach = |open: bool, end: f64, close: [Option<f64>; 3]| {
                    if open { Some((end, true)) } else { close[0].map(|t| (t, close.iter().all(|x| x.is_some_and(|x| level(x, t))))) }
                };
                let ((from, flat), (to, flat_far)) = (reach(near, span.0, close(false))?, reach(far, span.1, close(true))?);
                // A groove turned in a shaft has walls that round away, where a rim's are as thick a little
                // higher or lower; and a stroke of engraved lettering opens each way onto a floor that runs
                // on to a wall as high as its own.
                let flat_walls = [(a.x - by, 0.2, left.1), (a.x - by, 0.6, left.1), (b.x + by, 0.2, right.1), (b.x + by, 0.6, right.1)].iter().all(|&(x, up, end)| {
                    let like = |m: (f64, f64), n: (f64, f64)| (!near || level(m.0, n.0)) && (!far || level(m.1, n.1));
                    let thick = |up: f64| wall(x, foot + up * (end - foot));
                    thick(up).is_some_and(|m| like(m, span) || rim && [0.05, -0.05].iter().any(|d| thick(up + d).is_some_and(|n| like(m, n))))
                });
                let enclosed = (!near || columns[0].iter().any(|s| s.1 < mid && s.1 > under.0 + tol)) && (!far || columns[0].iter().any(|s| s.0 > mid && s.0 < under.1 - tol));
                // Closed on both sides, it is a pocket of the view that looks in at its mouth. Walls flat
                // for less than half its depth are a tooth's or a groove's.
                if !(near || far) || !flat_walls || enclosed || thick < 0.5 * (to - from) || (to - from).min(mouth - f.level) <= 2.0 * h || !past.into_iter().all(clear) {
                    return None;
                }
                // How many quarters of the plate's thickness its edge runs straight on beside the mouth.
                let runs = |corner: (f64, f64), sign: f64, way: P| {
                    let faces = |n: usize| {
                        let d = sign * 0.25 * thick * n as f64;
                        let (x, t) = (corner.0 + d * way[0], corner.1 + d * way[1]);
                        wall(x + by * way[1], t - by * way[0]).filter(|_| wall(x - by * way[1], t + by * way[0]).is_none())
                    };
                    let first = faces(1);
                    let alike = |m: (f64, f64), o: (f64, f64)| (!near || (m.0 - o.0).abs() <= tol) && (!far || (m.1 - o.1).abs() <= tol);
                    (1..=4).take_while(|n| faces(*n).zip(first).is_some_and(|(m, o)| alike(m, o))).count()
                };
                let way = unit(sub([right.0, right.1], [left.0, left.1]));
                let (x, y) = (runs(left, -1.0, way), runs(right, 1.0, way));
                let square = flat && flat_far && (left.1 - right.1).abs() <= tol;
                Some((Notch { floor: at(middle, f.level), mouth: at(middle, mouth), width, span: (from, to), near, far, square }, x.min(y) >= 1 && x.max(y) == 4))
            })
            .collect()
    };
    let mut found: Vec<(Notch, bool)> = floors.par_iter().flat_map_iter(find).collect();
    // One in another's floor is as deep as both, from the edge.
    found.sort_by(|a, b| b.0.width.total_cmp(&a.0.width));
    for i in 1..found.len() {
        let n = found[i].0;
        let within = |o: &Notch| {
            let off = sub(n.mouth, o.floor);
            dist(n.across(), o.across()) < 1e-6
                && dot(off, unit(sub(o.mouth, o.floor))).abs() <= tol
                && dot(off, o.across()).abs() + 0.5 * n.width <= 0.5 * o.width + tol
                && o.span.0 < 0.5 * (n.span.0 + n.span.1)
                && o.span.1 > 0.5 * (n.span.0 + n.span.1)
        };
        if let Some((o, _)) = found[..i].iter().find(|(o, edge)| *edge && within(o)) {
            // Its edge is the other's floor, however little of that is left beside it.
            found[i] = (Notch { mouth: add(n.mouth, sub(o.mouth, o.floor)), ..n }, true);
        }
    }
    // A comb's inner slots, between teeth thinner than the plate, are as its outer ones are.
    let alike = |a: &Notch, b: &Notch| {
        let same = |x: f64, y: f64| (x - y).abs() <= tol;
        dist(a.across(), b.across()) < 1e-6 && same(a.width, b.width) && same(a.depth(), b.depth()) && same(a.span.0, b.span.0) && same(a.span.1, b.span.1)
    };
    let mut out: Vec<Notch> = Vec::new();
    for (n, _) in &found {
        if found.iter().any(|(o, edge)| *edge && alike(n, o)) && !out.iter().any(|o| alike(n, o) && dist(n.floor, o.floor) <= tol) {
            out.push(*n);
        }
    }
    out
}
