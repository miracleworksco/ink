use ink_core::V3;
use ink_core::eval::{Ctx, SpatialIntervals, eval_interval, eval_point, eval_points};
use ink_core::interval::I;
use ink_core::sign::inside;
use ink_core::tape::Tape;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Cover {
    pub tol: f64,
    pub region: [I; 3],
    pub asked: [I; 3],
    pub sign: f64,
    pub read: [bool; 3],
    pub still: [bool; 3],
}

impl Cover {
    pub(crate) fn grown(&self, b: [I; 3]) -> [I; 3] {
        std::array::from_fn(|k| I::new((b[k].lo - self.tol).next_down().max(self.asked[k].lo), (b[k].hi + self.tol).next_up().min(self.asked[k].hi)))
    }

    pub(crate) fn covered<'w>(
        &self,
        sub: &Tape,
        wide: &dyn Fn() -> &'w Tape,
        out: &dyn Fn(I, &Ctx, [I; 3]) -> bool,
        ctx: &Ctx,
        b: [I; 3],
        side: V3,
        pts: &[V3],
        v: &[f64],
    ) -> bool {
        if self.tol == 0.0 {
            return false;
        }
        let (tol, sign) = (self.tol, self.sign);
        let outside = |x: f64| if sign > 0.0 { !inside(x) } else { inside(-x) };
        let grown = self.grown(b);
        let (read, still) = (self.read, self.still);
        let within = |p: &V3, r: &[I; 3]| (0..3).all(|k| r[k].contains(p[k]));
        let near_to = |q: V3, c: V3, half: V3, b: [I; 3]| far_within(q, c, half, b, still, tol);
        let side: V3 = std::array::from_fn(|k| if still[k] { 0.0 } else { side[k] });
        // Even the finest grid below has half sides of side / 8.
        if side.iter().any(|&s| s / 8.0 > tol) {
            return false;
        }
        // A column needs air at every height in b. Only a transverse step can
        // take the entire column past the domain.
        let past = |q: &V3| (0..3).any(|k| !still[k] && read[k] && !(self.asked[k].contains(q[k]) && self.region[k].contains(q[k])));
        let shown = |q: &V3, slots: &mut SpatialIntervals<'_>| -> bool {
            let at: [I; 3] = std::array::from_fn(|k| if still[k] { b[k] } else { I::point(q[k]) });
            let r = if within(q, &b) {
                slots.eval(at)
            } else if past(q) {
                return true;
            } else if within(q, &grown) {
                eval_interval(wide(), ctx, at, None)
            } else {
                return false;
            };
            out(r, ctx, at)
        };
        // The steps are guesses; the check is not.
        let near = |c: V3, x: f64, half: V3, slots: &mut SpatialIntervals<'_>| -> Option<V3> {
            if outside(x) && near_to(c, c, half, b) && shown(&c, slots) {
                return Some(c);
            }
            // 0.99: room for `far`'s rounding.
            let reach = 0.99 * (tol - ink_core::interval::norm(std::array::from_fn(|k| if still[k] { 0.0 } else { half[k] })));
            if !(reach > 0.0) {
                return None;
            }
            let g = ink_core::eval::eval_grad(sub, ctx, c);
            let [gx, gy, gz] = std::array::from_fn(|k| if still[k] { 0.0 } else { sign * g[k + 1] });
            // A slope 0 or not finite gives NaN points, which no test below takes as near or outside.
            let n = (gx * gx + gy * gy + gz * gz).sqrt();
            let step = ((-x / n).max(0.0) * 1.01 + 0.01 * reach).min(reach);
            let up = [gx / n, gy / n, gz / n];
            let axis = |k: usize, s: f64| -> V3 { std::array::from_fn(|a| if a == k { s } else { 0.0 }) };
            let ways = [
                (up, step),
                (up, reach),
                (up.map(|u| -u), reach),
                (axis(0, 1.0), reach),
                (axis(0, -1.0), reach),
                (axis(1, 1.0), reach),
                (axis(1, -1.0), reach),
                (axis(2, 1.0), reach),
                (axis(2, -1.0), reach),
            ];
            // At a tooth corner the slope can point at another face of
            // the same solid. For small cells, also try the directions
            // halfway and a quarter of the way between adjacent axes.
            // Each must pass the same distance and whole-column checks.
            let oblique = (0..3).filter(|&k| !still[k] && !still[(k + 1) % 3]).flat_map(|k| {
                (1..16).filter(|i| i % 4 != 0).map(move |i| {
                    let (a, b) = (i as f64 * std::f64::consts::FRAC_PI_8).sin_cos();
                    let mut u = [0.0; 3];
                    u[k] = a;
                    u[(k + 1) % 3] = b;
                    (u, reach)
                })
            });
            let small = half.iter().all(|&h| h <= tol / 8.0);
            ways.into_iter()
                .chain(small.then_some(oblique).into_iter().flatten())
                .filter(|(u, _)| (0..3).all(|k| !still[k] || u[k] == 0.0))
                .map(|(u, s)| [c[0] + s * u[0], c[1] + s * u[1], c[2] + s * u[2]])
                .filter(|q| q.iter().all(|x| x.is_finite()))
                .find(|q| {
                    near_to(*q, c, half, b) && (past(q) || within(q, &grown) && outside(sign * eval_point(if within(q, &b) { sub } else { wide() }, ctx, *q))) && shown(q, slots)
                })
        };
        let mut slots = SpatialIntervals::new(sub, ctx);
        let n = (side.iter().fold(0.0f64, |m, &x| m.max(x)) * 3f64.sqrt() / (2.0 * tol)).ceil().max(1.0);
        if n < 4.0 {
            let n = n as usize;
            let part: V3 = side.map(|x| x / n as f64);
            let mut grid = Vec::with_capacity(n * n * n);
            for a in 0..n {
                for c in 0..n {
                    for d in 0..n {
                        grid.push([b[0].lo + part[0] * (d as f64 + 0.5), b[1].lo + part[1] * (c as f64 + 0.5), b[2].lo + part[2] * (a as f64 + 0.5)]);
                    }
                }
            }
            let mut g = Vec::new();
            eval_points(sub, ctx, &grid, &mut g);
            g.iter_mut().for_each(|x| *x *= sign);
            let half = part.map(|x| 0.5 * x);
            if grid.iter().zip(&g).all(|(q, &x)| near(*q, x, half, &mut slots).is_some()) {
                return true;
            }
        }
        let v: Vec<f64> = v.iter().map(|x| sign * x).collect();
        let centre: V3 = std::array::from_fn(|k| 0.5 * b[k].lo + 0.5 * b[k].hi);
        let mut order: Vec<usize> = (0..pts.len()).filter(|&k| outside(v[k])).collect();
        let d2 = |k: usize| (0..3).map(|a| (pts[k][a] - centre[a]).powi(2)).sum::<f64>();
        order.sort_by(|&i, &j| d2(i).total_cmp(&d2(j)));
        let half: V3 = side.map(|x| 0.125 * x);
        let mut out: Vec<Option<bool>> = vec![None; pts.len()];
        let mut shown_pts: Vec<V3> = Vec::new();
        let mut deepest: Vec<usize> = (0..pts.len()).collect();
        deepest.sort_by(|&i, &j| v[i].total_cmp(&v[j]));
        deepest.into_iter().all(|j| {
            if shown_pts.iter().any(|&q| near_to(q, pts[j], half, b)) {
                return true;
            }
            let sample = std::iter::once(j)
                .chain(order.iter().copied().filter(|&k| k != j))
                .find(|&k| outside(v[k]) && near_to(pts[k], pts[j], half, b) && *out[k].get_or_insert_with(|| shown(&pts[k], &mut slots)));
            match sample.map(|k| pts[k]).or_else(|| near(pts[j], v[j], half, &mut slots)) {
                Some(q) => {
                    shown_pts.push(q);
                    true
                }
                None => false,
            }
        })
    }
}

pub(super) fn far(q: V3, c: V3, half: V3, b: [I; 3], still: [bool; 3]) -> f64 {
    ink_core::interval::norm(far_along(q, c, half, b, still))
}

fn far_along(q: V3, c: V3, half: V3, b: [I; 3], still: [bool; 3]) -> V3 {
    std::array::from_fn(|k| {
        if still[k] {
            return 0.0;
        }
        let ulps = 16.0 * f64::EPSILON * c[k].abs().max(q[k].abs()).max(b[k].lo.abs()).max(b[k].hi.abs());
        ((q[k] - c[k]).abs().next_up() + half[k] + ulps).next_up().next_up()
    })
}

/// `far(..) <= tol`: the norm is at least each side's reach, so one past `tol` answers
/// with no norm taken.
fn far_within(q: V3, c: V3, half: V3, b: [I; 3], still: [bool; 3], tol: f64) -> bool {
    // Even before the rounding margin, most previous samples are too
    // far along one axis. Only rejection uses this cheaper distance.
    if (0..3).any(|k| !still[k] && (q[k] - c[k]).abs() + half[k] > tol) {
        return false;
    }
    let along = far_along(q, c, half, b, still);
    !along.iter().any(|&x| x > tol) && ink_core::interval::norm(along) <= tol
}

#[test]
fn a_quick_distance_rejection_preserves_the_rounded_boundary() {
    let b = [I::new(1e9, 1e9 + 1.0), I::new(-4.0, 4.0), I::new(-0.5, 0.5)];
    let half = b.map(|i| (i.hi - i.lo) / 8.0);
    let c = b.map(|i| i.mid());
    for mask in 0..8 {
        let still = std::array::from_fn(|k| mask & (1 << k) != 0);
        for q in [c, b.map(|i| i.lo), [c[0], 0.0, -2.0]] {
            let d = far(q, c, half, b, still);
            assert!(far_within(q, c, half, b, still, d));
            assert!(!far_within(q, c, half, b, still, d.next_down()));
        }
    }
}

#[test]
fn a_slanted_band_can_have_a_different_slope_inside() {
    use crate::query::proof::box_samples;
    use crate::test_fields::{B, at};
    use ink_core::graph::{BinOp, UnOp, Var};

    // The second field is strictly negative. It changes the slope inside
    // the band but leaves the faces at 0.6 x + 0.8 y = ±width.
    let covered = |width| {
        let mut g = B::new();
        let (x, y, a, b) = (g.v(Var::X), g.v(Var::Y), g.c(0.6), g.c(0.8));
        let (u, v) = (g.bin(BinOp::Mul, a, x), g.bin(BinOp::Mul, b, y));
        let along = g.bin(BinOp::Add, u, v);
        let across = g.bin(BinOp::Sub, u, v);
        let band = g.slab(along, 0.0, width);
        let dip = g.slab(across, 0.0, -0.01);
        let dip = g.un(UnOp::Neg, dip);
        let f = g.bin(BinOp::Max, band, dip);
        let tape = g.tape(f);
        let region = [I::new(-1.0, 1.0); 3];
        let cell = [I::new(-0.0125, 0.0125); 3];
        let cover = Cover { tol: 0.05, region, asked: region, sign: 1.0, read: tape.space_read(), still: [false, false, true] };
        let ctx = at(0.0);
        let pts = box_samples(cell, 4);
        let mut values = Vec::new();
        eval_points(&tape, &ctx, &pts, &mut values);
        cover.covered(&tape, &|| &tape, &|r, _, _| r.none_inside(), &ctx, cell, [0.025; 3], &pts, &values)
    };
    assert!(covered(0.043));
    assert!(!covered(0.051));
}
