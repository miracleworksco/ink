//! Two parts of which one only turns about an axis that stays where it is in the other, a shaft in its bearing or a pulley in
//! its belt, or that both turn about one: proven clear at every turn at once, over cells of the distance from that axis and
//! of the place along it.
//!
//! In a cell that one of the parts is in at no angle they never meet, however they are turned. Nothing is swept by the turn
//! there, so a gap of microns all round takes no more than a gap that wide.

use super::looks::Piece;
use super::posed::{Clear, Part, Posed};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_interval_grad, span_mid};
use ink_core::graph::BinOp;
use ink_core::interval::{self, I, add_o, add_up, dot_o, hull, mag, mul_o, mul_up, norm, sub_o};
use ink_core::tape::{BOTH, Tape};
use ink_kernel::stop::reached;
use std::sync::Arc;

/// Steps of their formulas the cells may read.
const STEPS: usize = 1 << 26;
/// An arc is halved no more once it is this share of how high and wide a cell is.
const THIN: f64 = 1e-3;
/// Arcs a turn is read in to begin with.
const ARCS: usize = 8;

type M = [[I; 3]; 3];

/// Where a point of one frame is in another: `r x + t`, to `off`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Map {
    pub r: M,
    pub t: [I; 3],
    pub off: f64,
}

impl Map {
    pub const SAME: Map = {
        let (one, o) = (I { lo: 1.0, hi: 1.0 }, I { lo: 0.0, hi: 0.0 });
        Map { r: [[one, o, o], [o, one, o], [o, o, one]], t: [o; 3], off: 0.0 }
    };

    fn of(&self, x: [I; 3]) -> [I; 3] {
        std::array::from_fn(|i| add_o(add_o(dot_o(&self.r[i], &x), self.t[i]), I::new(-self.off, self.off)))
    }

    /// The other way, for a nearly true turn and points of the first frame no farther than `far` from its origin.
    fn undone(&self, far: f64) -> Map {
        let r: M = std::array::from_fn(|i| std::array::from_fn(|k| self.r[k][i]));
        // r^T (r x + t + e - t) is x, and what r^T r is off from one of it, and e turned.
        let cols = r;
        let skew = |i: usize, k: usize| mag(sub_o(dot_o(&cols[i], &cols[k]), I::point(if i == k { 1.0 } else { 0.0 })));
        let skew = (0..9).fold(0.0, |s, n| add_up(s, skew(n / 3, n % 3)));
        let t = std::array::from_fn(|i| -dot_o(&r[i], &self.t));
        Map { r, t, off: add_up(mul_up(skew, far), mul_up(add_up(1.0, skew), self.off)) }
    }

    /// This, of where `first` puts a point.
    fn after(&self, first: &Map) -> Map {
        let r: M = std::array::from_fn(|i| std::array::from_fn(|k| dot_o(&self.r[i], &std::array::from_fn(|j| first.r[j][k]))));
        // (No row of a nearly true turn is longer than two.)
        Map { r, t: std::array::from_fn(|i| add_o(dot_o(&self.r[i], &first.t), self.t[i])), off: add_up(self.off, mul_up(4.0, first.off)) }
    }
}

/// Two parts and the axis one of them turns about in the other: see the top of this file.
pub(super) struct Axis {
    /// Where a point `r x + t` of each part's own frame stands about the axis, that its z, and how far from there it may be.
    pub at: [([V3; 3], V3); 2],
    off: [f64; 2],
    /// How far from the axis, and where along it, they may meet.
    reach: (f64, (f64, f64)),
}

impl Axis {
    /// `parts` as the `drums` stand to each other over `met`, where a drum's part is put in it by `to`. None where neither
    /// turns so, or the axis does not stay.
    pub(super) fn of(drums: &Posed, parts: [&Part; 2], to: &[Option<Map>; 2], ctx: &Ctx, met: &[Piece], tol: f64) -> Option<Axis> {
        if to.iter().all(Option::is_none) {
            return None;
        }
        let rest = drums.rests(ctx, met, tol)?;
        let of_first = Map { r: rest.r.map(|row| row.map(I::point)), t: rest.t.map(I::point), off: rest.off };
        let drum = [0, 1].map(|n| &drums.parts[n].own);
        let back = |n: usize, m: &Map| m.undone(far(&parts[n].own));
        let maps = match to {
            [Some(a), None] => [back(0, a), of_first],
            [None, Some(b)] => [of_first.undone(far(drum[0])), back(1, b)],
            [None, None] => return None,
            [Some(a), Some(b)] => {
                // One axis: how far apart, and how much askew, is as much more that either may be off.
                let up = rest.r[2];
                let askew = norm([up[0], up[1], 0.0]);
                let apart = add_up(norm([rest.t[0], rest.t[1], 0.0]), mul_up(2.0 * askew, add_up(far(drum[0]), far(drum[1]))));
                if !(apart < super::posed::STILL * tol) {
                    return None;
                }
                let (one, o, s) = (I::point(1.0), I::point(0.0), I::point(up[2].signum()));
                let turned = Map { r: [[one, o, o], [o, one, o], [o, o, s]], t: [o, o, -mul_o(s, I::point(rest.t[2]))], off: add_up(apart, mul_up(2.0, rest.off)) };
                [back(0, a).after(&turned), back(1, b)]
            }
        };
        // What of the axis each part is by, those it may both.
        let mut reach = (f64::INFINITY, (f64::NEG_INFINITY, f64::INFINITY));
        for n in 0..2 {
            let own = &parts[n].own;
            let seen = maps[n].undone(add_up(mul_up(2.0, far(own)), 2.0 * norm(maps[n].t.map(mag))));
            let corners = ink_core::v3::box_corners(own.0, own.1).map(|c| seen.of(c.map(I::point)));
            let along = corners.iter().map(|c| c[2]).reduce(hull)?;
            let r = corners.iter().map(|c| norm([mag(c[0]), mag(c[1]), 0.0])).fold(0.0, f64::max);
            reach = (reach.0.min(r), (reach.1.0.max(along.lo), reach.1.1.min(along.hi)));
        }
        let all = add_up(norm([reach.0, 0.0, 0.0]), reach.1.0.abs().max(reach.1.1.abs()));
        // Each map as one of numbers, and what that is off by, seen from the axis.
        let half = |x: &I| 0.5 * (x.hi - x.lo).next_up();
        let off = maps.map(|m| {
            let by = m.r.iter().flatten().map(half).fold(0.0, add_up);
            mul_up(2.0, add_up(add_up(mul_up(by, all), m.t.iter().map(half).fold(0.0, add_up)), m.off))
        });
        (all.is_finite() && off.iter().all(|&o| o < 0.5 * tol)).then(|| Axis { at: maps.map(|m| (m.r.map(|row| row.map(|x| x.mid())), m.t.map(|x| x.mid()))), off, reach })
    }

    /// Whether the two never meet, each a formula of the distance from the axis, the angle about it and the place along it
    /// ([`ink_core::symmetry::polar`]). A part `within` reads t, and is asked over all of `motion`.
    pub(super) fn clear(&self, parts: &[Arc<Tape>; 2], ctx: &Ctx, tol: f64, within: bool, motion: (f64, f64)) -> Clear {
        let ctx = Ctx { t: span_mid(motion), t_span: within.then_some(motion), ..ctx.clone() };
        let turn = std::f64::consts::TAU.next_up();
        let at = |k: usize| if k == ARCS { turn } else { turn * k as f64 / ARCS as f64 };
        let all = |n: usize| (0..ARCS).map(|k| Turn { a: (at(k), at(k + 1)), of: parts[n].clone() }).collect();
        let (r, z) = self.reach;
        if !(z.0 <= z.1) {
            return Clear::Outright;
        }
        let mut todo = vec![Cell { r: (0.0, r), z, arcs: [Some(all(0)), Some(all(1))] }];
        let (mut steps, mut shown) = (0, Clear::Outright);
        while let Some(Cell { r, z, arcs }) = todo.pop() {
            let few = |a: &Option<Vec<Turn>>| a.as_ref().map_or(0, |a| a.iter().map(|t| t.of.len()).sum::<usize>());
            let order = if few(&arcs[1]) < few(&arcs[0]) { [1, 0] } else { [0, 1] };
            let mut arcs = arcs;
            let mut left = [None, None];
            let mut held = false;
            for n in order {
                let Some(arcs) = arcs[n].take() else { continue };
                match self.cut(n, &ctx, (r, z), arcs, tol, &mut steps, &mut shown) {
                    None => return Clear::No,
                    Some(Left::Fills) => {}
                    Some(Left::In(arcs, ..)) if arcs.is_empty() => {
                        held = true;
                        break;
                    }
                    Some(Left::In(arcs, deep, by)) => left[n] = Some((arcs, deep, by)),
                }
            }
            if held {
                continue;
            }
            // The part nearest to being out of it says how the cell is halved. Where both are at its middle, they are in each
            // other as they turn.
            let nearest = left.iter().flatten().map(|l: &(Vec<Turn>, f64, [f64; 2])| (l.1, l.2)).max_by(|p, q| p.0.total_cmp(&q.0));
            let Some((_, by)) = nearest.filter(|n| n.0 >= -tol) else {
                return Clear::No;
            };
            let half = |s: (f64, f64)| 0.5 * (s.1 - s.0);
            let by_r = if by[0].is_finite() && by[1].is_finite() && by[0].max(by[1]) > 0.0 { by[0] >= by[1] } else { half(r) >= half(z) };
            let s = if by_r { r } else { z };
            let m = span_mid(s);
            if !(s.0 < m && m < s.1) {
                return Clear::No;
            }
            let arcs = left.map(|l| l.map(|l| l.0));
            for (s, arcs) in [((s.0, m), arcs.clone()), ((m, s.1), arcs)] {
                todo.push(if by_r { Cell { r: s, z, arcs } } else { Cell { r, z: s, arcs } });
            }
        }
        shown
    }

    /// Whether all of a cell `q` is, moved one way no farther than the accuracy, out of a part: up its slope `g`, or straight
    /// out from the axis, in to it or along it.
    fn beside(&self, of: &Tape, ctx: &Ctx, (q, at): ([I; 3], [I; 3]), g: [I; 3], tol: f64, r: f64) -> bool {
        if r <= 4.0 * tol {
            return false;
        }
        let up: V3 = [g[0].mid(), g[1].mid() / r, g[2].mid()];
        let ways = [up, [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]];
        ways.into_iter().any(|up| {
            let far = norm(up);
            if !(far > 0.0 && far.is_finite()) {
                return false;
            }
            let by = up.map(|x| I::point(0.999 * tol * (x / far)));
            // Out from the axis, round it and along it, as each point stands: the way round takes it a little farther out too.
            let moved = |q: [I; 3]| -> [I; 3] {
                let r = add_o(q[0], by[0]);
                let u = interval::bin(BinOp::Div, by[1], r).0;
                let u2 = mag(mul_o(u, u));
                [mul_o(r, I::new(1.0, add_up(1.0, u2))), add_o(q[1], mul_o(u, I::new(1.0 - u2, 1.0))), add_o(q[2], by[2])]
            };
            let to = moved(q);
            if eval_interval(of, ctx, to, None).none_inside() {
                return true;
            }
            let middle = moved(at).map(|x| I::point(x.mid()));
            let g = eval_interval_grad(of, ctx, to).d;
            let all = (0..3).fold(0.0, |s, k| add_up(s, mul_up(mag(g[k]), mag(sub_o(to[k], middle[k])))));
            eval_interval(of, ctx, middle, None).lo >= all
        })
    }

    /// A part's arcs in a cell, those it is seen to be out of left out, and halved as far as they blur it most. None where the
    /// steps are spent.
    #[allow(clippy::too_many_arguments)]
    fn cut(&self, n: usize, ctx: &Ctx, (r, z): ((f64, f64), (f64, f64)), mut todo: Vec<Turn>, tol: f64, steps: &mut usize, shown: &mut Clear) -> Option<Left> {
        let off = self.off[n];
        let wide = |s: (f64, f64), by: f64| I::new(-add_up(-s.0, by), add_up(s.1, by));
        // Nearer the axis than a few times what it may be off, any angle.
        let turned = |a: (f64, f64)| {
            if off == 0.0 {
                wide(a, 0.0)
            } else if r.0 > 4.0 * off {
                wide(a, mul_up(2.0, (off / r.0).next_up()))
            } else {
                wide(a, 3.2)
            }
        };
        let (rs, zs) = (wide(r, off), wide(z, off));
        let mid = |s: (f64, f64)| I::point(span_mid(s));
        // (As far as any cell this one is halved into is, too: those begin with what is left of the formula here.)
        let near_axis = r.0 <= 4.0 * tol;
        let about = if near_axis { 0.5 } else { mul_up(2.0, (tol / r.0).next_up()) };
        // Halved no finer at once than one cell in many needs: the other part, or its halves, may settle it first.
        let most = (2 * todo.len()).max(8 * ARCS);
        let mut kept = Vec::new();
        let (mut deep, mut by_deep) = (f64::INFINITY, [0.0; 2]);
        while let Some(Turn { a, of }) = todo.pop() {
            *steps += 3 * of.len() + 64;
            if *steps > STEPS || reached() {
                return None;
            }
            let q = [rs, turned(a), zs];
            // Cut to what it reads there and as far around as it is moved by (`beside`).
            let mut ch = vec![BOTH; of.len()];
            let near = [wide((rs.lo, rs.hi), tol), wide((q[1].lo, q[1].hi), about), wide((zs.lo, zs.hi), tol)];
            let mut v = eval_interval(&of, ctx, near, Some(&mut ch));
            if v.none_inside() {
                continue;
            }
            if v.hi < -tol {
                return Some(Left::Fills);
            }
            let of = of.narrowed(&ch);
            if near_axis || v.hi - v.lo < 100.0 * tol {
                v = eval_interval(&of, ctx, q, None);
                if v.none_inside() {
                    continue;
                }
            }
            // How much each of the three blurs it, from its middle.
            let blur = |of: &Tape, q: [I; 3], at: [I; 3]| -> ([I; 3], [f64; 3], f64) {
                let g = eval_interval_grad(of, ctx, q).d;
                let by: [f64; 3] = std::array::from_fn(|k| mul_up(mag(g[k]), mag(sub_o(q[k], at[k]))));
                (g, by, add_up(add_up(by[0], by[1]), by[2]))
            };
            let at = [mid(r), mid(a), mid(z)];
            let (g, mut by, all) = blur(&of, q, at);
            let m = eval_interval(&of, ctx, at, None);
            if m.lo >= all {
                continue;
            }
            // Or every point of it has one beside it, no farther than the accuracy, that the part does not hold.
            if all.min(v.hi - v.lo) < 4.0 * tol && v.lo < tol {
                *steps += 6 * of.len();
                if self.beside(&of, ctx, (q, at), g, tol, r.0) {
                    *shown = Clear::ToAccuracy;
                    continue;
                }
            }
            let half = |s: (f64, f64)| 0.5 * (s.1 - s.0);
            let size = [half(r), r.1 * half(a), half(z)];
            if !v.is_finite() {
                by = size;
            } else if !(all < 2.0 * (v.hi - v.lo)) {
                // It is told by what it is and not by how it goes: at a point its slope has no bounds, and a belt's teeth, that
                // are everywhere at some moment, are steep and blur nothing. What each blurs is seen by leaving that out.
                *steps += 3 * of.len();
                by = std::array::from_fn(|k| {
                    let mut q = q;
                    q[k] = at[k];
                    let w = eval_interval(&of, ctx, q, None);
                    ((v.hi - v.lo) - (w.hi - w.lo)).max(0.0)
                });
            }
            let turns = by[1] > by[0].max(by[2]) && size[1] > THIN * size[0].max(size[2]) && kept.len() + todo.len() < most;
            let m_ = span_mid(a);
            if turns && a.0 < m_ && m_ < a.1 {
                todo.extend([Turn { a: (a.0, m_), of: of.clone() }, Turn { a: (m_, a.1), of }]);
                continue;
            }
            if m.hi < deep {
                (deep, by_deep) = (m.hi, [by[0], by[2]]);
            }
            kept.push(Turn { a, of });
        }
        Some(Left::In(kept, deep, by_deep))
    }
}

fn far(own: &(V3, V3)) -> f64 {
    norm(std::array::from_fn(|k| own.0[k].abs().max(own.1[k].abs())))
}

#[derive(Clone)]
struct Turn {
    a: (f64, f64),
    of: Arc<Tape>,
}

struct Cell {
    r: (f64, f64),
    z: (f64, f64),
    /// The arcs each part may still be in: None where it is seen to fill one.
    arcs: [Option<Vec<Turn>>; 2],
}

/// What is left of a part in a cell.
enum Left {
    Fills,
    /// Its arcs, and of the one it is seen deepest in, how deep, and how much the cell's width and height blur that.
    In(Vec<Turn>, f64, [f64; 2]),
}
