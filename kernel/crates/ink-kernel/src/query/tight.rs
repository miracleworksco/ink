//! A solid's box, each face from both sides: how far in the box is proved empty, and the
//! outermost point found solid. Where the two meet the face is the solid's own; where they do
//! not, the box still encloses the solid and `slack` says by how much it may be loose.

use super::bounds::focus;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grad, eval_interval, eval_interval_grad, eval_point};
use ink_core::interval::{I, add_dir};
use ink_core::sign::{axis, inside, levels};
use ink_core::tape::{BOTH, Tape};
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::Arc;

/// Cells one face's search may read before it stops where it is: the face then stays proved
/// and its slack says what is left.
const CELLS: usize = 1 << 16;

/// An enclosing box and what is known of each face.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Tight {
    pub lo: V3,
    pub hi: V3,
    /// For each axis, its low and high face: how far inside the face the outermost solid found
    /// lies (the box's whole width where none was). Within the tolerance asked the face is the
    /// solid's; beyond it the face is only a bound.
    pub slack: [[f64; 2]; 3],
}

impl Tight {
    pub fn size(&self) -> V3 {
        std::array::from_fn(|k| add_dir(self.hi[k], -self.lo[k], true))
    }

    /// How much smaller than `size` the solid may be along each axis.
    pub fn loose(&self) -> V3 {
        self.slack.map(|[a, b]| add_dir(a, b, true))
    }
}

/// Round a reported upper bound and its slack outward to the given decimal places.
/// The rounded size must enclose the original, and its lower limit must not move up.
pub fn round_bound(size: f64, slack: f64, places: u32) -> (f64, f64) {
    let scale = 10f64.powi(places as i32);
    let up = |v: f64| {
        let units = (v * scale).round();
        if units / scale < v { (units + 1.0) / scale } else { units / scale }
    };
    let upper = up(size);
    (upper, up(slack + (upper - size)))
}

struct Cell {
    /// The outer coordinate in the search direction, and the field's lower bound across it.
    pos: f64,
    least: f64,
    tape: Arc<Tape>,
    b: [I; 3],
    /// The outer half of a cell halved in depth, itself not proved empty.
    stalled: bool,
}

impl PartialEq for Cell {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Cell {}
impl PartialOrd for Cell {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Cell {
    /// The heap's greatest is the outermost cell, then the likeliest solid.
    fn cmp(&self, o: &Self) -> Ordering {
        o.pos.total_cmp(&self.pos).then(o.least.total_cmp(&self.least))
    }
}

/// The box `lo..hi` (one enclosing the solid) with the faces across `axes` moved in to the solid,
/// each to within `tol` where the search settles. A face moves only past cells interval
/// arithmetic proves empty, so the box always encloses the solid.
pub fn tight_box(tape: &Arc<Tape>, ctx: &Ctx, mut lo: V3, mut hi: V3, axes: &[usize], tol: f64) -> Tight {
    let mut slack = [[0.0; 2]; 3];
    if (0..3).any(|k| !(hi[k] > lo[k])) {
        return Tight { lo, hi, slack };
    }
    for &k in axes {
        for upper in [false, true] {
            let (proved, found) = face(tape, &focus(tape, ctx, lo, hi), ctx, lo, hi, k, upper, tol);
            let far = if upper { -lo[k] } else { hi[k] };
            slack[k][upper as usize] = add_dir(found.min(far), -proved, true).max(0.0);
            if upper { hi[k] = -proved } else { lo[k] = proved }
        }
    }
    Tight { lo, hi, slack }
}

/// At a cut coincident with an edge, the field can be zero with air on both sides.
/// Split at the field's own coordinates and replay the point evaluator over each box,
/// including the rounded operations that place a polygon corner on the cut.
fn air(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> bool {
    fn check(tape: &Tape, ctx: &Ctx, b: [I; 3], left: usize, scratch: &mut Vec<I>) -> bool {
        let v = ink_core::eval::eval_interval_rounded_while(tape, ctx, b, &[], scratch, || Ok::<(), ()>(())).unwrap();
        if v.is_none_or(I::none_inside) {
            return true;
        }
        if left == 0 {
            return false;
        }
        for &(i, c) in levels(tape) {
            if let Some(k) = axis(tape, i as usize)
                && b[k].lo < c
                && c < b[k].hi
            {
                let (mut l, mut h) = (b, b);
                l[k].hi = c;
                h[k].lo = c;
                return check(tape, ctx, l, left - 1, scratch) && check(tape, ctx, h, left - 1, scratch);
            }
        }
        false
    }
    check(tape, ctx, b, 3, &mut Vec::new())
}

/// The outer bound and first point found solid (infinite where none was), ordered
/// along the search direction. Only negate to reverse it. Subtracting a distant
/// origin to obtain depths can round distinct faces to the same coordinate.
///
/// Cells are read outermost first, so all short of the outermost one left is proved empty. A
/// cell whose outer face is proved empty is halved in depth (its outer half is likely empty
/// too, and the proof moves in). An outer half that is not, or a cell whose outer face is
/// not, is cut across instead, on the side the field can change most over: a slanted face
/// is chased toward the edge it meets the cell at, and a face of no thickness (two formulas
/// meeting at 0) is narrowed until one of them clears each side of it.
fn face(whole: &Tape, tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, k: usize, upper: bool, tol: f64) -> (f64, f64) {
    let orient = |x: f64| if upper { -x } else { x };
    let (near, far) = if upper { (-hi[k], -lo[k]) } else { (lo[k], hi[k]) };
    let outer = |b: &[I; 3]| if upper { b[k].hi } else { b[k].lo };
    let mut found = f64::INFINITY;
    let mut open = BinaryHeap::new();
    let mut choices = Vec::new();
    // A cell's reading: dropped where it is proved empty or lies wholly behind solid already
    // found, and read only as far in as that solid (what lies behind it settles nothing). The
    // cell itself keeps its depth, so cells are always halves of the box's own: a face at one
    // of those depths (a part drawn from a round number) is found exactly.
    let mut look = |open: &mut BinaryHeap<Cell>, found: &mut f64, t: &Arc<Tape>, b: [I; 3], stalled: bool| {
        let d = orient(outer(&b));
        if d >= *found {
            return;
        }
        let mut live = b;
        if found.is_finite() {
            live[k] = if upper { I::new(b[k].lo.max(orient(*found)), b[k].hi) } else { I::new(b[k].lo, b[k].hi.min(orient(*found))) };
        }
        choices.clear();
        choices.resize(t.len(), BOTH);
        let v = eval_interval(t, ctx, live, Some(&mut choices));
        if v.none_inside() {
            return;
        }
        if v.all_inside() {
            *found = found.min(d);
        } else if let Some(p) = solid_near(t, ctx, live.map(|x| x.mid())) {
            // The steps may leave the cell its tape is narrowed to: the whole field says.
            let at = orient(p[k]);
            if at >= near && at <= far && at < *found && inside(eval_point(whole, ctx, p)) {
                *found = at;
            }
        }
        open.push(Cell { pos: d, least: v.lo, tape: t.narrowed(&choices), b, stalled });
    };
    look(&mut open, &mut found, tape, std::array::from_fn(|a| I::new(lo[a], hi[a])), false);
    let fine = 1e-3 * tol;
    let mut read = 1;
    while let Some(c) = open.pop() {
        if c.pos >= found - tol {
            return (c.pos.min(found), found);
        }
        let w = c.b.map(|x| x.hi - x.lo);
        let mut skin = c.b;
        skin[k] = I::point(outer(&c.b));
        let clear = eval_interval(&c.tape, ctx, skin, None).none_inside() || air(&c.tape, ctx, skin);
        let a = if clear && !c.stalled && w[k] > fine {
            k
        } else {
            if !clear && inside(eval_point(&c.tape, ctx, skin.map(|x| x.mid()))) {
                return (c.pos, c.pos);
            }
            // Across the side the field can change most over within the cell (its width times
            // the slope's bound there): the side that most loosens the cell's reading. One the
            // field does not change over at all is never cut.
            let mut live = c.b;
            if found.is_finite() {
                live[k] = if upper { I::new(c.b[k].lo.max(orient(found)), c.b[k].hi) } else { I::new(c.b[k].lo, c.b[k].hi.min(orient(found))) };
            }
            if air(&c.tape, ctx, live) {
                continue;
            }
            let slope = eval_interval_grad(&c.tape, ctx, live).d;
            read += 1;
            let smear = |a: usize| match w[a] * slope[a].lo.abs().max(slope[a].hi.abs()) {
                _ if w[a] <= fine => -1.0,
                s if s.is_nan() => f64::INFINITY,
                s => s,
            };
            let [p, q] = [(k + 1) % 3, (k + 2) % 3];
            let (sp, sq) = (smear(p), smear(q));
            if sq > sp || (sq == sp && w[q] > w[p]) { q } else { p }
        };
        if read >= CELLS || w[a] <= fine {
            return (c.pos, found);
        }
        let m = c.b[a].mid();
        let (mut l, mut h) = (c.b, c.b);
        (l[a], h[a]) = (I::new(c.b[a].lo, m), I::new(m, c.b[a].hi));
        // An outer half that reaches the solid found is the whole of what was left to read.
        let halved = a == k && orient(m) < found;
        look(&mut open, &mut found, &c.tape, l, halved && !upper);
        look(&mut open, &mut found, &c.tape, h, halved && upper);
        read += 3;
    }
    // No cell is left: all short of the solid found is proved empty (the whole box where none was).
    (found.min(far), found)
}

/// A solid point near `p`, where a few steps down the field's slope from it reach one: each
/// goes a little past where the field would be 0 were its slope the same all the way.
fn solid_near(tape: &Tape, ctx: &Ctx, mut p: V3) -> Option<V3> {
    for _ in 0..8 {
        let [f, g @ ..] = eval_grad(tape, ctx, p);
        if inside(f) {
            return Some(p);
        }
        let gg = g[0] * g[0] + g[1] * g[1] + g[2] * g[2];
        if !(gg > 0.0 && gg.is_finite() && f.is_finite()) {
            return None;
        }
        let step = (1.05 * f + 1e-12) / gg;
        p = std::array::from_fn(|a| p[a] - step * g[a]);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fields::B;
    use ink_core::graph::{BinOp, NodeId, UnOp, Var};

    const HALF: V3 = [30.0, 7.5, 1.0];

    /// A 60 x 15 x 2 plate about the origin turned `deg` about z, asked from a box well off it.
    fn plate(deg: f64) -> Tight {
        let mut b = B::new();
        let (s, c) = deg.to_radians().sin_cos();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let (c, s) = (b.c(c), b.c(s));
        let (xc, ys, xs, yc) = (b.bin(BinOp::Mul, x, c), b.bin(BinOp::Mul, y, s), b.bin(BinOp::Mul, x, s), b.bin(BinOp::Mul, y, c));
        let (u, v) = (b.bin(BinOp::Add, xc, ys), b.bin(BinOp::Sub, yc, xs));
        let side = |b: &mut B, p: NodeId, h: f64| {
            let (a, h) = (b.un(UnOp::Abs, p), b.c(h));
            b.bin(BinOp::Sub, a, h)
        };
        let (su, sv, sz) = (side(&mut b, u, HALF[0]), side(&mut b, v, HALF[1]), side(&mut b, z, HALF[2]));
        let f = b.max3(su, sv, sz);
        tight_box(&Arc::new(b.tape(f)), &Ctx::new(0.0, vec![]), [-64.0, -50.0, -9.0], [47.0, 81.0, 13.0], &[0, 1, 2], 1e-6)
    }

    #[test]
    fn a_plate_s_faces_are_found_from_both_sides() {
        let t = plate(0.0);
        for k in 0..3 {
            assert!((t.lo[k] + HALF[k]).abs() < 1e-6 && (t.hi[k] - HALF[k]).abs() < 1e-6, "{t:?}");
            assert!(t.slack[k][0] <= 1e-6 && t.slack[k][1] <= 1e-6, "{t:?}");
        }
    }

    #[test]
    fn a_turned_plate_stays_enclosed_and_its_slack_covers_what_is_loose() {
        let t = plate(25.0);
        let (s, c) = 25f64.to_radians().sin_cos();
        let want = [HALF[0] * c + HALF[1] * s, HALF[0] * s + HALF[1] * c, HALF[2]];
        for k in 0..3 {
            for (face, got) in [(0, -t.lo[k]), (1, t.hi[k])] {
                assert!(got >= want[k] - 1e-9, "axis {k}: the box cuts the solid: {t:?}");
                assert!(got - want[k] <= t.slack[k][face] + 1e-6, "axis {k}: {} loose, {} said: {t:?}", got - want[k], t.slack[k][face]);
            }
        }
    }

    #[test]
    fn a_far_face_cannot_round_away_a_thin_solid() {
        for sign in [-1.0, 1.0] {
            let mut b = B::new();
            let f = b.cuboid([sign * 1e-8, 0.0, 0.0], [5e-9, 1.0, 1.0]);
            let far = sign * 536870912.0;
            let t = tight_box(&Arc::new(b.tape(f)), &Ctx::new(0.0, vec![]), [far.min(0.0), -2.0, -2.0], [far.max(0.0), 2.0, 2.0], &[0], 1e-12);
            assert!(t.lo[0] <= sign * 1e-8 - 5e-9 && t.hi[0] >= sign * 1e-8 + 5e-9, "{t:?}");
        }
    }

    #[test]
    fn a_box_off_the_solid_closes_to_nothing() {
        let mut b = B::new();
        let f = b.cuboid([0.0; 3], [1.0; 3]);
        let t = tight_box(&Arc::new(b.tape(f)), &Ctx::new(0.0, vec![]), [5.0; 3], [9.0; 3], &[0], 1e-6);
        assert!(t.size()[0] == 0.0 && t.loose()[0] == 0.0, "{t:?}");
    }
}
