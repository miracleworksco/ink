use super::*;
use crate::query::cover::far;
use crate::query::proof::{box_samples, contract, signed};
use ink_core::eval::{eval_grad, eval_points};
use ink_core::sign::inside;
use rayon::prelude::*;

/// Walks a witness deeper into the set; past the deadline it reads nothing more and keeps the deepest point accepted
/// before it, a witness all the same (a point read as the deadline passes is not taken).
pub(super) fn deepen(tape: &Tape, ctx: &Ctx, (t, params): (f64, &[(u32, f64)]), q: &Empty, witness: &mut V3, value: &mut f64, stop: &dyn Fn() -> bool) {
    let mut at = params.iter().fold(ctx.clone(), |c, &(k, x)| c.with_param(k, (x, x)));
    (at.t, at.t_span) = (t, None);
    let at = at.point();
    let within = |p: V3| (0..3).all(|k| q.region[k].lo <= p[k] && p[k] <= q.region[k].hi && q.asked[k].lo <= p[k] && p[k] <= q.asked[k].hi);
    let scale = (0..3).map(|k| q.region[k].hi - q.region[k].lo).fold(0.0f64, f64::max);
    let upper = |x: V3| if within(x) { ink_core::eval::eval_interval(tape, &at, x.map(I::point), None).hi } else { f64::INFINITY };
    walk(tape, &at, scale, witness, value, f64::NEG_INFINITY, upper, stop)
}

pub(super) fn walk(tape: &Tape, at: &Ctx, scale: f64, witness: &mut V3, value: &mut f64, target: f64, upper: impl Fn(V3) -> f64, stop: &dyn Fn() -> bool) {
    if !(scale > 0.0 && scale.is_finite()) {
        return;
    }
    let mut step = value.abs().min(scale).max(1e-6 * scale);
    for _ in 0..DEEPEN_STEPS {
        if *value < target || stop() {
            return;
        }
        let g = eval_grad(tape, at, *witness);
        let n = (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt();
        if !(n > 0.0 && n.is_finite()) {
            return;
        }
        let ways: [V3; 7] = [[-g[1] / n, -g[2] / n, -g[3] / n], [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]];
        let deeper = 'found: loop {
            if stop() || !(step > 0.0 && step.is_finite()) || step < 1e-9 * scale {
                return;
            }
            for w in &ways {
                let x: V3 = std::array::from_fn(|k| witness[k] + step * w[k]);
                if stop() {
                    return;
                }
                let hi = upper(x);
                if stop() {
                    return;
                }
                if hi < *value {
                    break 'found (x, hi);
                }
            }
            let next = step * 0.5;
            if !(next < step) {
                return;
            }
            step = next;
        };
        (*witness, *value) = deeper;
        step = (step * 2.0).min(scale);
    }
}

const DEEPEN_STEPS: usize = 256;

impl Empty {
    fn to_faces(&self, b: [I; 3]) -> f64 {
        use ink_core::interval::{add_up, mul_up};
        (0..3)
            .filter(|&k| self.read[k])
            .map(|k| {
                let (r, x) = (self.region[k], b[k]);
                let half = mul_up(add_up(r.hi, -r.lo), 0.5);
                add_up(x.hi, -r.lo).min(add_up(r.hi, -x.lo)).min(half).max(0.0)
            })
            .fold(f64::INFINITY, f64::min)
    }

    /// The most of `floor` and this box's depth: a sample whose least is no more than the most
    /// so far cannot raise it, so a floor already reached elsewhere stops samples sooner.
    fn depth(&self, n: &search::Node<Pieces>, floor: f64) -> f64 {
        let Some(b) = self.clip(n.b) else { return floor.max(0.0) };
        let (ctx, read) = (&*n.ctx, n.state.0.read());
        let except = n.state.2.as_ref().map(|(a, z)| Except { a: a.read(), b: z.read() });
        let floor = floor.max(0.0);
        let Some(b) = contract(&read, ctx, b) else { return floor };
        if self.to_faces(b) <= floor {
            return floor;
        }
        let sub = signed(&read, ctx, b);
        let still = sub.space_read().map(|r| !r);
        let pts = box_samples(b, 4);
        let half: V3 = b.map(|x| 0.125 * (x.hi - x.lo));
        let mut v = Vec::new();
        eval_points(&sub, ctx, &pts, &mut v);
        let mut slots = Vec::new();
        let within = |p: &V3| (0..3).all(|k| b[k].contains(p[k]));
        let column = |p: V3| -> [I; 3] { std::array::from_fn(|k| if still[k] { b[k] } else { I::point(p[k]) }) };
        // Whether a sample is a point out, bounded only once a least reaches it.
        let mut out: Vec<Option<bool>> = vec![None; pts.len()];
        let mut is_out = |k: usize| {
            *out[k].get_or_insert_with(|| {
                let at = column(pts[k]);
                !inside(v[k]) && within(&pts[k]) && Self::out_at(except.as_ref(), ink_core::eval::eval_interval_in(&sub, ctx, at, None, &mut slots), ctx, at)
            })
        };
        // The most over the samples of the least over the points out: a sample's least
        // stops once it is no more than the most so far, as it can only fall. The points
        // are read nearest first, so the first out is the least of them.
        let mut most = floor;
        let mut near: Vec<(f64, usize)> = Vec::with_capacity(pts.len());
        for (j, &c) in pts.iter().enumerate() {
            let around: [I; 3] = std::array::from_fn(|k| I::new((c[k] - half[k]).next_down().max(b[k].lo), (c[k] + half[k]).next_up().min(b[k].hi)));
            let mut least = self.to_faces(around);
            // No sample is nearer a sample than itself (`far` grows with each side's distance, and its rounding
            // margin with the farther coordinate): when it is out, it is the nearest out, and no other is read.
            let own = || far(c, c, half, b, still);
            if least > most && own() < least && is_out(j) {
                least = own();
            } else if least > most {
                near.clear();
                near.extend((0..pts.len()).map(|k| (far(pts[k], c, half, b, still), k)));
                near.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
                for &(d, k) in &near {
                    if least <= most {
                        break;
                    }
                    // A distance that is no number lowers nothing (`min`).
                    if d.is_nan() {
                        continue;
                    }
                    if !(d < least) {
                        break;
                    }
                    if is_out(k) {
                        least = d;
                        break;
                    }
                }
            }
            most = most.max(least);
        }
        most
    }

    /// The most depth over `left`; read only until it is past `past`, when what is returned is past it too.
    pub(super) fn attained(&self, left: &[&search::Node<Pieces>], past: f64) -> f64 {
        let mut order: Vec<(f64, usize)> = left.iter().enumerate().map(|(i, n)| (self.clip(n.b).map_or(0.0, |b| self.to_faces(b)), i)).collect();
        order.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)));
        // The most is a max, whatever order the depths reach it in: each starts from the most
        // reached so far, any thread's.
        use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
        let most = AtomicU64::new(0.0f64.to_bits());
        let now = || f64::from_bits(most.load(Relaxed));
        // Each thread takes the next box in that order as it finishes one, with no round to wait on: the boxes
        // are read deepest first all the same, and once a box's faces are no deeper than the most, no later one is.
        let next = AtomicUsize::new(0);
        let threads = rayon::current_num_threads().min(order.len());
        (0..threads).into_par_iter().for_each(|_| {
            while let Some(&(f, i)) = order.get(next.fetch_add(1, Relaxed)) {
                let floor = now();
                if floor > past {
                    break;
                }
                // Faces that are no number bound nothing: such a box is not read.
                if f.is_nan() {
                    continue;
                }
                if f <= floor {
                    break;
                }
                let d = self.depth(left[i], floor);
                // Depths are at least 0 (a -0 or NaN is 0): their bits order as the numbers do.
                most.fetch_max(if d > 0.0 { d } else { 0.0 }.to_bits(), Relaxed);
            }
        });
        now()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_core::eval::eval_interval;
    use ink_core::graph::{Graph, Var};

    #[test]
    fn a_sample_is_no_farther_from_itself_than_from_any_other() {
        // `depth` takes a sample proven out as the nearest out to itself, without sorting the others: so `far`
        // from it to itself must be the least, at any scale or offset and with any sides held still.
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut draw = |lo: f64, hi: f64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            lo + (hi - lo) * ((seed >> 11) as f64 / (1u64 << 53) as f64)
        };
        for scale in [1e-9, 1e-3, 1.0, 1e4] {
            for offset in [0.0, -7.3, 1e6, -1e9] {
                for _ in 0..8 {
                    let b: [I; 3] = std::array::from_fn(|_| {
                        let lo = offset + scale * draw(-2.0, 2.0);
                        I::new(lo, lo + scale * draw(0.0, 3.0))
                    });
                    let half: V3 = b.map(|x| 0.125 * (x.hi - x.lo));
                    let pts = box_samples(b, 4);
                    for mask in 0..8 {
                        let still: [bool; 3] = std::array::from_fn(|k| mask >> k & 1 == 1);
                        for &c in &pts {
                            let own = far(c, c, half, b, still);
                            for &q in &pts {
                                assert!(own <= far(q, c, half, b, still), "{c:?} is nearer {q:?} than itself in {b:?}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_depth_read_until_past_a_level_is_past_it_or_the_whole() {
        // A ball's surface through boxes of a grid, as a search leaves them about a contact: the most depth read
        // to the end, in either order, and read only until past a level, which is past it or the same.
        let mut g = Graph::new();
        let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
        let (xx, yy, zz) = (g.mul(x, x), g.mul(y, y), g.mul(z, z));
        let (r2, hundred) = (g.add(xx, yy), g.constant(100.0));
        let r2 = g.add(r2, zz);
        let ball = g.sub(r2, hundred);
        let ball = Arc::new(Tape::new(&g, ball));
        let ctx = Ctx::new(0.0, vec![]);
        let q = Empty::new(0.01, ([-12.0; 3], [12.0; 3]), ([-12.0; 3], [12.0; 3]), &ctx, &ball, 0.05);
        let side = 24.0 / 9.0;
        let nodes: Vec<search::Node<Pieces>> = (0..9 * 9 * 9)
            .map(|i| [i % 9, i / 9 % 9, i / 81].map(|j| I::new(-12.0 + side * j as f64, -12.0 + side * (j + 1) as f64)))
            .filter(|&b| {
                let r = eval_interval(&ball, &ctx, b, None);
                !r.clear_of_surface() && !r.all_inside()
            })
            .map(|b| search::Node { b, ctx: Arc::new(ctx.clone()), state: (Kept::of(&ball), Kept::of(&ball), None) })
            .collect();
        let left: Vec<&search::Node<Pieces>> = nodes.iter().collect();
        let whole = q.attained(&left, f64::INFINITY);
        assert!(whole > 0.0 && whole.is_finite(), "{whole} over {} boxes", left.len());
        assert_eq!(q.attained(&left.iter().rev().copied().collect::<Vec<_>>(), f64::INFINITY), whole, "the order changed the most");
        for past in [0.0, 0.5 * whole, whole, 2.0 * whole] {
            let read = q.attained(&left, past);
            match whole <= past {
                true => assert_eq!(read, whole, "within {past}"),
                false => assert!(past < read && read <= whole, "{read} read until past {past}, of {whole}"),
            }
        }
    }

    #[test]
    fn deepening_a_witness_stops_at_the_deadline() {
        let mut g = Graph::new();
        let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
        let (xx, yy, zz) = (g.mul(x, x), g.mul(y, y), g.mul(z, z));
        let (r2, hundred) = (g.add(xx, yy), g.constant(100.0));
        let r2 = g.add(r2, zz);
        let ball = g.sub(r2, hundred);
        let tape = Tape::new(&g, ball);
        let ctx = Ctx::new(0.0, vec![]);
        let q = Empty::new(0.0, ([-20.0; 3], [20.0; 3]), ([-20.0; 3], [20.0; 3]), &ctx, &tape, 1.0);
        // r^2 - 100 at x = 9.9 is -1.99; the first step, 1.99 down the gradient, lands inside at x = 7.91.
        let start = ([9.9, 0.0, 0.0], 9.9 * 9.9 - 100.0);
        let stops_at = |n: usize| {
            let checks = std::cell::Cell::new(0);
            move || {
                checks.set(checks.get() + 1);
                assert!(checks.get() <= n, "read on after the deadline");
                checks.get() == n
            }
        };
        let (mut at, mut value) = start;
        // Already passed: exits at the first stop check without updating the witness.
        deepen(&tape, &ctx, (0.0, &[]), &q, &mut at, &mut value, &stops_at(1));
        assert_eq!((at, value), start, "stops at the first check past the deadline");
        // Checks: before the gradient (1), at the top of the halving loop (2), before the first candidate (3),
        // and after it (4). Passing during that read rejects the deeper candidate and stops before another gradient.
        deepen(&tape, &ctx, (0.0, &[]), &q, &mut at, &mut value, &stops_at(4));
        assert_eq!((at, value), start, "a candidate read as the deadline passed is not taken");
        deepen(&tape, &ctx, (0.0, &[]), &q, &mut at, &mut value, &stops_at(5));
        assert!(value < start.1 && at[0] < 9.0, "the candidate read before the deadline is taken: {at:?} {value}");
        let (mut at, mut value) = start;
        deepen(&tape, &ctx, (0.0, &[]), &q, &mut at, &mut value, &|| false);
        assert!(value < start.1, "{value}");

        // Infinite witness value (`x - 1e308 - 1e308` gives `-inf` with finite gradient): must not spin.
        let mut g_inf = Graph::new();
        let gx = g_inf.var(Var::X);
        let big = g_inf.constant(1e308);
        let s1 = g_inf.sub(gx, big);
        let s2 = g_inf.sub(s1, big);
        let tape_inf = Tape::new(&g_inf, s2);
        let q_inf = Empty::new(0.0, ([-20.0; 3], [20.0; 3]), ([-20.0; 3], [20.0; 3]), &ctx, &tape_inf, 1.0);
        let (mut at_inf, mut val_inf) = ([0.0, 0.0, 0.0], f64::NEG_INFINITY);
        let checks = std::cell::Cell::new(0usize);
        deepen(&tape_inf, &ctx, (0.0, &[]), &q_inf, &mut at_inf, &mut val_inf, &|| {
            checks.set(checks.get() + 1);
            assert!(checks.get() <= 2000, "deepen spun on infinite witness value");
            false
        });
        assert_eq!(val_inf, f64::NEG_INFINITY);

        // Subnormal region scale (`2e-320`) where `1e-9 * scale` rounds to `0.0`: use `tape_inf`
        // (finite nonzero gradient `(1, 0, 0)`, value `-inf` so no candidate improves it) so
        // `deepen` genuinely enters the halving loop and must exit cleanly when `step` reaches `0.0`.
        let q_tiny = Empty::new(0.0, ([-1e-320; 3], [1e-320; 3]), ([-1e-320; 3], [1e-320; 3]), &ctx, &tape_inf, 1.0);
        let (mut at_tiny, mut val_tiny) = ([0.0, 0.0, 0.0], f64::NEG_INFINITY);
        let tiny_checks = std::cell::Cell::new(0usize);
        deepen(&tape_inf, &ctx, (0.0, &[]), &q_tiny, &mut at_tiny, &mut val_tiny, &|| {
            tiny_checks.set(tiny_checks.get() + 1);
            assert!(tiny_checks.get() <= 2000, "deepen spun on subnormal region scale");
            false
        });
        assert!(tiny_checks.get() > 2, "subnormal-scale test must enter the halving loop");
        assert_eq!((at_tiny, val_tiny), ([0.0, 0.0, 0.0], f64::NEG_INFINITY));
    }
}
