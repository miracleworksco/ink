//! A formula bounded over four boxes in one pass, each step as a quadratic of where in the box
//! and how far from it the value may be. That holds everywhere in the box and not at points of
//! it, so what it says of a min, a max or a surface holds for whatever lies between.

// (Each loop over the lanes reads and writes several arrays at one lane.)
#![allow(clippy::needless_range_loop)]

use super::Step;
use crate::compiled::{BINARY, UNARY};
use ink_core::graph::{BinOp, UnOp, bin_f64, un_f64};
use ink_core::interval::{self, I};

/// Boxes bounded in one pass, one to a lane.
pub const LANES: usize = 4;

type F = [f64; LANES];

const EPS: f64 = f64::EPSILON;
/// More than a handful of roundings lose together, of the sum of their terms' sizes.
const LOSS: f64 = 32.0 * EPS;
/// A sum of a few terms, none below zero, times this is no less than their true sum.
const UP: f64 = 1.0 + 32.0 * EPS;
/// More than a few products lose where they underflow.
const TINY: f64 = 1024.0 * f64::MIN_POSITIVE;
const INF: f64 = f64::INFINITY;
/// Past this a value may be more than a float holds: none is modelled.
const HUGE: f64 = 1e300;

/// Coefficients: the constant; x, y, z; their squares; xy, xz, yz. (Each axis is -1 to 1 across
/// the box.)
const SQUARES: usize = 4;
const CROSS: [(usize, usize, usize); 3] = [(7, 1, 2), (8, 1, 3), (9, 2, 3)];

#[derive(Clone, Copy, Debug)]
#[repr(align(32))]
pub(super) struct Model {
    c: [F; 10],
    /// How far from the quadratic the value may be; infinite where only `lo` and `hi` are known.
    r: F,
    pub lo: F,
    pub hi: F,
}

/// The choice each lane's box makes of a step (0 none; the first, second or third operand).
pub(super) type Take = [u8; LANES];

// (Plain comparisons: `a` only where it is a number, and compiled to one instruction a lane.)
#[inline(always)]
fn least(a: f64, b: f64) -> f64 {
    if a < b { a } else { b }
}

#[inline(always)]
fn most(a: f64, b: f64) -> f64 {
    if a > b { a } else { b }
}

/// `a + b` rounded down; exact where it is.
#[inline(always)]
fn sum_down(a: f64, b: f64) -> f64 {
    let s = a + b;
    let v = s - a;
    let lost = (a - (s - v)) + (b - v);
    let s = if lost < 0.0 { s - (s.abs() * (2.0 * EPS) + TINY) } else { s };
    if s.is_nan() { -INF } else { s }
}

#[inline(always)]
fn sum_up(a: f64, b: f64) -> f64 {
    -sum_down(-a, -b)
}

/// The least and the most of four products or quotients, rounded outward; one of nothing and
/// something without end is nothing.
#[inline(always)]
fn ends(p: [f64; 4], exact: bool) -> (f64, f64) {
    let [a, b, c, d] = p.map(|v| if v.is_nan() { 0.0 } else { v });
    let (lo, hi) = (least(least(a, b), least(c, d)), most(most(a, b), most(c, d)));
    let tiny = if exact { 0.0 } else { TINY };
    // (What is past the greatest float is no less than it.)
    let (lo, hi) = (least(lo, f64::MAX), most(hi, f64::MIN));
    (lo - (lo.abs() * (2.0 * EPS) + tiny), hi + (hi.abs() * (2.0 * EPS) + tiny))
}

/// The bounds of a product or quotient of `a..b` and `c..d`, no further than zero where their
/// signs say so.
#[inline(always)]
fn signed(lo: f64, hi: f64, a: f64, b: f64, c: f64, d: f64) -> (f64, f64) {
    let alike = (a >= 0.0 && c >= 0.0) || (b <= 0.0 && d <= 0.0);
    let unlike = (a >= 0.0 && d <= 0.0) || (b <= 0.0 && c >= 0.0);
    (if alike { most(lo, 0.0) } else { lo }, if unlike { least(hi, 0.0) } else { hi })
}

const ZERO: Model = Model { c: [[0.0; LANES]; 10], r: [0.0; LANES], lo: [0.0; LANES], hi: [0.0; LANES] };

impl Model {
    #[inline(always)]
    fn constant(v: f64) -> Model {
        let mut m = ZERO;
        (m.c[0], m.lo, m.hi) = ([v; LANES], [v; LANES], [v; LANES]);
        // (A min of nothing is infinite: greater than anything.)
        if v.is_nan() {
            Model::within([-INF; LANES], [INF; LANES])
        } else if v.is_finite() {
            m
        } else {
            Model::within(m.lo, m.hi)
        }
    }

    #[inline(always)]
    fn coordinate(lo: F, hi: F, axis: usize) -> Model {
        let mut m = ZERO;
        (m.lo, m.hi) = (lo, hi);
        for l in 0..LANES {
            m.c[0][l] = 0.5 * lo[l] + 0.5 * hi[l];
            m.c[1 + axis][l] = 0.5 * hi[l] - 0.5 * lo[l];
            m.r[l] = (lo[l].abs() + hi[l].abs()) * LOSS + TINY;
        }
        m
    }

    /// Nothing but its bounds.
    #[inline(always)]
    fn within(lo: F, hi: F) -> Model {
        let mut m = Model { r: [INF; LANES], lo, hi, ..ZERO };
        m.flatten(&lo, &hi);
        m
    }

    /// The sum of the coefficients' sizes, `from` to `to`.
    #[inline(always)]
    fn sizes<const FROM: usize, const TO: usize>(&self) -> F {
        let mut s = [0.0; LANES];
        for c in &self.c[FROM..TO] {
            for l in 0..LANES {
                s[l] += c[l].abs();
            }
        }
        s
    }

    /// The model given its bounds: how far the quadratic goes, met with `lo` and `hi`, what the
    /// value is known to be within. No worse a model than those alone.
    #[inline(always)]
    fn bounded(&mut self, lo: &F, hi: &F) {
        let (mut down, mut up) = ([0.0; LANES], [0.0; LANES]);
        for k in 0..3 {
            let (slopes, squares) = (&self.c[1 + k], &self.c[SQUARES + k]);
            for l in 0..LANES {
                // Of `s u + d u^2`: at an end, or between them where it turns there.
                let (s, d) = (slopes[l].abs(), squares[l]);
                let (bend, turns) = (d.abs(), s < 2.0 * d.abs());
                // (By their ratio: the square of a tiny slope is nothing.)
                let turn = 0.25 * s * if turns { s / bend } else { 0.0 };
                down[l] += if turns && d > 0.0 { turn } else { most(s - d, 0.0) };
                up[l] += if turns && d < 0.0 { turn } else { most(s + d, 0.0) };
            }
        }
        let (cross, all) = (self.sizes::<7, 10>(), self.sizes::<0, 10>());
        for l in 0..LANES {
            let more = cross[l] + self.r[l] + ((all[l] + self.r[l]) * LOSS + TINY);
            let a = most(self.c[0][l] - (down[l] + more), lo[l]);
            let b = least(self.c[0][l] + (up[l] + more), hi[l]);
            (self.lo[l], self.hi[l]) = if a <= b { (a, b) } else { (lo[l], hi[l]) };
        }
        self.flatten(lo, hi);
    }

    /// Where the value may be further from the model than from the middle of `lo` and `hi`, that
    /// middle is the model.
    #[inline(always)]
    fn flatten(&mut self, lo: &F, hi: &F) {
        let (mut worse, mut any) = ([false; LANES], false);
        for l in 0..LANES {
            worse[l] = !(self.r[l] <= 0.5 * hi[l] - 0.5 * lo[l]) || !(self.r[l] < INF) || !(self.lo[l] > -HUGE && self.hi[l] < HUGE);
            any |= worse[l];
        }
        if any {
            for l in (0..LANES).filter(|&l| worse[l]) {
                for c in &mut self.c {
                    c[l] = 0.0;
                }
                let (a, b) = (self.lo[l], self.hi[l]);
                let r = (0.5 * b - 0.5 * a) * UP + (a.abs() + b.abs()) * LOSS + TINY;
                self.r[l] = INF;
                if r < INF && a > -HUGE && b < HUGE {
                    (self.c[0][l], self.r[l]) = (0.5 * a + 0.5 * b, r);
                }
            }
        }
    }

    /// Lane `l` as `o` has it.
    #[inline(always)]
    fn lane_of(&mut self, l: usize, o: &Model) {
        for (c, o) in self.c.iter_mut().zip(&o.c) {
            c[l] = o[l];
        }
        (self.r[l], self.lo[l], self.hi[l]) = (o.r[l], o.lo[l], o.hi[l]);
    }

    #[inline(always)]
    fn neg(&self) -> Model {
        let mut m = Model { r: self.r, ..ZERO };
        for (m, c) in m.c.iter_mut().zip(&self.c) {
            for l in 0..LANES {
                m[l] = -c[l];
            }
        }
        for l in 0..LANES {
            (m.lo[l], m.hi[l]) = (-self.hi[l], -self.lo[l]);
        }
        m
    }

    /// `self + s o`, its bounds not made (as of what follows, but `mul` to `round`).
    #[inline(always)]
    fn plus(&self, o: &Model, s: f64) -> Model {
        let mut m = ZERO;
        for k in 0..10 {
            for l in 0..LANES {
                m.c[k][l] = self.c[k][l] + s * o.c[k][l];
            }
        }
        let all = m.sizes::<0, 10>();
        for l in 0..LANES {
            m.r[l] = (self.r[l] + o.r[l] + all[l] * EPS) * UP + TINY;
        }
        m
    }

    #[inline(always)]
    fn times(&self, by: &F) -> Model {
        let mut m = ZERO;
        for (m, c) in m.c.iter_mut().zip(&self.c) {
            for l in 0..LANES {
                m[l] = c[l] * by[l];
            }
        }
        let all = m.sizes::<0, 10>();
        for l in 0..LANES {
            m.r[l] = (self.r[l] * by[l].abs() + all[l] * EPS) * UP + TINY;
        }
        m
    }

    /// The product, all of it above a square as error.
    #[inline(always)]
    fn product(&self, o: &Model) -> Model {
        let (a, b, mut m) = (self, o, ZERO);
        for k in 1..10 {
            for l in 0..LANES {
                m.c[k][l] = a.c[0][l] * b.c[k][l] + b.c[0][l] * a.c[k][l];
            }
        }
        for l in 0..LANES {
            m.c[0][l] = a.c[0][l] * b.c[0][l];
        }
        for k in 0..3 {
            for l in 0..LANES {
                m.c[SQUARES + k][l] += a.c[1 + k][l] * b.c[1 + k][l];
            }
        }
        for (k, i, j) in CROSS {
            for l in 0..LANES {
                m.c[k][l] += a.c[i][l] * b.c[j][l] + a.c[j][l] * b.c[i][l];
            }
        }
        let (la, qa, lb, qb) = (a.sizes::<1, 4>(), a.sizes::<4, 10>(), b.sizes::<1, 4>(), b.sizes::<4, 10>());
        for l in 0..LANES {
            let (all_a, all_b) = (a.c[0][l].abs() + la[l] + qa[l], b.c[0][l].abs() + lb[l] + qb[l]);
            let above = la[l] * qb[l] + qa[l] * lb[l] + qa[l] * qb[l];
            m.r[l] = (above + a.r[l] * all_b + b.r[l] * all_a + a.r[l] * b.r[l] + all_a * all_b * LOSS) * UP + TINY;
        }
        m
    }

    #[inline(always)]
    fn square(&self) -> Model {
        let (mut lo, mut hi) = ([0.0; LANES], [0.0; LANES]);
        for l in 0..LANES {
            let (a, b) = (self.lo[l].abs(), self.hi[l].abs());
            let (near, far) = (if self.lo[l] <= 0.0 && self.hi[l] >= 0.0 { 0.0 } else { least(a, b) }, most(a, b));
            lo[l] = most(near * near * (1.0 - 2.0 * EPS) - TINY, 0.0);
            hi[l] = if far == 0.0 { 0.0 } else { far * far * (1.0 + 2.0 * EPS) + TINY };
        }
        let mut m = self.product(self);
        m.bounded(&lo, &hi);
        m
    }

    #[inline(always)]
    fn mul(&self, o: &Model) -> Model {
        let (mut lo, mut hi) = ([0.0; LANES], [0.0; LANES]);
        let nothing = |m: &Model, l: usize| m.lo[l] == 0.0 && m.hi[l] == 0.0;
        for l in 0..LANES {
            let (a, b, c, d) = (self.lo[l], self.hi[l], o.lo[l], o.hi[l]);
            (lo[l], hi[l]) = ends([a * c, a * d, b * c, b * d], nothing(self, l) || nothing(o, l));
            (lo[l], hi[l]) = signed(lo[l], hi[l], a, b, c, d);
        }
        let fixed = |m: &Model| m.lo == m.hi;
        let mut m = if fixed(o) {
            self.times(&o.lo)
        } else if fixed(self) {
            o.times(&self.lo)
        } else {
            self.product(o)
        };
        m.bounded(&lo, &hi);
        m
    }

    /// `f0 + f1 t + f2 t^2`, within `e`, of `t`, the value less `at`.
    #[inline(always)]
    fn curve(&self, at: &F, [f0, f1, f2]: &[F; 3], e: &F) -> Model {
        let mut t = *self;
        for l in 0..LANES {
            t.c[0][l] -= at[l];
            t.r[l] = (t.r[l] + t.c[0][l].abs() * EPS) * UP;
        }
        let mut m = t.times(f1).plus(&t.product(&t).times(f2), 1.0);
        for l in 0..LANES {
            m.c[0][l] += f0[l];
            m.r[l] = (m.r[l] + e[l] + (m.c[0][l].abs() + f0[l].abs()) * LOSS) * UP;
        }
        m
    }

    /// `f` of the value: `series` its value, slope and half its bend at the bounds' middle. Where
    /// `f`'s third derivative is of one sign over the bounds, that quadratic is furthest from it at
    /// an end of them. (`f` is right to a few roundings.)
    #[inline(always)]
    fn bent(&self, series: impl Fn(f64) -> (f64, f64, f64), f: impl Fn(f64) -> f64) -> Model {
        let (mut at, mut fs, mut e) = ([0.0; LANES], [[0.0; LANES]; 3], [0.0; LANES]);
        for l in 0..LANES {
            at[l] = 0.5 * self.lo[l] + 0.5 * self.hi[l];
            let (f0, f1, f2) = series(at[l]);
            (fs[0][l], fs[1][l], fs[2][l]) = (f0, f1, f2);
            let gap = |x: f64| {
                let (t, y) = (x - at[l], f(x));
                let (a, b) = (f1 * t, f2 * t * t);
                (y - (f0 + a + b)).abs() + (y.abs() + f0.abs() + a.abs() + b.abs()) * LOSS
            };
            // (And the rounding of the middle itself, taken off the value and off the ends.)
            e[l] = most(gap(self.lo[l]), gap(self.hi[l])) * UP + (f0.abs() + (f1 * at[l]).abs() + (f2 * at[l] * at[l]).abs()) * LOSS;
        }
        self.curve(&at, &fs, &e)
    }

    /// The model with a harmless stand-in in each lane but `good`, whose own is then its bounds'.
    #[inline(always)]
    fn only(&self, good: &[bool; LANES]) -> Model {
        let mut m = *self;
        for l in (0..LANES).filter(|&l| !good[l]) {
            (m.lo[l], m.hi[l], m.r[l]) = (1.0, 1.0, INF);
        }
        m
    }

    #[inline(always)]
    fn sqrt(&self) -> Model {
        let (mut lo, mut hi, mut good, mut to_nothing) = ([0.0; LANES], [0.0; LANES], [false; LANES], [false; LANES]);
        for l in 0..LANES {
            lo[l] = most(self.lo[l], 0.0).sqrt() * (1.0 - 2.0 * EPS);
            hi[l] = most(self.hi[l], 0.0).sqrt() * (1.0 + 2.0 * EPS);
            let known = self.r[l] < INF && self.lo[l] >= 0.0 && self.hi[l] > 0.0;
            to_nothing[l] = known && self.lo[l] * 64.0 < self.hi[l];
            good[l] = known && !to_nothing[l];
        }
        let mut m = if good.contains(&true) {
            self.only(&good).bent(
                |x| {
                    let s = x.sqrt();
                    (s, 0.5 / s, -0.125 / (x * s))
                },
                f64::sqrt,
            )
        } else {
            Model { r: [INF; LANES], ..ZERO }
        };
        if to_nothing.contains(&true) {
            // Above its chord from 0, by no more than a quarter of the most it is.
            let by = std::array::from_fn(|l| if to_nothing[l] { 1.0 / hi[l] } else { 0.0 });
            let chord = self.times(&by);
            for l in (0..LANES).filter(|&l| to_nothing[l]) {
                m.lane_of(l, &chord);
                m.c[0][l] += 0.125 * hi[l];
                m.r[l] = (m.r[l] + 0.125 * hi[l] + (m.c[0][l].abs() + hi[l]) * LOSS) * UP;
            }
        }
        m.bounded(&lo, &hi);
        m
    }

    /// `self / by`.
    #[inline(always)]
    fn over(&self, by: &Model) -> Model {
        let (mut lo, mut hi, mut good) = ([-INF; LANES], [INF; LANES], [false; LANES]);
        for l in 0..LANES {
            let (a, b, c, d) = (self.lo[l], self.hi[l], by.lo[l], by.hi[l]);
            good[l] = c > 0.0 || d < 0.0;
            if c == 0.0 && d == 0.0 {
                // (Anything over nothing is nothing: graph/scalar.rs `div_f64`.)
                (lo[l], hi[l]) = (0.0, 0.0);
            } else if good[l] {
                (lo[l], hi[l]) = ends([a / c, a / d, b / c, b / d], a == 0.0 && b == 0.0);
                (lo[l], hi[l]) = signed(lo[l], hi[l], a, b, c, d);
            }
        }
        if !good.contains(&true) {
            return Model::within(lo, hi);
        }
        if by.lo == by.hi {
            let mut m = self.times(&std::array::from_fn(|l| 1.0 / by.lo[l]));
            let all = m.sizes::<0, 10>();
            for l in 0..LANES {
                m.r[l] = (m.r[l] + all[l] * LOSS) * UP;
            }
            m.bounded(&lo, &hi);
            return m;
        }
        let one = by.only(&good).bent(
            |x| {
                let f = 1.0 / x;
                (f, -f * f, f * f * f)
            },
            |x| 1.0 / x,
        );
        let mut m = one.product(self);
        m.bounded(&lo, &hi);
        m
    }

    /// The greater of the two, and in each lane which that is where it is one all over (1, 2).
    #[inline(always)]
    fn greater(&self, o: &Model, take: &mut Take) -> Model {
        let (mut lo, mut hi) = ([0.0; LANES], [0.0; LANES]);
        for l in 0..LANES {
            take[l] = if self.lo[l] > o.hi[l] { 1 } else { 2 * (o.lo[l] > self.hi[l]) as u8 };
            (lo[l], hi[l]) = (most(self.lo[l], o.lo[l]), most(self.hi[l], o.hi[l]));
        }
        if take == &[1; LANES] {
            return *self;
        }
        if take == &[2; LANES] {
            return *o;
        }
        let mut d = self.plus(o, -1.0);
        d.bounded(&[-INF; LANES], &[INF; LANES]);
        // `o`, and the difference where that is above zero: between a chord of it and as much over
        // the chord as an end of it is.
        let (mut chord, mut over) = ([0.5; LANES], [0.0; LANES]);
        for l in 0..LANES {
            let (a, b) = (d.lo[l], d.hi[l]);
            if take[l] == 0 {
                take[l] = if a > 0.0 { 1 } else { 2 * (b < 0.0) as u8 };
            }
            let wide = b - a;
            if a <= 0.0 && b >= 0.0 && wide > 0.0 && wide < INF {
                chord[l] = b / wide;
            }
            let k = chord[l];
            over[l] = most(-(k * a), b - k * b) * UP + ((k * a).abs() + b.abs()) * LOSS + TINY;
        }
        let mut m = o.plus(&d.times(&chord), 1.0);
        for l in 0..LANES {
            m.c[0][l] += 0.5 * over[l];
            m.r[l] = (m.r[l] + 0.5 * over[l] + m.c[0][l].abs() * EPS) * UP;
        }
        m.bounded(&lo, &hi);
        for l in 0..LANES {
            match take[l] {
                1 => m.lane_of(l, self),
                2 => m.lane_of(l, o),
                _ => {}
            }
        }
        m
    }

    /// `b` where this is below zero, else `c`.
    #[inline(always)]
    fn select(&self, b: &Model, c: &Model, take: &mut Take) -> Model {
        let (mut lo, mut hi) = ([0.0; LANES], [0.0; LANES]);
        for l in 0..LANES {
            take[l] = if self.hi[l] < 0.0 { 2 } else { 3 * (self.lo[l] >= 0.0) as u8 };
            (lo[l], hi[l]) = (least(b.lo[l], c.lo[l]), most(b.hi[l], c.hi[l]));
        }
        if take == &[2; LANES] {
            return *b;
        }
        if take == &[3; LANES] {
            return *c;
        }
        let mut d = b.plus(c, -1.0);
        d.bounded(&[-INF; LANES], &[INF; LANES]);
        let mut m = b.plus(c, 1.0).times(&[0.5; LANES]);
        for l in 0..LANES {
            m.r[l] = (m.r[l] + 0.5 * most(d.lo[l].abs(), d.hi[l].abs())) * UP;
        }
        m.bounded(&lo, &hi);
        for l in 0..LANES {
            match take[l] {
                2 => m.lane_of(l, b),
                3 => m.lane_of(l, c),
                _ => {}
            }
        }
        m
    }

    /// `sqrt(a^2 + b^2)` where both are above zero, else the greater (`emax`).
    #[inline(always)]
    fn round(&self, o: &Model, take: &mut Take) -> Model {
        let (mut lo, mut hi, mut above) = ([0.0; LANES], [0.0; LANES], [false; LANES]);
        for l in 0..LANES {
            let v = interval::bin(BINARY[8], I::new(self.lo[l], self.hi[l]), I::new(o.lo[l], o.hi[l])).0;
            (lo[l], hi[l]) = (v.lo, v.hi);
            above[l] = self.lo[l] > 0.0 && o.lo[l] > 0.0;
        }
        // Over the greater by less than 0.4143 of the lesser.
        let mut m = self.greater(o, take);
        for l in 0..LANES {
            let more = 0.4143 * most(least(self.hi[l], o.hi[l]), 0.0);
            // (The other below zero all over, or it is not the greater alone.)
            take[l] = if more == 0.0 { take[l] } else { 0 };
            m.c[0][l] += 0.5 * more;
            m.r[l] = (m.r[l] + 0.5 * more + m.c[0][l].abs() * EPS) * UP;
        }
        m.bounded(&lo, &hi);
        if above.contains(&true) {
            let mut s = self.product(self).plus(&o.product(o), 1.0);
            s.bounded(&[0.0; LANES], &[INF; LANES]);
            let s = s.sqrt();
            for l in (0..LANES).filter(|&l| above[l]) {
                let (lo, hi) = (most(lo[l], s.lo[l]), least(hi[l], s.hi[l]));
                m.lane_of(l, &s);
                (m.lo[l], m.hi[l]) = (lo, hi);
            }
        }
        m
    }

    /// A function of one step bounded by the kernel, a lane at a time.
    #[inline(always)]
    fn plain(&self, op: UnOp) -> Model {
        let (mut lo, mut hi) = ([0.0; LANES], [0.0; LANES]);
        for l in 0..LANES {
            let v = interval::un(op, I::new(self.lo[l], self.hi[l]));
            (lo[l], hi[l]) = (v.lo, v.hi);
        }
        Model::within(lo, hi)
    }

    /// The value's sine, or its cosine.
    fn wave(&self, op: UnOp) -> Model {
        let own = self.plain(op);
        let (mut at, mut fs, mut e) = ([0.0; LANES], [[0.0; LANES]; 3], [INF; LANES]);
        for l in 0..LANES {
            let half = 0.5 * self.hi[l] - 0.5 * self.lo[l];
            if half < 1.5 && self.lo[l].abs() < 1e6 && self.r[l] < INF {
                at[l] = 0.5 * self.lo[l] + 0.5 * self.hi[l];
                let (s, c) = (un_f64(UnOp::Sin, at[l]), un_f64(UnOp::Cos, at[l]));
                let (f0, f1) = if op == UnOp::Sin { (s, c) } else { (c, -s) };
                (fs[0][l], fs[1][l], fs[2][l]) = (f0, f1, -0.5 * f0);
                e[l] = half * half * half / 6.0 * UP + (1.0 + at[l].abs()) * LOSS;
            }
        }
        let mut m = self.curve(&at, &fs, &e);
        m.bounded(&own.lo, &own.hi);
        m
    }

    /// The angle this (y) is at beside `x`.
    fn angle(&self, x: &Model) -> Model {
        let (mut lo, mut hi) = ([0.0; LANES], [0.0; LANES]);
        for l in 0..LANES {
            let v = interval::bin(BINARY[6], I::new(self.lo[l], self.hi[l]), I::new(x.lo[l], x.hi[l])).0;
            (lo[l], hi[l]) = (v.lo, v.hi);
        }
        // Of the quotient that is no more than one, or there at all.
        let arc = |q: &Model| {
            let (mut at, mut fs, mut e) = ([0.0; LANES], [[0.0; LANES]; 3], [INF; LANES]);
            for l in 0..LANES {
                let half = 0.5 * q.hi[l] - 0.5 * q.lo[l];
                if half < 1.5 && q.r[l] < INF {
                    let a = 0.5 * q.lo[l] + 0.5 * q.hi[l];
                    let d = 1.0 / (1.0 + a * a);
                    (at[l], fs[0][l], fs[1][l], fs[2][l]) = (a, bin_f64(BinOp::Atan2, a, 1.0), d, -a * d * d);
                    // (Its third derivative is 2 at most.)
                    e[l] = half * half * half / 3.0 * UP + (1.0 + a.abs()) * LOSS;
                }
            }
            q.curve(&at, &fs, &e)
        };
        let right: [bool; LANES] = std::array::from_fn(|l| x.lo[l] > 0.0);
        let mut m = if right.contains(&true) { arc(&self.over(x)) } else { Model { r: [INF; LANES], ..ZERO } };
        if right != [true; LANES] {
            let turned = arc(&x.over(self)).neg();
            for l in (0..LANES).filter(|&l| !right[l]) {
                m.lane_of(l, &turned);
                let quarter = std::f64::consts::FRAC_PI_2;
                m.c[0][l] += if self.lo[l] > 0.0 { quarter } else { -quarter };
                m.r[l] = if self.lo[l] > 0.0 || self.hi[l] < 0.0 { (m.r[l] + (4.0 + m.c[0][l].abs()) * LOSS) * UP } else { INF };
            }
        }
        for l in 0..LANES {
            // (Of two without end, no quotient says.)
            let known = [self.lo[l], self.hi[l], x.lo[l], x.hi[l]].iter().all(|v| v.is_finite());
            m.r[l] = if known { m.r[l] } else { INF };
        }
        m.bounded(&lo, &hi);
        m
    }
}

/// Each step of `ssa` over the boxes `lo` to `hi` (`models`), and the operand each box takes of
/// each min, max and select (`takes`).
pub(super) fn bound(ssa: &[Step], lo: &[[f32; 3]; LANES], hi: &[[f32; 3]; LANES], models: &mut Vec<Model>, takes: &mut Vec<Take>) {
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx") {
            // SAFETY: CPU support for `avx` was checked immediately above.
            return unsafe { bound_avx(ssa, lo, hi, models, takes) };
        }
    }
    bound_in(ssa, lo, hi, models, takes)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
unsafe fn bound_avx(ssa: &[Step], lo: &[[f32; 3]; LANES], hi: &[[f32; 3]; LANES], models: &mut Vec<Model>, takes: &mut Vec<Take>) {
    bound_in(ssa, lo, hi, models, takes)
}

#[inline(always)]
fn bound_in(ssa: &[Step], lo: &[[f32; 3]; LANES], hi: &[[f32; 3]; LANES], models: &mut Vec<Model>, takes: &mut Vec<Take>) {
    if models.len() < ssa.len() {
        models.resize(ssa.len(), ZERO);
    }
    takes.clear();
    takes.resize(ssa.len(), [0; LANES]);
    for (k, x) in ssa.iter().enumerate() {
        let (made, rest) = models.split_at_mut(k);
        let take = &mut takes[k];
        let a = if x.op >= 5 { &made[x.a as usize] } else { &ZERO };
        let b = if x.op >= 15 { &made[x.b as usize] } else { &ZERO };
        let same = x.a == x.b;
        rest[0] = match x.op {
            0 => Model::constant(x.v),
            1..=3 => {
                let axis = x.op as usize - 1;
                let of = |v: &[[f32; 3]; LANES]| -> F { [v[0][axis] as f64, v[1][axis] as f64, v[2][axis] as f64, v[3][axis] as f64] };
                Model::coordinate(of(lo), of(hi), axis)
            }
            4 => Model::constant(0.0),
            5 => a.neg(),
            6 => {
                let mut m = a.greater(&a.neg(), take);
                for l in 0..LANES {
                    take[l] = (a.lo[l] >= 0.0) as u8;
                    m.lo[l] = most(m.lo[l], 0.0);
                }
                m
            }
            7 => a.sqrt(),
            8 => a.square(),
            9 | 10 | 13 | 14 => a.plain(UNARY[x.op as usize - 5]),
            11 | 12 => a.wave(UNARY[x.op as usize - 5]),
            15 | 16 => {
                let (mut lo, mut hi) = ([0.0; LANES], [0.0; LANES]);
                let less = x.op == 16;
                for l in 0..LANES {
                    let (p, q) = if less { (-b.hi[l], -b.lo[l]) } else { (b.lo[l], b.hi[l]) };
                    (lo[l], hi[l]) = (sum_down(a.lo[l], p), sum_up(a.hi[l], q));
                }
                let mut m = a.plus(b, if less { -1.0 } else { 1.0 });
                m.bounded(&lo, &hi);
                m
            }
            17 if same => a.square(),
            17 => a.mul(b),
            18 => a.over(b),
            19 | 20 if same => {
                *take = [1; LANES];
                *a
            }
            19 => a.neg().greater(&b.neg(), take).neg(),
            20 => a.greater(b, take),
            21 => a.angle(b),
            22 => {
                let v: [I; LANES] = std::array::from_fn(|l| interval::bin(BINARY[7], I::new(a.lo[l], a.hi[l]), I::new(b.lo[l], b.hi[l])).0);
                Model::within(v.map(|v| v.lo), v.map(|v| v.hi))
            }
            23 => a.round(b, take),
            24 => a.select(b, &made[x.c as usize], take),
            op => panic!("a step of kind {op} in a fitted body"),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dice(u64);

    impl Dice {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % n
        }
        fn unit(&mut self) -> f64 {
            self.below(1 << 30) as f64 / (1u64 << 30) as f64
        }
    }

    /// Steps of every kind, each of steps before it, most of them a machine part's: sums, products,
    /// choices and roots of lengths, by numbers of a part's size, of none at all, and of no end.
    fn formula(d: &mut Dice, n: usize) -> Vec<Step> {
        let mut s: Vec<Step> = (1..=3).map(|op| Step { op, ..Step::default() }).collect();
        for _ in 0..8 {
            let v = match d.below(12) {
                0 => 0.0,
                1 => 1.0,
                2 => [f64::INFINITY, f64::NEG_INFINITY][d.below(2)],
                // (As a decayed `exp` is.)
                3 => (d.unit() - 0.5) * [1e-90, 1e-137, 1e-170, 1e-300][d.below(4)],
                4 => 1e-9 * (d.unit() - 0.5),
                _ => 40.0 * (d.unit() - 0.5),
            };
            s.push(Step { op: 0, v, ..Step::default() });
        }
        while s.len() < n {
            const OFTEN: [u8; 16] = [15, 16, 16, 17, 17, 18, 19, 20, 19, 20, 24, 24, 7, 8, 6, 23];
            let op = if d.below(8) == 0 { [5, 9, 10, 11, 12, 13, 14, 21, 22][d.below(9)] } else { OFTEN[d.below(16)] };
            let late = |d: &mut Dice, n: usize| if d.below(2) == 0 { n - 1 - d.below(n.min(6)) } else { d.below(n) } as u32;
            let k = s.len();
            s.push(Step { op, a: late(d, k), b: late(d, k), c: late(d, k), v: 0.0 });
        }
        s
    }

    /// The kernel's own bound of step `x` by its operands' as they are in lane `l`.
    fn kernel(x: &Step, m: &[Model], l: usize, lo: [f32; 3], hi: [f32; 3]) -> I {
        let of = |k: u32| I::new(m[k as usize].lo[l], m[k as usize].hi[l]);
        match x.op {
            0 => I::point(x.v),
            1..=3 => I::new(lo[x.op as usize - 1] as f64, hi[x.op as usize - 1] as f64),
            5..=14 => interval::un(UNARY[x.op as usize - 5], of(x.a)),
            15..=23 => interval::bin(BINARY[x.op as usize - 15], of(x.a), of(x.b)).0,
            _ => {
                let (c, a, b) = (of(x.a), of(x.b), of(x.c));
                if c.hi < 0.0 {
                    a
                } else if c.lo >= 0.0 {
                    b
                } else {
                    I::new(a.lo.min(b.lo), a.hi.max(b.hi))
                }
            }
        }
    }

    /// At every point tried of a box, each step's value is within its bounds and as near its
    /// quadratic as that says, each choice is the one made there, and no bound is wider than the
    /// kernel's but for rounding.
    #[test]
    fn a_model_holds_at_every_point_of_its_box() {
        let mut d = Dice(1);
        let (mut models, mut takes) = (Vec::new(), Vec::new());
        let (mut told, mut modelled, mut chosen, mut tighter) = (0usize, 0usize, 0usize, 0usize);
        for round in 0..10_000 {
            let s = formula(&mut d, 14 + round % 40);
            let boxes: [([f32; 3], [f32; 3]); LANES] = std::array::from_fn(|_| {
                let (far, side) = ([1.0, 20.0, 400.0][d.below(3)], [1e-3, 0.1, 0.5, 4.0, 30.0][d.below(5)]);
                let lo: [f32; 3] = std::array::from_fn(|_| (far * (d.unit() - 0.5)) as f32);
                (lo, std::array::from_fn(|a| lo[a] + (side * (0.5 + d.unit())) as f32))
            });
            bound(&s, &boxes.map(|b| b.0), &boxes.map(|b| b.1), &mut models, &mut takes);
            for (l, (lo, hi)) in boxes.into_iter().enumerate() {
                for (k, x) in s.iter().enumerate() {
                    let (m, own) = (&models[k], kernel(x, &models, l, lo, hi));
                    // (Each end the kernel has; past 1e300 is without end.)
                    let near = |v: f64| if v.abs() < 1e300 { 1e-11 * v.abs() } else { 0.0 };
                    let slack = near(own.lo) + near(own.hi) + 1e-280;
                    let held = (own.lo < -1e300 || m.lo[l] >= own.lo.min(1e300) - slack) && (own.hi > 1e300 || m.hi[l] <= own.hi.max(-1e300) + slack);
                    assert!(
                        held,
                        "step {k}, {x:?} of [{}] and [{}]: [{:e}, {:e}], the kernel's {own:?}",
                        if x.op < 5 { String::new() } else { format!("{:e}, {:e}", models[x.a as usize].lo[l], models[x.a as usize].hi[l]) },
                        if x.op < 15 { String::new() } else { format!("{:e}, {:e}", models[x.b as usize].lo[l], models[x.b as usize].hi[l]) },
                        m.lo[l],
                        m.hi[l]
                    );
                    tighter += (own.is_finite() && m.hi[l] - m.lo[l] < 0.9 * (own.hi - own.lo)) as usize;
                }
                for n in 0..12 {
                    // (Its corners, then points in it.)
                    let u: [f64; 3] = std::array::from_fn(|a| if n < 8 { (n >> a & 1) as f64 } else { d.unit() });
                    let p: [f64; 3] = std::array::from_fn(|a| (lo[a] as f64 + u[a] * (hi[a] as f64 - lo[a] as f64)).clamp(lo[a] as f64, hi[a] as f64));
                    let mut v: Vec<f64> = Vec::with_capacity(s.len());
                    for (k, x) in s.iter().enumerate() {
                        let [a, b, c] = [x.a, x.b, x.c].map(|k| v.get(k as usize).copied().unwrap_or(0.0));
                        let y = match x.op {
                            0 => x.v,
                            1..=3 => p[x.op as usize - 1],
                            _ => crate::compiled::value_of(x.op as u32, a, b, c),
                        };
                        v.push(y);
                        let (m, take) = (&models[k], takes[k][l]);
                        assert!(y >= m.lo[l] && y <= m.hi[l], "step {k} at {p:?}: {y} out of [{}, {}], of {s:?}", m.lo[l], m.hi[l]);
                        if m.r[l] < INF {
                            let w: [f64; 3] = std::array::from_fn(|a| 2.0 * (p[a] - lo[a] as f64) / (hi[a] as f64 - lo[a] as f64) - 1.0);
                            let q = m.c[0][l]
                                + (0..3).map(|a| (m.c[1 + a][l] + m.c[4 + a][l] * w[a]) * w[a]).sum::<f64>()
                                + CROSS.iter().map(|&(c, i, j)| m.c[c][l] * w[i - 1] * w[j - 1]).sum::<f64>();
                            let size: f64 = m.c.iter().map(|c| c[l].abs()).sum();
                            // (`w` is off by a rounding or two.)
                            assert!((q - y).abs() <= m.r[l] + 1e-13 * size, "step {k} at {p:?}: {y}, its model {q} within {}, of {s:?}", m.r[l]);
                            modelled += 1;
                        }
                        if take != 0 {
                            let taken = [a, b, c][take as usize - 1];
                            assert!(taken == y || taken.is_nan(), "step {k} at {p:?}: {y}, by its choice {taken}, of {s:?}");
                            chosen += 1;
                        }
                        told += 1;
                    }
                }
            }
        }
        assert!(modelled * 2 > told && chosen * 50 > told && tighter > 5000, "{told} values, {modelled} modelled, {chosen} chosen, {tighter} bounds tighter by a tenth");
    }
}
