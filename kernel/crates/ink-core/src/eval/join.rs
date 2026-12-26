//! Whether a select's branches meet on its seam (`meet`, by exact forms) and
//! whether an expression is continuous across a time span (`time_continuity`, by
//! exact one-sided limits).

mod forms;
mod piece;
#[cfg(test)]
mod rounding_tests;
#[cfg(test)]
mod tests;

pub use piece::{ContinuityError, time_continuity};

use super::context::{Ctx, eval_fixed, fixed};
use super::gradient::eval_interval_every;
use super::range::{Floats, eval_interval};
use super::seam::{float, int, zero};
use crate::graph::{BinOp, UnOp, Var};
use crate::interval::I;
use crate::tape::{Op, Tape};
use num_rational::BigRational as Q;
use std::collections::{BTreeMap, HashMap};

/// Follows `k` down a sign-stable chain (`Neg`/`Abs`/`Square`/`Mul(a, a)`,
/// through `Tag`/`Real`), each step bit-exactly determined by its operand
/// in IEEE, to the first SSA `stop` accepts or the first off the chain.
fn chain_end(tape: &Tape, mut k: usize, stop: impl Fn(usize) -> bool) -> usize {
    loop {
        if stop(k) {
            return k;
        }
        let ins = tape.ssa[k];
        match ins.op {
            Op::Un(UnOp::Neg | UnOp::Abs | UnOp::Square) | Op::Tag(_) | Op::Real => k = ins.a as usize,
            Op::Bin(BinOp::Mul) if ins.a == ins.b => k = ins.a as usize,
            _ => return k,
        }
    }
}

/// A tape SSA whose f64 value stays bit-exactly determined by the Vars its
/// chain reads: `Var`, `Const`, or a chain of `Neg`/`Abs`/`Square`/`Mul(a, a)`
/// (all sign-only or deterministic unary in IEEE) over one. Two trusted SSAs
/// whose `Forms`-atoms match on the seam f64-agree too, so they safely share
/// an `Atom::Un`/`Atom::Bin` identity; untrusted SSAs stay their own
/// `Atom::Ins`. `Mul(a, a)` is accepted because both operands read the same
/// SSA (one f64 value), so `a * a` equals `rn(a^2)` bit-exactly like
/// `UnOp::Square`.
fn trusted(tape: &Tape, k: usize) -> bool {
    matches!(tape.ssa[chain_end(tape, k, |_| false)].op, Op::Var(_) | Op::Const(_))
}

/// True when `operand`'s f64 value is bit-exactly 0 wherever the switch SSA
/// is 0 in f64. A `Neg`/`Abs`/`Square`/`Mul(a, a)` chain preserves 0, so the
/// leaf has to be either the switch SSA itself (0 in f64 on the seam) or a
/// `Const(0.0)` (0 everywhere). Lossy rational cancellations like
/// `((2^54 + y) - 2^54) - y` cannot reach the leaf through this chain, so
/// they are rejected even when their rational form is 0.
fn zero_on_switch(tape: &Tape, operand: usize, switch_ssa: usize) -> bool {
    let end = chain_end(tape, operand, |k| k == switch_ssa);
    end == switch_ssa || matches!(tape.ssa[end].op, Op::Const(0.0))
}

/// True when an atom represents a continuous function of its inputs, so
/// substituting its value across the seam is sound. Atom::Ins at a tape SSA
/// whose op is discontinuous (floor, tan, ln, atan2, pow, Select, or a Div
/// whose divisor is not tape-fixed) is not continuous: its left and right
/// limits at the seam differ, so a pivot value picked from it would carry
/// one limit instead of the branches' actual f64 values.
fn continuous_atom(a: &Atom, tape: &Tape) -> bool {
    match a {
        Atom::Var(_) | Atom::Un(_, _) | Atom::Bin(_, _, _) => true,
        Atom::Ins(k) => matches!(
            tape.ssa[*k].op,
            Op::Un(UnOp::Neg | UnOp::Abs | UnOp::Sqrt | UnOp::Square | UnOp::Exp | UnOp::Sin | UnOp::Cos | UnOp::Rad | UnOp::Deg)
                | Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Min | BinOp::Max | BinOp::Emax)
                | Op::Var(_)
                | Op::Const(_)
                | Op::Tag(_)
                | Op::Real
        ),
    }
}

const BUDGET: usize = 256;

fn small(q: &Q) -> bool {
    q.numer().bits().max(q.denom().bits()) <= 4096
}

fn fixed_q(tape: &Tape, ctx: &Ctx, i: usize, memo: &mut HashMap<usize, f64>) -> Option<Q> {
    eval_fixed(tape, ctx, i, memo, None).and_then(float)
}

/// The SSAs the `roots` read, each root included; a fixed SSA is read whole,
/// its arguments not.
fn needed(tape: &Tape, ctx: &Ctx, roots: &[u32]) -> Vec<bool> {
    let top = roots.iter().max().map_or(0, |&r| r as usize + 1);
    let mut need = vec![false; top];
    roots.iter().for_each(|&r| need[r as usize] = true);
    for k in (0..top).rev() {
        if need[k] && !fixed(tape, ctx, k) {
            let (args, na) = tape.ssa[k].args();
            args[..na].iter().for_each(|&a| need[a as usize] = true);
        }
    }
    need
}

/// True when `pred` holds for every non-fixed SSA in `root`'s cone, stopping
/// immediately on the first failing SSA without expanding its dependencies.
fn cone_all(tape: &Tape, ctx: &Ctx, root: usize, mut pred: impl FnMut(usize) -> bool) -> bool {
    let mut need = vec![false; root + 1];
    need[root] = true;
    for k in (0..=root).rev() {
        if !need[k] || fixed(tape, ctx, k) {
            continue;
        }
        if !pred(k) {
            return false;
        }
        let (args, na) = tape.ssa[k].args();
        args[..na].iter().for_each(|&a| need[a as usize] = true);
    }
    true
}

/// A value on a select's seam: a rational constant plus rational multiples of
/// atoms, each a variable, an instruction kept whole, or an operation of forms.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct Form {
    c: Q,
    terms: BTreeMap<u32, Q>,
}

impl Form {
    fn constant(c: Q) -> Self {
        Self { c, terms: BTreeMap::new() }
    }

    fn value(&self) -> Option<&Q> {
        self.terms.is_empty().then_some(&self.c)
    }

    /// self + k o.
    fn plus(mut self, k: &Q, o: &Form) -> Self {
        self.c += k * &o.c;
        for (&a, q) in &o.terms {
            let x = self.terms.entry(a).or_insert_with(|| int(0));
            *x += k * q;
            if *x == *zero() {
                self.terms.remove(&a);
            }
        }
        self
    }

    fn scale(&self, k: &Q) -> Self {
        Form::default().plus(k, self)
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Atom {
    Var(Var),
    /// Opaque to the meet: a specific tape SSA, matched only by site. Floor,
    /// Atan2, a select's switch value, a division by something that may be 0
    /// and anything else whose limit does not follow from substituting the
    /// pivot through continuous steps alone take this form, so the same real
    /// value computed at two SSA sites is not treated as the same jump.
    Ins(usize),
    Un(UnOp, Form),
    Bin(BinOp, Form, Form),
}

/// Forms of a tape's values, an atom `pivot` replaced by its value where the
/// condition is 0.
struct Forms<'a> {
    tape: &'a Tape,
    ctx: &'a Ctx,
    /// Box the meet runs over. A region-dependent side condition (the
    /// `sqrt(u^2) = |u|` f64 identity needs `u^2` normal, not a subnormal
    /// underflow nor an overflow to infinity) reads it.
    b: [I; 3],
    fixed: HashMap<usize, f64>,
    atoms: HashMap<Atom, u32>,
    by_id: Vec<Atom>,
    pivot: Option<(u32, Form)>,
    /// Outward-rounded bound of each SSA, as `eval_interval` on its cone.
    bounds: HashMap<usize, Option<I>>,
    /// The SSA of the enclosing select's switch condition. Used by
    /// `sqrt_operand_as_square` to require a `trusted` seam when stripping
    /// zero-form Add/Sub partners.
    switch_ssa: usize,
}

/// Where select i's condition is 0 its branches are equal, shown exactly: the
/// condition's form solved for one atom, that substituted throughout, the
/// branches' forms the same. A real-valued identity (`sqrt(u^2) == |u|`,
/// `|-u| == |u|`) is used only when its f64 side condition holds on the box,
/// and the pivot is a continuous atom (Var), so the result reads the box
/// bounds, time, and param spans alongside the instruction.
pub(super) fn meet(tape: &Tape, ctx: &Ctx, i: usize, b: [I; 3]) -> bool {
    let mut key = vec![i as u64, u64::MAX, 0, 0];
    // The select, including its condition and both branches, may depend only on motion.
    for x in if tape.axes_read(i) == 0 { [I::point(0.0); 3] } else { b } {
        key.push(x.lo.to_bits());
        key.push(x.hi.to_bits());
    }
    // The `safe_sqrt_of_square` and other `bound_ins` checks read the box;
    // `eval_fixed` and the Form's constants read `ctx.t`, `ctx.t_span`, and
    // every ranged param's span and band. Every variable-length section is
    // length-prefixed so sections of one `Ctx` can never fuse into a
    // different `Ctx`'s sections and share a key (see the regression test
    // `meet_cache_key_domain_separates_params_from_param_spans`).
    key.push(ctx.t.to_bits());
    key.push(ctx.t_span.is_some() as u64);
    if let Some((a, b)) = ctx.t_span {
        key.push(a.to_bits());
        key.push(b.to_bits());
    }
    key.push(ctx.p_spans.iter().count() as u64);
    for s in ctx.p_spans.iter() {
        key.push(ctx.params.get(s.k as usize).copied().unwrap_or(f64::NAN).to_bits());
        key.push(s.span.0.to_bits());
        key.push(s.span.1.to_bits());
        key.push(s.band.0.to_bits());
        key.push(s.band.1.to_bits());
        key.push(s.derived as u64);
    }
    super::seam::kept_keyed(tape, ctx, &key, || vec![branches_meet(tape, ctx, i, b).is_some()])[0]
}

fn branches_meet(tape: &Tape, ctx: &Ctx, i: usize, b: [I; 3]) -> Option<()> {
    let ins = tape.ssa[i];
    // Before picking any pivot, require every non-fixed node feeding the
    // switch to be continuous. The per-atom `continuous_atom` only sees the
    // outermost SSA an atom carries, so a seemingly continuous atom like the
    // `Sqrt` in `sqrt(t/t) - 0.5` or the `Var` in `t + floor(t) + 0.5` could
    // be picked as a pivot even though a discontinuous operation (Div, Floor,
    // Tan, Ln, Atan2, Pow, Select) hides in its SSA cone. Substituting a
    // single value for such an atom would carry one side's limit through the
    // branches and falsely meet across a real jump.
    if !switch_continuous(tape, ctx, b, ins.a as usize) {
        return None;
    }
    let mut forms = Forms { tape, ctx, b, fixed: HashMap::new(), atoms: HashMap::new(), by_id: Vec::new(), pivot: None, bounds: HashMap::new(), switch_ssa: ins.a as usize };
    let mut c = forms.of(&[ins.a])?.pop()?;
    // Solve `c = 0` for a continuous atom only. An atom tied to a
    // discontinuous SSA (`floor`, `tan`, `ln`, `atan2`, `pow`, a select, or
    // a non-constant-divisor division) jumps between its left and right
    // limits, so substituting a single value for it would carry a false
    // limit through the branches — see `select(t/t - 0.5, t/t - 0.5, 0)`,
    // where `t/t` jumps 0 → 1 at 0. An opaque `Ins` at a continuous op
    // (e.g. `sqrt` or `Mul` whose operands were not trusted) is fine as a
    // pivot: its value, if known, carries through the branches cleanly.
    let (p, k) = c.terms.iter().rev().find(|&(&id, _)| continuous_atom(&forms.by_id[id as usize], tape)).map(|(&id, q)| (id, q.clone()))?;
    c.terms.remove(&p);
    forms.pivot = Some((p, c.scale(&-k.recip())));
    let bd = forms.of(&[ins.b, ins.c])?;
    (bd[0] == bd[1]).then_some(())
}

/// True when SSA `root` depends on no coordinates, time, or ranged params
/// (only constants, fixed params, and exact arithmetic / `Real` / `Tag`), so
/// its rational `Form` value is a genuine constant across the entire domain.
fn exact_real_const(tape: &Tape, ctx: &Ctx, root: usize) -> bool {
    cone_all(tape, ctx, root, |k| match tape.ssa[k].op {
        Op::Const(_)
        | Op::Tag(_)
        | Op::Real
        | Op::Un(UnOp::Neg | UnOp::Abs | UnOp::Square)
        | Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Min | BinOp::Max) => true,
        Op::Var(Var::Param(p)) => ctx.p_spans.get(p).is_none(),
        _ => false,
    })
}

/// True when every non-fixed SSA in `root`'s cone is a continuous operation
/// with strictly finite interval bounds on the box, so pivot substitution
/// across the whole switch stays sound. The check is a strict allowlist —
/// every `Op` variant is named, and anything that is not provably continuous
/// (`Floor`, `Tan`, `Ln`, `Atan2`, `Pow`, any `Select`, any `Div` whose divisor
/// is not a finite nonzero tape-fixed constant, `CornerReach`, grid/read
/// lookups, derivatives, `Within`, Lipschitz-tagged opaques) is refused. A
/// denylist with a `_ => true` wildcard quietly admits every new op the kernel
/// grows, which is how `CornerReach` first slipped past; the exhaustive match
/// forces a re-read next time.
///
/// The finite-bounds gate catches `±inf` propagation that an otherwise
/// continuous cone can suffer. E.g. `max(-2, min(0, square(t) - square(2*t)))`
/// at t = 2^512 has `square(t) = inf`, `square(2*t) = inf`, and the kernel's
/// `defined` turns `inf - inf = NaN` into `0`; just below 2^512 the clamp
/// stays at `-2`, so the switch jumps by 2 — a discontinuity that pivot
/// substitution would silently cross. Requiring every non-fixed SSA to have
/// finite interval bounds rules it out.
///
/// One pass of the root's cone bounds every value it reads. Where that shows too little, each value is bounded
/// by a cone of its own, which may read tighter.
fn switch_continuous(tape: &Tape, ctx: &Ctx, b: [I; 3], root: usize) -> bool {
    // What no bound mends, first: most switches that are refused are refused by an operation.
    if !cone_all(tape, ctx, root, |k| continuous_op(tape.ssa[k].op)) {
        return false;
    }
    let cone = tape.cone(root);
    let all = eval_interval_every(&cone, ctx, b);
    continuous_over(&cone, ctx, cone.ssa.len() - 1, |k| all[k]) || continuous_over(tape, ctx, root, |k| eval_interval(&tape.cone(k), ctx, b, None))
}

/// Whether every non-fixed value in `root`'s cone is finite by its `bound`, and every divisor off 0.
fn continuous_over(tape: &Tape, ctx: &Ctx, root: usize, bound: impl Fn(usize) -> I) -> bool {
    let finite = |v: I| v.lo.is_finite() && v.hi.is_finite();
    cone_all(tape, ctx, root, |k| {
        let ins = tape.ssa[k];
        finite(bound(k))
            && match ins.op {
                // Division is continuous where the divisor stays finite and strictly bounded away from 0 across the
                // box. For a fixed divisor (skipped by the loop), check its exact fixed value; for a non-fixed divisor
                // (such as `(real c)` or a continuous expression), require a strictly finite nonzero interval bound
                // over the box (its own cone is still walked by the loop).
                Op::Bin(BinOp::Div) if fixed(tape, ctx, ins.b as usize) => {
                    eval_fixed(tape, ctx, ins.b as usize, &mut HashMap::new(), None).is_some_and(|q| q.is_finite() && q != 0.0)
                }
                Op::Bin(BinOp::Div) => {
                    let dv = bound(ins.b as usize);
                    finite(dv) && (dv.lo > 0.0 || dv.hi < 0.0)
                }
                _ => true,
            }
    })
}

fn continuous_op(op: Op) -> bool {
    match op {
        Op::Const(_) | Op::Var(_) | Op::Tag(_) | Op::Real | Op::Frame => true,
        Op::Un(op) => match op {
            UnOp::Neg | UnOp::Abs | UnOp::Sqrt | UnOp::Square | UnOp::Exp | UnOp::Sin | UnOp::Cos | UnOp::Rad | UnOp::Deg => true,
            UnOp::Floor | UnOp::Tan | UnOp::Ln => false,
        },
        Op::Bin(op) => match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Min | BinOp::Max | BinOp::Emax | BinOp::Div => true,
            BinOp::Atan2 | BinOp::Pow => false,
        },
        Op::Select | Op::Grid(..) | Op::Read | Op::Lipschitz | Op::Deriv(_) | Op::Within(_) | Op::CornerReach(..) => false,
    }
}

/// Whether the value is continuous in t over `ctx.t_span` at every value of the ranged params, shown by its operations
/// alone, so where a slope is infinite too (a square root from rest). `moves`: the params that move with t, each
/// continuously. `joined`: the tag of a condition its select's branches were shown to meet at. False includes unproved
/// cases.
pub(super) fn unbroken(tape: &Tape, ctx: &Ctx, moves: &[u32], joined: Option<u32>) -> bool {
    let at = [I::point(0.0); 3];
    let mut moving = vec![false; tape.ssa.len()];
    for (k, ins) in tape.ssa.iter().enumerate() {
        let (args, n) = ins.args();
        moving[k] = match ins.op {
            Op::Var(Var::Param(p)) => moves.contains(&p),
            Op::Var(v) => v == Var::T,
            _ => args[..n].iter().any(|&a| moving[a as usize]),
        };
    }
    let mut floats = Floats::new(tape, ctx, at);
    let mut seen = vec![false; tape.ssa.len()];
    let mut todo = vec![tape.ssa.len() - 1];
    while let Some(k) = todo.pop() {
        if !moving[k] || std::mem::replace(&mut seen[k], true) {
            continue;
        }
        let ins = tape.ssa[k];
        let (a, b, c) = (ins.a as usize, ins.b as usize, ins.c as usize);
        let mut bound = |i: usize| floats.all(i).0;
        // An overflow's infinity less another is 0, whatever the value was on its way there.
        if !bound(k).is_finite() {
            return false;
        }
        let mut apart = false;
        match ins.op {
            Op::Var(_) => {}
            Op::Tag(_) | Op::Real | Op::Read | Op::Lipschitz => todo.push(a),
            Op::Un(op) => {
                match op {
                    UnOp::Neg | UnOp::Abs | UnOp::Sqrt | UnOp::Square | UnOp::Exp | UnOp::Sin | UnOp::Cos | UnOp::Rad | UnOp::Deg => {}
                    // Finite over the whole of its argument, it has no pole there.
                    UnOp::Tan => {}
                    UnOp::Ln => apart = !(bound(a).lo > 0.0),
                    UnOp::Floor => {
                        let x = bound(a);
                        apart = x.lo.floor() != x.hi.floor();
                    }
                }
                todo.push(a);
            }
            Op::Bin(op) => {
                match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Min | BinOp::Max | BinOp::Emax => {}
                    BinOp::Div => apart = moving[b] && bound(b).contains(0.0),
                    BinOp::Atan2 => {
                        let (y, x) = (bound(a), bound(b));
                        apart = !(x.lo > 0.0 || y.lo > 0.0 || y.hi < 0.0 || y.lo >= 0.0 && x.hi < 0.0);
                    }
                    BinOp::Pow => apart = !(bound(a).lo > 0.0 || !moving[b] && bound(b).lo > 0.0),
                }
                todo.extend([a, b]);
            }
            Op::Select => {
                let x = bound(a);
                if x.hi < 0.0 {
                    todo.push(b);
                } else if x.lo >= 0.0 {
                    todo.push(c);
                } else {
                    apart = moving[a] && !matches!(tape.ssa[a].op, Op::Tag(j) if Some(j) == joined) && !meet(tape, ctx, k, at);
                    todo.extend([b, c]);
                }
            }
            Op::Const(_) | Op::Frame | Op::Grid(..) | Op::Deriv(_) | Op::Within(_) | Op::CornerReach(..) => return false,
        }
        if apart {
            return false;
        }
    }
    true
}
