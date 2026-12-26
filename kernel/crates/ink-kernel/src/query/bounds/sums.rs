//! That nothing is solid far away, from the straight measures of a point its field reads.
//!
//! A tilted tube, an outline or a thread reads x, y and z through sums `a x + b y + c z + d`, and what it
//! is far away hangs on their signs. Along a ray from its middle a sum only grows or only falls, so a cone
//! of rays is read once for every distance, where splitting space into boxes reads each octave of the
//! floats, a thousand of them. What is made of the sums is bounded by how it grows along the cone too
//! (`eval_interval_rounded_far`), so two of them that grow alike are still so when one is taken from the other.
//!
//! Each sum is bounded as its floats round. A float sum or product is the real one times 1 + e,
//! |e| <= 2^-53, give or take the least float for a product too small to hold, while nothing
//! overflows. So a rounded sum is still exactly some `a x + b y + c z + d`, its numbers within
//! intervals a few ulps wide.

use ink_core::V3;
use ink_core::eval::Rays;
use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::interval::{I, add_o, mag, mul_o, sub_o};
use ink_core::tape::{Op, Tape};

/// The farthest a point is spoken for. Every sum read is at most `ROOM` times it, so none overflows.
pub(super) const NO_OVERFLOW: f64 = f64::from_bits(((1023 + 1000) as u64) << 52);
const ROOM: f64 = 65536.0;
const HALF_ULP: f64 = f64::EPSILON / 2.0;
/// Where the cones start, in halves of the box they start from: what a box cuts close is read as boxes.
pub(super) const NEAR: f64 = 16.0;
/// Cones read at most, and the narrowest one split: a solid's signs settle in a few hundred, or not so.
const CONES: usize = 1 << 13;
const NARROWEST: f64 = 1.0 / 65536.0;

/// `rate . p + base`, over every number its intervals hold.
#[derive(Clone, Copy)]
struct Sum {
    rate: [I; 3],
    base: I,
}

impl Sum {
    fn each(self, f: impl Fn(I) -> I) -> Sum {
        Sum { rate: self.rate.map(&f), base: f(self.base) }
    }

    fn with(self, o: Sum, f: impl Fn(I, I) -> I) -> Sum {
        Sum { rate: std::array::from_fn(|k| f(self.rate[k], o.rate[k])), base: f(self.base, o.base) }
    }

    /// As one float operation leaves it.
    fn rounded(self) -> Sum {
        self.each(|x| mul_o(x, I::new(1.0 - HALF_ULP, 1.0 + 2.0 * HALF_ULP)))
    }

    fn moves(&self) -> bool {
        self.rate.iter().any(|r| r.lo != 0.0 || r.hi != 0.0)
    }

    /// No float it stands for overflows at a point within `NO_OVERFLOW`.
    fn holds(&self) -> bool {
        let rate: f64 = self.rate.iter().map(|&r| mag(r)).sum();
        rate <= ROOM && mag(self.base) <= NO_OVERFLOW
    }

    fn at(&self, p: V3) -> I {
        (0..3).fold(self.base, |s, k| add_o(s, mul_o(self.rate[k], I::point(p[k]))))
    }
}

/// The sums of `tape` that something other than a sum reads, each with its instruction. `values`: what
/// each instruction can be anywhere, as its floats round; one that reads no x, y or z is that alone.
fn sums(tape: &Tape, values: &[I]) -> Vec<(usize, Sum)> {
    let still = [I::point(0.0); 3];
    let mut sum: Vec<Option<Sum>> = Vec::with_capacity(tape.len());
    let mut moving = Vec::with_capacity(tape.len());
    let mut read = vec![false; tape.len()];
    for (i, ins) in tape.ssa.iter().enumerate() {
        let (args, n) = ins.args();
        let args = &args[..n];
        let axis = match ins.op {
            Op::Var(Var::X) => Some(0),
            Op::Var(Var::Y) => Some(1),
            Op::Var(Var::Z) => Some(2),
            _ => None,
        };
        // A field read as data (a grid) can depend on where it is read by more than its arguments.
        let moves = axis.is_some() || matches!(ins.op, Op::Frame) || args.iter().any(|&a| moving[a as usize]);
        moving.push(moves);
        let of = |a: u32| sum[a as usize];
        let made = match ins.op {
            _ if !moves => values[i].is_finite().then_some(Sum { rate: still, base: values[i] }),
            Op::Var(_) => axis.map(|k| Sum { rate: std::array::from_fn(|j| I::point(f64::from(u8::from(j == k)))), base: I::point(0.0) }),
            Op::Tag(_) | Op::Real | Op::Lipschitz => of(ins.a),
            Op::Un(UnOp::Neg) => of(ins.a).map(|a| a.each(|x| -x)),
            Op::Bin(BinOp::Add) => of(ins.a).zip(of(ins.b)).map(|(a, b)| a.with(b, add_o).rounded()),
            Op::Bin(BinOp::Sub) => of(ins.a).zip(of(ins.b)).map(|(a, b)| a.with(b, sub_o).rounded()),
            Op::Bin(BinOp::Mul) => of(ins.a).zip(of(ins.b)).and_then(|(a, b)| {
                let (a, by) = if a.moves() { (a, b) } else { (b, a) };
                let least = f64::from_bits(1);
                let m = a.each(|x| mul_o(x, by.base)).rounded();
                (!by.moves()).then(|| Sum { base: add_o(m.base, I::new(-least, least)), ..m })
            }),
            _ => None,
        };
        let made = made.filter(Sum::holds);
        if made.is_none() {
            args.iter().for_each(|&a| read[a as usize] = true);
        }
        sum.push(made);
    }
    if let Some(last) = read.last_mut() {
        *last = true;
    }
    sum.into_iter().enumerate().filter_map(|(i, s)| s.filter(|s| read[i] && s.moves()).map(|s| (i, s))).collect()
}

/// Directions from the middle of a box: the ones through a patch of one of its faces.
struct Cone {
    face: usize,
    side: f64,
    patch: [(f64, f64); 2],
}

impl Cone {
    fn halves(self) -> [Cone; 2] {
        let long = usize::from(self.patch[1].1 - self.patch[1].0 > self.patch[0].1 - self.patch[0].0);
        let (from, to) = self.patch[long];
        let mid = 0.5 * (from + to);
        [(from, mid), (mid, to)].map(|part| {
            let mut patch = self.patch;
            patch[long] = part;
            Cone { patch, ..self }
        })
    }

    fn width(&self) -> f64 {
        self.patch.iter().map(|p| p.1 - p.0).fold(0.0, f64::max)
    }
}

/// Whether no float is in the solid from `NEAR` times as far from the middle of `lo`..`hi` as its faces are,
/// out to the box this gives. A point there is `centre + s half d` with d on the unit cube's faces, so a sum is
/// `B + s G`: over a cone of d its sign holds from the first s to the last, and one read speaks for every s.
/// `air(cell, ranges, rays)`: whether nothing is solid in the box `cell` where each instruction keeps to its range, along
/// `rays`.
pub(super) fn far_is_air(tape: &Tape, values: &[I], (lo, hi): (V3, V3), mut air: impl FnMut([I; 3], &[(usize, I)], &Rays) -> bool) -> Option<(V3, V3)> {
    let centre: V3 = std::array::from_fn(|k| 0.5 * lo[k] + 0.5 * hi[k]);
    // A half rounded up: the cones start no nearer than the box's faces.
    let half: V3 = std::array::from_fn(|k| (hi[k] - centre[k]).max(centre[k] - lo[k]).next_up());
    let widest = half.iter().copied().fold(0.0, f64::max);
    let last = NO_OVERFLOW / widest;
    let middling = |x: f64| x.is_finite() && x.abs() <= NO_OVERFLOW / ROOM;
    // Rounded up, the half of a box a few floats wide is no longer near its size, and the cones would start past the boxes.
    let boxed = half.iter().all(|&h| h >= f64::MIN_POSITIVE && middling(h)) && centre.iter().all(|&c| middling(c)) && last > 2.0 * NEAR && last.is_finite();
    if !boxed || values.len() != tape.len() {
        return None;
    }
    let along = |base: I, rate: I| {
        let (first, end) = (add_o(base, mul_o(I::point(NEAR), rate)), add_o(base, mul_o(I::point(last), rate)));
        I::new(first.lo.min(end.lo), first.hi.max(end.hi))
    };
    let sums: Vec<(usize, Sum, I)> = sums(tape, values).into_iter().map(|(i, s)| (i, s, s.at(centre))).collect();
    let mut stack: Vec<Cone> = (0..6).map(|f| Cone { face: f / 2, side: if f % 2 == 0 { -1.0 } else { 1.0 }, patch: [(-1.0, 1.0); 2] }).collect();
    let (mut ranges, mut rates) = (Vec::with_capacity(sums.len()), Vec::with_capacity(sums.len()));
    // One step's part of where a sum starts, over them all.
    let part = I::new(0.0, 1.0 / NEAR);
    for _ in 0..CONES {
        let Some(cone) = stack.pop() else {
            // The sides, rounded in: what is past them is read box by box.
            return Some((std::array::from_fn(|k| (centre[k] - 0.5 * last * half[k]).next_up()), std::array::from_fn(|k| (centre[k] + 0.5 * last * half[k]).next_down())));
        };
        let mut d = [I::point(cone.side); 3];
        for (j, &(from, to)) in cone.patch.iter().enumerate() {
            d[(cone.face + 1 + j) % 3] = I::new(from, to);
        }
        let step: [I; 3] = std::array::from_fn(|k| mul_o(I::point(half[k]), d[k]));
        ranges.clear();
        rates.clear();
        for &(i, s, base) in &sums {
            let rate = (0..3).fold(I::point(0.0), |g, k| add_o(g, mul_o(s.rate[k], step[k])));
            ranges.push((i, along(base, rate)));
            rates.push((i, add_o(rate, mul_o(base, part))));
        }
        if air(std::array::from_fn(|k| along(I::point(centre[k]), step[k])), &ranges, &Rays { from: NEAR, to: last, sums: &rates }) {
            continue;
        }
        if cone.width() <= NARROWEST {
            return None;
        }
        stack.extend(cone.halves());
    }
    None
}

#[cfg(test)]
mod fuzz;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::bounds::exterior::certify_cover;
    use crate::query::bounds::{Extent, extent_with_limit};
    use crate::stop::Limit;
    use ink_core::eval::{Ctx, eval_interval_rounded_far, eval_interval_rounded_while, eval_point};
    use ink_core::graph::{Graph, NodeId};
    use std::sync::Arc;

    const BOX: Extent = Extent::Bounded([-500.0; 3], [500.0; 3]);

    fn sum(g: &mut Graph, rate: V3, base: f64) -> NodeId {
        let of = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let mut total = g.constant(base);
        for k in 0..3 {
            let (r, v) = (g.constant(rate[k]), of[k]);
            let term = g.bin(BinOp::Mul, r, v);
            total = g.bin(BinOp::Add, total, term);
        }
        total
    }

    /// A tube along a tilted line, `long` either way of its middle.
    fn tube(g: &mut Graph, long: f64) -> NodeId {
        let (u, v, w) = (sum(g, [0.36, 0.48, -0.8], 3.0), sum(g, [-0.8, 0.6, 0.0], -7.0), sum(g, [0.48, 0.64, 0.6], 11.0));
        let squares = [u, v].map(|x| g.un(UnOp::Square, x));
        let (across, r, end) = (g.bin(BinOp::Add, squares[0], squares[1]), g.constant(0.45), g.constant(long));
        let (across, along) = (g.un(UnOp::Sqrt, across), g.un(UnOp::Abs, w));
        let (side, cap) = (g.bin(BinOp::Sub, across, r), g.bin(BinOp::Sub, along, end));
        g.bin(BinOp::Max, side, cap)
    }

    fn far(tape: &Tape, reads: &mut usize) -> Option<(V3, V3)> {
        let ctx = Ctx::new(0.0, vec![]);
        let mut values = Vec::new();
        eval_interval_rounded_while(tape, &ctx, [I::new(-f64::MAX, f64::MAX); 3], &[], &mut values, || Ok::<(), ()>(())).unwrap();
        let everywhere = values.clone();
        far_is_air(tape, &everywhere, ([-500.0; 3], [500.0; 3]), |cell, ranges, rays| {
            *reads += 1;
            eval_interval_rounded_far(tape, &ctx, cell, ranges, rays, &mut values, &mut Vec::new(), || Ok::<(), ()>(())).unwrap().is_none_or(I::none_inside)
        })
    }

    /// By boxes, a tube this tilted takes some fifty thousand reads.
    #[test]
    fn a_tilted_tubes_far_space_is_air_in_a_few_hundred_cones() {
        let mut g = Graph::new();
        let field = tube(&mut g, 9.0);
        let tape = Tape::new(&g, field);
        let mut reads = 0;
        let (lo, hi) = far(&tape, &mut reads).expect("air");
        assert!(reads < 1000, "{reads} cones");
        assert!(lo.iter().all(|&x| x < -1e290) && hi.iter().all(|&x| x > 1e290), "{lo:?} {hi:?}");
        assert_eq!(certify_cover(&tape, &Ctx::new(0.0, vec![]), BOX, Limit::NEVER, 1 << 12), Ok(Some(BOX)));
    }

    /// A wall whose outline goes from one rectangle to another as it rises: the first, and the second less the first times
    /// how far up it is, both as large as the distance. `open`: they go on along one side for ever.
    fn blended(g: &mut Graph, open: bool) -> NodeId {
        let z = g.var(Var::Z);
        let (none, one, ten) = (g.constant(0.0), g.constant(1.0), g.constant(10.0));
        let outline = |g: &mut Graph, turned: f64, half: [f64; 2]| {
            let (cos, sin) = (turned.cos(), turned.sin());
            let sides = [([cos, sin, 0.0], half[0]), ([-cos, -sin, 0.0], half[0]), ([-sin, cos, 0.0], half[1]), ([sin, -cos, 0.0], half[1])];
            let sides = sides.map(|(rate, half)| sum(g, rate, -half));
            sides[usize::from(open)..].iter().copied().reduce(|a, b| g.bin(BinOp::Max, a, b)).unwrap()
        };
        let (low, high) = (outline(g, 0.3, [30.0, 20.0]), outline(g, 0.3, [28.0, 19.0]));
        let (up, part) = (g.bin(BinOp::Max, z, none), g.bin(BinOp::Sub, high, low));
        let up = g.bin(BinOp::Min, up, one);
        let part = g.bin(BinOp::Mul, part, up);
        let (wall, tall) = (g.bin(BinOp::Add, low, part), g.un(UnOp::Abs, z));
        let ends = g.bin(BinOp::Sub, tall, ten);
        g.bin(BinOp::Max, wall, ends)
    }

    #[test]
    fn a_blend_of_two_outlines_is_air_in_a_few_hundred_cones() {
        let ctx = Ctx::new(0.0, vec![]);
        for open in [false, true] {
            let mut g = Graph::new();
            let field = blended(&mut g, open);
            let tape = Tape::new(&g, field);
            let mut reads = 0;
            assert_eq!(far(&tape, &mut reads).is_some(), !open, "open {open}");
            assert!(open || reads < 1000, "{reads} cones");
            assert_eq!(certify_cover(&tape, &ctx, BOX, Limit::NEVER, 1 << 12) == Ok(Some(BOX)), !open, "open {open}");
            assert_eq!(eval_point(&tape, &ctx, [1e9 * 0.3f64.cos(), 1e9 * 0.3f64.sin(), 5.0]) < 0.0, open);
        }
    }

    /// Material past the box, however far, is never read as air: an endless tube, a ball beyond the box, and one
    /// so far out that its own floats are coarser than it.
    #[test]
    fn material_far_away_is_never_air() {
        let ctx = Ctx::new(0.0, vec![]);
        let mut g = Graph::new();
        let endless = tube(&mut g, f64::INFINITY);
        let near = tube(&mut g, 9.0);
        let mut fields = vec![endless];
        for (at, r) in [(1e4, 1.0), (1e9, 1.0), (1e120, 1e110), (1e220, 1e210), (1e303, 1e300)] {
            let on = |k: usize| [at, -0.5 * at, 0.25 * at][k];
            let off: [NodeId; 3] = std::array::from_fn(|k| {
                let past = sum(&mut g, std::array::from_fn(|j| f64::from(u8::from(j == k))), -on(k));
                g.un(UnOp::Abs, past)
            });
            let far = off.into_iter().reduce(|a, b| g.bin(BinOp::Max, a, b)).unwrap();
            let r = g.constant(r);
            let block = g.bin(BinOp::Sub, far, r);
            assert!(eval_point(&Tape::new(&g, block), &ctx, std::array::from_fn(on)) < 0.0);
            fields.push(g.bin(BinOp::Min, near, block));
        }
        for (n, field) in fields.into_iter().enumerate() {
            let tape = Tape::new(&g, field);
            assert_ne!(certify_cover(&tape, &ctx, BOX, Limit::NEVER, 1 << 14), Ok(Some(BOX)), "field {n}");
            if n < 5 {
                assert_eq!(far(&tape, &mut 0), None, "field {n}");
            }
        }
    }

    /// Each sum holds the float the tape gives at any point, near or as far as it speaks for.
    #[test]
    fn a_sum_holds_what_its_floats_round_to() {
        let ctx = Ctx::new(0.0, vec![]);
        let mut g = Graph::new();
        let inner = sum(&mut g, [0.1, -0.7, 0.3], 1e-3);
        let (third, turned) = (g.constant(1.0 / 3.0), g.var(Var::Y));
        let scaled = g.bin(BinOp::Mul, inner, third);
        let less = g.bin(BinOp::Sub, scaled, turned);
        let field = g.un(UnOp::Abs, less);
        let tape = Tape::new(&g, field);
        let mut values = Vec::new();
        eval_interval_rounded_while(&tape, &ctx, [I::new(-f64::MAX, f64::MAX); 3], &[], &mut values, || Ok::<(), ()>(())).unwrap();
        let found = sums(&tape, &values);
        assert_eq!(found.len(), 1, "one sum is read by something else");
        let mut seed = 1u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5
        };
        for scale in [1e-320, 1e-300, 1.0, 1e3, 1e100, 1e300] {
            for _ in 0..2000 {
                let p: V3 = std::array::from_fn(|_| next() * scale);
                let (at, is) = (found[0].1.at(p), eval_point(&tape, &ctx, p));
                assert!(at.contains(is) || at.contains(-is), "{p:?}: {is} not in {at:?}");
            }
        }
    }

    #[test]
    fn a_tilted_tubes_extent_is_found() {
        let mut g = Graph::new();
        let field = tube(&mut g, 9.0);
        let tape = Arc::new(Tape::new(&g, field));
        let e = extent_with_limit(&tape, &Ctx::new(0.0, vec![]), ([-500.0; 3], [500.0; 3]), Limit::NEVER);
        assert!(matches!(e, Extent::Bounded(..)), "{e:?}");
    }
}
