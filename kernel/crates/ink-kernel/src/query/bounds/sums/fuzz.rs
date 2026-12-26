//! Random fields, boxes and points against `far_is_air` and what reads the space around it, most of them where near
//! boxes, cones and far boxes meet, and where rounding, underflow or a cancelled sum is everything.

use super::*;
use crate::query::bounds::Extent;
use crate::query::bounds::exterior::{RoundedCover, certify_cover};
use crate::stop::Limit;
use ink_core::eval::{Ctx, eval_interval_rounded_far, eval_interval_rounded_while, eval_point};
use ink_core::graph::{Graph, NodeId};
use rayon::prelude::*;

const SEEDS: u64 = 20_000;

struct R(u64);
impl R {
    fn u(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }
    fn n(&mut self, n: usize) -> usize {
        (self.u() % n as u64) as usize
    }
    fn f(&mut self) -> f64 {
        (self.u() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn s(&mut self) -> f64 {
        2.0 * self.f() - 1.0
    }
    /// Log-uniform size between 10^a and 10^b, either sign.
    fn log(&mut self, a: f64, b: f64) -> f64 {
        let e = a + (b - a) * self.f();
        let v = 10f64.powf(e) * (1.0 + self.f());
        if self.n(2) == 0 { v } else { -v }
    }
    /// Constants a hostile part might hold.
    fn c(&mut self) -> f64 {
        match self.n(12) {
            0 => 0.0,
            1 => 1.0,
            2 => -1.0,
            3 => self.log(-323.0, -290.0),
            4 => self.log(-20.0, 4.0),
            5 => self.log(280.0, 307.0),
            6 => self.log(-5.0, 5.0),
            7 => [0.1, 1.0 / 3.0, 0.6, 0.8][self.n(4)],
            _ => 3.0 * self.s(),
        }
    }
    fn bits(&mut self) -> f64 {
        loop {
            let v = f64::from_bits(self.u());
            if v.is_finite() {
                return v;
            }
        }
    }
}

fn whole(tape: &Tape, ctx: &Ctx) -> Option<Vec<I>> {
    let mut v = Vec::new();
    eval_interval_rounded_while(tape, ctx, [I::new(-f64::MAX, f64::MAX); 3], &[], &mut v, || Ok::<(), ()>(())).unwrap()?;
    Some(v)
}

fn ulps(x: f64, n: i64) -> f64 {
    let mut x = x;
    for _ in 0..n.abs() {
        x = if n > 0 { x.next_up() } else { x.next_down() }
    }
    x
}

fn random_box(r: &mut R) -> (V3, V3) {
    let kind = r.n(8);
    let scale = r.log(-6.0, 6.0).abs();
    let mut lo = [0.0; 3];
    let mut hi = [0.0; 3];
    for k in 0..3 {
        let (c, h) = match kind {
            0 => (r.log(-3.0, 3.0), r.log(-20.0, 3.0).abs()),
            1 => (r.log(-300.0, 290.0), r.log(-300.0, 290.0).abs()),
            2 => (0.0, r.log(-300.0, 290.0).abs()),
            3 => (r.log(5.0, 15.0), r.log(-3.0, 3.0).abs()),
            4 => (r.log(-3.0, 6.0), 0.0),
            _ => (scale * r.s(), scale * r.f()),
        };
        lo[k] = c - h;
        hi[k] = c + h;
        if hi[k] <= lo[k] {
            hi[k] = ulps(lo[k], 1 + r.n(3) as i64)
        }
    }
    (lo, hi)
}

const TS: (f64, f64) = (-0.25, 1.5);
const PS: (f64, f64) = (0.3, 0.30000001);

/// A pool of nodes, most of them linear, over x, y, z, t, a ranged param and constants.
fn pool(g: &mut Graph, r: &mut R) -> Vec<NodeId> {
    let mut p: Vec<NodeId> = [Var::X, Var::Y, Var::Z, Var::T, Var::Param(0)].map(|v| g.var(v)).to_vec();
    for _ in 0..6 {
        let c = r.c();
        p.push(g.constant(c))
    }
    let still = p.len();
    for _ in 0..6 + r.n(20) {
        let any = |r: &mut R, p: &Vec<NodeId>| if r.n(3) == 0 { p[r.n(still)] } else { p[r.n(p.len())] };
        let (a, b) = (any(r, &p), any(r, &p));
        let n = match r.n(16) {
            0..=4 => g.bin(BinOp::Add, a, b),
            5..=7 => g.bin(BinOp::Sub, a, b),
            8..=11 => {
                let c = p[3 + r.n(still - 3)];
                if r.n(2) == 0 { g.bin(BinOp::Mul, a, c) } else { g.bin(BinOp::Mul, c, a) }
            }
            12 => g.un(UnOp::Neg, a),
            13 => g.tag_opaque("t", a),
            14 => {
                let k = g.constant(1.0);
                g.lipschitz(a, k)
            }
            _ => bent(g, r, a, b),
        };
        p.push(n);
    }
    // And what is made of those: distances, blends, the nearer of two.
    for _ in 0..r.n(12) {
        let (a, b) = (p[r.n(p.len())], p[r.n(p.len())]);
        let n = bent(g, r, a, b);
        p.push(n);
    }
    p
}

/// What is no sum, of `a` and `b`.
fn bent(g: &mut Graph, r: &mut R, a: NodeId, b: NodeId) -> NodeId {
    match r.n(14) {
        0 => g.un(UnOp::Abs, a),
        1 => g.un(UnOp::Floor, a),
        2 => g.bin(BinOp::Mul, a, b),
        3 => g.bin(BinOp::Max, a, b),
        4 => g.un(UnOp::Sin, a),
        5 => g.bin(BinOp::Min, a, b),
        6 => g.bin(BinOp::Emax, a, b),
        7 => g.bin(BinOp::Div, a, b),
        8 => g.un(UnOp::Sqrt, a),
        9 => g.un(UnOp::Square, a),
        10 => {
            let c = g.sub(a, b);
            g.select(c, a, b)
        }
        11 | 12 => {
            let (x, y) = (g.un(UnOp::Square, a), g.un(UnOp::Square, b));
            let sum = g.bin(BinOp::Add, x, y);
            g.un(UnOp::Sqrt, sum)
        }
        _ => {
            let (t, none, all) = (g.sub(a, b), g.constant(0.0), g.constant(1.0));
            let (t, d) = (g.bin(BinOp::Max, t, none), g.sub(b, a));
            let t = g.bin(BinOp::Min, t, all);
            let part = g.bin(BinOp::Mul, d, t);
            g.bin(BinOp::Add, a, part)
        }
    }
}

fn point_near(r: &mut R, (lo, hi): (V3, V3), sums: &[(usize, Sum)]) -> V3 {
    let w: V3 = std::array::from_fn(|k| hi[k] - lo[k]);
    let c: V3 = std::array::from_fn(|k| 0.5 * lo[k] + 0.5 * hi[k]);
    let clean = |p: V3| p.map(|x| if x.is_finite() { x } else { f64::MAX });
    let mut p = match r.n(6) {
        0 => std::array::from_fn(|_| r.bits()),
        1 => {
            let s = r.log(-1.0, 300.0).abs();
            std::array::from_fn(|k| c[k] + s * w[k] * r.s())
        }
        // About where the cones start.
        2 => {
            let s = [15.9, 16.0, 16.1, 8.0, 31.9, 32.0, 32.1][r.n(7)];
            let f = r.n(3);
            std::array::from_fn(|k| c[k] + 0.5 * w[k] * s * if k == f { if r.n(2) == 0 { 1.0 } else { -1.0 } } else { [r.s(), 0.0, 1.0][r.n(3)] })
        }
        // About where they end.
        3 => {
            let last = NO_OVERFLOW / (0.5 * w.iter().copied().fold(0.0, f64::max));
            let s = last * [0.49, 0.5, 0.51, 0.25, 1e-3][r.n(5)];
            let f = r.n(3);
            std::array::from_fn(|k| c[k] + 0.5 * w[k] * s * if k == f { if r.n(2) == 0 { 1.0 } else { -1.0 } } else { [r.s(), 0.0, 1.0, 1e-200][r.n(4)] })
        }
        4 => std::array::from_fn(|k| c[k] + w[k] * r.log(-3.0, 30.0)),
        _ => {
            let s = r.log(0.0, 60.0);
            std::array::from_fn(|k| c[k] + s * if r.n(3) == 0 { 0.0 } else { r.s() })
        }
    };
    // On a sum's zero, where rounding is everything.
    if !sums.is_empty() && r.n(2) == 0 {
        let s = sums[r.n(sums.len())].1;
        let k = r.n(3);
        if s.rate[k].lo != 0.0 {
            let rest: f64 = (0..3).filter(|&j| j != k).map(|j| s.rate[j].lo * p[j]).sum::<f64>() + s.base.lo;
            p[k] = -rest / s.rate[k].lo;
        }
    }
    if r.n(3) == 0 {
        let k = r.n(3);
        p[k] = ulps(p[k], r.n(7) as i64 - 3)
    }
    clean(p)
}

/// Whether `q` is along `rays` from the middle of the box: its step from there is one of theirs, and each sum is over that
/// what it is held to be.
fn in_cone(rays: &Rays, (lo, hi): (V3, V3), sums: &[(usize, Sum)], q: V3) -> bool {
    let centre: V3 = std::array::from_fn(|k| 0.5 * lo[k] + 0.5 * hi[k]);
    let half: V3 = std::array::from_fn(|k| (hi[k] - centre[k]).max(centre[k] - lo[k]).next_up());
    let s = (0..3).map(|k| ((q[k] - centre[k]) / half[k]).abs()).fold(0.0, f64::max);
    let within = |c: I, v: I| c.lo <= v.lo && v.hi <= c.hi;
    s >= rays.from * (1.0 + 1e-14)
        && s <= rays.to * (1.0 - 1e-14)
        && rays.sums.iter().zip(sums).all(|(&(_, c), (_, f))| within(c, mul_o(f.at(q), I::new(1.0 / s * (1.0 - 1e-14), 1.0 / s * (1.0 + 1e-14)))))
}

/// Every float outside the box is in the near boxes, the far boxes, or a cone whose cell and
/// ranges hold it and every float the tape computes there.
#[test]
fn every_float_outside_a_box_is_spoken_for() {
    let counts: Vec<[usize; 7]> = (0..SEEDS)
        .into_par_iter()
        .map(|seed| {
            let mut r = R(seed.wrapping_mul(7919));
            let mut g = Graph::new();
            let p = pool(&mut g, &mut r);
            let mut root = *p.last().unwrap();
            for _ in 0..3 {
                let a = p[r.n(p.len())];
                let a = g.un(UnOp::Abs, a);
                root = g.bin(BinOp::Max, root, a)
            }
            let tape = Tape::new(&g, root);
            let mut span = Ctx::new(0.5, vec![0.3]);
            span.t_span = Some(TS);
            let span = span.with_band(0, PS);
            let (mut count, read) = ([0usize; 7], std::cell::Cell::new(0));
            let Some(values) = whole(&tape, &span) else { return count };
            let found = sums(&tape, &values);
            let (lo, hi) = random_box(&mut r);
            if !lo.iter().chain(&hi).all(|x| x.is_finite()) {
                return count;
            }
            for _ in 0..12 {
                let q = point_near(&mut r, (lo, hi), &found);
                if (0..3).all(|k| lo[k] <= q[k] && q[k] <= hi[k]) {
                    continue;
                }
                let at = Ctx::new(TS.0 + (TS.1 - TS.0) * r.f(), vec![PS.0 + (PS.1 - PS.0) * r.f()]);
                let mut v = Vec::new();
                eval_interval_rounded_while(&tape, &at, q.map(I::point), &[], &mut v, || Ok::<(), ()>(())).unwrap();
                assert!(v.last().unwrap().contains(eval_point(&tape, &at, q)));
                if q.iter().all(|x| x.abs() <= NO_OVERFLOW) {
                    for &(i, f) in &found {
                        let a = f.at(q);
                        assert!(a.lo <= v[i].lo && v[i].hi <= a.hi, "seed {seed} sum {i} {:?} not in {a:?} at {q:?}", v[i]);
                    }
                }
                let mut held = false;
                let mut rr = R(r.u());
                let far = far_is_air(&tape, &values, (lo, hi), |cell, ranges, rays| {
                    let here = (0..3).all(|k| cell[k].contains(q[k]));
                    let all = here && ranges.iter().all(|&(i, c)| c.lo <= v[i].lo && v[i].hi <= c.hi);
                    // (A cell is a box about its cone: the point is spoken for where it is in that.)
                    if all && in_cone(rays, (lo, hi), &found, q) {
                        let (mut bounds, mut rates) = (Vec::new(), Vec::new());
                        let root = eval_interval_rounded_far(&tape, &span, cell, ranges, rays, &mut bounds, &mut rates, || Ok::<(), ()>(())).unwrap();
                        let i = bounds.len().min(v.len() - 1);
                        assert!(root.is_some(), "seed {seed}: nothing said to be at {q:?}, for instruction {i} {:?} = {:?}", tape.ssa[i], v[i]);
                        for (i, (b, v)) in bounds.iter().zip(&v).enumerate() {
                            assert!(b.lo <= v.lo && v.hi <= b.hi, "seed {seed} {i} {:?}: {v:?} not in {b:?}, {:?} at {q:?}", tape.ssa[i], rates[i]);
                        }
                        read.set(read.get() + 1);
                    }
                    // Go down to narrow cones about the point, but leave some wide.
                    let stop = !here || rr.n(4) == 0;
                    held |= stop && all;
                    stop
                });
                let Some((fl, fh)) = far else {
                    count[0] += 1;
                    continue;
                };
                let near = |end: f64, other: f64| 0.5 * end + 0.5 * other + (2.0 * NEAR) * (0.5 * end - 0.5 * other);
                let (nl, nh): (V3, V3) = (std::array::from_fn(|k| near(lo[k], hi[k])), std::array::from_fn(|k| near(hi[k], lo[k])));
                let within = |l: V3, h: V3| (0..3).all(|k| l[k] <= q[k] && q[k] <= h[k]);
                if within(nl, nh) {
                    count[1] += 1
                } else if !within(fl, fh) {
                    count[2] += 1
                } else {
                    count[3] += 1;
                    count[4] += found.len();
                    assert!(held, "seed {seed}: {q:?} box {lo:?} {hi:?} near {nl:?} {nh:?} far {fl:?} {fh:?} sums {} ", found.len());
                }
            }
            count[5] += found.len();
            count[6] = read.get();
            count
        })
        .collect();
    let t = counts.iter().fold([0; 7], |a, b| std::array::from_fn(|k| a[k] + b[k]));
    assert!(t[3] > 1000 && t[6] > 100_000, "{t:?}");
}

/// A speck of material anywhere outside the box, most often where near boxes, cones and far boxes meet.
#[test]
fn no_speck_outside_a_box_is_missed() {
    let counts: Vec<[usize; 2]> = (0..SEEDS)
        .into_par_iter()
        .map(|seed| {
            let mut r = R(seed.wrapping_mul(15485863) + 5);
            let (lo, hi) = random_box(&mut r);
            if !lo.iter().chain(&hi).all(|x| x.is_finite()) || (0..3).any(|k| hi[k] - lo[k] < 1e-300) {
                return [0, 0];
            }
            let q = point_near(&mut r, (lo, hi), &[]);
            if (0..3).all(|k| lo[k] <= q[k] && q[k] <= hi[k]) {
                return [0, 0];
            }
            let mut g = Graph::new();
            let vars = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
            // The least block about q its floats can hold, or a larger one.
            let size = if r.n(2) == 0 { 0.0 } else { r.f() * (0..3).map(|k| hi[k] - lo[k]).fold(0.0, f64::max) };
            let mut speck = None;
            let mut body = None;
            for k in 0..3 {
                let (c, h) = (g.constant(q[k]), g.constant(size.max(q[k].abs().next_up() - q[k].abs()).max(1e-320)));
                let d = g.sub(vars[k], c);
                let d = g.un(UnOp::Abs, d);
                let d = g.sub(d, h);
                speck = Some(match speck {
                    None => d,
                    Some(s) => g.max(s, d),
                });
                let (a, b) = (g.constant(lo[k]), g.constant(hi[k]));
                let (a, b) = (g.sub(a, vars[k]), g.sub(vars[k], b));
                let d = g.max(a, b);
                body = Some(match body {
                    None => d,
                    Some(s) => g.max(s, d),
                });
            }
            let (speck, body) = (speck.unwrap(), body.unwrap());
            let ctx = Ctx::new(0.0, vec![]);
            let mut out = [0, 0];
            for (n, f) in [body, g.min(body, speck)].into_iter().enumerate() {
                let tape = Tape::new(&g, f);
                let mut proof = RoundedCover { tape: &tape, ctx: &ctx, limit: Limit::NEVER, clamps: Vec::new(), values: Vec::new() };
                proof.clamp_material();
                let yes = proof.air_by_cones(lo, hi, 1 << 10);
                if n == 0 {
                    out[0] = usize::from(yes);
                    if !yes {
                        return out;
                    }
                } else if eval_point(&tape, &ctx, q) < 0.0 {
                    out[1] = 1;
                    assert!(!yes, "seed {seed}: speck at {q:?} size {size:e} missed, box {lo:?} {hi:?}");
                }
            }
            out
        })
        .collect();
    let t = counts.iter().fold([0; 2], |a, b| [a[0] + b[0], a[1] + b[1]]);
    assert!(t[1] > 1000);
}

/// A flat box: its halves are the least float, and the boxes end before the cones start.
#[test]
fn a_box_a_few_floats_wide_is_not_read_by_cones() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut wrong = 0;
    for (l, h) in [(0.0, 0.0), (0.0, 5e-324), (-5e-324, 5e-324), (-1e-323, 1e-323), (-5e-323, 5e-323), (-1e-321, 1e-321)] {
        for n in 1..200u64 {
            let far = f64::from_bits(n);
            if far <= h {
                continue;
            }
            let mut g = Graph::new();
            let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
            let side = |g: &mut Graph, a, h: f64| {
                let a = g.un(UnOp::Abs, a);
                let h = g.constant(h);
                g.sub(a, h)
            };
            let (a, b, c) = (side(&mut g, x, far.next_up()), side(&mut g, y, 1.0), side(&mut g, z, 1.0));
            let m = g.max(a, b);
            let f = g.max(m, c);
            let tape = Tape::new(&g, f);
            let p = [far, 0.0, 0.0];
            assert!(eval_point(&tape, &ctx, p) < 0.0);
            let boxed = Extent::Bounded([l, -1.0, -1.0], [h, 1.0, 1.0]);
            let got = certify_cover(&tape, &ctx, boxed, Limit::NEVER, 1 << 14);
            if got == Ok(Some(boxed)) {
                wrong += 1;
            }
        }
    }
    assert_eq!(wrong, 0);
}
