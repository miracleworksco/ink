//! The field's sign as a set expression of half-spaces, and the choices its instructions make.

use crate::tape::{FIRST, Op, SECOND, Tape};
use ink_core::graph::{BinOp, UnOp};
use ink_core::interval;
use ink_core::interval::{I, add_dir};

/// Which values of one term a set holds: those below a level (`below`) or above it, the level
/// itself too unless `strict`; the level is somewhere from `lo` to `hi`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Key {
    pub(super) id: u32,
    pub(super) lo: f64,
    pub(super) hi: f64,
    pub(super) below: bool,
    pub(super) strict: bool,
}

impl Key {
    /// No value of the term is in both.
    pub(super) fn excludes(&self, o: &Key) -> bool {
        if self.id != o.id || self.below == o.below {
            return false;
        }
        let (under, over) = if self.below { (self, o) } else { (o, self) };
        over.lo > under.hi || over.lo == under.hi && (over.strict || under.strict)
    }
}

#[derive(Clone, Debug)]
pub(super) enum Set {
    All,
    No,
    /// Surely within where `sure[0] + sure[1..] . d <= 0` (None: nowhere surely), and nowhere but
    /// where `may` is (None: anywhere), `d` from the cube's centre.
    Half {
        sure: Option<[f64; 4]>,
        may: Option<[f64; 4]>,
        key: Option<Key>,
    },
    /// A term the bounds cannot follow: at most all of the cube, at least none of it.
    Open,
    /// A set that holds the first and lies within the second.
    Between(Box<Set>, Box<Set>),
    /// A set of one term's values, however it is bounded.
    Known(Key, Box<Set>),
    And(Vec<Set>),
    Or(Vec<Set>),
}

pub(super) fn and2(a: Set, b: Set) -> Set {
    match (a, b) {
        (Set::No, _) | (_, Set::No) => Set::No,
        (Set::All, x) | (x, Set::All) => x,
        (Set::And(mut xs), Set::And(ys)) => {
            xs.extend(ys);
            Set::And(xs)
        }
        (Set::And(mut xs), y) => {
            xs.push(y);
            Set::And(xs)
        }
        (x, Set::And(mut ys)) => {
            ys.push(x);
            Set::And(ys)
        }
        (x, y) => Set::And(vec![x, y]),
    }
}

pub(super) fn or2(a: Set, b: Set) -> Set {
    match (a, b) {
        (Set::All, _) | (_, Set::All) => Set::All,
        (Set::No, x) | (x, Set::No) => x,
        (Set::Or(mut xs), Set::Or(ys)) => {
            xs.extend(ys);
            Set::Or(xs)
        }
        (Set::Or(mut xs), y) => {
            xs.push(y);
            Set::Or(xs)
        }
        (x, Set::Or(mut ys)) => {
            ys.push(x);
            Set::Or(ys)
        }
        (x, y) => Set::Or(vec![x, y]),
    }
}

pub(super) fn and(xs: impl IntoIterator<Item = Set>) -> Set {
    let mut iter = xs.into_iter();
    let mut acc = Set::All;
    for x in &mut iter {
        acc = and2(acc, x);
        if matches!(acc, Set::No) {
            return Set::No;
        }
    }
    acc
}

pub(super) fn or(xs: impl IntoIterator<Item = Set>) -> Set {
    let mut iter = xs.into_iter();
    let mut acc = Set::No;
    for x in &mut iter {
        acc = or2(acc, x);
        if matches!(acc, Set::All) {
            return Set::All;
        }
    }
    acc
}

/// Whether every value in `v` is on the asked side of every level in `lv` (Some(true)), or none
/// is of any (Some(false)). A set grown reaches values `reach` further.
pub(super) fn decide(v: I, lv: I, below: bool, strict: bool, reach: f64) -> Option<bool> {
    let (least, most) = (add_dir(v.lo, -reach, false), add_dir(v.hi, reach, true));
    let (all, none) = match (below, strict) {
        (true, true) => (v.hi < lv.lo, least >= lv.hi),
        (true, false) => (v.hi <= lv.lo, least > lv.hi),
        (false, true) => (v.lo > lv.hi, most <= lv.lo),
        (false, false) => (v.lo >= lv.hi, most < lv.lo),
    };
    if all {
        Some(true)
    } else if none {
        Some(false)
    } else {
        None
    }
}

/// A level's end moved out by the rounding of a value near `by`, and by `more`.
pub(super) fn ease(e: f64, by: f64, more: f64, upper: bool) -> f64 {
    let m = 4.0 * f64::EPSILON * by.abs() + more;
    if m == 0.0 || !e.is_finite() || m.is_nan() {
        e
    } else if upper {
        (e + m).next_up()
    } else {
        (e - m).next_down()
    }
}

pub(super) fn eased(lv: I, more: f64) -> I {
    I::new(ease(lv.lo, lv.lo, more, false), ease(lv.hi, lv.hi, more, true))
}

/// The levels a term is against where its sum with a term within `k` is against `lv`. A sum is
/// below 0 exactly where its terms' is: only a level off 0 rounds.
pub(super) fn less(lv: I, k: I) -> I {
    I::new(ease(add_dir(lv.lo, -k.hi, false), lv.lo, 0.0, false), ease(add_dir(lv.hi, -k.lo, true), lv.hi, 0.0, true))
}

/// Input thresholds for a rounded exponential or logarithm. Widen the output
/// first because a single subnormal rounding cell can span many input floats.
pub(super) fn exp_threshold(lv: I) -> I {
    let outputs = interval::widen(lv, 4);
    let lo = if outputs.lo > 0.0 { interval::un(UnOp::Ln, I::point(outputs.lo)).lo } else { f64::NEG_INFINITY };
    let hi = if outputs.hi > 0.0 { interval::un(UnOp::Ln, I::point(outputs.hi)).hi } else { f64::NEG_INFINITY };
    I::new(lo, hi)
}

pub(super) fn ln_threshold(lv: I) -> I {
    let e = interval::un(UnOp::Exp, interval::widen(lv, 4));
    I::new(e.lo.max(0.0), e.hi)
}

/// Outside the subnormal range a nonzero product or quotient cannot round to zero.
pub(super) const TINY: f64 = f64::MIN_POSITIVE;

/// Terms' identities: one number for one function of the point, whichever reading bounds it.
#[derive(Default)]
pub(super) struct Ids {
    known: Vec<((u32, [u32; 3]), u32)>,
}

impl Ids {
    pub(super) fn of(&mut self, n: usize, i: usize, args: [u32; 3]) -> u32 {
        let key = (i as u32, args);
        if let Some(&(_, id)) = self.known.iter().find(|&&(k, _)| k == key) {
            return id;
        }
        let next = (n + self.known.len()) as u32;
        self.known.push((key, next));
        next
    }
}

/// The two terms instruction `j` is a mix of, and their share: `q + k (p - q)` with `k` from 0
/// to 1 by its bounds `v`. A value from the one term to the other (to within its sum's
/// rounding, which parts them by no volume), that never falls as either rises.
pub(super) fn mix_of(tape: &Tape, v: &[I], j: usize) -> Option<([usize; 2], usize)> {
    let ssa = &tape.ssa;
    let through = |j: u32| {
        let mut j = j as usize;
        while let Op::Tag(_) | Op::Real | Op::Lipschitz = ssa[j].op {
            j = ssa[j].a as usize;
        }
        j
    };
    let Op::Bin(BinOp::Add) = ssa[j].op else { return None };
    let (x, y) = (through(ssa[j].a), through(ssa[j].b));
    // The term it starts from, and the share of the way to the other.
    [(x, y), (y, x)].into_iter().find_map(|(from, part)| {
        let Op::Bin(BinOp::Mul) = ssa[part].op else { return None };
        let (m, n) = (through(ssa[part].a), through(ssa[part].b));
        [(m, n), (n, m)].into_iter().find_map(|(k, way)| {
            let Op::Bin(BinOp::Sub) = ssa[way].op else { return None };
            let (to, back) = (through(ssa[way].a), through(ssa[way].b));
            (back == from && v[k].lo >= 0.0 && v[k].hi <= 1.0).then_some(([to, from], k))
        })
    })
}

/// The term a choice is, where it is one of its terms throughout: as `ch` has it, or by its
/// terms' bounds `v`. One term at most the other throughout is their minimum, where they tie too.
pub(super) fn picked(tape: &Tape, ch: &[u8], v: &[I], i: usize) -> Option<usize> {
    let ins = tape.ssa[i];
    let (a, b, c) = (ins.a as usize, ins.b as usize, ins.c as usize);
    let through = |mut j: usize| {
        while let Op::Tag(_) | Op::Real | Op::Lipschitz = tape.ssa[j].op {
            j = tape.ssa[j].a as usize;
        }
        j
    };
    // Whether `x` is `of` less a term never under 0 (`less`), or plus one: never over `of`.
    let under = |x: usize, of: usize, less: bool| {
        let (x, of) = (through(x), through(of));
        let ins = tape.ssa[x];
        let (p, q) = (ins.a as usize, ins.b as usize);
        match ins.op {
            Op::Bin(BinOp::Sub) => through(p) == of && if less { v[q].lo >= 0.0 } else { v[q].hi <= 0.0 },
            Op::Bin(BinOp::Add) => {
                (through(p) == of && if less { v[q].hi <= 0.0 } else { v[q].lo >= 0.0 }) || (through(q) == of && if less { v[p].hi <= 0.0 } else { v[p].lo >= 0.0 })
            }
            _ => false,
        }
    };
    // Whether `x` is a mix of the two terms `of` is the minimum (`least`) or the maximum of: it
    // is from the one to the other, so never under their minimum nor over their maximum. `x` may
    // be such a mix clamped to them already.
    let between = |x: usize, of: usize, least: bool| {
        let (x, of) = (through(x), through(of));
        let ends = match (tape.ssa[of].op, least) {
            (Op::Bin(BinOp::Min), true) | (Op::Bin(BinOp::Max), false) => [through(tape.ssa[of].a as usize), through(tape.ssa[of].b as usize)],
            _ => return false,
        };
        let same = |m: Option<[usize; 2]>| m.is_some_and(|m| m == ends || m == [ends[1], ends[0]]);
        let mix = |j: usize| mix_of(tape, v, j).map(|m| m.0);
        // A mix, or the maximum of one and its terms' minimum (which is the mix).
        let clamped = |x: usize| {
            let ins = tape.ssa[x];
            let (p, q) = (through(ins.a as usize), through(ins.b as usize));
            let least_of = |m: usize| matches!(tape.ssa[m].op, Op::Bin(BinOp::Min)) && same(Some([through(tape.ssa[m].a as usize), through(tape.ssa[m].b as usize)]));
            matches!(ins.op, Op::Bin(BinOp::Max)) && (same(mix(p)) && least_of(q) || same(mix(q)) && least_of(p))
        };
        same(mix(x)) || clamped(x)
    };
    match (ins.op, ch[i]) {
        (Op::Bin(BinOp::Min | BinOp::Max), _) if a == b => Some(a),
        (Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax), FIRST) => Some(a),
        (Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax), SECOND) => Some(b),
        (Op::Select, FIRST) => Some(b),
        (Op::Select, SECOND) => Some(c),
        (Op::Bin(BinOp::Min), _) if v[a].hi <= v[b].lo => Some(a),
        (Op::Bin(BinOp::Min), _) if v[b].hi <= v[a].lo => Some(b),
        // A term less one never under 0 is their minimum, as a blend less its fillet is.
        (Op::Bin(BinOp::Min), _) if under(a, b, true) => Some(a),
        (Op::Bin(BinOp::Min), _) if under(b, a, true) => Some(b),
        (Op::Bin(BinOp::Max), _) if under(a, b, false) => Some(a),
        (Op::Bin(BinOp::Max), _) if under(b, a, false) => Some(b),
        // A mix clamped to its terms is the mix: std's blend.
        (Op::Bin(BinOp::Max), _) if between(a, b, true) => Some(a),
        (Op::Bin(BinOp::Max), _) if between(b, a, true) => Some(b),
        (Op::Bin(BinOp::Min), _) if between(a, b, false) => Some(a),
        (Op::Bin(BinOp::Min), _) if between(b, a, false) => Some(b),
        (Op::Bin(BinOp::Max), _) if v[a].lo >= v[b].hi => Some(a),
        (Op::Bin(BinOp::Max), _) if v[b].lo >= v[a].hi => Some(b),
        // An emax is its greater term where the other is at most 0.
        (Op::Bin(BinOp::Emax), _) if v[b].hi <= 0.0 && v[b].hi <= v[a].lo => Some(a),
        (Op::Bin(BinOp::Emax), _) if v[a].hi <= 0.0 && v[a].hi <= v[b].lo => Some(b),
        (Op::Select, _) if v[a].hi < 0.0 => Some(b),
        (Op::Select, _) if v[a].lo >= 0.0 => Some(c),
        _ => None,
    }
}
