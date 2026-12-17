//! Deviation from a field, measured by probes along each sample's normal and more.

use super::*;
use crate::simplify::deviation::deviation_of;

/// A field written as arithmetic on x, y, z and run by the kernel: its
/// values, gradients (or a stand-in), and ranges over boxes.
struct Probe {
    tape: ink_core::tape::Tape,
    ctx: ink_core::eval::Ctx,
    /// A gradient to report instead of the field's own.
    grad: Option<fn(V3) -> V3>,
}

/// A node of the graph a `Probe` is built in.
#[derive(Clone, Copy)]
struct E<'g>(&'g std::cell::RefCell<ink_core::graph::Graph>, ink_core::graph::NodeId);

trait Arg {
    fn node(self, g: &std::cell::RefCell<ink_core::graph::Graph>) -> ink_core::graph::NodeId;
}

impl Arg for E<'_> {
    fn node(self, _: &std::cell::RefCell<ink_core::graph::Graph>) -> ink_core::graph::NodeId {
        self.1
    }
}

impl Arg for f64 {
    fn node(self, g: &std::cell::RefCell<ink_core::graph::Graph>) -> ink_core::graph::NodeId {
        g.borrow_mut().constant(self)
    }
}

impl<'g> E<'g> {
    fn bin(self, op: ink_core::graph::BinOp, o: impl Arg) -> E<'g> {
        let o = o.node(self.0);
        E(self.0, self.0.borrow_mut().bin(op, self.1, o))
    }
    fn min(self, o: impl Arg) -> E<'g> {
        self.bin(ink_core::graph::BinOp::Min, o)
    }
    fn pow(self, o: impl Arg) -> E<'g> {
        self.bin(ink_core::graph::BinOp::Pow, o)
    }
    fn sqrt(self) -> E<'g> {
        E(self.0, self.0.borrow_mut().un(ink_core::graph::UnOp::Sqrt, self.1))
    }
    /// `below` where self < 0, else `above`.
    fn select(self, below: impl Arg, above: impl Arg) -> E<'g> {
        let (a, b) = (below.node(self.0), above.node(self.0));
        E(self.0, self.0.borrow_mut().select(self.1, a, b))
    }
}

macro_rules! ops {
    ($($tr:ident $f:ident $op:ident),*) => {$(
        impl<'g, A: Arg> std::ops::$tr<A> for E<'g> {
            type Output = E<'g>;
            fn $f(self, o: A) -> E<'g> {
                self.bin(ink_core::graph::BinOp::$op, o)
            }
        }
        impl<'g> std::ops::$tr<E<'g>> for f64 {
            type Output = E<'g>;
            fn $f(self, o: E<'g>) -> E<'g> {
                let a = self.node(o.0);
                E(o.0, o.0.borrow_mut().bin(ink_core::graph::BinOp::$op, a, o.1))
            }
        }
    )*};
}
ops!(Add add Add, Sub sub Sub, Mul mul Mul, Div div Div);

impl Probe {
    fn new(f: impl for<'g> FnOnce([E<'g>; 3]) -> E<'g>) -> Probe {
        use ink_core::graph::{Graph, Var};
        let g = std::cell::RefCell::new(Graph::new());
        let xyz = [Var::X, Var::Y, Var::Z].map(|v| E(&g, g.borrow_mut().var(v)));
        let root = f(xyz).1;
        let tape = ink_core::tape::Tape::new(&g.borrow(), root);
        Probe { tape, ctx: ink_core::eval::Ctx::new(0.0, vec![]), grad: None }
    }
    fn with_grad(self, grad: fn(V3) -> V3) -> Probe {
        Probe { grad: Some(grad), ..self }
    }
    fn field(&self, p: &[V3]) -> Vec<f64> {
        let mut v = Vec::new();
        ink_core::eval::eval_points(&self.tape, &self.ctx, p, &mut v);
        v
    }
    fn grads(&self, p: &[V3]) -> Vec<[f64; 4]> {
        match self.grad {
            None => ink_core::eval::eval_grads(&self.tape, &self.ctx, p),
            Some(g) => self.field(p).into_iter().zip(p).map(|(f, &q)| [f, g(q)[0], g(q)[1], g(q)[2]]).collect(),
        }
    }
    fn boxed(&self, b: [ink_core::interval::I; 3]) -> ink_core::interval::I {
        ink_core::eval::eval_interval(&self.tape, &self.ctx, b, None)
    }
    /// Over `m`, sampled 1 apart.
    fn on(&self, m: &Mesh, step: f64, reach: f64) -> Deviation {
        deviation(&|p| self.field(p), &|p| self.grads(p), &|b| self.boxed(b), m, 1.0, step, reach)
    }
    /// One sample at the origin with normal `n`.
    fn at(&self, n: V3, step: f64, reach: f64) -> Deviation {
        self.at_point([0.0; 3], n, step, reach)
    }
    /// One sample at `p` with normal `n`.
    fn at_point(&self, p: V3, n: V3, step: f64, reach: f64) -> Deviation {
        deviation_of(&|p| self.field(p), &|p| self.grads(p), &|b| self.boxed(b), &[(p, n)], step, reach)
    }
}

/// A tiny triangle at `p`, in the xz plane.
fn speck(p: V3) -> Mesh {
    let s = 0.01;
    Mesh { verts: vec![p, [p[0], p[1], p[2] + s], [p[0] + s, p[1], p[2]]], tris: vec![[0, 1, 2]] }
}

/// The distance to a sphere of radius 10, its gradient stuck along y.
fn sphere() -> Probe {
    Probe::new(|[x, y, z]| (x * x + y * y + z * z).sqrt() - 10.0).with_grad(|_| [0.0, 1.0, 0.0])
}

#[test]
fn deviation_multi_probe_finds_crossing_missed_by_normal_and_gradient() {
    let dev = sphere().on(&speck([10.05, 0.0, 0.0]), 0.005, 0.2);
    assert_eq!(dev.beyond, 0, "multi-probe should find all crossings; beyond = {}", dev.beyond);
    assert!(dev.max > 0.0 && dev.max < 0.2, "deviation {:.6} should be in (0, 0.2)", dev.max);
}

#[test]
fn deviation_beyond_reach_stays_beyond() {
    let dev = sphere().on(&speck([10.5, 0.0, 0.0]), 0.005, 0.2);
    assert!(dev.beyond > 0, "points beyond reach should stay in beyond");
    assert!(dev.first_beyond.is_some(), "first_beyond should be set");
}

#[test]
fn deviation_crossing_just_past_reach_stays_beyond() {
    let dev = sphere().on(&speck([10.25, 0.0, 0.0]), 0.005, 0.2);
    assert!(dev.beyond > 0, "crossing at 0.25 with reach 0.2 should stay beyond (old bug probed to 0.32)");
}

#[test]
fn deviation_non_finite_field_stays_beyond() {
    use ink_core::interval::I;
    for v in [f64::NAN, f64::INFINITY] {
        let field: Field = &|pts: &[V3]| pts.iter().map(|_| v).collect();
        let grads = |pts: &[V3]| pts.iter().map(|_| [v, 1.0, 0.0, 0.0]).collect();
        let dev = deviation(field, &grads, &|_| I::ENTIRE, &speck([1.0, 0.0, 0.0]), 1.0, 0.005, 0.2);
        assert!(dev.beyond > 0, "{v} field should not clear beyond");
        assert_eq!(dev.max, 0.0, "{v} should not inflate d.max");
    }
}

#[test]
fn deviation_isolated_zero_stays_beyond() {
    let dev = Probe::new(|[x, y, z]| x * x + y * y + z * z).on(&speck([0.0; 3]), 0.005, 0.2);
    assert!(dev.beyond > 0, "isolated zero (x^2) should not clear beyond");
    assert_eq!(dev.first_beyond, Some([0.0; 3]), "the origin itself (sample 0) must stay unresolved");
}

#[test]
fn deviation_closest_probe_direction_wins() {
    let f = Probe::new(|[x, _, z]| (x - 1.0).min(z - 0.5)).with_grad(|_| [0.0, 1.0, 0.0]);
    let dev = f.on(&Mesh { verts: vec![[1.15, 0.0, 0.55], [1.16, 0.0, 0.55], [1.15, 0.0, 0.56]], tris: vec![[0, 1, 2]] }, 0.005, 0.2);
    assert_eq!(dev.beyond, 0, "both crossings within reach");
    assert!(dev.max < 0.10, "d.max {:.4} should track closest crossing (~0.05), not farthest (~0.15)", dev.max);
}

const X: V3 = [1.0, 0.0, 0.0];

#[test]
fn deviation_skips_fixed_directions_only_for_hits_below_a_final_maximum() {
    // The origin crosses along x. Once the second sample sets a larger
    // distance, no diagonal through the origin can change the report.
    let plane = Probe::new(|[x, _, _]| x);
    let samples = [([0.0; 3], X), ([0.01, 0.0, 0.0], X)];
    let field = |p: &[V3]| {
        assert!(p.iter().all(|q| q[1] == 0.0 && q[2] == 0.0));
        plane.field(p)
    };
    let d = deviation_of(&field, &|p| plane.grads(p), &|b| plane.boxed(b), &samples, 0.005, 0.2);
    let expected = plane.at_point(samples[1].0, X, 0.005, 0.2);
    assert_eq!((d.max, d.at, d.beyond, d.first_beyond), (expected.max, samples[1].0, 0, None));

    // Here the zero's normal hit is farther away than the other sample.
    // Only a fixed direction brings it back below the other distance.
    let f = Probe::new(|[x, y, _]| y * y * y + x * x * (x - 0.004));
    let samples = [([0.0; 3], X), ([0.006, 0.0, 0.0], X)];
    let d = deviation_of(&|p| f.field(p), &|p| f.grads(p), &|b| f.boxed(b), &samples, 0.005, 0.2);
    let expected = f.at_point(samples[1].0, X, 0.005, 0.2);
    assert_eq!((d.max, d.at, d.beyond, d.first_beyond), (expected.max, samples[1].0, 0, None));
}

#[test]
fn deviation_exact_zero_with_tangent_normal_finds_crossing() {
    let dev = Probe::new(|[x, _, _]| x).at([0.0, 1.0, 0.0], 0.005, 0.2);
    assert_eq!(dev.beyond, 0, "a transverse crossing at the sample clears it");
    assert!(dev.max < 1e-4, "distance {} should refine to ~0", dev.max);
}

#[test]
fn deviation_exact_zero_tangency_measures_the_sign_change_not_the_zero() {
    // Tangent at the sample; the only sign change is at 0.005, past reach.
    let dev = Probe::new(|[x, _, _]| x * x * (x - 0.005)).at(X, 1.0, 0.001);
    assert_eq!(dev.beyond, 1, "no sign change within reach");
    // Within reach, at 0.0005: the distance is to it, not 0.
    let dev = Probe::new(|[x, _, _]| x * x * (x - 0.0005)).at(X, 1.0, 0.001);
    assert_eq!(dev.beyond, 0);
    assert!((dev.max - 0.0005).abs() < 2e-5, "distance {} should be ~0.0005", dev.max);
}

#[test]
fn deviation_pole_is_not_a_crossing() {
    // 1/(x - 0.5) changes sign only through its pole, on the normal (hit
    // exactly by bisection) and on the diagonals (approached, never hit).
    let dev = Probe::new(|[x, _, _]| 1.0 / (x - 0.5)).at(X, 1.0, 1.0);
    assert_eq!(dev.beyond, 1, "a pole must not clear the sample (max {})", dev.max);
    // A real root behind the sample still counts.
    let dev = Probe::new(|[x, _, _]| (x + 0.7) / (x - 0.5)).at(X, 1.0, 1.0);
    assert_eq!(dev.beyond, 0);
    assert!((0.7..0.705).contains(&dev.max), "distance {} should be the root at -0.7", dev.max);
}

#[test]
fn deviation_pole_with_bounded_ends_is_not_a_crossing() {
    // Its ends stay near 0 until within ~1e-6 of the pole, on every ray, so no
    // growth rate of sampled values tells it from a root.
    let f = Probe::new(|[x, _, _]| (x - 0.3) + 1e-12 / (x - 0.3));
    for n in [X, [0.6, 0.8, 0.0], [0.0, 1.0, 0.0]] {
        let dev = f.at(n, 1.0, 1.0);
        assert_eq!(dev.beyond, 1, "normal {n:?}: a pole must not clear the sample (max {})", dev.max);
    }
}

#[test]
fn deviation_root_with_growing_ends_is_a_crossing() {
    // A smooth root at radius 0.3 whose ends grow ~300-fold on the way in, on every ray.
    let f = Probe::new(|[x, y, z]| {
        let s = x * x + y * y + z * z;
        let w = s - 0.3125 * 0.3125;
        (s - 0.09) * (1e-8 + w * w)
    });
    let d = 3.0_f64.sqrt().recip();
    for n in [X, [0.0, 0.0, 1.0], [d, d, d], [0.6, 0.0, 0.8]] {
        let dev = f.at(n, 1.0, 1.0);
        assert_eq!(dev.beyond, 0, "normal {n:?}");
        assert!((0.3..0.305).contains(&dev.max), "normal {n:?}: distance {} should be the root at 0.3", dev.max);
    }
}

#[test]
fn deviation_refines_every_crossing_in_the_same_step() {
    // Both sides of the normal cross in (0.08, 0.16]: +x at 0.15, -x at 0.09.
    let dev = Probe::new(|[x, _, _]| (0.15 - x) * (x + 0.09)).at(X, 0.005, 0.2);
    assert_eq!(dev.beyond, 0);
    assert!((0.09..0.0905).contains(&dev.max), "distance {} should be the -x crossing at 0.09", dev.max);
    // Normal and gradient miss; x crosses at 0.15 and z at 0.09, in the same step.
    let dev = Probe::new(|[x, _, z]| (0.15 - x).min(0.09 - z)).with_grad(|_| [0.0, 1.0, 0.0]).at([0.0, 1.0, 0.0], 0.005, 0.2);
    assert_eq!(dev.beyond, 0);
    assert!((0.09..0.092).contains(&dev.max), "distance {} should be the z crossing at 0.09", dev.max);
}

#[test]
fn deviation_exact_zero_ignores_an_infinite_end() {
    // A double root at the sample; the only sign change is the pole at 1, where x^-1 is +inf.
    let dev = Probe::new(|[x, _, _]| x * x * (x - 1.0).pow(-1.0)).at(X, 1.0, 1.0);
    assert_eq!(dev.beyond, 1, "+inf at 1 against -0.5 at -1 is no crossing (max {})", dev.max);
}

#[test]
fn deviation_pole_near_an_end_is_not_a_crossing() {
    // |f(0)| = 1000 dwarfs every end value on the way to the pole at 0.001.
    let dev = Probe::new(|[x, _, _]| 1.0 / (x - 0.001)).at(X, 1.0, 1.0);
    assert_eq!(dev.beyond, 1, "a pole must not clear the sample (max {})", dev.max);
}

#[test]
fn deviation_root_with_tiny_ends_is_a_crossing() {
    // Both starting ends are ~1e-6; |f| rises to ~3e-4 on the way in, then falls to the root at 0.9.
    let dev = Probe::new(|[x, _, _]| {
        let w = x * (1.0 - x);
        (x - 0.9) * (1e-6 + w * w)
    })
    .at(X, 1.0, 1.0);
    assert_eq!(dev.beyond, 0);
    assert!((0.9..0.905).contains(&dev.max), "distance {} should be the root at 0.9", dev.max);
}

#[test]
fn deviation_jump_is_a_crossing() {
    // A sign jump bounded on both sides is a boundary, unlike a pole.
    let dev = Probe::new(|[x, _, _]| (x - 0.3).select(-1.0, 1.0)).at(X, 1.0, 1.0);
    assert_eq!(dev.beyond, 0);
    assert!((0.3..0.305).contains(&dev.max), "distance {} should be the jump at 0.3", dev.max);
}

#[test]
fn deviation_probe_on_a_zero_moves_on() {
    // From [0, 1] the first split lands on the root at 0.5 itself.
    let dev = Probe::new(|[x, _, _]| x - 0.5).at(X, 1.0, 1.0);
    assert_eq!(dev.beyond, 0);
    assert!((0.5..0.505).contains(&dev.max), "distance {} should be the root at 0.5", dev.max);
    // From [-1, 1] the 0.5 split is the sample's own zero and the next lands on the root at -0.236;
    // the split must not keep landing there.
    let dev = Probe::new(|[x, _, _]| x * (x + 0.236) * (x - 0.5)).at(X, 1.0, 1.0);
    assert_eq!(dev.beyond, 0);
    assert!(dev.max < 0.51, "distance {} should refine onto a root, not stay at the bracket end 1", dev.max);
}

#[test]
fn deviation_exact_zero_tries_the_gradient_past_a_displaced_normal_hit() {
    // Along the normal x the nearest sign change is at 0.004; along the gradient y the sample itself crosses.
    let dev = Probe::new(|[x, y, _]| y + x * x * (x - 0.004)).at(X, 0.005, 0.2);
    assert_eq!(dev.beyond, 0);
    assert!(dev.max < 1e-4, "distance {} should refine to ~0 along y", dev.max);
}

#[test]
fn deviation_exact_zero_tries_fixed_directions_past_a_displaced_normal_hit() {
    // As above, but the gradient at the sample is 0: only the fixed y axis crosses through it.
    let dev = Probe::new(|[x, y, _]| y * y * y + x * x * (x - 0.004)).at(X, 0.005, 0.2);
    assert_eq!(dev.beyond, 0);
    assert!(dev.max < 1e-4, "distance {} should refine to ~0 along y", dev.max);
}

#[test]
fn deviation_search_continues_past_a_rejected_pole() {
    // Step 0.02 brackets only the pole at 0.013; step 0.16 brackets the root at -0.15.
    let dev = Probe::new(|[x, _, _]| (x + 0.15) / (x - 0.013)).at(X, 0.005, 0.2);
    assert_eq!(dev.beyond, 0);
    assert!((0.15..0.1505).contains(&dev.max), "distance {} should be the root at -0.15", dev.max);
    // The root at 0.15 lies past the pole on the same side.
    let dev = Probe::new(|[x, _, _]| (x - 0.15) / (x - 0.013)).at(X, 0.02, 0.2);
    assert_eq!(dev.beyond, 0);
    assert!((0.15..0.1505).contains(&dev.max), "distance {} should be the root at 0.15", dev.max);
}

#[test]
fn deviation_invalid_step_stops_before_probing() {
    use ink_core::interval::I;
    for step in [0.0, f64::from_bits(1), -1.0, f64::INFINITY, f64::NAN] {
        let field = |p: &[V3]| {
            assert!(p.len() <= 1, "invalid step {step} started probing");
            vec![1.0; p.len()]
        };
        let dev = deviation_of(&field, &|p| vec![[0.0; 4]; p.len()], &|_| I::ENTIRE, &[([0.0; 3], X)], step, 1.0);
        assert_eq!(dev.first_beyond, Some([0.0; 3]));
    }
}

#[test]
fn deviation_exact_zero_finds_symmetric_nearby_crossings() {
    let dev = Probe::new(|[x, _, _]| x * x * (x * x - 0.12 * 0.12)).at(X, 0.005, 0.2);
    assert_eq!(dev.beyond, 0);
    assert!((0.12..0.1205).contains(&dev.max), "{dev:?}");
}

#[test]
fn deviation_rounded_zero_before_nearby_crossings() {
    let dev = Probe::new(|[x, _, _]| {
        let shifted = 1.0 + x;
        let zero = shifted * shifted - 1.0;
        zero * zero * (x * x - 0.001 * 0.001)
    })
    .at(X, 0.005, 0.2);
    assert_eq!(dev.beyond, 0);
    assert!((0.001..=0.001 + 0.005 / 256.0).contains(&dev.max), "{dev:?}");
}

#[test]
fn deviation_rounded_zero_at_reach() {
    let sphere = Probe::new(|[x, y, z]| {
        let shifted = 1.0 + x;
        shifted * shifted + y * y + z * z - 1.0
    });
    let dev = sphere.at_point([0.25, 0.0, 0.0], X, 0.0625, 0.25);
    assert_eq!(dev.beyond, 0);
    assert_eq!(dev.max, 0.25);
}

#[test]
fn deviation_dependent_terms_cross_at_reach() {
    let f = Probe::new(|[x, _, _]| x - x * x);
    let dev = f.at_point([0.75, 0.0, 0.0], X, 0.125, 0.25);
    assert_eq!(dev.beyond, 0, "{dev:?}");
    assert_eq!(dev.max, 0.25);
}

#[test]
fn deviation_reach_rounded_zero_before_crossing() {
    let f = Probe::new(|[x, _, _]| {
        let shifted = 1.0 + x * 2.0_f64.powi(-50);
        shifted * shifted - 1.0
    });
    let p = [-1.0, 0.0, 0.0];
    let dev = f.at_point(p, X, 0.25, 0.9375);
    assert_eq!(dev.first_beyond, Some(p), "{dev:?}");
}

#[test]
fn deviation_reach_crossing_with_sub_ulp_step() {
    let start = 2.0_f64.powi(52);
    let f = Probe::new(|[x, _, _]| x - (start + 4.0));
    let dev = f.at_point([start, 0.0, 0.0], X, 0.25, 4.0);
    assert_eq!(dev.beyond, 0, "{dev:?}");
    assert_eq!(dev.max, 4.0);
}

#[test]
fn deviation_exact_zero_between_two_other_crossings() {
    let dev = Probe::new(|[x, y, z]| x * (x * x + y * y + z * z - 0.001 * 0.001)).at(X, 0.005, 0.2);
    assert_eq!(dev.beyond, 0);
    assert!(dev.max < 1e-6, "{dev:?}");
}

#[test]
fn deviation_diagonal_crosses_beside_a_pole() {
    let d = std::f64::consts::FRAC_1_SQRT_2;
    let dev = Probe::new(|[x, y, _]| (x + y - 1.27) / (x - y + 0.0001)).at([d, d, 0.0], 1.0, 1.0);
    assert_eq!(dev.beyond, 0);
    assert!((1.27 * d..1.27 * d + 0.0001).contains(&dev.max), "{dev:?}");
}

#[test]
fn deviation_crossing_exactly_at_reach() {
    for root in [-1.0, 1.0] {
        let dev = Probe::new(|[x, _, _]| x - root).at(X, 0.25, 1.0);
        assert_eq!(dev.beyond, 0);
        assert_eq!(dev.max, 1.0);
    }
    let tangent = Probe::new(|[x, _, _]| (x - 1.0) * (x - 1.0)).at(X, 0.25, 1.0);
    assert_eq!(tangent.beyond, 1);
    // Ink evaluates division by zero to zero; its neighbourhood still contains a pole.
    let pole = Probe::new(|[x, _, _]| 1.0 / (x - 1.0)).at(X, 0.25, 1.0);
    assert_eq!(pole.beyond, 1);

    // Here the neighbouring ray parameters round to the same world coordinate.
    let f = Probe::new(|[x, _, _]| x - 101.0);
    let dev = f.at_point([100.0, 0.0, 0.0], X, 0.25, 1.0);
    assert_eq!(dev.beyond, 0);
    assert_eq!(dev.max, 1.0);
}

#[test]
fn deviation_finds_a_right_angle_edge_off_every_axis() {
    // bearing/51100's housing washer: a bore of radius 5.5 meets its seat
    // at z = 0, square. The sample lies on the seat's plane 0.00155 inside the
    // bore, with the seat's normal. The normal runs beside the bore wall, the
    // gradient along the seat's exact zeros; only a ray leaning out of the
    // bore and up into the washer crosses, and no axis lies in that wedge
    // unless the fixed directions cover every octant.
    let (px, py) = (-3.7137527511424926, -4.054746728364852);
    let washer = Probe::new(|[x, y, z]| 0.0 - (((x + px) * (x + px) + (y + py) * (y + py)).sqrt() - 5.5).min(z));
    let dev = washer.at([0.0, 0.0, -1.0], 0.005, 0.2);
    assert_eq!(dev.beyond, 0, "the edge 0.0016 away must be found");
    assert!(dev.max < 0.004, "distance {} should be ~0.002", dev.max);
}
