//! Numbers held whole. Every finite float is a whole number times a power of two, and so is every sum and product of
//! floats: held as that, nothing is rounded, lost under the least float or carried past the largest on the way, whatever
//! the sizes of what is summed. An answer is rounded once, where it is asked for as a float.

use num_bigint::{BigInt, BigUint, Sign};
use std::ops::{Add, Mul, Neg, Sub};

/// A number held whole, or what the floats make of one that is not finite.
#[derive(Clone, Debug)]
pub(crate) enum Exact {
    /// m 2^e.
    Whole(BigInt, i64),
    /// Not finite (infinite, or no number): what the floats give for it, each whole number it was summed or multiplied
    /// with read as its sign alone. So a sum of a term that is not finite is infinite or no number as the plain sum
    /// is, and never a float.
    Lost(f64),
}

use Exact::{Lost, Whole};

impl Exact {
    pub(crate) fn zero() -> Exact {
        Whole(BigInt::ZERO, 0)
    }

    /// x, whole: its 53 bits less those that are 0 at its end, and the power of two they are over.
    pub(crate) fn of(x: f64) -> Exact {
        if !x.is_finite() {
            return Lost(x);
        }
        let (bits, low) = (x.to_bits(), (1u64 << 52) - 1);
        let (m, e) = match (bits >> 52 & 0x7ff) as i64 {
            0 => (bits & low, -1074),
            e => (bits & low | 1 << 52, e - 1075),
        };
        if m == 0 {
            return Exact::zero();
        }
        let by = m.trailing_zeros();
        let m = BigInt::from(m >> by);
        Whole(if x < 0.0 { -m } else { m }, e + i64::from(by))
    }

    /// The numbers of `row` (each finite) as whole numbers over one power of two, and that power: the least any has.
    pub(crate) fn together(row: &[f64]) -> (Vec<BigInt>, i64) {
        let parts: Vec<Exact> = row.iter().map(|x| Exact::of(*x)).collect();
        let under = parts.iter().filter_map(|x| x.parts().filter(|(m, _)| m.sign() != Sign::NoSign).map(|x| x.1)).min().unwrap_or(0);
        (parts.iter().map(|x| x.parts().map_or(BigInt::ZERO, |(m, e)| m << (e - under).max(0) as u64)).collect(), under)
    }

    fn parts(&self) -> Option<(&BigInt, i64)> {
        match self {
            Whole(m, e) => Some((m, *e)),
            Lost(_) => None,
        }
    }

    /// Its sign, as a float (-1, 0 or 1), or what it is where it is not finite.
    fn sense(&self) -> f64 {
        match self {
            Whole(m, _) => match m.sign() {
                Sign::Minus => -1.0,
                Sign::NoSign => 0.0,
                Sign::Plus => 1.0,
            },
            Lost(x) => *x,
        }
    }

    pub(crate) fn is_whole(&self) -> bool {
        matches!(self, Whole(..))
    }

    pub(crate) fn abs(&self) -> Exact {
        if self.sense() < 0.0 { -self } else { self.clone() }
    }

    /// Whether it is at most `other`: never where either is no number.
    pub(crate) fn at_most(&self, other: &Exact) -> bool {
        (other - self).sense() >= 0.0
    }

    /// The float nearest it: rounded once, to even at a half, to 53 bits or at the least float where they would end
    /// under it, and infinite past the largest.
    pub(crate) fn float(&self) -> f64 {
        let Whole(m, e) = self else { return self.sense() };
        nearest(m.magnitude(), *e, false, m.sign() == Sign::Minus)
    }

    /// The float nearest it over `under` (whole, and not 0): rounded once, as `float` is. The quotient's whole part is
    /// found to 65 bits or more, and whether anything is left under it.
    pub(crate) fn over(&self, under: &Exact) -> f64 {
        let Whole(m, a) = self else { return self.sense() };
        let Whole(d, b) = under else { return f64::NAN };
        let by = (d.bits() + 66).saturating_sub(m.bits());
        let num = m.magnitude() << by;
        let whole = &num / d.magnitude();
        let left = num - &whole * d.magnitude();
        nearest(&whole, a - b - by as i64, left.bits() != 0, m.sign() != d.sign())
    }

    /// The float nearest it over the root of `under` (whole, and over 0): rounded once, as `float` is. The quotient is
    /// no whole number, so it is found as one of 57 bits or more and what is left under them, both exact: its square
    /// is a quotient of whole numbers, whose whole part's whole root is the quotient's own.
    pub(crate) fn over_root(&self, under: &Exact) -> f64 {
        let Whole(m, a) = self else { return self.sense() };
        let Whole(d, b) = under else { return f64::NAN };
        if m.sign() == Sign::NoSign {
            return 0.0;
        }
        let (n, d) = (m.magnitude(), d.magnitude());
        // The quotient q lies past 2^low and under 2^(low + 2), so q 2^-t has 57 or 58 bits and its square under 116.
        let low = n.bits() as i64 - 1 + a - (d.bits() as i64 + b + 1).div_euclid(2);
        let t = low - 56;
        let by = 2 * a - b - 2 * t;
        let (num, den) = if by >= 0 { ((n * n) << by as u64, d.clone()) } else { (n * n, d << (-by) as u64) };
        let square = &num / &den;
        let left = num - &square * &den;
        let square = u128::try_from(square).expect("under 116 bits");
        let root = square.isqrt();
        pack(root, t, root * root != square || left.bits() != 0, m.sign() == Sign::Minus)
    }
}

/// (n + f) 2^e as the float nearest it, f in [0, 1) and 0 unless `more`: n's top 64 bits, and whether anything lies
/// under them. Where `more`, n has 54 bits or more.
fn nearest(n: &BigUint, e: i64, more: bool, negative: bool) -> f64 {
    let drop = n.bits().saturating_sub(64);
    let top = u64::try_from(n >> drop).expect("64 bits");
    pack(u128::from(top), e + drop as i64, more || n.trailing_zeros().is_some_and(|z| z < drop), negative)
}

/// (s + f) 2^t as the float nearest it, f in [0, 1) and 0 unless `more`: s has every bit the float keeps and one more
/// wherever `more`. Rounded once, to even at a half.
fn pack(s: u128, t: i64, more: bool, negative: bool) -> f64 {
    if s == 0 {
        return 0.0;
    }
    // The float's last place: 52 under its first bit, or the least float's.
    let last = (t + 127 - i64::from(s.leading_zeros()) - 52).max(-1074);
    let by = last - t;
    let (m, at) = match by {
        ..=0 => (s, t),
        129.. => (0, last),
        _ => {
            let (kept, left) = if by == 128 { (0, s) } else { (s >> by, s & ((1 << by) - 1)) };
            let half = 1u128 << (by - 1);
            (kept + u128::from(left > half || left == half && (more || kept & 1 == 1)), last)
        }
    };
    // m is a whole number of 53 bits at most (2^53 where it was rounded up to it), so m 2^at is a float or past them all.
    let x = if at > 1023 { f64::INFINITY } else { m as f64 * two_to(at as i32) };
    if negative { -x } else { x }
}

/// 2^k, k from -1074 to 1023.
fn two_to(k: i32) -> f64 {
    f64::from_bits(if k < -1022 { 1 << (k + 1074) } else { ((k + 1023) as u64) << 52 })
}

impl Exact {
    /// self + other, or self - other: the one over the larger power of two is taken to the other's, and nothing else is copied.
    fn sum(&self, other: &Exact, less: bool) -> Exact {
        match (self, other) {
            (Whole(m, _), Whole(..)) if m.sign() == Sign::NoSign => {
                if less {
                    -other
                } else {
                    other.clone()
                }
            }
            (Whole(..), Whole(n, _)) if n.sign() == Sign::NoSign => self.clone(),
            (Whole(m, e), Whole(n, f)) => {
                let sum = match (e.cmp(f), less) {
                    (std::cmp::Ordering::Greater, false) => (m << (e - f) as u64) + n,
                    (std::cmp::Ordering::Greater, true) => (m << (e - f) as u64) - n,
                    (std::cmp::Ordering::Less, false) => (n << (f - e) as u64) + m,
                    (std::cmp::Ordering::Less, true) => m - (n << (f - e) as u64),
                    (std::cmp::Ordering::Equal, false) => m + n,
                    (std::cmp::Ordering::Equal, true) => m - n,
                };
                Whole(sum, *e.min(f))
            }
            _ if less => Lost(self.sense() - other.sense()),
            _ => Lost(self.sense() + other.sense()),
        }
    }
}

impl Add for &Exact {
    type Output = Exact;
    fn add(self, other: &Exact) -> Exact {
        self.sum(other, false)
    }
}

impl Neg for &Exact {
    type Output = Exact;
    fn neg(self) -> Exact {
        match self {
            Whole(m, e) => Whole(-m, *e),
            Lost(x) => Lost(-x),
        }
    }
}

impl Sub for &Exact {
    type Output = Exact;
    fn sub(self, other: &Exact) -> Exact {
        self.sum(other, true)
    }
}

impl Mul for &Exact {
    type Output = Exact;
    fn mul(self, other: &Exact) -> Exact {
        match (self, other) {
            (Whole(m, e), Whole(n, f)) if m.sign() != Sign::NoSign && n.sign() != Sign::NoSign => Whole(m * n, e + f),
            (Whole(..), Whole(..)) => Exact::zero(),
            _ => Lost(self.sense() * other.sense()),
        }
    }
}

impl std::iter::Sum for Exact {
    fn sum<I: Iterator<Item = Exact>>(terms: I) -> Exact {
        terms.fold(Exact::zero(), |sum, x| &sum + &x)
    }
}

/// The sum of the products `terms`, rounded once: the float nearest the true sum, whatever its terms' sizes and whatever
/// order they come in. Terms that cancel to nothing leave nothing, and terms that cancel 52 bits of each other leave
/// their difference whole. So too at either end of the floats: two products of 2^-1075 sum to 2^-1074, where each alone
/// is under the least float, and four of the largest float that cancel sum to 0, where two of them are past it. The sum
/// of a term that is not finite is the plain sum's.
pub(crate) fn sum_of_products(terms: &[(f64, f64)]) -> f64 {
    terms.iter().map(|&(a, b)| &Exact::of(a) * &Exact::of(b)).sum::<Exact>().float()
}

/// The power of two at or under `x` (over 0): dividing by it rounds nothing. The least there is, under the least normal number.
pub(crate) fn two_under(x: f64) -> f64 {
    f64::from_bits((x.to_bits() & (0x7ff << 52)).max(1))
}

#[cfg(test)]
mod tests {
    use super::{Exact, sum_of_products};
    use ink_core::v3::cross;

    /// Terms of any size that cancel to nothing leave nothing, in any order, and what does not cancel is left whole: a
    /// running sum with one correction lost 2^-18 of three terms of 2^88, and here 0.75 beside two of 2^160.
    #[test]
    fn a_sum_of_products_is_rounded_once() {
        let (big, huge) = (2f64.powi(88), 2f64.powi(160));
        assert_eq!(sum_of_products(&[(big, 3.0), (0.1, 0.1), (-big, 1.0), (-big, 2.0), (-0.1, 0.1)]), 0.0);
        assert_eq!(sum_of_products(&[(huge, 1.0 + f64::EPSILON), (0.5, 1.5), (-huge, 1.0 + f64::EPSILON)]), 0.75);
        assert_eq!(sum_of_products(&[(1.0, 1.0), (f64::EPSILON, 0.25), (-1.0, 1.0)]), 0.25 * f64::EPSILON);
        assert_eq!(sum_of_products(&[]), 0.0);
        assert_eq!(sum_of_products(&[(1e200, 1e200), (1.0, 1.0)]), f64::INFINITY);
    }

    /// At either end of the floats a sum is still its terms', rounded once. Two products of 2^-1075 are 2^-1074, where
    /// each (and what its rounding leaves) is nothing as a float; four of the largest float that cancel are nothing,
    /// where the first two are past it; and a product of the least float is not lost under two of the largest that
    /// cancel. Kept as floats on the way, these read 0, no number, and 0.
    #[test]
    fn a_sum_of_products_is_whole_at_either_end_of_the_floats() {
        let (max, least) = (f64::MAX, f64::from_bits(1));
        let (low, lower) = (2f64.powi(-537), 2f64.powi(-538));
        assert_eq!((low * lower, low.mul_add(lower, 0.0)), (0.0, 0.0));
        assert_eq!(sum_of_products(&[(low, lower), (low, lower)]), least);
        assert_eq!(sum_of_products(&[(max, 1.0), (max, 1.0), (-max, 1.0), (-max, 1.0)]), 0.0);
        assert_eq!(sum_of_products(&[(1e200, 1e200), (-1e200, 1e200)]), 0.0);
        assert_eq!(sum_of_products(&[(max, max), (low, low), (-max, max)]), least);
        // Rounded once where the sum is under the least normal float: half the least float is none (to even), and
        // half and 2^-55 of it more is the least float. Rounded to 53 bits first it is the half, and then none.
        assert_eq!(sum_of_products(&[(low, lower)]), 0.0);
        assert_eq!(sum_of_products(&[(low, lower), (2f64.powi(-565), 2f64.powi(-565))]), least);
        assert_eq!(sum_of_products(&[(low, lower), (3.0 * low, lower), (-low, lower)]), 2.0 * least);
        // And at the largest: twice it less itself is itself, half its last place past it is past it, and less is not.
        assert_eq!(sum_of_products(&[(max, 2.0), (-max, 1.0)]), max);
        assert_eq!(sum_of_products(&[(max, 1.0), (max, 1.0)]), f64::INFINITY);
        assert_eq!(sum_of_products(&[(-max, 1.0), (-2f64.powi(970), 1.0)]), f64::NEG_INFINITY);
        assert_eq!(sum_of_products(&[(max, 1.0), (2f64.powi(969), 1.0), (2f64.powi(-1000), 2f64.powi(-1000))]), max);
        // A term that is not finite makes the sum what its terms' plain sum is.
        assert_eq!(sum_of_products(&[(f64::INFINITY, 2.0), (max, max)]), f64::INFINITY);
        assert!(sum_of_products(&[(f64::INFINITY, 1.0), (f64::NEG_INFINITY, 1.0)]).is_nan() && sum_of_products(&[(f64::INFINITY, 0.0)]).is_nan());
    }

    /// 2^52 u - (2^52 + 1) u is -u. Each product rounded before the two are subtracted, it reads -0.5 for u = 0.7071.
    #[test]
    fn products_that_cancel_52_bits_leave_their_difference_whole() {
        let (far, u) = (2f64.powi(52), std::f64::consts::FRAC_1_SQRT_2);
        assert_eq!(far * u - (far + 1.0) * u, -0.5);
        assert_eq!(sum_of_products(&[(far, u), (-(far + 1.0), u)]), -u);
        assert_eq!(cross([far, far + 1.0, 0.0], [u, u, 0.0])[2], -0.5);
    }

    /// Every float is itself held whole and read back, from the least to the largest, and what is not finite is what
    /// it was.
    #[test]
    fn a_float_held_whole_is_itself() {
        for x in [0.0, 1.0, -1.0, 0.1, -3e-310, f64::from_bits(1), f64::MIN_POSITIVE, f64::MAX, -f64::MAX, 2f64.powi(52) + 1.0, 1e-300, std::f64::consts::PI] {
            assert_eq!(Exact::of(x).float().to_bits(), (x + 0.0).to_bits(), "{x:e}");
        }
        assert_eq!((Exact::of(f64::INFINITY).float(), Exact::of(f64::NEG_INFINITY).float()), (f64::INFINITY, f64::NEG_INFINITY));
        assert!(Exact::of(f64::NAN).float().is_nan() && (&Exact::of(f64::INFINITY) * &Exact::zero()).float().is_nan());
        assert!(!Exact::of(f64::NAN).at_most(&Exact::of(1.0)) && Exact::of(-2.0).at_most(&Exact::of(-2.0)) && !Exact::of(1.0).at_most(&Exact::of(0.5)));
    }

    /// A number over another is the float nearest the quotient: of two floats, what the floats' own division gives, and
    /// of numbers that are no floats, the same, at either end of them.
    #[test]
    fn a_number_over_another_is_the_float_nearest_it() {
        let whole = |x: f64| Exact::of(x);
        for n in -40..40 {
            for d in (-40..40).filter(|d| *d != 0) {
                let (n, d) = (f64::from(n) * 0.1, f64::from(d) * 0.3);
                assert_eq!(whole(n).over(&whole(d)).to_bits(), (n / d + 0.0).to_bits(), "{n} over {d}");
            }
        }
        let (max, least) = (f64::MAX, f64::from_bits(1));
        for (n, d) in [(max, least), (least, max), (max, 3.0), (least, 0.75), (1.0, max), (3e-320, 7.0), (max, 0.5), (-max, 0.999), (1e308, -1e-10)] {
            assert_eq!(whole(n).over(&whole(d)).to_bits(), (n / d).to_bits(), "{n:e} over {d:e}");
        }
        // Past the floats on the way: the largest squared over three of it, and the least squared over three of it.
        assert_eq!((&whole(max) * &whole(max)).over(&(&whole(max) * &whole(3.0))), max / 3.0);
        assert_eq!((&whole(least) * &whole(least)).over(&(&whole(least) * &whole(0.25))), 4.0 * least);
        // Halves of the least float go to even, and anything past a half goes up.
        let of = |x: f64| &whole(least) * &whole(x);
        assert_eq!([1.0, 3.0, 5.0, 7.0].map(|x| of(x).over(&whole(2.0)) / least), [0.0, 2.0, 2.0, 4.0]);
        assert_eq!((&of(1.0) + &(&of(1.0) * &of(1.0))).over(&whole(2.0)), least);
        assert_eq!(((&whole(max) + &whole(2f64.powi(970))).over(&whole(1.0)), (&whole(max) + &whole(2f64.powi(969))).over(&whole(-1.0))), (f64::INFINITY, -max));
        assert!(whole(f64::NAN).over(&whole(1.0)).is_nan() && whole(0.0).over(&whole(-3.0)) == 0.0);
    }

    /// A number over a root is the float nearest the quotient, which the float quotient of the two rounded is not: over
    /// every pair of small whole numbers it is the nearest of the float quotient and its two neighbours, told apart by
    /// their squares, whole. And at the ends of the floats, where neither the number nor what it is over is a float.
    #[test]
    fn a_number_over_a_root_is_the_float_nearest_it() {
        let whole = |x: f64| Exact::of(x);
        // |x - n / sqrt d| against |y - n / sqrt d|, for x and y either side of it: by (x + y)^2 d against 4 n^2.
        let nearer = |x: f64, y: f64, n: f64, d: f64| {
            let mid = &whole(x) + &whole(y);
            let (lhs, rhs) = (&(&mid * &mid) * &whole(d), &whole(4.0) * &(&whole(n) * &whole(n)));
            if x < y { rhs.at_most(&lhs) } else { lhs.at_most(&rhs) }
        };
        let mut off = 0;
        for n in 1..60 {
            for d in 1..60 {
                let (n, d) = (f64::from(n), f64::from(d));
                let (q, plain) = (whole(n).over_root(&whole(d)), n / d.sqrt());
                off += u32::from(q != plain);
                for other in [q.next_down(), q.next_up()] {
                    assert!(nearer(q, other, n, d), "{n} over the root of {d}: {q:e} against {other:e}");
                }
            }
        }
        assert!(off > 100, "the float quotient is not the nearest for {off} of them");
        assert_eq!((whole(3.0).over_root(&whole(4.0)), whole(-1.0).over_root(&whole(1.0)), whole(0.0).over_root(&whole(2.0))), (1.5, -1.0, 0.0));
        // The largest float squared, twice, over the root of its fourth power, four times: itself. And the least so.
        for x in [f64::MAX, f64::from_bits(1), 2f64.powi(-1022), 3e-320] {
            let (two, four) = (&whole(x) * &whole(x), &(&whole(x) * &whole(x)) * &(&whole(x) * &whole(x)));
            assert_eq!((&two * &two).over_root(&(&four * &four)), 1.0);
            assert_eq!((&two * &whole(x)).over_root(&four), x);
            assert_eq!((&four * &whole(x)).over_root(&(&four * &four)), x);
        }
        // Under the least float: 0.49 of it is none, 0.6 of it is it, and half of it is none (to even), 1.5 of it two.
        let least = whole(f64::from_bits(1));
        let (norm, of) = (whole(1.0 + 0.5625 * 0.5625), |x: f64| &least * &whole(x));
        assert_eq!((of(0.5625).over_root(&norm), of(0.75).over_root(&whole(1.5625)), of(-0.75).over_root(&whole(1.5625))), (0.0, f64::from_bits(1), -f64::from_bits(1)));
        assert_eq!((of(0.5).over_root(&whole(1.0)), of(1.5).over_root(&whole(1.0)), of(2.5).over_root(&whole(1.0))), (0.0, f64::from_bits(2), f64::from_bits(2)));
        // Past the largest: half its last place past it is infinite, and less is it.
        let max = whole(f64::MAX);
        assert_eq!((&max + &whole(2f64.powi(970))).over_root(&whole(1.0)), f64::INFINITY);
        assert_eq!((&max + &whole(2f64.powi(969))).over_root(&whole(1.0)), f64::MAX);
        assert!(whole(f64::NAN).over_root(&whole(1.0)).is_nan() && whole(f64::INFINITY).over_root(&whole(2.0)) == f64::INFINITY);
    }
}
