//! One ray's stretch judged by the field's rate along it, and a crossing polished to rounding.

use ink_core::V3;
use ink_core::eval::{Ctx, eval_grad};
use ink_core::interval::{G, I, add_o, lipschitz, meet, mul_o};
use ink_core::sign::{SOLID, inside};
use ink_core::tape::Tape;
use ink_core::v3::dot;

/// The field's rate of change along the unit direction `d` over a box: its partials' bounds
/// dotted with `d`, within its Lipschitz bound.
pub(super) fn rate_along(g: &G, d: V3) -> I {
    let r = (0..3).fold(I::point(0.0), |s, i| add_o(s, mul_o(g.d[i], I::point(d[i]))));
    // `d` is a unit vector to rounding.
    let l = lipschitz(g) * (1.0 + 1e-12);
    if l.is_finite() { meet(r, I::new(-l, l)) } else { r }
}

/// Whether a stretch whose field changes at `rate` along it, `fa` and `fb` at its ends, is in
/// material for one run at most: a field that never falls (or never rises) along it changes
/// sign once at most. One that may be flat throughout is trusted so only where both ends are
/// off the surface, so a ray along a face is still traced.
pub(super) fn monotonic(rate: I, fa: f64, fb: f64) -> bool {
    let off = |v: f64| v != 0.0 && v != SOLID;
    rate.lo.is_finite() && rate.hi.is_finite() && (rate.lo > 0.0 || rate.hi < 0.0 || ((rate.lo >= 0.0 || rate.hi <= 0.0) && off(fa) && off(fb)))
}

/// Where in a stretch with its ends on one side of the surface a crossing can be: to cross and
/// come back the field must reach zero, which from either end's value its rate allows only so
/// far in. None where those overlap: no crossing at all.
pub(super) fn window(rate: I, a: (f64, f64), b: (f64, f64)) -> Option<(f64, f64)> {
    // The values are rounded; so is the step taken from them.
    const SAFE: f64 = 1.0 - 1e-9;
    // The least distance from an end of value `v` to a zero when the field moves toward zero
    // at most `r` per unit.
    let room = |v: f64, r: f64| {
        if v == 0.0 {
            0.0
        } else if r > 0.0 {
            v.abs() / r * SAFE
        } else {
            f64::INFINITY
        }
    };
    // In material the field must rise to leave it; out of it, fall to enter.
    let (from_a, from_b) = if inside(a.1) { (rate.hi, -rate.lo) } else { (-rate.lo, rate.hi) };
    let lo = (a.0 + room(a.1, from_a)).max(a.0);
    let hi = (b.0 - room(b.1, from_b)).min(b.0);
    (lo < hi).then_some((lo, hi))
}

/// The field's unit gradient at a point, where it has one.
pub(super) fn normal(tape: &Tape, ctx: &Ctx, w: V3) -> Option<[f32; 3]> {
    let g = eval_grad(tape, ctx, w);
    let n = [g[1], g[2], g[3]];
    let l = dot(n, n).sqrt();
    (l > 1e-12 && l.is_finite()).then(|| n.map(|x| (x / l) as f32))
}

/// The crossing between two points of a ray whose values differ in sign: false position with
/// Illinois' halving, bisecting after three steps running that each leave more than half the
/// bracket, and whenever the steps taken outrun one and a half times the halvings the bracket
/// has had (so no field takes much more than bisection would). The end returned is on `b`'s
/// side of the surface.
///
/// A value of exactly zero is the surface itself (a seam's zero reads `SOLID`): it is returned
/// where it is on `b`'s side, else the point a few roundings past it toward `b` where that is.
/// A plane's first false-position step lands on its zero, which bisection would otherwise have
/// approached from one side for the remaining fifty-odd halvings.
///
/// Beside a zero found inside material (`SOLID`: a seam, where two faces of a union meet flush)
/// the crossing is placed to `zeros` and no finer: `ink_core::sign::at` judges a zero over a cube
/// that size about it, so within it of a face a seam's zero reads as air, and where the two part
/// is known to that and no better. Each step inside it asked the kernel again, and proved the
/// air beside by cones: a section cut along a seam spent four fifths of its 11 s there,
/// polishing its 16,384 area chords' ends from 4e-8 mm to rounding.
pub(super) fn root(f: &dyn Fn(f64) -> f64, (mut a, mut fa): (f64, f64), (mut b, mut fb): (f64, f64), zeros: f64) -> f64 {
    let side = inside(fb);
    let (mut kept, mut slow) = (0i8, 0u8);
    // Whether each end is a seam's zero (Illinois' halving scales its value, never its point).
    let seam = |v: f64| v == ink_core::sign::SOLID;
    let (mut za, mut zb) = (seam(fa), seam(fb));
    let w0 = b - a;
    for n in 0..200 {
        let (w, mid) = (b - a, 0.5 * (a + b));
        let tol = 4.0 * f64::EPSILON * a.abs().max(b.abs()).max(1e-6);
        if mid <= a || mid >= b || w <= tol || (za || zb) && w <= zeros {
            break;
        }
        let lagging = n as f64 >= 1.5 * (w0 / w).log2() + 8.0;
        let m = if slow >= 3 || lagging || za || zb || !(fa - fb).is_finite() || fa == fb {
            mid
        } else {
            let s = a + w * (fa / (fa - fb));
            if s <= a {
                a.next_up()
            } else if s >= b {
                b.next_down()
            } else {
                s
            }
        };
        let m = if m > a && m < b { m } else { mid };
        let fm = f(m);
        if fm == 0.0 {
            if inside(fm) == side {
                return m;
            }
            let past = (m + (4.0 * f64::EPSILON * m.abs().max(1e-6)).max(f64::MIN_POSITIVE)).min(b);
            if past >= b {
                return b;
            }
            let fp = f(past);
            if inside(fp) == side {
                return past;
            }
            (a, fa, za, kept, slow) = (past, fp, seam(fp), 0, 0);
            continue;
        }
        if inside(fm) == side {
            (b, fb, zb) = (m, fm, seam(fm));
            if kept == -1 {
                fa *= 0.5;
            }
            kept = -1;
        } else {
            (a, fa, za) = (m, fm, seam(fm));
            if kept == 1 {
                fb *= 0.5;
            }
            kept = 1;
        }
        slow = if m == mid || b - a <= 0.5 * w { 0 } else { slow + 1 };
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_bracketed_root_is_polished_to_rounding() {
        let f = |t: f64| 2.0 - t * t;
        let t = root(&f, (0.0, f(0.0)), (3.0, f(3.0)), 1e-9);
        assert!((t - 2f64.sqrt()).abs() < 1e-14, "{t}");
        assert!(inside(f(t)));
    }

    /// The values a root takes to polish, and where it lands.
    fn counted(f: &dyn Fn(f64) -> f64, a: f64, b: f64) -> (f64, usize) {
        let n = Cell::new(0);
        let g = |t: f64| {
            n.set(n.get() + 1);
            f(t)
        };
        let t = root(&g, (a, f(a)), (b, f(b)), 1e-9);
        (t, n.get())
    }

    #[test]
    fn a_plane_s_root_is_its_zero_in_a_step_or_two() {
        // Out of material into it, and out of it: false position lands on the zero at once.
        let (t, n) = counted(&|t| 2.5 - t, 0.0, 3.0);
        assert!(t > 2.5 && t - 2.5 < 1e-14 && inside(2.5 - t) && n <= 2, "{t} {n}");
        let (t, n) = counted(&|t| t - 2.5, 0.0, 3.0);
        assert!(t == 2.5 && n <= 2, "{t} {n}");
        // A zero landed on beside the bracket's far end.
        let (t, n) = counted(&|t: f64| if t < 1.0 { 1.0 - t } else { 0.0f64.min(1.0 - t) - (t - 1.0) }, 0.0, 2.0);
        assert!(t > 1.0 && t - 1.0 < 1e-14 && n <= 6, "{t} {n}");
        // A tilted non-dyadic plane where f(t) skips exact 0.0 across adjacent floats: secant
        // clamping to `next_up`/`next_down` must still converge in a few steps, not ~45 bisections.
        let dz = -1.0 / 3.0_f64.sqrt();
        let (t, n) = counted(&|t| (200.0 + t * dz) - 113.6002, 148.0, 151.0);
        let want = (113.6002 - 200.0) / dz;
        assert!((t - want).abs() < 1e-12 && inside((200.0 + t * dz) - 113.6002) && n <= 6, "{t} {want} {n}");
    }

    #[test]
    fn a_curved_root_is_polished_in_a_few_steps() {
        // A ray through a ball off its centre, and a cubic flat at its root's side.
        for (f, a, b, want) in [
            (&(|t: f64| (t * t + 1.0).sqrt() - 2.0) as &dyn Fn(f64) -> f64, 0.0, 3.0, 3f64.sqrt()),
            (&|t: f64| 4.0 - (t * t + 1.0).sqrt(), 0.0, 5.0, 15f64.sqrt()),
            (&|t: f64| t * t * t - 0.001, -1.0, 2.0, 0.1),
        ] {
            let (t, n) = counted(f, a, b);
            // Bisection took 49 to 56.
            assert!((t - want).abs() < 1e-14 * want.abs().max(1.0) && inside(f(t)) == inside(f(b)) && n <= 24, "{t} {want} {n}");
        }
        // A jump, where false position only creeps: bisection's count and a little more.
        let (t, n) = counted(&|t: f64| if t < 0.31 { 100.0 } else { -1.0 }, 0.0, 1.0);
        assert!((t - 0.31).abs() < 1e-14 && n <= 90, "{t} {n}");
    }

    #[test]
    fn a_stretch_that_only_rises_or_falls_crosses_once_at_most() {
        let r = |lo, hi| I::new(lo, hi);
        assert!(monotonic(r(0.0, 1.0), -1.0, 1.0) && monotonic(r(-1.0, 0.0), 1.0, 1.0) && monotonic(r(0.5, 1.0), 0.0, 1.0));
        assert!(!monotonic(r(-1.0, 1.0), -1.0, 1.0) && !monotonic(r(0.0, f64::INFINITY), -1.0, 1.0));
        // Flat where it may be on the surface throughout: a ray along a face.
        assert!(!monotonic(r(0.0, 0.0), 0.0, 0.0) && !monotonic(r(0.0, 1.0), SOLID, 1.0) && monotonic(r(0.0, 0.0), 1.0, 1.0));
    }

    #[test]
    fn a_crossing_is_only_where_the_rate_lets_the_field_reach_zero() {
        let r = I::new(-1.0, 2.0);
        // Out of material at both ends: falling at 1 from 0.25, rising back at 2 to 0.5.
        let (lo, hi) = window(r, (0.0, 0.25), (1.0, 0.5)).unwrap();
        assert!((lo - 0.25).abs() < 1e-9 && lo <= 0.25 && (hi - 0.75).abs() < 1e-9 && hi >= 0.75, "{lo} {hi}");
        // In material: rising at 2 from -0.5, falling back at 1 to -0.25.
        let (lo, hi) = window(r, (0.0, -0.5), (1.0, -0.25)).unwrap();
        assert!((lo - 0.25).abs() < 1e-9 && (hi - 0.75).abs() < 1e-9, "{lo} {hi}");
        assert!(window(r, (0.0, 0.6), (1.0, 0.9)).is_none());
        assert!(window(I::new(0.0, 2.0), (0.0, 0.1), (1.0, 0.1)).is_none());
        assert_eq!(window(I::ENTIRE, (0.0, 0.1), (1.0, 0.1)), Some((0.0, 1.0)));
        assert_eq!(window(r, (0.0, 0.0), (1.0, 0.0)), Some((0.0, 1.0)));
    }
}
