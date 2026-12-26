//! A formula shortened for a box: each min, max and select the box decides (`model::bound`)
//! replaced by the operand it takes, and what nothing reads left out.

use super::Step;
use super::model::{self, Model, Take};

type Box3 = ([f32; 3], [f32; 3]);

/// The last formula bounded, over `LANES` boxes, and what shortening it reads and marks.
#[derive(Default)]
pub struct Bounds {
    models: Vec<Model>,
    takes: Vec<Take>,
    /// The formula's steps, 0 before one is bounded.
    len: usize,
    need: Vec<bool>,
    at: Vec<u32>,
}

impl Bounds {
    /// Bounds the formula over each of `boxes`, `LANES` at most.
    pub(super) fn over(&mut self, ssa: &[Step], boxes: &[Box3]) {
        let of = |l: usize| boxes[l.min(boxes.len() - 1)];
        let (lo, hi) = (std::array::from_fn(|l| of(l).0), std::array::from_fn(|l| of(l).1));
        model::bound(ssa, &lo, &hi, &mut self.models, &mut self.takes);
        self.len = ssa.len();
    }

    /// Whether box `l` may hold the surface.
    pub(super) fn straddles(&self, l: usize) -> bool {
        let root = &self.models[self.len - 1];
        !(root.lo[l] > 0.0 || root.hi[l] < 0.0)
    }

    /// Marks each step the root reads in box `l`, through the operand each decided step takes; how
    /// many of them are not decided.
    fn mark(&mut self, ssa: &[Step], l: usize) -> usize {
        let (n, need, takes) = (ssa.len(), &mut self.need, &self.takes[..ssa.len()]);
        need.clear();
        need.resize(n, false);
        need[n - 1] = true;
        let mut kept = 0;
        for k in (0..n).rev() {
            if !need[k] {
                continue;
            }
            let (x, t) = (ssa[k], takes[k][l]);
            kept += (t == 0) as usize;
            if x.op >= 5 && t <= 1 {
                need[x.a as usize] = true;
            }
            if x.op >= 15 && (t == 0 || t == 2) {
                need[x.b as usize] = true;
            }
            if x.op == 24 && (t == 0 || t == 3) {
                need[x.c as usize] = true;
            }
        }
        kept
    }

    /// The formula as box `l` has it, into `out`; not (false) where that leaves out fewer than
    /// `least` steps.
    pub(super) fn shorten(&mut self, ssa: &[Step], l: usize, least: usize, out: &mut Vec<Step>) -> bool {
        let (n, kept) = (ssa.len(), self.mark(ssa, l));
        if n - kept < least {
            return false;
        }
        let (at, takes, need) = (&mut self.at, &self.takes[..n], &self.need[..n]);
        at.clear();
        at.resize(n, u32::MAX);
        out.clear();
        out.reserve(kept);
        for k in (0..n).filter(|&k| need[k]) {
            let mut x = ssa[k];
            let took = match takes[k][l] {
                1 => x.a,
                2 => x.b,
                3 => x.c,
                _ => {
                    if x.op >= 5 {
                        x.a = at[x.a as usize];
                    }
                    if x.op >= 15 {
                        x.b = at[x.b as usize];
                    }
                    if x.op == 24 {
                        x.c = at[x.c as usize];
                    }
                    at[k] = out.len() as u32;
                    out.push(x);
                    continue;
                }
            };
            at[k] = at[took as usize];
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::LANES;
    use super::*;

    /// Over boxes all about it, a formula tightened is the formula, and one of none has no surface there.
    #[test]
    fn a_formula_tightened_for_a_box_is_the_formula_in_it() {
        let s = |op: u8, a: u32, b: u32, c: u32, v: f64| Step { op, a, b, c, v };
        let ssa = [
            s(1, 0, 0, 0, 0.0),
            s(2, 0, 0, 0, 0.0),
            s(3, 0, 0, 0, 0.0),
            s(0, 0, 0, 0, 1.3),
            s(8, 0, 0, 0, 0.0),
            s(8, 1, 0, 0, 0.0),
            s(15, 4, 5, 0, 0.0),
            s(7, 6, 0, 0, 0.0),   // 7: r
            s(16, 7, 3, 0, 0.0),  // 8: r - 1.3
            s(18, 1, 7, 0, 0.0),  // 9: y / r, by what varies
            s(17, 9, 2, 0, 0.0),  // 10: z y / r
            s(11, 10, 0, 0, 0.0), // 11: its sine
            s(20, 8, 11, 0, 0.0), // 12: the greater
            s(5, 7, 0, 0, 0.0),
            s(18, 2, 13, 0, 0.0), // 14: z / -r, by what is below zero
            s(19, 12, 14, 0, 0.0),
            s(16, 0, 1, 0, 0.0),
            s(24, 16, 15, 12, 0.0), // 17: x < y
            s(6, 2, 0, 0, 0.0),
            s(16, 18, 3, 0, 0.0),
            s(20, 17, 19, 0, 0.0),
        ];
        let value = |ssa: &[Step], p: [f64; 3]| {
            let mut v: Vec<f64> = Vec::new();
            for x in ssa {
                v.push(match x.op {
                    0 => x.v,
                    1..=3 => p[x.op as usize - 1],
                    _ => crate::compiled::value_of(x.op as u32, v[x.a as usize], v[x.b as usize], v[x.c as usize]),
                });
            }
            *v.last().unwrap()
        };
        let mut seed = 1u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64
        };
        let (mut none, mut shorter, mut out, mut bounds) = (0, 0, Vec::new(), Bounds::default());
        for _ in 0..1000 {
            let boxes: [Box3; LANES] = std::array::from_fn(|_| {
                let side = (0.02 + 0.6 * next()) as f32;
                let lo: [f32; 3] = std::array::from_fn(|_| (3.6 * next() - 1.8) as f32);
                (lo, lo.map(|v| v + side))
            });
            bounds.over(&ssa, &boxes);
            for (l, (lo, hi)) in boxes.into_iter().enumerate() {
                let points: Vec<[f64; 3]> = (0..64).map(|n| std::array::from_fn(|a| lo[a] as f64 + (hi[a] - lo[a]) as f64 * ((n >> (2 * a)) & 3) as f64 / 3.0)).collect();
                let was: Vec<f64> = points.iter().map(|&p| value(&ssa, p)).collect();
                if !bounds.straddles(l) {
                    assert!(was.iter().all(|v| *v > 0.0) || was.iter().all(|v| *v < 0.0), "a surface in {lo:?} {hi:?}: {was:?}");
                    none += 1;
                } else if bounds.shorten(&ssa, l, 1, &mut out) {
                    shorter += 1;
                    for (p, w) in points.iter().zip(&was) {
                        assert_eq!(value(&out, *p), *w, "at {p:?} of {lo:?} {hi:?}");
                    }
                }
            }
        }
        assert!(none > 1000 && shorter > 500, "{none} empty, {shorter} shorter");
    }
}
