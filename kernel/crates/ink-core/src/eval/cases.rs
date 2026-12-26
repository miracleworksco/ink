use super::context::{Ctx, Inputs, fixed, input_at, input_in, set_input, span_mid};
use super::fork::same_branches;
use super::point::eval_point;
use super::poly::{Form, Reader};
use super::range::{Floats, eval_interval};
use super::scope::{eval_interval_rates, eval_interval_scope};
use crate::graph::{BinOp, UnOp, Var};
use crate::interval::{self, I};
use crate::tape::{Op, Tape};

/// Strictly monotone in one input and exactly 0 (bounded [0, 0]) at `at`: two
/// conditions with one Moment switch together, however they are written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    pub var: Var,
    pub at: f64,
    pub rising: bool,
}

pub fn moment(tape: &Tape, ctx: &Ctx, c: usize, b: [I; 3]) -> Option<Moment> {
    let m = Monotone::of(tape, ctx, c, b)?;
    m.zero(ctx, b).map(|at| Moment { var: m.var, at, rising: m.rising })
}

/// Monotone in one input over its span (`strict`: its slope is never 0, else it
/// may be level: 9t^2 - 1 from t = 0), every value it reads finite there, its
/// sign changing in floats between `lo` and `hi` (adjacent, or one float).
pub(super) struct Monotone {
    cone: Tape,
    var: Var,
    span: (f64, f64),
    rising: bool,
    strict: bool,
    lo: f64,
    hi: f64,
}

impl Monotone {
    pub(super) fn of(tape: &Tape, ctx: &Ctx, c: usize, b: [I; 3]) -> Option<Monotone> {
        let sides = (0..3).filter(|&k| b[k].lo != b[k].hi).fold(0, |m, k| m | 1 << k);
        if fixed(tape, ctx, c) || tape.axes_read(c) & sides != 0 {
            return None;
        }
        let cone = tape.cone(c);
        let mut var = None;
        for ins in &cone.ssa {
            let Op::Var(v) = ins.op else { continue };
            if let Some(k) = v.axis() {
                if b[k].lo != b[k].hi {
                    return None;
                }
                continue;
            }
            let input = match v {
                Var::T => ctx.t_span.is_some_and(|(a, b)| a < b),
                Var::Param(k) => ctx.p_spans.get(k).is_some_and(|(a, b)| a < b && !ctx.p_spans.is_derived(k)),
                _ => unreachable!(),
            };
            if input && var.replace(v).is_some_and(|w| w != v) {
                return None;
            }
        }
        let var = var?;
        // The slope is the real numbers': floats follow it only while every value
        // on the way is finite. At t = f64::MAX, 3t - 2t is inf less inf: 0.
        if !Floats::new(&cone, ctx, b).all(cone.ssa.len() - 1).1 {
            return None;
        }
        let (span, inputs) = match var {
            Var::T => (ctx.t_span?, Inputs { t: true, params: Vec::new() }),
            Var::Param(k) => (ctx.p_spans.get(k)?, Inputs { t: false, params: vec![k] }),
            _ => return None,
        };
        let rate = eval_interval_rates(&cone, ctx, b, &inputs).1[0];
        // A slope with one sign either side of a pole does not make it monotone across.
        if !rate.is_finite() {
            return None;
        }
        let rising = if rate.lo >= 0.0 && rate.hi > 0.0 {
            true
        } else if rate.hi <= 0.0 && rate.lo < 0.0 {
            false
        } else {
            return None;
        };
        let strict = rate.lo > 0.0 || rate.hi < 0.0;
        let (p, mut here) = ([b[0].lo, b[1].lo, b[2].lo], ctx.clone());
        let mut f = |u: f64| {
            set_input(&mut here, var, u);
            eval_point(&cone, &here, p)
        };
        let (mut lo, mut hi) = span;
        for _ in 0..2100 {
            let m = span_mid((lo, hi));
            if !(lo < m && m < hi) {
                break;
            }
            let v = f(m);
            if v.is_nan() {
                return None;
            }
            if v == 0.0 {
                (lo, hi) = (m, m);
                break;
            }
            if (v < 0.0) == rising {
                lo = m;
            } else {
                hi = m;
            }
        }
        Some(Monotone { cone, var, span, rising, strict, lo, hi })
    }

    /// Every other ranged param anywhere in its span.
    fn at(&self, ctx: &Ctx, b: [I; 3], u: f64) -> I {
        eval_interval(&self.cone, &input_at(ctx, self.var, u), b, None)
    }

    /// The one zero of a strictly monotone condition, where a float is it.
    fn zero(&self, ctx: &Ctx, b: [I; 3]) -> Option<f64> {
        let near = [self.lo.next_down(), self.lo, self.hi, self.hi.next_up()];
        near.into_iter().filter(|_| self.strict).find(|&u| self.span.0 <= u && u <= self.span.1 && self.at(ctx, b, u) == I::point(0.0))
    }

    /// A zero lies only from `lo` to `hi`: at each the sign is proven, in real
    /// numbers and not 0, and the slope carries it to the span's end. An end of
    /// the span reached unproven has nothing beyond it.
    pub(super) fn root(&self, ctx: &Ctx, b: [I; 3]) -> Root {
        let (var, span, rising) = (self.var, self.span, self.rising);
        if let Some(at) = self.zero(ctx, b) {
            return Root { var, span, rising, lo: at, hi: at, exact: true };
        }
        let ulp = (self.hi - self.lo).max(self.lo.next_up() - self.lo);
        let from = |start: f64, out: f64, positive: bool| {
            let end = if out < 0.0 { span.0 } else { span.1 };
            let mut far = 0.0;
            for _ in 0..64 {
                let u = (start + out * far).clamp(span.0, span.1);
                let v = self.at(ctx, b, u);
                if (if positive { v.lo > 0.0 } else { v.hi < 0.0 }) || u == end {
                    return u;
                }
                far = if far == 0.0 { ulp } else { 2.0 * far };
            }
            end
        };
        Root { var, span, rising, lo: from(self.lo, -1.0, !rising), hi: from(self.hi, 1.0, rising), exact: false }
    }
}

/// Of a condition monotone in `var` over `span`: negative only on one
/// side of `hi`, positive only on the other side of `lo`, 0 only between them.
#[derive(Clone, Copy, Debug)]
pub(super) struct Root {
    var: Var,
    span: (f64, f64),
    pub(super) rising: bool,
    pub(super) lo: f64,
    pub(super) hi: f64,
    pub(super) exact: bool,
}

impl Root {
    /// Where in the span the condition may have this sign.
    fn part(&self, sign: f64) -> (Var, (f64, f64)) {
        let side = if self.rising { sign } else { -sign };
        let part = if side < 0.0 {
            (self.span.0, self.hi)
        } else if side > 0.0 {
            (self.lo, self.span.1)
        } else {
            (self.lo, self.hi)
        };
        (self.var, part)
    }
}

/// Sign relationship in real arithmetic. Rounded evaluations are checked
/// independently when the conditions are joined.
fn together(reader: &mut Reader, a: &(Option<Root>, Option<Form>), b: &(Option<Root>, Option<Form>)) -> Option<bool> {
    if let (Some(x), Some(y)) = (&a.0, &b.0)
        && x.exact
        && y.exact
        && x.var == y.var
        && x.lo == y.lo
    {
        return Some(x.rising != y.rising);
    }
    reader.real_relation(a.1.as_ref()?, b.1.as_ref()?)
}

const MAX_CASE_CONDITIONS: usize = 3;

/// Sound: at any point the tape is the case its conditions' signs pick, so a
/// switch read several times never pairs a branch of one read with another's.
pub fn eval_interval_cases(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> I {
    cases(tape, ctx, b, &mut Reader::new(tape, ctx, b), false)
}

/// `eval_interval_cases(..).none_inside()`, stopping at the first case bounded below 0 where
/// the plain bound is too: the hull of the cases only widens, the floats only widen it more,
/// and their meet with the plain bound (or their hull, where apart) then reaches below 0.
pub fn eval_interval_cases_none_inside(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> bool {
    cases(tape, ctx, b, &mut Reader::new(tape, ctx, b), true).none_inside()
}

/// How many bounds `eval_interval_switches_none_inside` takes at most.
const SWITCH_BOUNDS: usize = 32;

/// Whether the plain bound shows nothing inside once a switch it leaves open is taken each way, then another. One
/// often settles those that read what it picks (which of two faces is nearer, then every round rolled on the one
/// picked), so many open together take few cases, where `eval_interval_cases` takes each with each. The switch taken
/// is the one whose worse side is bounded highest. At any point every read of one condition picks the same side, so
/// the two sides cover the box.
pub fn eval_interval_switches_none_inside(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> bool {
    use crate::tape::{BOTH, FIRST, SECOND};
    // Its lower bound and the tape with what the box settles taken, or None where the bound shows nothing inside.
    let narrowed = |tape: &Tape| {
        let mut ch = vec![BOTH; tape.ssa.len()];
        let v = eval_interval(tape, ctx, b, Some(&mut ch));
        (!v.none_inside()).then(|| (v.lo, tape.simplify(&ch)))
    };
    let mut left = SWITCH_BOUNDS;
    let mut todo: Vec<Tape> = narrowed(tape).map(|x| x.1).into_iter().collect();
    while let Some(tape) = todo.pop() {
        let mut open: Vec<u32> = (0..tape.ssa.len()).filter(|&i| matches!(tape.ssa[i].op, Op::Select) && !same_branches(&tape, i)).map(|i| tape.ssa[i].a).collect();
        open.sort_unstable();
        open.dedup();
        let mut best: Option<(f64, Vec<Tape>)> = None;
        for on in open {
            if left < 2 {
                return false;
            }
            left -= 2;
            let (mut worse, mut sides) = (f64::INFINITY, Vec::new());
            for side in [FIRST, SECOND] {
                let picked: Vec<u8> = tape.ssa.iter().map(|i| if matches!(i.op, Op::Select) && i.a == on { side } else { BOTH }).collect();
                if let Some((lo, side)) = narrowed(&tape.simplify(&picked)) {
                    worse = worse.min(lo);
                    sides.push(side);
                }
            }
            let settled = sides.is_empty();
            if best.as_ref().is_none_or(|x| worse > x.0) {
                best = Some((worse, sides));
            }
            if settled {
                break;
            }
        }
        let Some((_, sides)) = best else { return false };
        todo.extend(sides);
    }
    true
}

/// Once plain evaluation proves a select's side, its condition and the other
/// branch can be discarded. Only the remaining output cone needs to be finite
/// for scope arithmetic. Returns the bound and whether that cone was finite.
fn checked_scope(tape: &Tape, ctx: &Ctx, b: [I; 3], plain: &mut Floats, choices: Option<&mut [u8]>) -> (I, bool) {
    use crate::tape::{BOTH, FIRST, SECOND};
    let (v, finite) = plain.all(tape.ssa.len() - 1);
    if finite {
        return (eval_interval_scope(tape, ctx, b, choices), true);
    }
    let mut picks = vec![BOTH; tape.ssa.len()];
    for (i, ins) in tape.ssa.iter().enumerate().filter(|(_, ins)| matches!(ins.op, Op::Select)) {
        let c = plain.all(ins.a as usize).0;
        if c.hi < 0.0 {
            picks[i] = FIRST;
        } else if c.lo >= 0.0 {
            picks[i] = SECOND;
        }
    }
    if let Some(choices) = choices {
        choices.copy_from_slice(&picks);
    }
    if picks.iter().all(|&p| p == BOTH) {
        return (v, false);
    }
    let selected = tape.simplify(&picks);
    let (bound, finite) = Floats::new(&selected, ctx, b).all(selected.ssa.len() - 1);
    if finite { (eval_interval_scope(&selected, ctx, b, None), true) } else { (bound, false) }
}

/// With the reader that proves its switches one, and holds what work is left.
pub(super) fn cases(tape: &Tape, ctx: &Ctx, b: [I; 3], reader: &mut Reader, stop_below: bool) -> I {
    use crate::tape::{BOTH, FIRST, SECOND};
    let mut ch = vec![BOTH; tape.code.len()];
    let (v, finite) = checked_scope(tape, ctx, b, &mut reader.plain, Some(&mut ch));
    // x - y is -(y - x) in floats too.
    let ssa = &tape.ssa;
    let condition = |mut c: usize| {
        let mut neg = false;
        loop {
            match ssa[c].op {
                Op::Tag(_) => c = ssa[c].a as usize,
                Op::Un(UnOp::Neg) => (c, neg) = (ssa[c].a as usize, !neg),
                _ => break,
            }
        }
        let (x, y) = (ssa[c].a as usize, ssa[c].b as usize);
        match ssa[c].op {
            Op::Bin(BinOp::Sub) => ((x.min(y), x.max(y)), neg ^ (x > y)),
            _ => ((c, usize::MAX), neg),
        }
    };
    let mut read = vec![false; ssa.len()];
    read[ssa.len() - 1] = true;
    for i in (0..ssa.len()).rev() {
        if read[i] {
            let (args, k) = if let Op::Deriv(_) = ssa[i].op { ([ssa[i].a, 0, 0], 1) } else { ssa[i].args() };
            args[..k].iter().for_each(|&a| read[a as usize] = true);
        }
    }
    let mut groups: Vec<((usize, usize), Vec<(usize, bool)>)> = Vec::new();
    for (i, ins) in ssa.iter().enumerate() {
        if !read[i] || !matches!(ins.op, Op::Select) || fixed(tape, ctx, i) || same_branches(tape, i) {
            continue;
        }
        if ch[i] != BOTH {
            continue;
        }
        let (c, neg) = condition(ins.a as usize);
        match groups.iter_mut().find(|g| g.0 == c) {
            Some(g) => g.1.push((i, neg)),
            None => groups.push((c, vec![(i, neg)])),
        }
    }
    // Each group's selects with its condition's root, where one is known: held
    // for its cone's instructions of the reader's work.
    let several = groups.len() > 1;
    let known: Vec<(Option<Root>, Option<Form>)> = groups
        .iter()
        .map(|(_, sel)| {
            let (c, neg) = (ssa[sel[0].0].a as usize, sel[0].1);
            let held = reader.spend_cone(c).then(|| Monotone::of(tape, ctx, c, b)).flatten();
            let root = held.map(|m| m.root(ctx, b)).map(|r| Root { rising: r.rising != neg, ..r });
            let form = several.then(|| reader.form(c)).flatten().map(|mut f| {
                f.neg ^= neg;
                f
            });
            (root, form)
        })
        .collect();
    let mut up: Vec<(usize, bool)> = (0..groups.len()).map(|g| (g, false)).collect();
    let root = |up: &[(usize, bool)], mut g: usize| {
        let mut neg = false;
        while up[g].0 != g {
            (g, neg) = (up[g].0, neg ^ up[g].1);
        }
        (g, neg)
    };
    // Each pairing tried is proof work too: none past the budget, however many
    // the switches.
    // Real identities also cover the continuum between floats. When rounded
    // evaluations lack the same identity, independently enclose every floating
    // branch combination and take the hull of both answers.
    let mut check_floats = false;
    'pairs: for g in 1..groups.len() {
        for h in 0..g {
            if !reader.spend(1) {
                break 'pairs;
            }
            let ((rg, ng), (rh, nh)) = (root(&up, g), root(&up, h));
            if rg != rh
                && let Some(opposed) = together(reader, &known[g], &known[h])
            {
                let raw_opposed = opposed ^ groups[g].1[0].1 ^ groups[h].1[0].1;
                check_floats |= !known[g].1.as_ref().zip(known[h].1.as_ref()).is_some_and(|(x, y)| Reader::same_evaluation(x, y, raw_opposed));
                up[rg] = (rh, ng ^ nh ^ opposed);
            }
        }
    }
    let mut joined: Vec<(Vec<(usize, bool)>, Option<Root>)> = Vec::new();
    let mut at = vec![usize::MAX; groups.len()];
    for (g, (_, sel)) in groups.into_iter().enumerate() {
        let (r, flip) = root(&up, g);
        if at[r] == usize::MAX {
            at[r] = joined.len();
            joined.push((Vec::new(), None));
        }
        let j = &mut joined[at[r]];
        j.0.extend(sel.into_iter().map(|(i, neg)| (i, neg ^ flip)));
        j.1 = j.1.or(known[g].0.map(|x| Root { rising: x.rising != flip, ..x }));
    }
    // A case holds only in its part of one input's span, where its root is known.
    type Case = (Vec<(usize, u8)>, Vec<(usize, f64)>, Option<(Var, (f64, f64))>);
    let mut cases: Vec<Vec<Case>> = joined
        .iter()
        .map(|(sel, root)| {
            let mut cs: Vec<Case> = Vec::new();
            for sign in [-1.0, 0.0, 1.0] {
                let c: Vec<(usize, u8)> = sel.iter().map(|&(i, neg)| (i, if (if neg { -sign } else { sign }) < 0.0 { FIRST } else { SECOND })).collect();
                let part = root.map(|r| r.part(sign));
                match cs.iter_mut().find(|x| x.0 == c) {
                    Some(x) => x.2 = x.2.zip(part).map(|((var, p), (_, q))| (var, (p.0.min(q.0), p.1.max(q.1)))),
                    None => cs.push((c, Vec::new(), part)),
                }
            }
            cs
        })
        .collect();
    let mut floors: Vec<(usize, [f64; 2], Vec<usize>)> = Vec::new();
    for (i, ins) in ssa.iter().enumerate() {
        if !read[i] || !matches!(ins.op, Op::Un(UnOp::Floor)) || fixed(tape, ctx, i) {
            continue;
        }
        if let Some(f) = floors.iter_mut().find(|f| f.0 == ins.a as usize) {
            f.2.push(i);
            continue;
        }
        let (plain, finite) = reader.plain(ins.a as usize);
        let a = if finite { eval_interval_scope(&tape.cone(ins.a as usize), ctx, b, None) } else { plain };
        let (lo, hi) = (a.lo.floor(), a.hi.floor());
        if hi - lo == 1.0 {
            floors.push((ins.a as usize, [lo, hi], vec![i]));
        }
    }
    for (_, ends, is) in &floors {
        cases.push(ends.map(|k| (Vec::new(), is.iter().map(|&i| (i, k)).collect(), None)).to_vec());
    }
    if cases.is_empty() || cases.len() > MAX_CASE_CONDITIONS {
        return if check_floats { reader.include_floats(v) } else { v };
    }
    let mut hull: Option<I> = None;
    let mut pick = vec![0usize; cases.len()];
    loop {
        let (mut forced, mut values, mut parts) = (vec![BOTH; ssa.len()], Vec::new(), Vec::<(Var, (f64, f64))>::new());
        for (g, &k) in pick.iter().enumerate() {
            let case = &cases[g][k];
            for &(i, side) in &case.0 {
                forced[i] = side;
            }
            values.extend_from_slice(&case.1);
            if let Some((var, p)) = case.2 {
                match parts.iter_mut().find(|x| x.0 == var) {
                    Some(x) => x.1 = (x.1.0.max(p.0), x.1.1.min(p.1)),
                    None => parts.push((var, p)),
                }
            }
        }
        // Parts that do not meet: no point has these signs together.
        if parts.iter().all(|x| x.1.0 <= x.1.1) {
            let within = parts.iter().fold(std::borrow::Cow::Borrowed(ctx), |c, &(var, p)| std::borrow::Cow::Owned(input_in(&c, var, p)));
            let case = tape.with_consts(&values).simplify(&forced);
            // Forcing a branch can erase the overflowing condition that made it
            // reachable. Keep its rounded values even if the branch is finite.
            let mut plain = Floats::new(&case, &within, b);
            let w = if finite { checked_scope(&case, &within, b, &mut plain, None).0 } else { plain.all(case.ssa.len() - 1).0 };
            let h = hull.map_or(w, |h| interval::hull(h, w));
            if stop_below && v.lo < 0.0 && w.lo < 0.0 {
                return interval::meet(v, h);
            }
            hull = Some(h);
        } else {
            // Distinct real roots can still overlap in floats: adding and
            // subtracting a large offset can round a whole interval to zero.
            check_floats = true;
        }
        let Some(g) = (0..pick.len()).find(|&g| pick[g] + 1 < cases[g].len()) else { break };
        pick[g] += 1;
        pick[..g].iter_mut().for_each(|k| *k = 0);
    }
    let bound = hull.map_or(v, |h| interval::meet(v, h));
    if check_floats { reader.include_floats(bound) } else { bound }
}
