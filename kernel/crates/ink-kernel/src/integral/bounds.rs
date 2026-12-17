mod round;

use super::clipping::BoxGeom;
use super::faces::{ALWAYS, MAYBE, MOMENTS, NEVER, Region};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_interval_grad};
#[cfg(test)]
use ink_core::eval::{eval_interval_every, eval_interval_grad_every, throttled_count};
use ink_core::graph::{BinOp, UnOp};
use ink_core::interval::{G, I, add_o, add_up, div_o, mul_o, mul_up, sub_o, un};
use ink_core::tape::{Op, Tape};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

#[inline]
fn span(v: I) -> f64 {
    sub_o(I::point(v.hi), I::point(v.lo)).hi
}

#[inline]
fn box_sides(b: [I; 3]) -> [I; 3] {
    b.map(|x| sub_o(I::point(x.hi), I::point(x.lo)))
}

#[inline]
pub(super) fn box_volume(b: [I; 3]) -> I {
    let side = box_sides(b);
    mul_o(mul_o(side[0], side[1]), side[2])
}

#[inline]
pub(super) fn intersect(a: I, b: I) -> I {
    I::new(a.lo.max(b.lo), a.hi.min(b.hi))
}

#[inline]
pub(super) fn narrow(a: I, b: I) -> I {
    let (lo, hi) = (a.lo.max(b.lo), a.hi.min(b.hi));
    if lo <= hi { I::new(lo, hi) } else { a }
}

pub(super) fn centred(g: &Tape, ctx: &Ctx, b: [I; 3], vol: I) -> (I, [I; 3]) {
    let side = box_sides(b);
    let gg = eval_interval_grad(g, ctx, b);
    let centre: V3 = b.map(|x| x.mid());
    let mut centred = mul_o(vol, eval_interval(g, ctx, centre.map(I::point), None));
    for k in 0..3 {
        let area = mul_o(side[(k + 1) % 3], side[(k + 2) % 3]);
        let half = |d: I| mul_o(mul_o(area, mul_o(d, d)), I::point(0.5));
        let up = half(sub_o(I::point(b[k].hi), I::point(centre[k])));
        let down = half(sub_o(I::point(centre[k]), I::point(b[k].lo)));
        centred = add_o(centred, sub_o(mul_o(gg.d[k], up), mul_o(gg.d[k], down)));
    }
    (centred, gg.d)
}

#[derive(Default)]
pub(super) struct FxHasher(u64);

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ b as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.0 = (self.0.rotate_left(5) ^ i as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

pub(super) type Memo = HashMap<(usize, u8, u64, u64), u32, BuildHasherDefault<FxHasher>>;

/// The volume of the material a box's joins make: its terms' faces as a region, measured (faces.rs).
#[cfg(test)]
pub(super) fn branch_volume(t: &Tape, ctx: &Ctx, b: [I; 3], vol: I, over: Vec<G>) -> I {
    let at = eval_interval_every(t, ctx, b.map(|x| I::point(x.mid())));
    let (mut joins, mut memo, mut region) = (Vec::new(), Memo::default(), Region::default());
    branch_volume_in(t, &BoxGeom::new(b), vol, &over, &at, None, &mut joins, &mut memo, &mut region, false, false).0
}

#[allow(clippy::too_many_arguments)]
pub(super) fn branch_volume_in(
    t: &Tape,
    geom: &BoxGeom,
    vol: I,
    over: &[G],
    at: &[I],
    picked: Option<(&[u8], &[bool])>,
    joins: &mut Vec<bool>,
    memo: &mut Memo,
    region: &mut Region,
    moments: bool,
    fast_region: bool,
) -> (I, bool, Option<[I; MOMENTS]>) {
    let n = t.ssa.len();
    joins.clear();
    joins.resize(n, false);
    for (j, ins) in t.ssa.iter().enumerate() {
        if let Some((ch, live)) = picked {
            if !live[j] {
                continue;
            }
            if let Some(a) = t.pick(ch, j) {
                joins[j] = joins[a as usize];
                continue;
            }
        }
        joins[j] = match ins.op {
            Op::Bin(BinOp::Max | BinOp::Min | BinOp::Emax) | Op::Un(UnOp::Abs) | Op::Select => true,
            Op::Tag(_) | Op::Lipschitz | Op::Un(UnOp::Neg) => joins[ins.a as usize],
            Op::Bin(BinOp::Mul) if ins.a == ins.b => false,
            Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div) => joins[ins.a as usize] || joins[ins.b as usize],
            _ => false,
        };
    }
    let choices = picked.map(|(ch, _)| ch);
    let terms = Terms { t, reach: geom.reach(), over, at, joins, choices, visits: std::cell::Cell::new(TERM_VISITS) };
    let root = choices.map_or(n - 1, |ch| t.picked(ch, n - 1));
    memo.clear();
    region.clear();
    let part = terms.part(root, false, I::point(0.0), false, 64, region, memo);
    let (volume, held) =
        if fast_region { region.measure_budget(part, geom.b, geom.c, vol, moments, 32, 3, 1.0 / 128.0) } else { region.measure(part, geom.b, geom.c, vol, moments) };
    (volume, region.is_flat(part), held)
}

/// Fast pre-check before `eval_interval_grad`: returns `true` when the active top-level CSG tree
/// strictly exceeds `Region`'s capacity (32 faces or 64 parts), so building a `Region` would overflow.
pub(super) fn overflows_region(t: &Tape, choices: Option<&[u8]>) -> bool {
    let n = t.len();
    if n < 128 {
        return false;
    }
    let mut stack = [0usize; 128];
    let mut top = 1usize;
    stack[0] = n - 1;
    let mut leaves = 0usize;
    let mut nodes = 0usize;
    while top > 0 {
        top -= 1;
        let mut j = choices.map_or(stack[top], |ch| t.picked(ch, stack[top]));
        while let Op::Tag(_) | Op::Lipschitz | Op::Real | Op::Read | Op::Deriv(_) | Op::Un(UnOp::Neg) = t.ssa[j].op {
            j = choices.map_or(t.ssa[j].a as usize, |ch| t.picked(ch, t.ssa[j].a as usize));
        }
        let ins = t.ssa[j];
        match ins.op {
            Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) => {
                nodes += 1;
                if nodes > 64 || top + 2 > stack.len() {
                    return true;
                }
                stack[top] = ins.a as usize;
                stack[top + 1] = ins.b as usize;
                top += 2;
            }
            Op::Select => {
                nodes += 3;
                if nodes > 64 || top + 3 > stack.len() {
                    return true;
                }
                stack[top] = ins.a as usize;
                stack[top + 1] = ins.b as usize;
                stack[top + 2] = ins.c as usize;
                top += 3;
            }
            _ => {
                leaves += 1;
                nodes += 1;
                if leaves > 32 || nodes > 64 {
                    return true;
                }
            }
        }
    }
    false
}

/// The ten moments about `about` of material of volume `vol` whose moments from the box's low corner are `held`:
/// x - about = u + e, with e the corner less `about`.
pub(super) fn moments_about(b: [I; 3], about: V3, vol: I, held: &[I; MOMENTS]) -> [I; 10] {
    let e: [I; 3] = std::array::from_fn(|k| sub_o(I::point(b[k].lo), I::point(about[k])));
    let first = |k: usize| add_o(held[k], mul_o(e[k], vol));
    let square = |k: usize| add_o(add_o(held[3 + k], mul_o(mul_o(I::point(2.0), e[k]), held[k])), mul_o(un(UnOp::Square, e[k]), vol));
    let product = |j: usize, a: usize, c: usize| add_o(add_o(held[j], mul_o(e[a], held[c])), add_o(mul_o(e[c], held[a]), mul_o(mul_o(e[a], e[c]), vol)));
    [vol, first(0), first(1), first(2), square(0), square(1), square(2), product(6, 0, 1), product(7, 1, 2), product(8, 2, 0)]
}

pub(super) fn can_branch(t: &Tape, choices: Option<&[u8]>) -> bool {
    let mut stack = [0usize; 64];
    let mut top = 1usize;
    stack[0] = t.ssa.len() - 1;
    let mut steps = 0usize;
    while top > 0 {
        top -= 1;
        let j = choices.map_or(stack[top], |ch| t.picked(ch, stack[top]));
        steps += 1;
        if steps > 64 {
            return true;
        }
        let ins = t.ssa[j];
        match ins.op {
            Op::Bin(BinOp::Max | BinOp::Min | BinOp::Emax) | Op::Un(UnOp::Abs) | Op::Select => return true,
            Op::Tag(_) | Op::Lipschitz | Op::Un(UnOp::Neg) => {
                if top >= stack.len() {
                    return true;
                }
                stack[top] = ins.a as usize;
                top += 1;
            }
            Op::Bin(BinOp::Mul) if ins.a == ins.b => {}
            // A root may be a round term's.
            Op::Un(UnOp::Sqrt) => return true,
            Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div) => {
                if top + 2 > stack.len() {
                    return true;
                }
                stack[top] = ins.a as usize;
                stack[top + 1] = ins.b as usize;
                top += 2;
            }
            _ => {}
        }
    }
    false
}

pub(super) fn has_sign_join(t: &Tape) -> bool {
    let above_0 = |k: u32| matches!(t.ssa[k as usize].op, Op::Const(c) if c > 0.0);
    let mut i = t.len() - 1;
    loop {
        let ins = t.ssa[i];
        match ins.op {
            Op::Tag(_) | Op::Un(UnOp::Neg) => i = ins.a as usize,
            Op::Bin(BinOp::Mul) if above_0(ins.a) => i = ins.b as usize,
            Op::Bin(BinOp::Mul) if above_0(ins.b) => i = ins.a as usize,
            Op::Bin(BinOp::Max | BinOp::Min | BinOp::Emax) => return true,
            _ => return false,
        }
    }
}

#[cfg(test)]
pub(super) fn joins(t: &Tape) -> bool {
    t.ssa.iter().any(|x| matches!(x.op, Op::Bin(BinOp::Max | BinOp::Min | BinOp::Emax) | Op::Un(UnOp::Abs) | Op::Select))
}

#[cfg(test)]
pub(super) fn every_value(t: &Tape, ctx: &Ctx, b: [I; 3]) -> (Vec<G>, bool) {
    let throttled = throttled_count();
    let over = eval_interval_grad_every(t, ctx, b);
    let own = t.remainders.is_empty() && throttled_count() == throttled;
    (over, own)
}

#[cfg(test)]
pub(super) fn over_slopes(t: &Tape, ctx: &Ctx, b: [I; 3], over: Option<&(Vec<G>, bool)>) -> [I; 3] {
    match over {
        Some((over, true)) => over[over.len() - 1].d,
        _ => eval_interval_grad(t, ctx, b).d,
    }
}

struct Terms<'a> {
    t: &'a Tape,
    reach: V3,
    over: &'a [G],
    at: &'a [I],
    joins: &'a [bool],
    choices: Option<&'a [u8]>,
    visits: std::cell::Cell<usize>,
}

const KINK_SEARCH: usize = 64;
const TERM_VISITS: usize = 1024;

impl Terms<'_> {
    fn point(&self, k: usize) -> Option<I> {
        let v = self.over[k].v;
        (v.lo == v.hi && v.lo.is_finite()).then_some(v)
    }

    fn number(&self, k: usize) -> Option<I> {
        self.point(k).filter(|v| v.lo != 0.0)
    }

    /// All or none of the box, where a term's range over it says so: below 0, or at most 0 where `closed`.
    fn fixed(range: I, closed: bool) -> Option<u32> {
        match closed {
            _ if range.hi < 0.0 => Some(ALWAYS),
            true if range.hi <= 0.0 => Some(ALWAYS),
            true if range.lo > 0.0 => Some(NEVER),
            false if range.lo >= 0.0 => Some(NEVER),
            _ => None,
        }
    }

    /// A join of the value `j` whose side is not known (its slopes unbounded: a fold's seam) is bounded by the
    /// value's own face too, which may be (a fold under an abs is continuous).
    fn with_own(&self, j: usize, flip: bool, t: I, closed: bool, sides: [u32; 2], joined: u32, r: &mut Region) -> u32 {
        if !sides.contains(&MAYBE) {
            return joined;
        }
        let own = self.leaf(j, flip, t, closed, r);
        r.known(joined, own)
    }

    /// The face of the value `j` itself, negated if `flip`, less the level `t`: a round one where it is one.
    fn leaf(&self, j: usize, flip: bool, t: I, closed: bool, r: &mut Region) -> u32 {
        let sign = |x: I| if flip { un(UnOp::Neg, x) } else { x };
        r.round(sub_o(sign(self.at[j]), t), self.over[j].d.map(sign), self.round(j, flip, t), closed)
    }

    /// A term is linear where its slopes over the box are single numbers, to their rounding
    /// (measured against the gradient's overall scale so rotated axes whose zero component carries
    /// `[-eps, +eps]` cancellation noise still qualify; `off()` adds every axis's exact span to slack).
    fn linear(&self, k: usize) -> bool {
        let scale = self.over[k].d.iter().fold(0.0_f64, |m, d| m.max(d.lo.abs().max(d.hi.abs())));
        let tol = 64.0 * f64::EPSILON * scale;
        self.over[k].d.iter().all(|d| d.is_finite() && d.hi - d.lo <= tol) && self.at[k].is_finite()
    }

    /// A linear term as a row: its value at the centre and its slopes.
    fn row(&self, k: usize) -> [f64; 4] {
        [self.at[k].mid(), self.over[k].d[0].mid(), self.over[k].d[1].mid(), self.over[k].d[2].mid()]
    }

    /// The most a linear term is off its row over the box, rounded strictly up so subnormal or
    /// underflowing slope-reach products never round to zero before scaling.
    fn off(&self, k: usize) -> f64 {
        let mut e = span(self.at[k]);
        for a in 0..3 {
            e = add_up(e, mul_up(span(self.over[k].d[a]), self.reach[a]));
        }
        e
    }

    /// Where the value `j`, negated if `flip`, is below the level `t` (at most it where `closed`), as a part of `r`.
    #[allow(clippy::too_many_arguments)]
    fn part(&self, j: usize, flip: bool, t: I, closed: bool, depth: u32, r: &mut Region, memo: &mut Memo) -> u32 {
        let j = self.choices.map_or(j, |ch| self.t.picked(ch, j));
        let sign = |x: I| if flip { un(UnOp::Neg, x) } else { x };
        let g = &self.over[j];
        let range = sub_o(sign(g.v), t);
        if let Some(fixed) = Self::fixed(range, closed) {
            return fixed;
        }
        let key = (j, flip as u8 | (closed as u8) << 1, t.lo.to_bits(), t.hi.to_bits());
        if let Some(&x) = memo.get(&key) {
            return x;
        }
        let left = self.visits.get();
        let follow = depth > 0 && self.joins[j] && left > 0 && t.lo.is_finite() && t.hi.is_finite();
        let ins = self.t.ssa[j];
        let (a, e) = (ins.a as usize, ins.b as usize);
        let x = if !follow {
            self.leaf(j, flip, t, closed, r)
        } else {
            self.visits.set(left - 1);
            let depth = depth - 1;
            if let Some((k, flip, t)) = self.through(j, flip, t) {
                self.part(k, flip, t, closed, depth, r, memo)
            } else {
                match ins.op {
                    Op::Lipschitz => {
                        let (inner, own) = (self.part(a, flip, t, closed, depth, r, memo), self.leaf(j, flip, t, closed, r));
                        r.known(inner, own)
                    }
                    // An emax is its max only at levels of at most 0.
                    Op::Bin(op @ (BinOp::Max | BinOp::Min | BinOp::Emax)) if op != BinOp::Emax || if flip { t.lo >= 0.0 } else { t.hi <= 0.0 } => {
                        let (x, y) = (self.part(a, flip, t, closed, depth, r, memo), self.part(e, flip, t, closed, depth, r, memo));
                        let joined = if (op == BinOp::Min) == flip { r.and(x, y) } else { r.or(x, y) };
                        self.with_own(j, flip, t, closed, [x, y], joined, r)
                    }
                    // Over 0 an emax is below a level where both are and, where both are over 0, their length is.
                    Op::Bin(BinOp::Emax) => {
                        let (zero, long) = (I::point(0.0), self.corner(j, [a, e], flip, t, closed, r));
                        let (x, y) = (self.part(a, flip, t, closed, depth, r, memo), self.part(e, flip, t, closed, depth, r, memo));
                        if flip {
                            let (pa, pe) = (self.part(a, true, zero, closed, depth, r, memo), self.part(e, true, zero, closed, depth, r, memo));
                            let (past, either) = (r.and(pa, pe), r.or(x, y));
                            let far = r.and(past, long);
                            r.or(either, far)
                        } else {
                            let (na, ne) = (self.part(a, false, zero, true, depth, r, memo), self.part(e, false, zero, true, depth, r, memo));
                            let (aside, both) = (r.or(na, ne), r.and(x, y));
                            let near = r.or(aside, long);
                            r.and(both, near)
                        }
                    }
                    Op::Select => {
                        let cond = self.over[a].v;
                        let c = ins.c as usize;
                        if cond.hi < 0.0 {
                            self.part(e, flip, t, closed, depth, r, memo)
                        } else if cond.lo >= 0.0 {
                            self.part(c, flip, t, closed, depth, r, memo)
                        } else {
                            // Its first where the condition is below 0, its second where it is at least 0, and where both are below either way.
                            let zero = I::point(0.0);
                            let (first, second) = (self.part(a, false, zero, false, depth, r, memo), self.part(a, true, zero, true, depth, r, memo));
                            let (x, y) = (self.part(e, flip, t, closed, depth, r, memo), self.part(c, flip, t, closed, depth, r, memo));
                            let (on_first, on_second, both) = (r.and(first, x), r.and(second, y), r.and(x, y));
                            let picked = r.or(on_first, on_second);
                            r.or(picked, both)
                        }
                    }
                    // |a| is below a level where a and -a both are; -|a| where either is.
                    Op::Un(UnOp::Abs) => {
                        let (x, y) = (self.part(a, false, t, closed, depth, r, memo), self.part(a, true, t, closed, depth, r, memo));
                        let joined = if flip { r.or(x, y) } else { r.and(x, y) };
                        self.with_own(j, flip, t, closed, [x, y], joined, r)
                    }
                    _ => match self.kink(j, flip, t, closed, r) {
                        Some((sides, joined)) => self.with_own(j, flip, t, closed, sides, joined, r),
                        None => self.leaf(j, flip, t, closed, r),
                    },
                }
            }
        };
        memo.insert(key, x);
        x
    }

    fn through(&self, j: usize, flip: bool, t: I) -> Option<(usize, bool, I)> {
        let sign = |x: I| if flip { un(UnOp::Neg, x) } else { x };
        let scaled = |x: usize, n: I| match n {
            n if n.lo > 0.0 => Some((x, flip, div_o(t, n))),
            n if n.hi < 0.0 => Some((x, !flip, div_o(t, un(UnOp::Neg, n)))),
            _ => None,
        };
        let ins = self.t.ssa[j];
        let (a, e) = (ins.a as usize, ins.b as usize);
        match ins.op {
            Op::Tag(_) => Some((a, flip, t)),
            Op::Un(UnOp::Neg) => Some((a, !flip, t)),
            Op::Bin(op @ (BinOp::Add | BinOp::Sub)) => match (self.point(a), self.point(e)) {
                (_, Some(n)) => Some((a, flip, sub_o(t, sign(if op == BinOp::Sub { un(UnOp::Neg, n) } else { n })))),
                (Some(n), _) => Some((e, flip != (op == BinOp::Sub), sub_o(t, sign(n)))),
                _ => None,
            },
            Op::Bin(BinOp::Mul) if a != e => match (self.number(a), self.number(e)) {
                (_, Some(n)) => scaled(a, n),
                (Some(n), _) => scaled(e, n),
                _ => None,
            },
            Op::Bin(BinOp::Div) => self.number(e).and_then(|n| scaled(a, div_o(I::point(1.0), n))),
            _ => None,
        }
    }

    /// c |g| + q with q no number: below a level where c g + q and -c g + q both are (c > 0), or where either is (c < 0).
    fn kink(&self, j: usize, flip: bool, t: I, closed: bool, r: &mut Region) -> Option<([u32; 2], u32)> {
        let one = I::point(if flip { -1.0 } else { 1.0 });
        let mut rest = Vec::new();
        let mut budget = KINK_SEARCH;
        let (_, g, a) = self.path(j, one, &mut rest, &mut budget)?;
        let (mut rv, mut rc, mut rd) = (I::point(0.0), I::point(0.0), [I::point(0.0); 3]);
        for &(k, coef) in &rest {
            let og = &self.over[k];
            rv = add_o(rv, mul_o(coef, og.v));
            rc = add_o(rc, mul_o(coef, self.at[k]));
            for axis in 0..3 {
                rd[axis] = add_o(rd[axis], mul_o(coef, og.d[axis]));
            }
        }
        let og = &self.over[g];
        let mut side = |a: I| {
            let d = std::array::from_fn(|axis| add_o(mul_o(a, og.d[axis]), rd[axis]));
            Self::fixed(sub_o(add_o(mul_o(a, og.v), rv), t), closed).unwrap_or_else(|| r.round(sub_o(add_o(mul_o(a, self.at[g]), rc), t), d, None, closed))
        };
        let (x, y) = (side(a), side(un(UnOp::Neg, a)));
        Some(([x, y], if a.lo > 0.0 { r.and(x, y) } else { r.or(x, y) }))
    }

    fn path(&self, j: usize, coef: I, rest: &mut Vec<(usize, I)>, budget: &mut usize) -> Option<(usize, usize, I)> {
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        let j = self.choices.map_or(j, |ch| self.t.picked(ch, j));
        let ins = self.t.ssa[j];
        let (a, b) = (ins.a as usize, ins.b as usize);
        let either = |rest: &mut Vec<(usize, I)>, budget: &mut usize, (p, cp): (usize, I), (o, co): (usize, I)| {
            let n = rest.len();
            rest.push((o, co));
            if let Some(x) = self.path(p, cp, rest, budget) {
                return Some(x);
            }
            rest.truncate(n);
            None
        };
        match ins.op {
            Op::Tag(_) | Op::Lipschitz => self.path(a, coef, rest, budget),
            Op::Un(UnOp::Neg) => self.path(a, un(UnOp::Neg, coef), rest, budget),
            Op::Un(UnOp::Abs) => {
                let r = self.over[a].v;
                (r.lo < 0.0 && r.hi > 0.0 && (coef.lo > 0.0 || coef.hi < 0.0)).then_some((j, a, coef))
            }
            Op::Bin(BinOp::Mul) if ins.a != ins.b => match (self.number(a), self.number(b)) {
                (_, Some(c)) => self.path(a, mul_o(coef, c), rest, budget),
                (Some(c), _) => self.path(b, mul_o(coef, c), rest, budget),
                _ => None,
            },
            Op::Bin(BinOp::Div) => self.number(b).and_then(|c| self.path(a, div_o(coef, c), rest, budget)),
            Op::Bin(op @ (BinOp::Add | BinOp::Sub)) => {
                let other = if op == BinOp::Sub { un(UnOp::Neg, coef) } else { coef };
                either(rest, budget, (a, coef), (b, other)).or_else(|| either(rest, budget, (b, other), (a, coef)))
            }
            _ => None,
        }
    }
}
