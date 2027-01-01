//! Numbers over a short interval of the motion as polynomials in its share of
//! it, with a bound on all that they leave out. A jet knows a number's rate
//! alone, so its bound on a sum of many arcs only falls as the square of the
//! interval: a wire's length, which hardly changes however far the wire goes,
//! took hundreds of cells to bound. Here what the arcs give each other
//! cancels term by term, and one cell does.
use super::{Calc, DEGREE, Jet, Stretch, sub_o};
use ink_core::interval::{I, mul_up, sqrt_up};

/// Terms kept: up to the seventh power.
const N: usize = 8;
/// Over what the terms of one operation round by, as a share of their size:
/// none sums more than two dozen products.
const ROUND: f64 = 64. * f64::EPSILON;
/// Over what the few sums and products of a bound itself round by, and what they lose under the least normal number.
const PAD: f64 = 1. + 1e-12;
const LEAST: f64 = 1e-290;
/// The most terms of a turn's series.
const TURNS: usize = 32;

/// sum of c[k] u^k over u in [-1, 1], give or take r. One with no bound has r NaN or infinite, and so has all made of it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Series {
    c: [f64; N],
    r: f64,
}

impl Series {
    const UNKNOWN: Series = Series { c: [0.; N], r: f64::INFINITY };

    fn constant(x: f64) -> Self {
        let mut c = [0.; N];
        c[0] = x;
        Self { c, r: 0. }
    }

    /// A number known at the middle, and its rate by half the interval.
    pub(super) fn of(jet: Jet) -> Self {
        let mut c = [0.; N];
        (c[0], c[1]) = (jet.m.mid(), jet.d.mid());
        // By the whole of each width, for a middle is rounded.
        Self { c, r: ((jet.m.hi - jet.m.lo) + (jet.d.hi - jet.d.lo)) * PAD }
    }

    fn size(&self) -> f64 {
        self.c.iter().map(|c| c.abs()).sum()
    }

    /// The most it is from its first term.
    fn sway(&self) -> f64 {
        (self.c[1..].iter().map(|c| c.abs()).sum::<f64>() + self.r) * PAD
    }

    /// All it takes. Its square term only goes one way.
    pub(super) fn range(&self) -> I {
        let half = 0.5 * self.c[2];
        let sway = self.sway() - half.abs();
        let sway = (sway + ROUND * (self.size() + self.r)) * PAD + LEAST;
        let at = self.c[0] + half;
        if sway.is_finite() && at.is_finite() { sub_o(I::point(at), I::new(-sway, sway)) } else { I::ENTIRE }
    }
}

/// Of a / b, its own first terms: no bound is taken from how they are found.
fn quotient(a: &[f64; N], b: &[f64; N]) -> [f64; N] {
    let (mut q, per) = ([0.; N], 1. / b[0]);
    for k in 0..N {
        let known: f64 = (0..k).map(|i| q[i] * b[k - i]).sum();
        q[k] = (a[k] - known) * per;
    }
    q
}

/// The least of a series known to be over 0, or 0.
fn least(b: &Series) -> f64 {
    let low = b.c[0] - b.sway();
    if low > 0. && low.is_finite() { low * (1. - 1e-12) - ROUND * b.c[0] } else { 0. }
}

pub(super) struct Terms;

impl Calc for Terms {
    type N = Series;
    fn lit(&mut self, x: f64) -> Series {
        Series::constant(x)
    }
    fn add(&mut self, a: Series, b: Series) -> Series {
        let c = std::array::from_fn(|k| a.c[k] + b.c[k]);
        let s = Series { c, r: 0. };
        Series { c, r: (a.r + b.r + f64::EPSILON * s.size()) * PAD }
    }
    fn sub(&mut self, a: Series, b: Series) -> Series {
        self.add(a, Series { c: b.c.map(|c| -c), r: b.r })
    }
    fn mul(&mut self, a: Series, b: Series) -> Series {
        let mut c = [0.; N];
        let (sizes, mut past) = ([a.size(), b.size()], 0.);
        // What of b each term of a takes past the last power.
        let mut tail = 0.;
        for i in 0..N {
            for j in 0..N - i {
                c[i + j] += a.c[i] * b.c[j];
            }
            past += a.c[i].abs() * tail;
            tail += b.c[N - 1 - i].abs();
        }
        let [p, q] = sizes;
        Series { c, r: (past + p * b.r + q * a.r + a.r * b.r + ROUND * p * q) * PAD + LEAST }
    }
    fn div(&mut self, a: Series, b: Series) -> Series {
        if b.c[0] < 0. {
            let less = |s: Series| Series { c: s.c.map(|c| -c), r: s.r };
            return self.div(less(a), less(b));
        }
        let low = least(&b);
        if !(low > 0.) {
            return Series::UNKNOWN;
        }
        // Whatever q is, a / b - q = (a - q b) / b.
        let q = Series { c: quotient(&a.c, &b.c), r: 0. };
        let back = self.mul(q, b);
        let left = self.sub(a, back);
        Series { c: q.c, r: (left.size() + left.r) / low * PAD + LEAST }
    }
    fn sqrt(&mut self, a: Series) -> Series {
        if !(least(&a) > 0.) {
            return Series::UNKNOWN;
        }
        let mut c = [0.; N];
        c[0] = a.c[0].sqrt();
        let per = 0.5 / c[0];
        for k in 1..N {
            let known: f64 = (1..k).map(|i| c[i] * c[k - i]).sum();
            c[k] = (a.c[k] - known) * per;
        }
        let s = Series { c, r: 0. };
        let low = least(&s);
        if !(low > 0.) {
            return Series::UNKNOWN;
        }
        // Whatever s is over 0, sqrt a - s = (a - s^2) / (sqrt a + s).
        let back = self.mul(s, s);
        let left = self.sub(a, back);
        Series { c, r: (left.size() + left.r) / low * PAD + LEAST }
    }
    fn slew(&mut self, q: Series) -> Series {
        // 1 - q / 3 + q^2 / 5 - ..: for q of 0 or more, its terms' signs turn
        // about, and what is left out is under the first of it. As a
        // tangent squared it is 0 or more, whatever its own bound says.
        let most = (q.size() + q.r) * PAD;
        let mut power = most;
        let Some(terms) = (1..TURNS).find(|&n| {
            let small = power < 1e-13 * (2 * n + 1) as f64;
            power *= most;
            small
        }) else {
            return Series::UNKNOWN;
        };
        let left = libm::pow(most, terms as f64) * PAD / (2 * terms + 1) as f64;
        let term = |k: usize| (if k.is_multiple_of(2) { 1. } else { -1. }) / (2 * k + 1) as f64;
        let mut sum = Series::constant(term(terms - 1));
        for k in (0..terms - 1).rev() {
            sum = self.mul(sum, q);
            sum = self.add(sum, Series::constant(term(k)));
        }
        // (Each term is itself rounded, by half an ulp of no more than 1.)
        Series { c: sum.c, r: (sum.r + left + f64::EPSILON * terms as f64 * most.max(1.)) * PAD }
    }
}

/// A stretch's Chebyshev polynomials about the middle of a cell, in the
/// cell's own share, and what each may be off by.
pub(super) struct Basis {
    terms: [[f64; DEGREE + 1]; DEGREE + 1],
    off: [f64; DEGREE + 1],
}

impl Basis {
    pub(super) fn new(s: &Stretch, mid: f64, half: f64) -> Self {
        let x = s.share(mid);
        let r = 2. * (half / (s.b - s.a));
        let mut terms = [[0.; DEGREE + 1]; DEGREE + 1];
        let (mut size, mut off) = ([1.; DEGREE + 1], [0.; DEGREE + 1]);
        terms[0][0] = 1.;
        (terms[1][0], terms[1][1]) = (x, r);
        let wide = x.abs() + r;
        (size[1], off[1]) = (wide, ROUND * wide.max(1.));
        for j in 2..=DEGREE {
            for k in 0..=DEGREE {
                let on = if k > 0 { r * terms[j - 1][k - 1] } else { 0. };
                terms[j][k] = 2. * (x * terms[j - 1][k] + on) - terms[j - 2][k];
            }
            // With every sign for the worst: more than the terms are, and than their rounding.
            size[j] = 2. * wide * size[j - 1] + size[j - 2];
            off[j] = (2. * wide * off[j - 1] + off[j - 2] + ROUND * (size[j] + 2. * size[j - 1])) * PAD;
        }
        Self { terms, off }
    }

    /// The number with these coefficients.
    pub(super) fn sum(&self, k: &[f64; DEGREE + 1]) -> Series {
        let mut all = [0.; DEGREE + 1];
        let (mut size, mut r) = (0., 0.);
        for (j, k) in k.iter().enumerate() {
            for (all, t) in all.iter_mut().zip(&self.terms[j]) {
                *all += k * t;
                size += (k * t).abs();
            }
            r += k.abs() * self.off[j];
        }
        r += all[N..].iter().map(|c| c.abs()).sum::<f64>() + ROUND * size;
        Series { c: std::array::from_fn(|i| all[i]), r: r * PAD + LEAST }
    }
}

/// The most its square root is.
pub(super) fn root(s: &Series) -> f64 {
    let hi = s.range().hi;
    if hi.is_finite() { sqrt_up(hi.max(0.)) } else { f64::INFINITY }
}

/// The most half the root of `turned` is of `way`.
pub(super) fn rate(turned: &Series, way: &Series) -> f64 {
    let low = way.range().lo;
    if low > 0. { (mul_up(0.5, root(turned)) / low).next_up() } else { f64::INFINITY }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    /// A moment's own numbers.
    struct Plain;
    impl Calc for Plain {
        type N = f64;
        fn lit(&mut self, x: f64) -> f64 {
            x
        }
        fn add(&mut self, a: f64, b: f64) -> f64 {
            a + b
        }
        fn sub(&mut self, a: f64, b: f64) -> f64 {
            a - b
        }
        fn mul(&mut self, a: f64, b: f64) -> f64 {
            a * b
        }
        fn div(&mut self, a: f64, b: f64) -> f64 {
            a / b
        }
        fn sqrt(&mut self, a: f64) -> f64 {
            a.sqrt()
        }
        fn slew(&mut self, q: f64) -> f64 {
            slew(q)
        }
    }

    fn at(s: &Series, u: f64) -> f64 {
        s.c.iter().rev().fold(0., |sum, c| sum * u + c)
    }

    /// Numbers from -1 to 1 that only look like chance.
    fn chance() -> impl FnMut() -> f64 {
        let mut n = 0u64;
        move || {
            n += 1;
            let x = (n as f64 * 0.754_877_666_246_692_8).fract() + (n as f64 * n as f64 * 0.569_840_290_998_053_3).fract();
            x.fract() * 2. - 1.
        }
    }

    /// Whatever a and b are within their bounds, so is all that is made of them: at every moment, and to the ends of the bounds.
    #[test]
    fn a_series_holds_all_its_number_takes() {
        let mut next = chance();
        let mut known = 0;
        for round in 0..400 {
            // From hardly moving to going past 0, and known exactly or not.
            let (wide, give) = ([1e-9, 1e-3, 0.03, 0.2, 0.6][round % 5], [0., 1e-12, 1e-4, 0.05][round % 4]);
            let mut one = |over: f64| Series { c: std::array::from_fn(|k| if k == 0 { over + 0.5 * next() } else { wide * next() }), r: give };
            let (a, b, q) = (one(0.), one(1.5), one(0.));
            // The square of a tangent: 0 or more.
            let lean = Terms.mul(q, q);
            let c = &mut Terms;
            let made = [c.add(a, b), c.sub(a, b), c.mul(a, b), c.div(a, b), c.sqrt(b), c.slew(lean)];
            known += made.iter().filter(|s| s.r.is_finite()).count();
            for i in 0..=40 {
                let u = i as f64 / 20. - 1.;
                for (p, r) in [(-1., -1.), (-1., 1.), (1., -1.), (1., 1.), (0., 0.)] {
                    let (x, y, t) = (at(&a, u) + p * give, at(&b, u) + r * give, at(&q, u) + p * give);
                    let truth = [x + y, x - y, x * y, x / y, y.sqrt(), slew(t * t)];
                    for (k, (s, truth)) in made.iter().zip(truth).enumerate() {
                        if s.r.is_finite() {
                            assert!((at(s, u) - truth).abs() <= s.r + 1e-14, "{k} at {u}: {} and not {truth}, by {}", at(s, u), s.r);
                            assert!(s.range().lo - 1e-14 <= truth && truth <= s.range().hi + 1e-14, "{k} at {u}");
                        }
                    }
                }
            }
        }
        assert!(known > 1500, "{known} of 2400 are bounded at all");
    }

    /// A wire's length, bend and turning as series say them of a cell, against what they are at moments of it; and one cell is enough.
    #[test]
    fn a_cell_is_told_no_less_than_what_a_wire_does_in_it() {
        let mut g = Graph::new();
        let (t, zero, one, back, far) = (g.var(Var::T), g.constant(0.), g.constant(1.), g.constant(-1.), g.constant(90.));
        let reach = g.add(far, t);
        let ends = [(zero, one), (reach, back)].map(|(x, d)| End::new(&g, [[x, zero, zero], [d, zero, zero], [zero, one, zero]], 4.));
        let mut next = chance();
        // A bow that sways and lifts, some mm in all, on 24 joints.
        let shape = |u: f64, s: f64, k: usize| {
            let turn = std::f64::consts::PI * s;
            let (x, z) = (4. + (82. + u) * s, -(22. + 1.5 * u) * libm::sin(turn).powi(2));
            let y = (3. + 2. * u + 0.4 * u * u) * libm::sin(turn).powi(2);
            [x, y, z][k]
        };
        for (a, b) in [(0., 1.), (0.25, 0.5)] {
            let joints = 24;
            let sample = |u: f64| -> Vec<Vec<f64>> {
                let mut out = Vec::new();
                for j in 1..joints {
                    let s = j as f64 / joints as f64;
                    let p: V3 = std::array::from_fn(|k| shape(u, s, k));
                    let d = unit(std::array::from_fn(|k| shape(u, s + 1e-5, k) - shape(u, s - 1e-5, k)));
                    let row = unit(cross([0., 0., 1.], d));
                    out.extend([p, d, row].concat());
                }
                out.push(0.);
                vec![out]
            };
            let poses: [Vec<Vec<f64>>; DEGREE + 1] = std::array::from_fn(|j| sample(Stretch::node(a, b, j)));
            let stretch = Stretch::fit(a, b, poses.each_ref().map(|p| p.as_slice()));
            let drive = Drive { var: Var::T, lo: 0., hi: 1., at: 0., tol: (0., 0.) };
            let router = Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: 0.6, gap: 0., bend: 4., by_solid: true };
            for (from, to) in cells(a, b, 16) {
                let (mid, half, _) = halved(from, to);
                let over = drive.over(&router.ctx, from, to);
                let line = |length| Line { ends: ends.each_ref(), offset: 0., length, radius: 0.6, bend: 4. };
                let told = |length| Proof { router: &router, drive: &drive, lines: vec![line(length)], rows: true }.drawing(&stretch, mid, half, &over, |_| true).next().unwrap();
                // The drawing's own length at a moment, and its tightest bend.
                let real = |u: f64| {
                    let (basis, _) = stretch.basis(u);
                    let c = &mut Plain;
                    let port = |e: &End| {
                        let p = e.port(&drive.at(&router.ctx, u));
                        [p.point, p.exit, p.row]
                    };
                    let (first, last) = (tip(c, port(&ends[0]), 0., 4., false).1, tip(c, port(&ends[1]), 0., 4., true).1);
                    let mut all = vec![first];
                    let numbers = &stretch.wires[0];
                    for k in numbers[..numbers.len() - 1].as_chunks::<9>().0 {
                        let v = |i: usize| -> V3 { std::array::from_fn(|x| k[i + x].iter().zip(basis).map(|(k, t)| k * t).sum()) };
                        all.push(Joint { at: v(0), along: c.unit(v(3)) });
                    }
                    all.push(last);
                    let bows: Vec<_> = all.windows(2).flat_map(|j| bows(c, j[0], j[1])).collect();
                    (8. + bows.iter().map(|b| b.length).sum::<f64>(), bows.iter().map(|b| norm(b.k)).fold(0., f64::max), bows)
                };
                let length = real(mid).0;
                let d = told(length);
                // The wire here is longer by turns. All of the rest is the bound's own width.
                let mut most = (0f64, 0f64);
                for i in 0..=12 {
                    let u = (from + (to - from) * (0.5 + 0.5 * if i < 12 { next() } else { 1. })).clamp(from, to);
                    let (l, k, bows) = real(u);
                    assert!((l - length).abs() <= d.off.v + 1e-12, "at {u} it is {} off, and {} was told", l - length, d.off.v);
                    assert!(k <= d.curve.v * (1. + 1e-12), "at {u} it bends by {k}, and {} was told", d.curve.v);
                    for p in bows.iter().flat_map(|b| [b.a, b.b, b.apex]) {
                        assert!((0..3).all(|k| d.room[k].lo - 1e-9 <= p[k] && p[k] <= d.room[k].hi + 1e-9), "at {u}");
                    }
                    most = (most.0.max((l - length).abs()), most.1.max(k));
                }
                assert!(d.off.v < 1.5 * most.0 + 1e-3, "{} told of {}", d.off.v, most.0);
                assert!(d.curve.v < 1.2 * most.1, "{} told of {}", d.curve.v, most.1);
            }
        }
    }
}
