use super::{Atom, BUDGET, Form, Forms, Q, exact_real_const, fixed_q, needed, small, trusted, zero_on_switch};
use crate::eval::context::fixed;
use crate::eval::range::eval_interval;
use crate::eval::seam::{int, zero};
use crate::graph::{BinOp, UnOp};
use crate::interval::I;
use crate::tape::Op;
use std::cmp::Ordering;

impl Forms<'_> {
    fn atom(&mut self, a: Atom) -> Form {
        let n = self.atoms.len() as u32;
        let id = *self.atoms.entry(a.clone()).or_insert_with(|| {
            self.by_id.push(a);
            n
        });
        let mut f = Form::default();
        f.terms.insert(id, int(1));
        f
    }

    /// The atom and its coefficient when `f` is one atom with no constant.
    fn single<'a>(&'a self, f: &'a Form) -> Option<(&'a Atom, &'a Q)> {
        if f.c != *zero() || f.terms.len() != 1 {
            return None;
        }
        let (&id, k) = f.terms.iter().next()?;
        Some((&self.by_id[id as usize], k))
    }

    /// Canonicalizes unary operations so real-valued identities agree with each
    /// other at the seam. Each rewrite is bit-exact in f64 and is backed by a
    /// tape-level check: the collapsed atom's operand SSA is `trusted` (so two
    /// SSAs reaching the same canonical form f64-agree too), and rewrites tied
    /// to a tape shape look at that shape, not at a form reached through
    /// coefficient cancellation. `arg_ssa` is the operand's SSA, `self_ssa`
    /// the SSA whose f64 output this call represents (used by the fallback
    /// `Atom::Ins`).
    fn canon_un(&mut self, op: UnOp, a: Form, arg_ssa: usize, self_ssa: usize) -> Form {
        // Strip a negative coefficient from the single-atom argument of the
        // sign-stable operations before matching deeper identities, so e.g.
        // `(abs (neg y))` and `(abs y)` end up with the same canonical atom.
        // The strip is tape-anchored: only follow Neg's own SSA, not an
        // arbitrary negative coefficient reached by cancellation.
        if matches!(op, UnOp::Abs | UnOp::Square) && matches!(self.tape.ssa[arg_ssa].op, Op::Un(UnOp::Neg)) && self.single(&a).is_some_and(|(_, k)| *k < *zero()) {
            let inner_ssa = self.tape.ssa[arg_ssa].a as usize;
            return self.canon_un(op, a.scale(&int(-1)), inner_ssa, self_ssa);
        }
        let inner_atom = self.single(&a).filter(|(_, k)| **k == int(1)).map(|(atom, _)| atom.clone());
        match (op, inner_atom) {
            // ||u|| = |u|: idempotent, bit-exact. Accept only when the outer
            // tape is actually an Abs of an Abs SSA, so a form that merely
            // reduced to a `Un(Abs, _)` atom through cancellation is refused.
            (UnOp::Abs, Some(Atom::Un(UnOp::Abs, _))) if matches!(self.tape.ssa[arg_ssa].op, Op::Un(UnOp::Abs)) => a,
            // |u^2| = u^2: square is already nonneg. Tape-anchored for the
            // same reason as above.
            (UnOp::Abs, Some(Atom::Un(UnOp::Square, _))) if matches!(self.tape.ssa[arg_ssa].op, Op::Un(UnOp::Square)) => a,
            // square(|u|) = square(u): bit-exact (|u| * |u| == u * u in IEEE).
            (UnOp::Square, Some(Atom::Un(UnOp::Abs, inner))) if matches!(self.tape.ssa[arg_ssa].op, Op::Un(UnOp::Abs)) => {
                let inner_ssa = self.tape.ssa[arg_ssa].a as usize;
                self.emit_un(UnOp::Square, inner, inner_ssa, self_ssa)
            }
            _ => self.emit_un(op, a, arg_ssa, self_ssa),
        }
    }

    /// Emits a `Un(op, a)` atom only when the operand's TAPE SSA is trusted
    /// (its f64 value is bit-exactly determined by the Vars `a` reads via the
    /// chain in `trusted`). Otherwise falls back to `Atom::Ins(self_ssa)` — the
    /// SSA whose f64 output this emission represents — so two SSAs whose atoms
    /// would collide by form equality but diverge in f64 stay distinct.
    fn emit_un(&mut self, op: UnOp, a: Form, operand_ssa: usize, self_ssa: usize) -> Form {
        if trusted(self.tape, operand_ssa) { self.atom(Atom::Un(op, a)) } else { self.atom(Atom::Ins(self_ssa)) }
    }

    /// Walks `k`'s tape to find the SSA whose value is `u` where `k` f64-
    /// computes `u^2` bit-exactly. Strips Add/Sub partners whose reduced form
    /// is constant 0 (so `x^2 + y^2` at `x = 0` on the seam sees `y^2`) until
    /// reaching a direct `Square(u)` or `Mul(u, u)`, and requires `u` to be
    /// `trusted`. A stripped partner's rational 0 must also be 0 in f64 on
    /// the seam: `strip_zero_ok` only accepts a sign-stable chain
    /// (`Neg`/`Abs`/`Square`/`Mul(a, a)`) grounded at the switch SSA or a
    /// `Const(0.0)`, so a form-zero reached through lossy cancellation
    /// (`((2^54 + y) - 2^54) - y`, which is -1 at `y = 1` in f64) cannot
    /// slip past. No `Mul`/`Div` scaling is followed — the fold is purely
    /// about the tape shape.
    fn sqrt_operand_as_square(&mut self, k: usize, forms: &[Option<Form>]) -> Option<(usize, usize)> {
        let ins = self.tape.ssa[k];
        match ins.op {
            Op::Un(UnOp::Square) if trusted(self.tape, ins.a as usize) => Some((k, ins.a as usize)),
            Op::Bin(BinOp::Mul) if ins.a == ins.b && trusted(self.tape, ins.a as usize) => Some((k, ins.a as usize)),
            Op::Tag(_) | Op::Real => self.sqrt_operand_as_square(ins.a as usize, forms),
            Op::Bin(BinOp::Add) => {
                let left = forms[ins.a as usize].as_ref()?;
                let right = forms[ins.b as usize].as_ref()?;
                if left.value() == Some(&int(0)) && self.strip_zero_ok(ins.a as usize) {
                    self.sqrt_operand_as_square(ins.b as usize, forms)
                } else if right.value() == Some(&int(0)) && self.strip_zero_ok(ins.b as usize) {
                    self.sqrt_operand_as_square(ins.a as usize, forms)
                } else {
                    None
                }
            }
            Op::Bin(BinOp::Sub) => {
                let right = forms[ins.b as usize].as_ref()?;
                (right.value() == Some(&int(0)) && self.strip_zero_ok(ins.b as usize)).then(|| self.sqrt_operand_as_square(ins.a as usize, forms))?
            }
            _ => None,
        }
    }

    /// A stripped Add/Sub partner whose form is 0 must be 0 in f64 on the seam too.
    fn strip_zero_ok(&self, operand_ssa: usize) -> bool {
        zero_on_switch(self.tape, operand_ssa, self.switch_ssa)
    }

    /// Outward-rounded bound of SSA `k` over the meet's box. None when the
    /// bound is not finite (so an identity that needs a finite argument stays
    /// unproved).
    fn bound_ins(&mut self, k: usize) -> Option<I> {
        if let Some(&cached) = self.bounds.get(&k) {
            return cached;
        }
        let cone = self.tape.cone(k);
        let v = eval_interval(&cone, self.ctx, self.b, None);
        let out = v.is_finite().then_some(v);
        self.bounds.insert(k, out);
        out
    }

    /// True when `k = a ± b`'s operand forms combine without the rational
    /// reassociation diverging from the f64 chain downstream. The gate is
    /// `max(|a|, |b|) <= 2^52 = 1/EPSILON`: at that magnitude the operand's
    /// ULP stays below 1, so any catastrophic cancellation that follows
    /// still produces a result an f64 op can represent, and the Form's
    /// rational pivot stays inside the real f64 roots. Operand magnitudes
    /// above `2^52` have ULP `>= 1`, so an Add that the Form treats as
    /// exact (e.g. `2^54 + y` with `|y| <= 64`) loses `y`'s bits in f64;
    /// a subsequent Sterbenz subtraction then holds exactly in f64 but
    /// disagrees with the rational Form.
    /// The rule is scale-driven, not a tuned constant: `2^52` is exactly
    /// where `ulp(x) >= 1`, the boundary at which f64 stops representing
    /// integers (and small fractions) losslessly across addition.
    fn add_sub_lossless(&mut self, a_ssa: usize, b_ssa: usize) -> bool {
        let (ra, rb) = match (self.bound_ins(a_ssa), self.bound_ins(b_ssa)) {
            (Some(a), Some(b)) => (a, b),
            _ => return false,
        };
        let mag = |v: I| v.lo.abs().max(v.hi.abs());
        mag(ra).max(mag(rb)) <= f64::EPSILON.recip()
    }

    /// True when the sqrt operand (an SSA whose f64 value is `u^2`) stays in
    /// the window where `sqrt(rn(u^2)) == |u|` is bit-exact in f64: the
    /// bound is finite with lower bound at least `2^-1022` (so `u^2` is a
    /// normal, not a subnormal, nor infinity). When the bound collapses to
    /// `[0, 0]`, the identity `sqrt(0) == |u|` holds only if `u` is itself
    /// identically 0 on the box. A fixed `u = 2^-600` evaluates `u^2` to f64
    /// `0` (underflow), so `bounds[sq] == [0, 0]` while `|u| = 2^-600`; the
    /// extra `u_ssa` bound check rejects it.
    fn safe_sqrt_of_square(&mut self, arg_ssa: usize, u_ssa: usize) -> bool {
        let Some(v) = self.bound_ins(arg_ssa) else { return false };
        if v.lo >= f64::MIN_POSITIVE && v.hi.is_finite() {
            return true;
        }
        if v.lo == 0.0 && v.hi == 0.0 {
            let Some(u) = self.bound_ins(u_ssa) else { return false };
            return u.lo == 0.0 && u.hi == 0.0;
        }
        false
    }

    fn reduced(&self, mut f: Form) -> Form {
        if let Some((p, v)) = &self.pivot
            && let Some(k) = f.terms.remove(p)
        {
            f = f.plus(&k, v);
        }
        f
    }

    pub(super) fn of(&mut self, roots: &[u32]) -> Option<Vec<Form>> {
        let top = *roots.iter().max()? as usize;
        let need = needed(self.tape, self.ctx, roots);
        if need.iter().filter(|&&x| x).count() > 4 * BUDGET {
            return None;
        }
        let mut forms: Vec<Option<Form>> = vec![None; top + 1];
        for k in (0..=top).filter(|&k| need[k]) {
            let f = self.form(k, &forms)?;
            let f = self.reduced(f);
            if !f.terms.values().chain([&f.c]).all(small) {
                return None;
            }
            forms[k] = Some(f);
        }
        Some(roots.iter().map(|&r| forms[r as usize].clone().expect("a root is needed")).collect())
    }

    /// Each step holds for limits onto the seam; division by 0 on the seam bails
    /// out so a removable/singular jump (e.g. `2x/x` vs `-x/x`) is never equated.
    fn form(&mut self, k: usize, forms: &[Option<Form>]) -> Option<Form> {
        let ins = self.tape.ssa[k];
        if fixed(self.tape, self.ctx, k) {
            return Some(match fixed_q(self.tape, self.ctx, k, &mut self.fixed) {
                Some(q) => Form::constant(q),
                None => self.atom(Atom::Ins(k)),
            });
        }
        let arg = |a: u32| forms[a as usize].clone().expect("an argument is needed");
        Some(match ins.op {
            Op::Var(v) => self.atom(Atom::Var(v)),
            Op::Tag(_) | Op::Real => arg(ins.a),
            Op::Un(UnOp::Neg) => arg(ins.a).scale(&int(-1)),
            // Floor's one-sided limits straddle each integer, Tan's each
            // odd multiple of pi/2, Ln's at 0 and across its left-of-zero
            // region (-inf then 0 by the kernel's NaN rule): each its own
            // SSA, so pivot substitution does not carry a left limit
            // through them to the point value.
            Op::Un(UnOp::Floor | UnOp::Tan | UnOp::Ln) => self.atom(Atom::Ins(k)),
            Op::Un(UnOp::Sqrt) => {
                let a = arg(ins.a);
                // sqrt(u^2) = |u|. In f64 `sqrt(rn(u^2)) == |u|` for every
                // normal `u`; at `u = 2^-550` the square underflows to
                // subnormal (0) and the branches jump by `|u|`. The tape
                // walker finds an SSA `u` whose square the Sqrt operand
                // f64-equals at the seam (a direct `Square(u)` or
                // `Mul(u, u)`, through Add/Sub chains stripping zero-sided
                // partners), and the box check gates on `u^2` staying a
                // normal float. A form that reaches `{Square: 1}` through
                // scaling such as `(5 * y^2) / 5` is not matched.
                //
                // `u_ssa` is read via the tape chain, not the needed set,
                // so `forms[u_ssa]` may be missing when `u_ssa` sits
                // beneath a fixed ancestor (e.g. `sqrt(square(t) + square(p))`
                // with fixed `p`: `square(p)` is skipped from needs so the
                // walker lands on `p_ssa` with no form). In that case the
                // fixed value stands in for the form.
                if let Some((sq_ssa, u_ssa)) = self.sqrt_operand_as_square(ins.a as usize, forms) {
                    let fixed_ok = if fixed(self.tape, self.ctx, sq_ssa) {
                        match (fixed_q(self.tape, self.ctx, sq_ssa, &mut self.fixed), fixed_q(self.tape, self.ctx, u_ssa, &mut self.fixed)) {
                            (Some(sq), Some(u)) => sq == &u * &u,
                            _ => false,
                        }
                    } else {
                        self.safe_sqrt_of_square(ins.a as usize, u_ssa)
                    };
                    if fixed_ok {
                        let u = forms[u_ssa].clone().or_else(|| fixed_q(self.tape, self.ctx, u_ssa, &mut self.fixed).map(Form::constant));
                        if let Some(u) = u {
                            // `canon_un` leaves a constant form wrapped as an
                            // opaque `Un(Abs, _)` atom, so a sibling branch's
                            // own `Form::constant(fixed_q)` would never match
                            // it. Fold `|q|` here so both paths agree.
                            if let Some(q) = u.value() {
                                return Some(Form::constant(if *q < *zero() { -q } else { q.clone() }));
                            }
                            return Some(self.canon_un(UnOp::Abs, u, u_ssa, k));
                        }
                    }
                }
                self.emit_un(UnOp::Sqrt, a, ins.a as usize, k)
            }
            Op::Un(op) => {
                let a = arg(ins.a);
                // `Abs` and `Square` are folded to a rational constant only
                // when the operand SSA is `trusted`: a form reaching the
                // rational constant 0 through lossy cancellation
                // (`((2^54 + y) - 2^54) - y`, which is -1 at y = 1 in f64)
                // is not that constant in f64, so `abs`/`square` of it would
                // reduce to an f64-wrong constant. Untrusted operands keep
                // falling into `canon_un`, which emits `Atom::Ins(self_ssa)`
                // via `emit_un` and stays opaque.
                match (op, a.value()) {
                    (UnOp::Abs, Some(q)) if trusted(self.tape, ins.a as usize) => Form::constant(if *q < *zero() { -q } else { q.clone() }),
                    (UnOp::Square, Some(q)) if trusted(self.tape, ins.a as usize) => Form::constant(q * q),
                    _ => self.canon_un(op, a, ins.a as usize, k),
                }
            }
            // atan2 jumps across the negative-x axis, pow straddles a 0
            // base with a non-integer exponent (+0 vs libm's own value):
            // each its own SSA, like floor.
            Op::Bin(BinOp::Atan2 | BinOp::Pow) => self.atom(Atom::Ins(k)),
            Op::Bin(op) => {
                let (a, b) = (arg(ins.a), arg(ins.b));
                // Catastrophic cancellation at an Add/Sub (operand bound
                // swamps the result bound) makes the rational combine
                // disagree with the f64 result — the classic
                // `(2^54 + y) - 2^54` family, including every later `d * d`,
                // `abs(d)`, `square(d)` or `d + ...` built on top. Reject
                // by keeping the SSA opaque so no downstream fold sees a
                // misleading constant.
                if matches!(op, BinOp::Add | BinOp::Sub) && !self.add_sub_lossless(ins.a as usize, ins.b as usize) {
                    return Some(self.atom(Atom::Ins(k)));
                }
                match (op, a.value(), b.value()) {
                    (BinOp::Add, ..) => a.plus(&int(1), &b),
                    (BinOp::Sub, ..) => a.plus(&int(-1), &b),
                    // Scaling by 0 is sound only when the other operand stays
                    // finite across the box: `0 * (1/t)` or `0 * ln(t)` can
                    // approach a nonzero limit at the seam (`t * (1/t) -> 1`).
                    (BinOp::Mul, Some(p), _) if *p != *zero() || self.bound_ins(ins.b as usize).is_some() => b.scale(p),
                    (BinOp::Mul, _, Some(q)) if *q != *zero() || self.bound_ins(ins.a as usize).is_some() => a.scale(q),
                    (BinOp::Mul, Some(p), _) if *p == *zero() => self.atom(Atom::Ins(k)),
                    (BinOp::Mul, _, Some(q)) if *q == *zero() => self.atom(Atom::Ins(k)),
                    // Any divisor that vanishes on the seam is singular: bail
                    // out immediately regardless of whether it is tape-fixed.
                    (BinOp::Div, _, Some(q)) if *q == *zero() => return None,
                    // A division's divisor is a real constant only when its
                    // SSA is tape-fixed or an exact variable-free real constant
                    // (such as `(real acc)` in `trapezoid-position`), never a
                    // form that cancels to a constant through variable
                    // arithmetic (like `1 + (u - y)` reducing to `1`).
                    (BinOp::Div, _, Some(q)) if fixed(self.tape, self.ctx, ins.b as usize) || exact_real_const(self.tape, self.ctx, ins.b as usize) => a.scale(&q.recip()),
                    (BinOp::Min, Some(p), Some(q)) => Form::constant(p.min(q).clone()),
                    (BinOp::Max, Some(p), Some(q)) => Form::constant(p.max(q).clone()),
                    // (* u u) = u^2 only when both operands are literally
                    // the same SSA (so f64 reads one value, not two that
                    // cancel rationally but differ as floats, like
                    // `((2^54 + y + t) - 2^54) * y`), that SSA is finite on
                    // the box (else BinOp::Mul's `defined` NaN-to-0 would
                    // disagree with UnOp::Square), AND it is `trusted` (a
                    // Var chain), so the resulting `Un(Square, _)` atom
                    // f64-agrees with a direct Square(y) from any other
                    // branch.
                    (BinOp::Mul, _, _) if ins.a == ins.b && self.bound_ins(ins.a as usize).is_some() && trusted(self.tape, ins.a as usize) => {
                        self.canon_un(UnOp::Square, a, ins.a as usize, k)
                    }
                    // A division whose divisor is not a tape-fixed nonzero
                    // constant can blow up at divisor = 0 or carry rounding-
                    // sensitive scaling: its own SSA, no identities.
                    (BinOp::Div, _, _) => self.atom(Atom::Ins(k)),
                    _ => self.atom(Atom::Bin(op, a, b)),
                }
            }
            Op::Select => {
                // Fold an inner select only when its switch's sign is proven
                // across the whole box (or tape-fixed), so a switch that
                // reduces to a constant only through pivot cancellation cannot
                // hide a real sign change inside the box.
                let (c, b, d) = (arg(ins.a), arg(ins.b), arg(ins.c));
                if fixed(self.tape, self.ctx, ins.a as usize)
                    && let Some(q) = fixed_q(self.tape, self.ctx, ins.a as usize, &mut self.fixed)
                {
                    match q.cmp(zero()) {
                        Ordering::Less => return Some(b),
                        Ordering::Greater => return Some(d),
                        Ordering::Equal if b == d => return Some(b),
                        _ => {}
                    }
                } else if let Some(v) = self.bound_ins(ins.a as usize) {
                    if v.hi < 0.0 && c.value().is_some_and(|q| *q < *zero()) {
                        return Some(b);
                    }
                    if v.lo > 0.0 && c.value().is_some_and(|q| *q > *zero()) {
                        return Some(d);
                    }
                }
                self.atom(Atom::Ins(k))
            }
            _ => self.atom(Atom::Ins(k)),
        })
    }
}
