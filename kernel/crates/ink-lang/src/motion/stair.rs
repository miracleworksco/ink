//! A stair a drive climbs less the slope it climbs, written again over one
//! step of the drive: a belt's tooth station (U + e) - p floor((U + e) / p), a
//! route piece's far end less the station, each S = c U + m F + e2 with
//! F = floor(A), A = l U + e1, c + m l = 0 and e1, e2 reading no U.
//!
//! In real numbers S is periodic in p = 1 / |l|: for U = b + n p + r, b a
//! multiple of p and r in [0, p), it is c r + m floor(l r + e1) + e2. Its floats
//! are not: the rounding of A grows with U and may cross a floor boundary that
//! no drive within a step of b crosses (U + 3 2^-34 at U = 2^20 + 1 less an ulp
//! rounds onto the next whole number). So S is written as
//!
//!   c r + m floor(l r + e1 + w1) + e2 + w2,  r = (U - b) - p floor((U - b) / p),
//!
//! w1, w2 `Within` bands that hold every float S takes. At each drive value and
//! point the float of A less the whole steps N it climbed, l b + sign(l) n, is
//! within w1 of l r + e1, so F less N is the written floor at some w1; and S's
//! float is then within w2 of the written sum at that floor. Each band is the
//! rounding of every operation of A and S (at most 2^-52 of its float, bounded
//! over the drive's travel, the region and every band, and an underflow), of
//! every operation written (over r in [0, p]), r itself as a float evaluator
//! holds it (an ulp of the drive off, and rounded), and the band's own sum. e1
//! and e2 are the floats the evaluator computes for them in both. So a bound of
//! what is written over one step of the drive, each band ranged over, holds of
//! every float S takes at any drive value, on both sides of every floor
//! boundary a rounding reaches. Only on the region: the field must be cut to
//! it.
//!
//! r is the exact remainder the period reader takes (`exact_integer_remainder`):
//! p a whole number and U - b at least 0. Where U may be below 0 the drive
//! becomes U - b, every other read of U reading (U - b) + b give or take the
//! two roundings that are (a third band).
//!
//! Every term the walks bound (e1, e2, the drive's travel) is bounded both as
//! a real number and as a point evaluator's float, so a term whose float leaves
//! its real bound (a corner reach) is never written.

use super::*;
use ink_core::exact::Ratio;
use ink_core::graph::{Fingerprint, Graph};
use interval::I;
use std::collections::{HashMap, HashSet};

/// The share of a step a band may reach.
const REACH: f64 = 0.25;

/// One stair: S = c U + m F + e2, F = floor(A), A = l U + e1, and how far rounding
/// moves the floats of A and of S from those.
struct Stair {
    sum: u32,
    floor: u32,
    l: Ratio,
    c: Ratio,
    m: Ratio,
    off: (f64, f64),
    pitch: f64,
}

/// u U + f F plus terms that read neither; a bound of its float; how far
/// rounding moves the float from the real sum of those (the terms' floats).
#[derive(Clone, Copy)]
struct Part {
    u: Ratio,
    f: Ratio,
    at: I,
    off: f64,
}

/// What a walk takes as given: U and its floats, F and its floats.
#[derive(Clone, Copy)]
struct Leaves {
    drive: (u32, I),
    floor: Option<(u32, I)>,
}

/// The roots with every stair of `drive` written over one step of it, and the
/// drive they read: `drive` or, where it may be below 0, `drive` less a
/// multiple of every pitch. The roots as they are where no floor reads the
/// drive. None where one does that no stair bounded here holds, or a time
/// derivative is read (the bands have no rate). `over` and `region` are every
/// moment, band and point the roots are read at.
pub(super) fn fold_stairs(g: &mut Graph, roots: &[u32], drive: u32, over: &Ctx, region: [I; 3]) -> Option<(Vec<u32>, u32)> {
    fold(g, roots, drive, over, region, false)
}

// First fold the travelled distance round a loop. The path itself may
// then use floors of that distance (which piece or tooth owns a point).
// Leave those intact. The caller checks the period of every output.
pub(super) fn fold_travel(g: &mut Graph, roots: &[u32], drive: u32, over: &Ctx) -> Option<(Vec<u32>, u32)> {
    fold(g, roots, drive, over, [I::ENTIRE; 3], true)
}

fn fold(g: &mut Graph, roots: &[u32], drive: u32, over: &Ctx, region: [I; 3], first: bool) -> Option<(Vec<u32>, u32)> {
    let nodes = g.reachable(roots);
    let reads = reading(g, &nodes, drive)?;
    let mut floors: Vec<u32> = nodes.iter().copied().filter(|&n| matches!(g.nodes[n as usize], Node::Un(UnOp::Floor, a) if reads.contains(&a))).collect();
    if first {
        let mut nested = HashSet::new();
        for &n in &nodes {
            let node = g.nodes[n as usize];
            let (c, k) = node.children();
            if matches!(node, Node::Un(UnOp::Floor, a) if reads.contains(&a)) || c[..k].iter().any(|j| nested.contains(j)) {
                nested.insert(n);
            }
        }
        floors.retain(|&f| matches!(g.nodes[f as usize], Node::Un(UnOp::Floor, a) if !nested.contains(&a)));
    }
    if floors.is_empty() {
        return Some((roots.to_vec(), drive));
    }
    if nodes.iter().any(|&n| matches!(g.nodes[n as usize], Node::Deriv(_, _, 3))) {
        return None;
    }
    let mut parents: HashMap<u32, Vec<u32>> = HashMap::new();
    for &n in &nodes {
        let (c, k) = g.nodes[n as usize].children();
        for &a in &c[..k] {
            parents.entry(a).or_default().push(n);
        }
    }
    let mut free = Free { over, region, of: HashMap::new() };
    let travel = free.of(g, drive);
    if !travel.is_finite() {
        return None;
    }
    let mut stairs: Vec<Stair> = Vec::new();
    for &f in &floors {
        let found = stairs_of(g, f, (drive, travel), &parents, &mut free)?;
        if found.is_empty() {
            return None;
        }
        stairs.extend(found);
    }
    let step = stairs.iter().try_fold(1u64, |l, s| lcm(l, s.pitch as u64))? as f64;
    let base = match travel.lo >= 0.0 {
        true => 0.0,
        // A whole number of every pitch, at least a step below the drive.
        false => -(((-travel.lo) / step).ceil() + 1.0) * step,
    };
    let reach = interval::add_up(interval::mag(travel), -base);
    if !(interval::add_up(reach, step) <= (1u64 << 52) as f64) {
        return None;
    }
    let shifted = match base == 0.0 {
        true => drive,
        false => {
            let b = g.constant(base);
            g.sub(drive, b)
        }
    };
    let mut map: HashMap<u32, u32> = HashMap::new();
    for s in &stairs {
        let written = write(g, s, drive, shifted, reach, &mut free)?;
        map.insert(s.sum, written);
    }
    if base != 0.0 {
        // (U - b) + b is U's float only to two roundings (and an underflow): every
        // other read of U reads it give or take those, so a select on U at
        // -5e-324, whose shifted float rounds back to 0, still reads both sides.
        let size = interval::add_up(reach, 1.0).next_up();
        let err = interval::add_up(rounding(I::point(size)), rounding(I::point(size)));
        let b = g.constant(base);
        let back = g.add(shifted, b);
        let id = Fingerprint::default().str("stair drive shift rounding").word(drive as u64).f64(base).f64(err).value() as u64;
        let near = g.within(-err, err, 0.0, id);
        map.insert(drive, g.add(back, near));
    }
    let written: Vec<u32> = roots.iter().map(|&n| g.replace(n, &map)).collect();
    // It reads the drive through the shifted drive alone.
    if base != 0.0 {
        let zero = g.constant(0.0);
        let cut: Vec<u32> = written.iter().map(|&n| g.replace(n, &[(shifted, zero)].into())).collect();
        if g.reachable(&cut).contains(&drive) {
            return None;
        }
    }
    Some((written, shifted))
}

/// The nodes that read `drive`. None where a corner reach does (its corners are
/// read beside its children).
fn reading(g: &Graph, nodes: &[u32], drive: u32) -> Option<HashSet<u32>> {
    let mut reads = HashSet::new();
    // Ids are made children first.
    for &n in nodes {
        let (c, k) = g.nodes[n as usize].children();
        if n == drive || c[..k].iter().any(|a| reads.contains(a)) {
            reads.insert(n);
        }
        if matches!(g.nodes[n as usize], Node::CornerReach(..)) && g.reachable(&[n]).contains(&drive) {
            return None;
        }
    }
    Some(reads)
}

/// Bounds of every term's real number and of its float as a point evaluator
/// computes it, over every moment, band and point: the two can part (a corner
/// reach's float is past its real bound), and each walk reads both. A term
/// either bounds as not finite, or as no float at all, is unbounded.
struct Free<'a> {
    over: &'a Ctx,
    region: [I; 3],
    of: HashMap<u32, I>,
}

impl Free<'_> {
    fn of(&mut self, g: &Graph, n: u32) -> I {
        *self.of.entry(n).or_insert_with(|| {
            let tape = Tape::new(g, n);
            let real = ink_core::eval::eval_interval(&tape, self.over, self.region, None);
            let float = ink_core::eval::eval_interval_rounded_while(&tape, self.over, self.region, &[], &mut Vec::new(), || Ok::<(), std::convert::Infallible>(()));
            match float {
                Ok(Some(f)) if real.is_finite() && f.is_finite() && real.lo <= real.hi && f.lo <= f.hi => interval::hull(real, f),
                _ => I::ENTIRE,
            }
        })
    }
}

/// At most 2^-53 of the exact result, which is under 2^-52 of a float of at
/// most this size, and an underflow's absolute error.
fn rounding(size: I) -> f64 {
    interval::add_up(interval::mul_up(interval::mag(size), f64::EPSILON), f64::MIN_POSITIVE)
}

/// The stairs a floor of the drive is in: the nearest sums above it, through
/// sums, negations, and products and quotients by constants, where its slope
/// cancels the drive's. None where its argument is no such sum.
fn stairs_of(g: &Graph, floor: u32, drive: (u32, I), parents: &HashMap<u32, Vec<u32>>, free: &mut Free) -> Option<Vec<Stair>> {
    let Node::Un(UnOp::Floor, arg) = g.nodes[floor as usize] else { return None };
    let a = walk(g, arg, Leaves { drive, floor: None }, free, &mut 256)?;
    let l = a.u;
    if l.n == 0 || a.f.n != 0 {
        return None;
    }
    let pitch = Ratio::new(l.d, l.n.checked_abs()?)?;
    if pitch.d != 1 || !(1..=1i128 << 52).contains(&pitch.n) {
        return None;
    }
    let leaves = Leaves { drive, floor: Some((floor, interval::un(UnOp::Floor, a.at))) };
    let mut found = Vec::new();
    let mut todo: Vec<u32> = parents.get(&floor).cloned().unwrap_or_default();
    let mut seen = HashSet::new();
    while let Some(n) = todo.pop() {
        if !seen.insert(n) || !linear(g, n) {
            continue;
        }
        if seen.len() > 64 {
            return None;
        }
        // Another floor, or a term no sum of these: nothing above is this floor's stair.
        let Some(s) = walk(g, n, leaves, free, &mut 256) else { continue };
        match s.f.n != 0 && s.u.plus(s.f.times(l)?)?.n == 0 {
            true => found.push(Stair { sum: n, floor, l, c: s.u, m: s.f, off: (a.off, s.off), pitch: pitch.n as f64 }),
            false => todo.extend(parents.get(&n).into_iter().flatten()),
        }
    }
    Some(found)
}

fn linear(g: &Graph, n: u32) -> bool {
    matches!(g.nodes[n as usize], Node::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div, ..) | Node::Un(UnOp::Neg, _) | Node::Tag(..) | Node::Real(_))
}

/// The float a constant node is, through tags and real-number marks.
fn constant(g: &Graph, mut n: u32) -> Option<f64> {
    loop {
        match g.nodes[n as usize] {
            Node::Tag(_, a) | Node::Real(a) => n = a,
            Node::Const(v) if v.is_finite() && v != 0.0 => return Some(v),
            _ => return None,
        }
    }
}

/// n as u U + f F plus terms that read neither. None where it reads another
/// floor of U, U other than through sums, negations and products and quotients
/// by constants, or a term reads t other than through U.
fn walk(g: &Graph, n: u32, leaves: Leaves, free: &mut Free, budget: &mut usize) -> Option<Part> {
    *budget = budget.checked_sub(1)?;
    let (zero, one) = (Ratio { n: 0, d: 1 }, Ratio { n: 1, d: 1 });
    if n == leaves.drive.0 {
        return Some(Part { u: one, f: zero, at: leaves.drive.1, off: 0.0 });
    }
    if let Some((_, at)) = leaves.floor.filter(|f| f.0 == n) {
        return Some(Part { u: zero, f: one, at, off: 0.0 });
    }
    if !g.reachable(&[n]).contains(&leaves.drive.0) {
        let at = free.of(g, n);
        return (at.is_finite() && !g.depends_on_t(n)).then_some(Part { u: zero, f: zero, at, off: 0.0 });
    }
    let rounded = |p: Part| (p.at.is_finite()).then(|| Part { off: interval::add_up(p.off, rounding(p.at)), ..p });
    match g.nodes[n as usize] {
        Node::Tag(_, a) | Node::Real(a) => walk(g, a, leaves, free, budget),
        Node::Un(UnOp::Neg, a) => {
            let p = walk(g, a, leaves, free, budget)?;
            Some(Part { u: p.u.negate()?, f: p.f.negate()?, at: interval::un(UnOp::Neg, p.at), off: p.off })
        }
        Node::Bin(op @ (BinOp::Add | BinOp::Sub), a, b) => {
            let (x, y) = (walk(g, a, leaves, free, budget)?, walk(g, b, leaves, free, budget)?);
            let (u, f) = match op {
                BinOp::Add => (x.u.plus(y.u)?, x.f.plus(y.f)?),
                _ => (x.u.minus(y.u)?, x.f.minus(y.f)?),
            };
            rounded(Part { u, f, at: interval::bin(op, x.at, y.at).0, off: interval::add_up(x.off, y.off) })
        }
        Node::Bin(BinOp::Mul, a, b) => {
            let (k, x) = match (constant(g, a), constant(g, b)) {
                (Some(k), _) => (k, b),
                (_, Some(k)) => (k, a),
                _ => return None,
            };
            let (p, q) = (walk(g, x, leaves, free, budget)?, Ratio::of_f64(k)?);
            let at = interval::bin(BinOp::Mul, I::point(k), p.at).0;
            rounded(Part { u: p.u.times(q)?, f: p.f.times(q)?, at, off: interval::mul_up(p.off, k.abs()) })
        }
        Node::Bin(BinOp::Div, a, b) => {
            let k = constant(g, b)?;
            let (p, q) = (walk(g, a, leaves, free, budget)?, Ratio::of_f64(k)?);
            let at = interval::bin(BinOp::Div, p.at, I::point(k)).0;
            rounded(Part { u: p.u.over(q)?, f: p.f.over(q)?, at, off: interval::mul_up(p.off, (1.0 / k.abs()).next_up()) })
        }
        _ => None,
    }
}

/// The stair written over one step of the shifted drive (`reach` the most it
/// is), with its bands. None where a band reaches past `REACH` of a step.
fn write(g: &mut Graph, s: &Stair, drive: u32, shifted: u32, reach: f64, free: &mut Free) -> Option<u32> {
    let pitch = g.constant(s.pitch);
    let q = g.bin(BinOp::Div, shifted, pitch);
    let whole = g.un(UnOp::Floor, q);
    let back = g.mul(pitch, whole);
    let r = g.sub(shifted, back);
    // A float evaluator over a box of the drive holds r at a float beside the
    // drive value, on its side of every multiple of the pitch: an ulp of the drive
    // away, and r rounded.
    let held = interval::add_up(rounding(I::point(reach)), rounding(I::point(s.pitch)));
    let r_at = I::new(-held, interval::add_up(s.pitch, held));
    let size = |q: Ratio| interval::mag(q.band());
    let Node::Un(UnOp::Floor, arg) = g.nodes[s.floor as usize] else { return None };
    let arg = g.replace(arg, &[(drive, r)].into());
    let a = walk(g, arg, Leaves { drive: (r, r_at), floor: None }, free, &mut 256).filter(|a| a.u == s.l && a.f.n == 0)?;
    let band = interval::add_up(interval::add_up(s.off.0, a.off), interval::mul_up(size(s.l), held));
    let band = interval::add_up(band, rounding(interval::add_o(a.at, I::new(-band, band))));
    if !(band < REACH) {
        return None;
    }
    let id = |what: &str, e: f64| Fingerprint::default().str(what).word(s.sum as u64).word(s.floor as u64).f64(e).value() as u64;
    let w1 = g.within(-band, band, 0.0, id("stair floor rounding", band));
    let near = g.add(arg, w1);
    let floor = g.un(UnOp::Floor, near);
    let floor_at = interval::un(UnOp::Floor, interval::add_o(a.at, I::new(-band, band)));
    let sum = g.replace(s.sum, &[(s.floor, floor), (drive, r)].into());
    let w = walk(g, sum, Leaves { drive: (r, r_at), floor: Some((floor, floor_at)) }, free, &mut 256).filter(|w| w.u == s.c && w.f == s.m)?;
    let band = interval::add_up(interval::add_up(s.off.1, w.off), interval::mul_up(size(s.c), held));
    let band = interval::add_up(band, rounding(interval::add_o(w.at, I::new(-band, band))));
    if !(band < REACH * size(s.m)) {
        return None;
    }
    let w2 = g.within(-band, band, 0.0, id("stair sum rounding", band));
    Some(g.add(sum, w2))
}

fn lcm(a: u64, b: u64) -> Option<u64> {
    let (mut p, mut q) = (a, b);
    while q != 0 {
        (p, q) = (q, p % q);
    }
    let l = a.checked_mul(b)? / p.max(1);
    (l <= 1 << 52).then_some(l)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_core::eval::{eval_interval, eval_interval_clamped, eval_interval_rounded_while, eval_point};
    use ink_core::period::{Shown, period};

    const ORIGIN: [I; 3] = [I { lo: 0.0, hi: 0.0 }; 3];

    /// f of a drive t over `travel`: the graph, the original and, where it folds,
    /// what is written and the drive it reads.
    fn fold(travel: (f64, f64), region: [I; 3], f: impl Fn(&mut Graph, u32) -> u32) -> (Graph, u32, Option<(u32, u32)>) {
        let mut g = Graph::new();
        let t = g.var(Var::T);
        let root = f(&mut g, t);
        let over = Ctx { t_span: Some(travel), ..Ctx::new(ink_core::eval::span_mid(travel), vec![]) };
        let folded = fold_stairs(&mut g, &[root], t, &over, region).map(|(w, d)| (w[0], d));
        (g, root, folded)
    }

    /// As the search reads it: the drive a param over its travel, and one period
    /// of it, shown by the period reader.
    struct Read {
        tape: Tape,
        ctx: Ctx,
        window: (f64, f64),
        base: f64,
    }

    fn read(g: &mut Graph, root: u32, drive: u32, travel: (f64, f64)) -> Option<Read> {
        let over = Ctx { t_span: Some(travel), ..Ctx::new(ink_core::eval::span_mid(travel), vec![]) };
        let range = eval_interval(&Tape::new(g, drive), &over, ORIGIN, None);
        let k = g.var(Var::Param(0));
        let root = g.replace(root, &[(drive, k)].into());
        let tape = Tape::new(g, root);
        let ctx = Ctx::new(0.0, vec![range.mid()]).with_band(0, (range.lo, range.hi));
        let Shown::Base(b) = period(&[&tape], Var::Param(0), &ctx)? else { return None };
        let window = b.window((range.lo, range.hi))?;
        // The drive less the param: what it was shifted by.
        let base = travel.0 - eval_point(&Tape::new(g, drive), &Ctx::new(travel.0, vec![]), [0.0; 3]);
        Some(Read { tape, ctx, window, base })
    }

    impl Read {
        fn over(&self, part: (f64, f64), at: [I; 3]) -> I {
            let mut c = self.ctx.with_band(0, part);
            c.params[0] = ink_core::eval::span_mid(part);
            eval_interval(&self.tape, &c, at, None)
        }

        /// As each evaluator a claim is certified by bounds it: the real cover,
        /// clamped, and replaying the point evaluator's floats.
        fn every(&self, part: (f64, f64), at: [I; 3]) -> [I; 3] {
            let mut c = self.ctx.with_band(0, part);
            c.params[0] = ink_core::eval::span_mid(part);
            bounds(&self.tape, &c, at)
        }

        /// Where the drive value d falls in the window, give or take `near`.
        fn at(&self, d: f64, near: f64) -> (f64, f64) {
            let p = self.window.1 - self.window.0;
            let k = self.window.0 + (d - self.base - self.window.0).rem_euclid(p);
            (k - near, k + near)
        }
    }

    /// The real, clamped and rounded bounds of a tape.
    fn bounds(tape: &Tape, c: &Ctx, at: [I; 3]) -> [I; 3] {
        let clamped = eval_interval_clamped(tape, c, at, &[], &mut Vec::new()).expect("a bound");
        let rounded = eval_interval_rounded_while(tape, c, at, &[], &mut Vec::new(), || Ok::<(), ()>(())).unwrap().expect("a bound");
        [eval_interval(tape, c, at, None), clamped, rounded]
    }

    fn at(g: &Graph, root: u32, d: f64, x: f64) -> f64 {
        eval_point(&Tape::new(g, root), &Ctx::new(d, vec![]), [x, 0.0, 0.0])
    }

    /// d - floor(d + 3 2^-34) + 7 2^-35 is above 2^-35 in reals; at d = 2^20 + 1 less
    /// an ulp the sum rounds up onto 2^20 + 1 and its float is -2^-35. Written over
    /// one step, it is bounded below 0 by the moment that float stands for, and a
    /// select it decides reads both of its sides there.
    #[test]
    fn a_rounding_onto_a_floor_boundary_far_along_the_drive_is_held_over_one_step() {
        let travel = (0.0, 2f64.powi(20) + 1.0);
        let f = |g: &mut Graph, d: u32| {
            let c = g.constant(3.0 * 2f64.powi(-34));
            let a = g.add(d, c);
            let whole = g.un(UnOp::Floor, a);
            let s = g.sub(d, whole);
            let e = g.constant(7.0 * 2f64.powi(-35));
            g.add(s, e)
        };
        let far = travel.1.next_down();
        for chosen in [false, true] {
            let (mut g, root, folded) = fold(travel, ORIGIN, |g, d| {
                let f = f(g, d);
                if !chosen {
                    return f;
                }
                let (yes, no) = (g.constant(100.0), g.constant(-100.0));
                g.select(f, yes, no)
            });
            assert_eq!(at(&g, root, far, 0.0), if chosen { 100.0 } else { -2f64.powi(-35) });
            let t = g.var(Var::T);
            assert!(read(&mut g, root, t, travel).is_none());
            let (written, drive) = folded.expect("folded");
            let r = read(&mut g, written, drive, travel).expect("a period");
            assert!(r.window.1 - r.window.0 <= 1.0 + 1e-12, "{:?}", r.window);
            // far is 1 - 2^-32 into its step: a box up to it, short of the seam at 1.
            assert_eq!(r.window.0, 0.0);
            let part = (1.0 - 2f64.powi(-30), 1.0 - 2f64.powi(-32));
            assert_eq!(r.over(part, ORIGIN), r.every(part, ORIGIN)[0]);
            // Every evaluator, the rounded one included: none reads a band at its
            // representative alone.
            for near in r.every(part, ORIGIN) {
                match chosen {
                    false => assert!(near.lo <= -2f64.powi(-35), "{near:?}"),
                    true => assert!(near.contains(100.0) && near.contains(-100.0), "{near:?}"),
                }
            }
        }
    }

    /// d - (floor(2^54 + d) - 2^54) is 0 to 1 in reals; over 0..8 its floats are 2
    /// at d = 2 and about -2 just above. A rounding four steps wide is no step's: not
    /// written.
    #[test]
    fn a_stair_whose_argument_rounds_by_whole_steps_is_not_written() {
        let h = 2f64.powi(54);
        let (g, root, folded) = fold((0.0, 8.0), ORIGIN, |g, d| {
            let h = g.constant(h);
            let a = g.add(h, d);
            let whole = g.un(UnOp::Floor, a);
            let back = g.sub(whole, h);
            g.sub(d, back)
        });
        assert_eq!(at(&g, root, 2.0, 0.0), 2.0);
        assert!(at(&g, root, 2f64.next_up(), 0.0) < -1.99);
        assert!(folded.is_none());
    }

    /// d - p floor(d / p) for p = 1 + 2^-33 is -2^-32 just below (2^20 + 3) p; for
    /// p = 3 and d = -5e-324 below 0, d / 3 is -0 and it is d. The first pitch is
    /// no whole number: not written. The second is written over d + 9, and bounded
    /// below 0 where -5e-324 stands.
    #[test]
    fn a_remainder_below_0_or_of_a_fractional_pitch_is_never_shown_at_least_0() {
        let rem = |p: f64| {
            move |g: &mut Graph, d: u32| {
                let p = g.constant(p);
                let q = g.bin(BinOp::Div, d, p);
                let whole = g.un(UnOp::Floor, q);
                let m = g.mul(p, whole);
                g.sub(d, m)
            }
        };
        let p = 1.0 + 2f64.powi(-33);
        let (g, root, folded) = fold((0.0, (2f64.powi(20) + 4.0) * p), ORIGIN, rem(p));
        let end = (2f64.powi(20) + 3.0) * p;
        let below = std::iter::successors(Some(end), |d| Some(d.next_down())).take(64).map(|d| at(&g, root, d, 0.0)).fold(f64::INFINITY, f64::min);
        assert!(below <= -2f64.powi(-32), "{below}");
        assert!(folded.is_none());

        let travel = (-6.0, 0.0);
        let (mut g, root, folded) = fold(travel, ORIGIN, rem(3.0));
        let tiny = -5e-324;
        assert_eq!(at(&g, root, tiny, 0.0), tiny);
        let (written, drive) = folded.expect("folded");
        let r = read(&mut g, written, drive, travel).expect("a period");
        assert_eq!(r.base, -9.0);
        assert!(r.window.1 - r.window.0 <= 3.0 + 1e-12, "{:?}", r.window);
        // d + 9 is 6 less 5e-324 on the window 3..6: just short of the seam, where a
        // float evaluator holds the drive at the float below 6.
        assert_eq!(r.window.0, 3.0);
        assert!(r.over((6.0 - 1e-9, 6f64.next_down()), ORIGIN).lo < tiny);
    }

    /// 2^54 corner_reach(x, x, 1, -1) is 0 in reals over x in [-2^54, 2^54] and
    /// 2^54 as a float at x = 2^54, where d - floor((d + E) - E) is -2 at d = 6.
    /// A term whose float leaves its real bound is not written.
    #[test]
    fn a_stair_reading_a_term_whose_float_leaves_its_real_bound_is_not_written() {
        let h = 2f64.powi(54);
        let region = [I::new(-h, h), I::point(0.0), I::point(0.0)];
        let (g, root, folded) = fold((0.0, 8.0), region, |g, d| {
            let x = g.var(Var::X);
            let (one, guard) = (g.constant(1.0), g.constant(-1.0));
            let reach = g.corner_reach(x, x, one, guard);
            let h = g.constant(h);
            let e = g.mul(h, reach);
            let a = g.add(d, e);
            let a = g.sub(a, e);
            let whole = g.un(UnOp::Floor, a);
            g.sub(d, whole)
        });
        assert_eq!(at(&g, root, 6.0, h), -2.0);
        assert!(folded.is_none());
    }

    /// For p = 3 over -6..0, d = -5e-324 is shifted to d + 9 = 9 and read back as
    /// 9 - 9 = 0: a select on d reads 10 there where d's own select reads -10. Read
    /// back give or take its rounding, the select reads both sides at d.
    #[test]
    fn a_select_on_a_shifted_drive_reads_both_sides_where_shifting_rounds_it_across_0() {
        let travel = (-6.0, 0.0);
        let (mut g, root, folded) = fold(travel, ORIGIN, |g, d| {
            let p = g.constant(3.0);
            let q = g.bin(BinOp::Div, d, p);
            let whole = g.un(UnOp::Floor, q);
            let m = g.mul(p, whole);
            let s = g.sub(d, m);
            let ten = g.constant(10.0);
            let low = g.sub(s, ten);
            g.select(d, low, ten)
        });
        let tiny = -5e-324;
        assert_eq!(at(&g, root, tiny, 0.0), -10.0);
        let (written, drive) = folded.expect("folded");
        assert_ne!(drive, g.var(Var::T));
        let c = Ctx { t_span: Some((tiny, tiny)), ..Ctx::new(tiny, vec![]) };
        for b in bounds(&Tape::new(&g, written), &c, ORIGIN) {
            assert!(b.contains(-10.0), "{b:?}");
        }
    }

    /// As a belt's tooth station is read at a wheel through a drive below and above
    /// 0, and a route piece's far end less the station: every float of it, at
    /// drive values and points across the travel and region, is within what is
    /// written over one step at the same point.
    #[test]
    fn a_belt_tooth_written_over_one_pitch_holds_its_floats_across_the_travel() {
        let travel = (-220.0000000000002, 220.0000000000002);
        let region = [I::new(-60.0, 60.0), I::new(-60.0, 60.0), I::new(-5.0, 5.0)];
        let station = |g: &mut Graph, d: u32| {
            let x = g.var(Var::X);
            let w = g.within(822.2638022763028, 822.2638022763455, 822.2638022763242, 1);
            let shift = g.add(x, w);
            let a = g.add(d, shift);
            let two = g.constant(2.0);
            let q = g.bin(BinOp::Div, a, two);
            let whole = g.un(UnOp::Floor, q);
            let m = g.mul(whole, two);
            g.sub(a, m)
        };
        let piece = |g: &mut Graph, d: u32| {
            let w = g.within(-416.1319011381739, -416.13190113815034, -416.1319011381621, 2);
            let half = g.constant(-0.5);
            let real = g.real(d);
            let slope = g.mul(half, real);
            let arg = g.add(slope, w);
            let whole = g.un(UnOp::Floor, arg);
            let down = g.un(UnOp::Neg, whole);
            let two = g.constant(2.0);
            let steps = g.mul(down, two);
            let shift = g.within(1.3699999999845427, 1.3700000000153527, 1.3699999999999477, 3);
            let gap = g.sub(steps, shift);
            let one = g.constant(1.0);
            let gap = g.sub(gap, one);
            let y = g.var(Var::Y);
            let ny = g.neg(y);
            let w = g.within(833.6338022763164, 833.633802276332, 833.6338022763241, 4);
            let at = g.add(ny, w);
            let at = g.add(d, at);
            g.sub(gap, at)
        };
        for build in [station as fn(&mut Graph, u32) -> u32, piece] {
            let (mut g, root, folded) = fold(travel, region, build);
            let (written, drive) = folded.expect("folded");
            let r = read(&mut g, written, drive, travel).expect("a period");
            assert!(r.window.1 - r.window.0 <= 2.0 + 1e-12, "{:?}", r.window);
            let mut seed = 0x9e3779b97f4a7c15u64;
            let mut next = || {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 11) as f64 / (1u64 << 53) as f64
            };
            for _ in 0..2000 {
                let d = travel.0 + (travel.1 - travel.0) * next();
                let (x, y) = (-60.0 + 120.0 * next(), -60.0 + 120.0 * next());
                let want = eval_point(&Tape::new(&g, root), &Ctx::new(d, vec![]), [x, y, 0.0]);
                let got = r.over(r.at(d, 1e-9), [I::point(x), I::point(y), I::point(0.0)]);
                assert!(got.contains(want), "{d} {x} {y}: {want} not in {got:?}");
            }
        }
    }
}
