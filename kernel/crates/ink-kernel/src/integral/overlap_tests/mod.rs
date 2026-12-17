//! An overlap's volume against a threshold: flush fits are under it in a few boxes, and nothing that holds a
//! threshold's worth of material is ever said to be under it. Each case's true volume is known in closed form
//! and must lie between the bounds given, whatever the answer.

mod contacts;
mod seams_and_soundness;
mod threads;

use super::overlap::{OverlapVolume, certify_overlap_volume};
use crate::test_fields::B;
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::{BinOp, NodeId, UnOp, Var};
use ink_core::interval::I;
use ink_core::tape::Tape;
use std::sync::Arc;

/// Overlap volume tolerance, in mm^3.
const TOL: f64 = 1e-3;
const BOXES: usize = 1 << 16;

fn ctx() -> Ctx {
    Ctx::new(0.0, vec![])
}

/// A turn about the unit axis `u` by `deg`, as the floats come to.
fn turn(u: V3, deg: f64) -> [[f64; 3]; 3] {
    let n = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
    let u = u.map(|x| x / n);
    let (s, c) = deg.to_radians().sin_cos();
    std::array::from_fn(|i| std::array::from_fn(|j| c * (i == j) as u8 as f64 + (1.0 - c) * u[i] * u[j] + s * [[0.0, -u[2], u[1]], [u[2], 0.0, -u[0]], [-u[1], u[0], 0.0]][i][j]))
}

const UPRIGHT: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn times(a: [[f64; 3]; 3], b: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

/// A part's own coordinates where it stands turned by `r` and moved by `t`: R^T (x - t), as an assembly places a
/// part and `ink interfere` reads it.
struct Frame([NodeId; 3]);

impl Frame {
    fn at(b: &mut B, r: [[f64; 3]; 3], t: V3) -> Frame {
        let p = [b.v(Var::X), b.v(Var::Y), b.v(Var::Z)];
        let d: [NodeId; 3] = std::array::from_fn(|j| {
            let c = b.c(t[j]);
            b.bin(BinOp::Sub, p[j], c)
        });
        Frame(std::array::from_fn(|i| {
            let terms: [NodeId; 3] = std::array::from_fn(|j| {
                let c = b.c(r[j][i]);
                b.bin(BinOp::Mul, c, d[j])
            });
            let sum = b.bin(BinOp::Add, terms[0], terms[1]);
            b.bin(BinOp::Add, sum, terms[2])
        }))
    }

    fn upright(b: &mut B) -> Frame {
        Frame([b.v(Var::X), b.v(Var::Y), b.v(Var::Z)])
    }

    /// |axis - centre| - half.
    fn slab(&self, b: &mut B, axis: usize, centre: f64, half: f64) -> NodeId {
        b.slab(self.0[axis], centre, half)
    }

    /// A box from `lo` to `hi`.
    fn block(&self, b: &mut B, lo: V3, hi: V3) -> NodeId {
        let s: [NodeId; 3] = std::array::from_fn(|k| self.slab(b, k, 0.5 * (lo[k] + hi[k]), 0.5 * (hi[k] - lo[k])));
        b.max3(s[0], s[1], s[2])
    }

    /// The distance from the z axis, less `r`.
    fn round(&self, b: &mut B, r: f64) -> NodeId {
        let (xx, yy) = (b.bin(BinOp::Mul, self.0[0], self.0[0]), b.bin(BinOp::Mul, self.0[1], self.0[1]));
        let sum = b.bin(BinOp::Add, xx, yy);
        let len = b.un(UnOp::Sqrt, sum);
        let r = b.c(r);
        b.bin(BinOp::Sub, len, r)
    }

    /// A shaft about z of radius `r`, from `z0` to `z1`; `join` is its rim's (std's cylinder-z is an emax).
    fn shaft(&self, b: &mut B, r: f64, z0: f64, z1: f64, join: BinOp) -> NodeId {
        let (round, ends) = (self.round(b, r), self.slab(b, 2, 0.5 * (z0 + z1), 0.5 * (z1 - z0)));
        b.bin(join, round, ends)
    }

    /// A sleeve about z bored to `bore`, of outer radius `outer`, from `z0` to `z1`.
    fn sleeve(&self, b: &mut B, bore: f64, outer: f64, z0: f64, z1: f64) -> NodeId {
        let (inner, body) = (self.round(b, bore), self.shaft(b, outer, z0, z1, BinOp::Max));
        let hole = b.un(UnOp::Neg, inner);
        b.bin(BinOp::Max, body, hole)
    }

    /// The distance from the origin, less `r`.
    fn ball(&self, b: &mut B, r: f64) -> NodeId {
        let sq: [NodeId; 3] = std::array::from_fn(|k| b.bin(BinOp::Mul, self.0[k], self.0[k]));
        let sum = b.bin(BinOp::Add, sq[0], sq[1]);
        let sum = b.bin(BinOp::Add, sum, sq[2]);
        let (len, r) = (b.un(UnOp::Sqrt, sum), b.c(r));
        b.bin(BinOp::Sub, len, r)
    }

    /// A cone about z whose side is `deg` from the axis and is `r` from it at z = 0, widening upward: the
    /// distance to its side, below 0 within it.
    fn cone(&self, b: &mut B, r: f64, deg: f64) -> NodeId {
        let (sin, cos) = deg.to_radians().sin_cos();
        let across = self.round(b, r);
        let (c, s) = (b.c(cos), b.c(sin));
        let (out, up) = (b.bin(BinOp::Mul, across, c), b.bin(BinOp::Mul, self.0[2], s));
        b.bin(BinOp::Sub, out, up)
    }
}

/// Proven bounds of the volume inside `tape` in a box, from `n` cubes a side: those all inside it, and those not
/// all outside.
fn counted(tape: &Tape, lo: V3, hi: V3, n: usize) -> (f64, f64) {
    let side: V3 = std::array::from_fn(|k| (hi[k] - lo[k]) / n as f64);
    let (mut full, mut some) = (0usize, 0usize);
    for i in 0..n * n * n {
        let at = [i % n, i / n % n, i / (n * n)];
        let cube = std::array::from_fn(|k| I::new(lo[k] + side[k] * at[k] as f64, lo[k] + side[k] * (at[k] + 1) as f64));
        let r = ink_core::eval::eval_interval(tape, &ctx(), cube, None);
        full += r.all_inside() as usize;
        some += !r.none_inside() as usize;
    }
    let cube = side[0] * side[1] * side[2];
    (full as f64 * cube * (1.0 - 1e-12), some as f64 * cube * (1.0 + 1e-12))
}

/// As `test_fields`' seeded draws: the same cases every run.
fn draws(mut seed: u64) -> impl FnMut(f64, f64) -> f64 {
    move |lo, hi| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        lo + (hi - lo) * ((seed >> 11) as f64 / (1u64 << 53) as f64)
    }
}

fn both(b: &mut B, a: NodeId, e: NodeId) -> Arc<Tape> {
    let f = b.bin(BinOp::Max, a, e);
    Arc::new(b.tape(f))
}

fn asked(tape: &Arc<Tape>, lo: V3, hi: V3) -> (OverlapVolume, usize) {
    certify_overlap_volume(tape, &ctx(), lo, hi, TOL, BOXES)
}

fn bounds(v: OverlapVolume) -> (f64, f64) {
    match v {
        OverlapVolume::CertifiedBelow { upper } => (0.0, upper),
        OverlapVolume::Exceeds { lower, upper, .. } | OverlapVolume::Unknown { lower, upper, .. } => (lower, upper),
    }
}

/// Under the threshold in at most `most` boxes, and no less than the `truth`.
#[track_caller]
fn under(tape: &Arc<Tape>, lo: V3, hi: V3, truth: f64, most: usize) -> f64 {
    let (v, boxes) = asked(tape, lo, hi);
    let OverlapVolume::CertifiedBelow { upper } = v else { panic!("not under {TOL}: {v:?} in {boxes} boxes") };
    assert!(truth <= upper && upper < TOL, "{upper} for a volume of {truth}");
    assert!(boxes <= most, "{boxes} boxes, over {most}");
    upper
}

/// Never under the threshold, its bounds about the `truth`; at least it, with a point inside both, where `settled`.
#[track_caller]
fn over(tape: &Arc<Tape>, lo: V3, hi: V3, truth: f64, settled: bool) {
    let (v, boxes) = asked(tape, lo, hi);
    assert!(!matches!(v, OverlapVolume::CertifiedBelow { .. }), "{truth} mm^3 said to be under {TOL}: {v:?}");
    let (lower, upper) = bounds(v);
    assert!(lower <= truth && truth <= upper, "{truth} is outside {lower}..{upper}");
    if settled {
        let OverlapVolume::Exceeds { lower, witness: Some(p), .. } = v else { panic!("not shown over {TOL}: {v:?} in {boxes} boxes") };
        assert!(lower >= TOL && ink_core::eval::eval_point(tape, &ctx(), p) < 0.0, "{lower} at {p:?}");
    }
}
