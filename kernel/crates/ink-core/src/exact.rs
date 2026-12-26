//! A value claim reads the exact fraction, so a comparison within rounding of
//! its limit is not decided by the float.

use crate::graph::{BinOp, UnOp};
use crate::interval::I;
use num_rational::BigRational;
use std::cmp::Ordering;

/// Numbers too large for Ratio. Only these and operations on them need big integers.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fraction(BigRational);

impl crate::save::Save for Fraction {
    fn save(&self, w: &mut crate::save::Saver) {
        self.0.to_string().save(w);
    }
    fn load(r: &mut crate::save::Loader) -> Option<Self> {
        Some(Self(String::load(r)?.parse().ok()?))
    }
}

impl From<Ratio> for Fraction {
    fn from(r: Ratio) -> Self {
        Self(r.big())
    }
}

impl Fraction {
    pub fn decimal(digits: &str, scale: Ratio) -> Option<Self> {
        let (m, e) = match digits.split_once(['e', 'E']) {
            Some((m, e)) => (m, e.parse::<i32>().ok()?),
            None => (digits, 0),
        };
        let places = m.split_once('.').map_or(0, |(_, f)| f.len());
        let power = e.checked_sub(i32::try_from(places).ok()?)?;
        // A zero alone can have an arbitrary exponent in a short literal.
        let whole = BigRational::from_integer(m.replace('.', "").parse().ok()?);
        if whole == BigRational::from_integer(0.into()) {
            return Some(Self(whole));
        }
        if power.unsigned_abs() as usize > m.len() + 400 {
            return None;
        }
        Some(Self(whole * BigRational::from_integer(10.into()).pow(power) * scale.big()))
    }

    // Repeated squaring must not double the work at every node indefinitely.
    // Beyond this, the outward enclosure still applies.
    fn bounded(q: BigRational) -> Option<Self> {
        (q.numer().bits().max(q.denom().bits()) <= 4096).then_some(Self(q))
    }

    pub fn un(&self, op: UnOp) -> Option<Self> {
        let a = &self.0;
        Self::bounded(match op {
            UnOp::Neg => -a,
            UnOp::Abs => a.max(&-a).clone(),
            UnOp::Square => a * a,
            UnOp::Floor => a.floor(),
            _ => return None,
        })
    }

    pub fn bin(&self, op: BinOp, other: &Self) -> Option<Self> {
        let (a, b) = (&self.0, &other.0);
        Self::bounded(match op {
            BinOp::Add => a + b,
            BinOp::Sub => a - b,
            BinOp::Mul => a * b,
            BinOp::Div if b != &BigRational::from_integer(0.into()) => a / b,
            BinOp::Min => a.min(b).clone(),
            BinOp::Max => a.max(b).clone(),
            BinOp::Pow if b.is_integer() => {
                let k = i32::try_from(b.numer()).ok()?;
                if !(0..=64).contains(&k) {
                    return None;
                }
                a.pow(k)
            }
            _ => return None,
        })
    }
}

crate::saved! {
/// n / d, d > 0, in lowest terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ratio {
    pub n: i128,
    pub d: i128,
}
}

pub(crate) fn gcd(mut a: u128, mut b: u128) -> u128 {
    if a <= u64::MAX as u128 && b <= u64::MAX as u128 {
        let (mut x, mut y) = (a as u64, b as u64);
        while y != 0 {
            (x, y) = (y, x % y);
        }
        return x as u128;
    }
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

impl Ratio {
    pub fn new(n: i128, d: i128) -> Option<Ratio> {
        if d == 0 {
            return None;
        }
        if d == 1 {
            return Some(Ratio { n, d: 1 });
        }
        if n == 0 {
            return Some(Ratio { n: 0, d: 1 });
        }
        let g = gcd(n.unsigned_abs(), d.unsigned_abs());
        // A gcd of 2^127 requires d = i128::MIN and n = 0 or i128::MIN.
        let Ok(g) = i128::try_from(g) else {
            return Some(Ratio { n: i128::from(n != 0), d: 1 });
        };
        let (n, d) = (n.checked_div(g)?, d.checked_div(g)?);
        Some(if d < 0 { Ratio { n: n.checked_neg()?, d: d.checked_neg()? } } else { Ratio { n, d } })
    }

    pub fn of_decimal(s: &str) -> Option<Ratio> {
        let b = s.as_bytes();
        let (m, e) = match b.iter().position(|&c| matches!(c, b'e' | b'E')) {
            Some(i) => (&b[..i], s[i + 1..].parse::<i32>().ok()?),
            None => (b, 0),
        };
        let (neg, m) = match m.first() {
            Some(&b'-') => (true, &m[1..]),
            Some(&b'+') => (false, &m[1..]),
            _ => (false, m),
        };
        let (int, frac) = match m.iter().position(|&c| c == b'.') {
            Some(i) => (&m[..i], &m[i + 1..]),
            None => (m, &[][..]),
        };
        if int.is_empty() && frac.is_empty() {
            return None;
        }
        let mut mag: u128 = 0;
        for &c in int.iter().chain(frac) {
            if !c.is_ascii_digit() {
                return None;
            }
            mag = mag.checked_mul(10)?.checked_add((c - b'0') as u128)?;
        }
        let n: i128 = if mag == 0 {
            0
        } else if neg {
            if mag == (i128::MAX as u128) + 1 { i128::MIN } else { -(i128::try_from(mag).ok()?) }
        } else {
            i128::try_from(mag).ok()?
        };
        let exp = e.checked_sub(i32::try_from(frac.len()).ok()?)?;
        let pow = |k: i32| 10i128.checked_pow(k.unsigned_abs());
        if exp >= 0 { Some(Ratio { n: n.checked_mul(pow(exp)?)?, d: 1 }) } else { Ratio::new(n, pow(exp)?) }
    }

    /// What `op` makes of it, where that is a fraction.
    pub fn un(self, op: UnOp) -> Option<Ratio> {
        match op {
            UnOp::Neg => self.negate(),
            UnOp::Abs if self.n < 0 => self.negate(),
            UnOp::Abs => Some(self),
            UnOp::Square => self.times(self),
            UnOp::Floor => Ratio::new(self.n.div_euclid(self.d), 1),
            _ => None,
        }
    }

    /// What `op` makes of it and `b`, where that is a fraction.
    pub fn bin(self, op: BinOp, b: Ratio) -> Option<Ratio> {
        match op {
            BinOp::Add => self.plus(b),
            BinOp::Sub => self.minus(b),
            BinOp::Mul => self.times(b),
            BinOp::Div if b.n != 0 => self.over(b),
            BinOp::Min => Some(if self.cmp_to(b)? <= 0 { self } else { b }),
            BinOp::Max => Some(if self.cmp_to(b)? >= 0 { self } else { b }),
            BinOp::Pow if b.d == 1 && (0..=64).contains(&b.n) => (0..b.n).try_fold(Ratio { n: 1, d: 1 }, |p, _| p.times(self)),
            _ => None,
        }
    }

    /// The decimal a person sees in a float: the shortest that reads back as it, 2.1 of what holds 2.100000000000000088.
    pub fn shown(v: f64) -> Option<Ratio> {
        v.is_finite().then(|| Ratio::of_decimal(&format!("{v:e}"))).flatten()
    }

    pub fn of_f64(v: f64) -> Option<Ratio> {
        if !v.is_finite() {
            return None;
        }
        if v == 0.0 {
            return Some(Ratio { n: 0, d: 1 });
        }
        let bits = v.to_bits();
        let (sign, exp, frac) = ((bits >> 63) as i128, ((bits >> 52) & 0x7ff) as i32, (bits & ((1 << 52) - 1)) as i128);
        let (m, e) = if exp == 0 { (frac, -1074) } else { (frac | 1 << 52, exp - 1075) };
        let m = if sign == 1 { m.checked_neg()? } else { m };
        if e >= 0 {
            return Some(Ratio { n: m.checked_mul(1i128.checked_shl(e as u32).filter(|&p| p > 0)?)?, d: 1 });
        }
        let k = e.unsigned_abs();
        let d = 1i128.checked_shl(k).filter(|&p| p > 0)?;
        // The denominator is a power of two, so cancelling common factors only takes a shift.
        let shift = m.unsigned_abs().trailing_zeros().min(k);
        Some(Ratio { n: m >> shift, d: d >> shift })
    }

    pub fn negate(self) -> Option<Ratio> {
        Some(Ratio { n: self.n.checked_neg()?, d: self.d })
    }

    pub fn plus(self, o: Ratio) -> Option<Ratio> {
        Ratio::new(self.n.checked_mul(o.d)?.checked_add(o.n.checked_mul(self.d)?)?, self.d.checked_mul(o.d)?)
    }

    pub fn minus(self, o: Ratio) -> Option<Ratio> {
        Ratio::new(self.n.checked_mul(o.d)?.checked_sub(o.n.checked_mul(self.d)?)?, self.d.checked_mul(o.d)?)
    }

    pub fn times(self, o: Ratio) -> Option<Ratio> {
        Ratio::new(self.n.checked_mul(o.n)?, self.d.checked_mul(o.d)?)
    }

    pub fn over(self, o: Ratio) -> Option<Ratio> {
        Ratio::new(self.n.checked_mul(o.d)?, self.d.checked_mul(o.n)?)
    }

    fn big(self) -> BigRational {
        BigRational::new(self.n.into(), self.d.into())
    }

    pub fn order(self, o: Ratio) -> Ordering {
        match (self.n.checked_mul(o.d), o.n.checked_mul(self.d)) {
            (Some(a), Some(b)) => a.cmp(&b),
            _ => self.big().cmp(&o.big()),
        }
    }

    pub fn cmp_to(self, o: Ratio) -> Option<i32> {
        Some(self.order(o) as i32)
    }

    /// Its float where exact, else a few steps either side of the nearest (n and d
    /// each rounded, then their quotient).
    pub fn band(self) -> I {
        let v = self.n as f64 / self.d as f64;
        if Ratio::of_f64(v) == Some(self) {
            return I::point(v);
        }
        I::new(v.next_down().next_down().next_down(), v.next_up().next_up().next_up())
    }
}

crate::saved! {
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Exact {
    pub ratio: Option<Ratio>,
    pub band: I,
}
}

impl Exact {
    pub fn of(r: Ratio) -> Exact {
        Exact { ratio: Some(r), band: r.band() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_and_floats_are_their_exact_values() {
        assert_eq!(Ratio::of_decimal("25.4"), Ratio::new(127, 5));
        assert_eq!(Ratio::of_decimal("-1.5e3"), Ratio::new(-1500, 1));
        assert_eq!(Ratio::of_decimal("0.10"), Ratio::new(1, 10));
        assert_eq!(Ratio::of_decimal("000.00"), Ratio::new(0, 1));
        assert_eq!(Ratio::of_decimal("170141183460469231731687303715884105728"), None);
        assert_eq!(Ratio::of_f64(0.5), Ratio::new(1, 2));
        assert!(Ratio::of_f64(0.1).is_some_and(|r| r != Ratio::new(1, 10).unwrap()));
        let foot = Ratio::of_decimal("304.8").unwrap();
        let inch = Ratio::of_decimal("25.4").unwrap();
        assert_eq!(foot.over(inch.times(Ratio::new(12, 1).unwrap()).unwrap()), Ratio::new(1, 1));
        assert!(Ratio::new(1, 10).unwrap().band().contains(0.1) && Ratio::new(1, 3).unwrap().band().lo < 1.0 / 3.0);
    }

    #[test]
    fn exact_arithmetic_checks_signed_limits() {
        let min = Ratio::new(i128::MIN, 1).unwrap();
        assert_eq!(Ratio::of_f64(-2.0_f64.powi(127)), Some(min));
        assert_eq!(Ratio::of_decimal("-170141183460469231731687303715884105728"), Some(min));
        assert_eq!(min.negate(), None);
        assert_eq!(min.minus(min), Ratio::new(0, 1));
        assert_eq!(Ratio::new(i128::MIN, -1), None);
        assert_eq!(Ratio::new(1, i128::MIN), None);
        assert_eq!(Ratio::new(i128::MIN, i128::MIN), Ratio::new(1, 1));
        assert_eq!(Ratio::of_decimal("1.0e-2147483648"), None);
    }

    #[test]
    fn exact_fold_drops_an_unrepresentable_negation() {
        use crate::graph::{BinOp, Graph};
        let mut g = Graph::new();
        let lo = g.constant(-2.0_f64.powi(63));
        let scale = g.constant(2.0_f64.powi(64));
        let min = g.mul(lo, scale);
        assert_eq!(g.real_value(min).unwrap().ratio, Ratio::new(i128::MIN, 1));
        let positive = g.neg(min);
        let scale = g.constant(2.0_f64.powi(126));
        let two = g.bin(BinOp::Div, positive, scale);
        let five = g.constant(5.0);
        let seven = g.add(two, five);
        let rate = g.bin(BinOp::Div, seven, five);
        assert_eq!(g.real_value(positive).unwrap().ratio, None);
        assert_eq!(g.real_value(rate).unwrap().ratio, Ratio::new(7, 5));
    }
}
