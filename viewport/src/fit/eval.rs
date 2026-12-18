//! A formula's steps bounded over several boxes in one pass. The cut asks this of each box below
//! a repeat collapsed for it (input.rs): there the formula is the collapsed one's, jump free, and
//! no box narrows it, so a box's eight eighths are bounded together, a box to a lane.
//!
//! Constants (and what is made of them alone) are bounded once, when the steps are read, by the
//! kernel's own rules; x, y and z and what is made of them in every pass. Each bound is rounded
//! outward: it holds the real number's value, and so the doubles' too (rounding to nearest is
//! monotonic: a float result is at least the rounded lower end, which is at least one float
//! below it). Plus, minus, times, a quotient and a root are correctly rounded, so one float out
//! holds them; the rest run the kernel's interval rules a lane at a time.

use super::Step;
use crate::compiled::{BINARY, UNARY};
use ink_core::interval::{self, I};

/// Boxes bounded in one pass at most: a box's eighths.
pub const LANES: usize = 8;

/// An operand is a constant's bound (`Batch::consts`) where this bit is set, else a slot.
const CONST: u32 = 1 << 31;

#[derive(Clone, Copy, Debug)]
struct Ins {
    op: u8,
    a: u32,
    b: u32,
    c: u32,
}

/// The steps a pass runs: slots 0, 1 and 2 are x, y and z, slot 3 + k the k-th of `ins`.
#[derive(Debug)]
pub struct Batch {
    consts: Vec<I>,
    ins: Vec<Ins>,
    out: u32,
}

/// The float below `x` (`x` itself at -inf); never NaN.
#[inline(always)]
fn down(x: f64) -> f64 {
    let b = x.to_bits();
    let d = if x > 0.0 {
        b - 1
    } else if x == 0.0 {
        0x8000_0000_0000_0001
    } else {
        b + 1
    };
    if x == f64::NEG_INFINITY { x } else { f64::from_bits(d) }
}

/// The float above `x` (`x` itself at +inf).
#[inline(always)]
fn up(x: f64) -> f64 {
    -down(-x)
}

/// A lower end that is NaN (inf - inf, 0 inf) is no bound: -inf.
#[inline(always)]
fn lo_of(x: f64) -> f64 {
    if x.is_nan() { f64::NEG_INFINITY } else { x }
}

#[inline(always)]
fn hi_of(x: f64) -> f64 {
    if x.is_nan() { f64::INFINITY } else { x }
}

impl Batch {
    /// None where a step is none the fit reads (fittable).
    pub fn new(s: &[Step]) -> Option<Batch> {
        if s.is_empty() || !super::fittable(s) {
            return None;
        }
        let arity = |op: u8| if op < 5 { 0 } else { 1 + (op >= 15) as usize + (op >= 24) as usize };
        // Each step's bound where it reads no coordinate.
        let mut fixed: Vec<Option<I>> = Vec::with_capacity(s.len());
        for x in s {
            let f = |j: u32| fixed[j as usize];
            fixed.push(match x.op {
                0 => Some(I::point(x.v)),
                1..=3 => None,
                5..=14 => f(x.a).map(|a| interval::un(UNARY[x.op as usize - 5], a)),
                15..=23 => f(x.a).zip(f(x.b)).map(|(a, b)| interval::bin(BINARY[x.op as usize - 15], a, b).0),
                _ => match (f(x.a), f(x.b), f(x.c)) {
                    (Some(c), Some(a), Some(b)) => Some(interval::select(c, a, b).0),
                    _ => None,
                },
            });
        }
        // Only what the root reads is run.
        let root = s.len() - 1;
        let mut need = vec![false; s.len()];
        need[root] = true;
        for k in (0..s.len()).rev() {
            if need[k] && fixed[k].is_none() {
                let x = s[k];
                [x.a, x.b, x.c][..arity(x.op)].iter().for_each(|&j| need[j as usize] = true);
            }
        }
        let (mut consts, mut ins) = (Vec::new(), Vec::new());
        let mut at = vec![0u32; s.len()];
        for k in 0..s.len() {
            if !need[k] {
                continue;
            }
            let x = s[k];
            at[k] = if let Some(v) = fixed[k] {
                consts.push(v);
                (consts.len() as u32 - 1) | CONST
            } else if x.op <= 3 {
                x.op as u32 - 1
            } else {
                let n = arity(x.op);
                let arg = |i: usize, j: u32| if i < n { at[j as usize] } else { 0 };
                ins.push(Ins { op: x.op, a: arg(0, x.a), b: arg(1, x.b), c: arg(2, x.c) });
                3 + ins.len() as u32 - 1
            };
        }
        Some(Batch { consts, ins, out: at[root] })
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.ins.len()
    }

    /// The formula's bound over each box, `L` of them.
    pub fn bound<const L: usize>(&self, lo: &[[f64; 3]; L], hi: &[[f64; 3]; L]) -> [I; L] {
        thread_local! {
            static SLOTS: std::cell::Cell<Vec<f64>> = const { std::cell::Cell::new(Vec::new()) };
        }
        if self.out & CONST != 0 {
            return [self.consts[(self.out & !CONST) as usize]; L];
        }
        let mut v = SLOTS.with(std::cell::Cell::take);
        let n = 3 + self.ins.len();
        let need = 2 * n * L;
        if v.len() < need {
            v.resize(need, 0.0);
        }
        let out = {
            let (l, h) = v[..need].split_at_mut(n * L);
            let (l, h) = (l.as_chunks_mut::<L>().0, h.as_chunks_mut::<L>().0);
            for a in 0..3 {
                l[a] = std::array::from_fn(|k| lo[k][a]);
                h[a] = std::array::from_fn(|k| hi[k][a]);
            }
            #[cfg(target_arch = "x86_64")]
            {
                if L >= 4 && std::arch::is_x86_feature_detected!("avx2") {
                    // SAFETY: CPU support for `avx2` was checked immediately above.
                    unsafe { self.run_avx2::<L>(l, h) };
                } else {
                    self.run::<L>(l, h);
                }
            }
            #[cfg(not(target_arch = "x86_64"))]
            {
                self.run::<L>(l, h);
            }
            let o = self.out as usize;
            std::array::from_fn(|k| I::new(l[o][k], h[o][k]))
        };
        SLOTS.with(|s| s.set(v));
        out
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn run_avx2<const L: usize>(&self, l: &mut [[f64; L]], h: &mut [[f64; L]]) {
        self.run::<L>(l, h);
    }

    #[inline(always)]
    fn run<const L: usize>(&self, l: &mut [[f64; L]], h: &mut [[f64; L]]) {
        for (k, x) in self.ins.iter().enumerate() {
            let get = |j: u32| -> ([f64; L], [f64; L]) {
                if j & CONST != 0 {
                    let c = self.consts[(j & !CONST) as usize];
                    ([c.lo; L], [c.hi; L])
                } else {
                    (l[j as usize], h[j as usize])
                }
            };
            let a = get(x.a);
            let r: ([f64; L], [f64; L]) = match x.op {
                // -x
                5 => (a.1.map(|v| -v), a.0.map(|v| -v)),
                // |x|
                6 => (std::array::from_fn(|i| a.0[i].max(-a.1[i]).max(0.0)), std::array::from_fn(|i| (-a.0[i]).max(a.1[i]))),
                // The kernel's root of a negative is 0.
                7 => (std::array::from_fn(|i| down(a.0[i].max(0.0).sqrt()).max(0.0)), std::array::from_fn(|i| up(a.1[i].max(0.0).sqrt()))),
                8 => square(a),
                14 => (a.0.map(f64::floor), a.1.map(f64::floor)),
                op @ 9..=13 => {
                    let mut r = ([0.0; L], [0.0; L]);
                    let uop = UNARY[op as usize - 5];
                    for i in 0..L {
                        let iv = interval::un(uop, I::new(a.0[i], a.1[i]));
                        (r.0[i], r.1[i]) = (iv.lo, iv.hi);
                    }
                    r
                }
                15 => {
                    let b = get(x.b);
                    (std::array::from_fn(|i| down(lo_of(a.0[i] + b.0[i]))), std::array::from_fn(|i| up(hi_of(a.1[i] + b.1[i]))))
                }
                16 => {
                    let b = get(x.b);
                    (std::array::from_fn(|i| down(lo_of(a.0[i] - b.1[i]))), std::array::from_fn(|i| up(hi_of(a.1[i] - b.0[i]))))
                }
                17 if x.a == x.b => square(a),
                17 => {
                    let b = get(x.b);
                    let mut r = ([0.0; L], [0.0; L]);
                    for i in 0..L {
                        let p0 = a.0[i] * b.0[i];
                        let p1 = a.0[i] * b.1[i];
                        let p2 = a.1[i] * b.0[i];
                        let p3 = a.1[i] * b.1[i];
                        let lo = lo_of(p0).min(lo_of(p1)).min(lo_of(p2)).min(lo_of(p3));
                        let hi = hi_of(p0).max(hi_of(p1)).max(hi_of(p2)).max(hi_of(p3));
                        r.0[i] = down(lo);
                        r.1[i] = up(hi);
                    }
                    r
                }
                // Over a divisor of one sign, the extreme quotients; else the kernel's rule
                // (x / 0 is 0).
                18 => {
                    let b = get(x.b);
                    let mut r = ([0.0; L], [0.0; L]);
                    for i in 0..L {
                        if (b.0[i] > 0.0 || b.1[i] < 0.0) && b.0[i].is_finite() && b.1[i].is_finite() {
                            let q0 = a.0[i] / b.0[i];
                            let q1 = a.0[i] / b.1[i];
                            let q2 = a.1[i] / b.0[i];
                            let q3 = a.1[i] / b.1[i];
                            let lo = lo_of(q0).min(lo_of(q1)).min(lo_of(q2)).min(lo_of(q3));
                            let hi = hi_of(q0).max(hi_of(q1)).max(hi_of(q2)).max(hi_of(q3));
                            (r.0[i], r.1[i]) = (down(lo), up(hi));
                        } else {
                            let iv = interval::bin(BINARY[3], I::new(a.0[i], a.1[i]), I::new(b.0[i], b.1[i])).0;
                            (r.0[i], r.1[i]) = (iv.lo, iv.hi);
                        }
                    }
                    r
                }
                19 => {
                    let b = get(x.b);
                    (std::array::from_fn(|i| a.0[i].min(b.0[i])), std::array::from_fn(|i| a.1[i].min(b.1[i])))
                }
                20 => {
                    let b = get(x.b);
                    (std::array::from_fn(|i| a.0[i].max(b.0[i])), std::array::from_fn(|i| a.1[i].max(b.1[i])))
                }
                24 => {
                    // a is the condition: b where it is below 0, c where not.
                    let (p, q) = (get(x.b), get(x.c));
                    let mut r = ([0.0; L], [0.0; L]);
                    for i in 0..L {
                        (r.0[i], r.1[i]) = if a.1[i] < 0.0 {
                            (p.0[i], p.1[i])
                        } else if a.0[i] >= 0.0 {
                            (q.0[i], q.1[i])
                        } else {
                            (p.0[i].min(q.0[i]), p.1[i].max(q.1[i]))
                        };
                    }
                    r
                }
                op => {
                    let b = get(x.b);
                    let mut r = ([0.0; L], [0.0; L]);
                    let bop = BINARY[op as usize - 15];
                    for i in 0..L {
                        let iv = interval::bin(bop, I::new(a.0[i], a.1[i]), I::new(b.0[i], b.1[i])).0;
                        (r.0[i], r.1[i]) = (iv.lo, iv.hi);
                    }
                    r
                }
            };
            (l[3 + k], h[3 + k]) = r;
        }
    }
}

#[inline(always)]
fn square<const L: usize>(a: ([f64; L], [f64; L])) -> ([f64; L], [f64; L]) {
    let mut r = ([0.0; L], [0.0; L]);
    for i in 0..L {
        let (lo, hi) = (a.0[i].max(-a.1[i]).max(0.0), (-a.0[i]).max(a.1[i]));
        r.0[i] = down(lo * lo).max(0.0);
        r.1[i] = up(hi * hi);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiled::value_of;

    struct Dice(u64);
    impl Dice {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() * n as f64) as usize % n
        }
    }

    /// The kernel's rules on every step, as its tapes bound them (a product of a value with
    /// itself its square).
    fn kernel(s: &[Step], lo: [f64; 3], hi: [f64; 3]) -> I {
        let mut v: Vec<I> = Vec::new();
        for x in s {
            v.push(match x.op {
                0 => I::point(x.v),
                1..=3 => I::new(lo[x.op as usize - 1], hi[x.op as usize - 1]),
                17 if x.a == x.b => interval::un(UNARY[3], v[x.a as usize]),
                5..=14 => interval::un(UNARY[x.op as usize - 5], v[x.a as usize]),
                15..=23 => interval::bin(BINARY[x.op as usize - 15], v[x.a as usize], v[x.b as usize]).0,
                _ => interval::select(v[x.a as usize], v[x.b as usize], v[x.c as usize]).0,
            });
        }
        *v.last().unwrap()
    }

    /// In doubles, as the formula is defined at a point.
    fn at(s: &[Step], p: [f64; 3]) -> f64 {
        let mut v: Vec<f64> = Vec::new();
        for x in s {
            let arg = |i: u32, n: u8| if x.op >= n { v[i as usize] } else { 0.0 };
            v.push(match x.op {
                0 => x.v,
                1..=3 => p[x.op as usize - 1],
                op => value_of(op as u32, arg(x.a, 5), arg(x.b, 15), arg(x.c, 24)),
            });
        }
        *v.last().unwrap()
    }

    const SPECIAL: [f64; 12] = [0.0, -0.0, 1.0, -1.0, 5e-324, -5e-324, 2.2250738585072014e-308, 1e300, -1e300, f64::INFINITY, f64::NEG_INFINITY, 0.5];

    /// A random formula of every step kind the fit reads, over x, y and z and a few constants
    /// (now and then an extreme one).
    fn formula(d: &mut Dice, n: usize) -> Vec<Step> {
        let mut s = vec![Step { op: 1, ..Default::default() }, Step { op: 2, ..Default::default() }, Step { op: 3, ..Default::default() }];
        for _ in 0..n {
            let k = s.len() as u32;
            let pick = |d: &mut Dice| d.below(k as usize) as u32;
            let op = [0, 0, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 15, 16, 16, 17, 17, 18, 19, 19, 20, 20, 21, 22, 23, 24][d.below(27)] as u8;
            let v = if d.below(8) == 0 { SPECIAL[d.below(SPECIAL.len())] } else { (d.next() - 0.5) * 8.0 };
            s.push(Step { op, a: pick(d), b: pick(d), c: pick(d), v });
        }
        s
    }

    fn a_box(d: &mut Dice) -> ([f64; 3], [f64; 3]) {
        let mut lo = [0.0; 3];
        let mut hi = [0.0; 3];
        for a in 0..3 {
            let c = (d.next() - 0.5) * 6.0;
            let e = [0.0, 1e-12, 1e-3, 0.5, 3.0][d.below(5)];
            (lo[a], hi[a]) = (c, c + e);
        }
        (lo, hi)
    }

    fn holds(b: I, v: f64) -> bool {
        v.is_nan() || (b.lo <= v && v <= b.hi)
    }

    /// Every lane's bound holds every point's value in doubles (x, y, z, constants, extreme
    /// constants and all, at the corners, the centre and inside), and where the formula is of
    /// correctly rounded and exact steps alone, the kernel's bound over its box (a float wider
    /// at most where the kernel's is exact).
    #[test]
    fn a_pass_bounds_each_box_as_the_kernel_does() {
        let mut d = Dice(0x9e37_79b9_7f4a_7c15);
        let (mut boxes, mut points) = (0, 0);
        for f in 0..3000 {
            let s = formula(&mut d, 1 + f % 40);
            let fast = Batch::new(&s).unwrap();
            // (The kernel's rules for the rest are not monotonic in their operands' bounds, a
            // float off: sin at an end a float further out is not always lower.)
            let rounded = s.iter().all(|x| !(9..=13).contains(&x.op) && !(21..=23).contains(&x.op));
            let mut lo = [[0.0; 3]; LANES];
            let mut hi = [[0.0; 3]; LANES];
            for k in 0..LANES {
                (lo[k], hi[k]) = a_box(&mut d);
            }
            let many = fast.bound::<LANES>(&lo, &hi);
            for k in 0..LANES {
                let one = fast.bound::<1>(&[lo[k]], &[hi[k]])[0];
                assert_eq!((one.lo.to_bits(), one.hi.to_bits()), (many[k].lo.to_bits(), many[k].hi.to_bits()), "a lane is a box alone");
                let r = kernel(&s, lo[k], hi[k]);
                assert!(!rounded || (many[k].lo <= r.lo && many[k].hi >= r.hi), "{s:?} over [{:?}, {:?}]: {:?}, the kernel's {r:?}", lo[k], hi[k], many[k]);
                boxes += 1;
                for q in 0..27 {
                    let p: [f64; 3] = std::array::from_fn(|a| {
                        if q == 26 { lo[k][a] + (hi[k][a] - lo[k][a]) * d.next() } else { lo[k][a] + (hi[k][a] - lo[k][a]) * ((q / [1, 3, 9][a]) % 3) as f64 * 0.5 }
                    });
                    let p: [f64; 3] = std::array::from_fn(|a| p[a].clamp(lo[k][a], hi[k][a]));
                    let v = at(&s, p);
                    assert!(holds(many[k], v), "{s:?} at {p:?}: {v} outside {:?}", many[k]);
                    points += 1;
                }
            }
        }
        assert!(boxes > 20_000 && points > 500_000);
    }

    /// Plus, minus, times, a root and a quotient over points: within a float of the kernel's,
    /// and holding the double's at every extreme operand.
    #[test]
    fn each_rounded_rule_holds_the_double_at_extremes() {
        let st = |op: u8, a: u32, b: u32| Step { op, a, b, c: 0, v: 0.0 };
        for op in [7u8, 8, 15, 16, 17, 18, 19, 20] {
            for &x in &SPECIAL {
                for &y in &SPECIAL {
                    // x and y as the first two coordinates, a point box.
                    let s = vec![st(1, 0, 0), st(2, 0, 0), st(op, 0, 1)];
                    let fast = Batch::new(&s).unwrap();
                    let b = fast.bound::<1>(&[[x, y, 0.0]], &[[x, y, 0.0]])[0];
                    let v = at(&s, [x, y, 0.0]);
                    assert!(holds(b, v), "op {op} of {x} and {y}: {v} outside {b:?}");
                    let r = kernel(&s, [x, y, 0.0], [x, y, 0.0]);
                    assert!(b.lo <= r.lo && b.hi >= r.hi, "op {op} of {x} and {y}: {b:?}, the kernel's {r:?}");
                    assert!(!b.lo.is_nan() && !b.hi.is_nan());
                }
            }
        }
    }

    #[test]
    fn the_float_either_side() {
        for &x in &SPECIAL {
            if x.is_finite() || x == f64::NEG_INFINITY {
                assert_eq!(up(x).to_bits(), x.next_up().to_bits(), "{x}");
            }
            if x.is_finite() || x == f64::INFINITY {
                assert_eq!(down(x).to_bits(), x.next_down().to_bits(), "{x}");
            }
        }
        assert_eq!(up(f64::INFINITY), f64::INFINITY);
        assert_eq!(down(f64::NEG_INFINITY), f64::NEG_INFINITY);
    }

    /// Constants are bounded when the steps are read, as the kernel bounds them, and what only
    /// they make runs in no pass; a constant formula is its bound.
    #[test]
    fn constants_are_bounded_once() {
        let st = |op: u8, a: u32, b: u32, v: f64| Step { op, a, b, c: 0, v };
        let s = vec![st(0, 0, 0, 2.0), st(7, 0, 0, 0.0), st(11, 1, 0, 0.0), st(1, 0, 0, 0.0), st(17, 3, 2, 0.0), st(15, 4, 1, 0.0)];
        let fast = Batch::new(&s).unwrap();
        assert_eq!(fast.len(), 2, "x sin(sqrt 2) + sqrt 2: a product and a sum per pass");
        let k = Batch::new(&s[..3]).unwrap();
        assert_eq!(k.len(), 0);
        let b = k.bound::<1>(&[[0.0; 3]], &[[1.0; 3]])[0];
        assert_eq!(b, kernel(&s[..3], [0.0; 3], [1.0; 3]));
    }
}
