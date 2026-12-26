//! What a tape's instructions are, read off their shape: the order of a min or
//! max (`apart`), a remainder's period, a unit remainder, and a min or max of
//! opposite operands.

use super::program::{OffsetAtom, Opposite, UnitRemainder};
use super::{BOTH, FIRST, Ins, Op, SECOND, Tape};
use crate::graph::{BinOp, UnOp, Var};

// A shared operand cancels only under the same operation. Op::kind groups min and max together.
fn same_extremum(a: Op, b: Op) -> bool {
    matches!((a, b), (Op::Bin(x), Op::Bin(y)) if x == y && matches!(x, BinOp::Min | BinOp::Max | BinOp::Emax))
}

impl Tape {
    /// Their order is c's sign, so bounds of c decide it where bounds of the two,
    /// each reading a, cannot (a smooth blend below the min of what it blends).
    pub fn apart_of(ssa: &[Ins], i: usize) -> Option<(u32, bool)> {
        Self::apart_of_ins(ssa, &ssa[i])
    }

    pub(super) fn apart_of_ins(ssa: &[Ins], ins: &Ins) -> Option<(u32, bool)> {
        if !matches!(ins.op, Op::Bin(BinOp::Min | BinOp::Max)) {
            return None;
        }
        let strip = |j: u32| Self::strip_tags(ssa, j);
        let (a, b) = (strip(ins.a), strip(ins.b));
        let off = |y: u32, x: u32| {
            let ins = ssa[y as usize];
            match ins.op {
                Op::Bin(BinOp::Sub) if strip(ins.a) == x => Some((ins.b, true)),
                Op::Bin(BinOp::Add) if strip(ins.a) == x => Some((ins.b, false)),
                Op::Bin(BinOp::Add) if strip(ins.b) == x => Some((ins.a, false)),
                _ => None,
            }
        };
        if a == b {
            return None;
        }
        off(b, a).or_else(|| off(a, b).map(|(c, neg)| (c, !neg)))
    }

    /// Its value lies in [0, p], which bounds reading a twice lose where the floor
    /// takes several values.
    pub fn remainder_of(ssa: &[Ins], i: usize) -> Option<u32> {
        Self::remainder_of_ins(ssa, &ssa[i])
    }

    pub(super) fn remainder_of_ins(ssa: &[Ins], ins: &Ins) -> Option<u32> {
        let strip = |j: u32| Self::strip_value(ssa, j);
        let Op::Bin(BinOp::Sub) = ins.op else { return None };
        let m = ssa[strip(ins.b) as usize];
        let Op::Bin(BinOp::Mul) = m.op else { return None };
        [(m.a, m.b), (m.b, m.a)].into_iter().find_map(|(p, f)| {
            let f = ssa[strip(f) as usize];
            let Op::Un(UnOp::Floor) = f.op else { return None };
            let q = ssa[strip(f.a) as usize];
            (matches!(q.op, Op::Bin(BinOp::Div)) && strip(q.a) == strip(ins.a) && strip(q.b) == strip(p)).then_some(p)
        })
    }

    /// Recognizes `a - floor(a)` (exact `[0, 1]`) and `a - floor(a + c)` / `a - floor(a - c)`
    /// for a finite constant `c` (`[-c, 1 - c]`).
    pub(super) fn unit_remainder_of_ins(ssa: &[Ins], i: usize, ins: &Ins) -> Option<UnitRemainder> {
        let strip = |j: u32| Self::strip_value(ssa, j);
        let Op::Bin(BinOp::Sub) = ins.op else { return None };
        let f = ssa[strip(ins.b) as usize];
        let Op::Un(UnOp::Floor) = f.op else { return None };
        let arg = strip(f.a);
        let a = strip(ins.a);
        if arg == a {
            return Some(UnitRemainder { ins: i as u32, shift: 0.0, shifted: false });
        }
        let s = ssa[arg as usize];
        let c_val = |j: u32| match ssa[strip(j) as usize].op {
            Op::Const(v) if v.is_finite() => Some(v),
            _ => None,
        };
        let shift = match s.op {
            Op::Bin(BinOp::Add) if strip(s.a) == a => c_val(s.b)?,
            Op::Bin(BinOp::Add) if strip(s.b) == a => c_val(s.a)?,
            Op::Bin(BinOp::Sub) if strip(s.a) == a => -c_val(s.b)?,
            _ => return None,
        };
        Some(UnitRemainder { ins: i as u32, shift, shifted: true })
    }

    /// Strips value-preserving wrappers (`Tag`, `Real`, `Lipschitz`) and `Neg`
    /// flips, returning `(inner_ssa, negated)`; with branch choices `ch` proven
    /// over a box, also known-sign `Abs` and decided `Min`/`Max`/`Emax`/`Select`
    /// branches. An empty `ch` decides none.
    fn peel_sign(ssa: &[Ins], ch: &[u8], mut j: u32) -> (u32, bool) {
        let mut neg = false;
        loop {
            let ins = ssa[j as usize];
            match (ins.op, ch.get(j as usize).copied().unwrap_or(BOTH)) {
                (Op::Tag(_) | Op::Real | Op::Lipschitz, _) => j = ins.a,
                (Op::Un(UnOp::Neg), _) => {
                    j = ins.a;
                    neg = !neg;
                }
                (Op::Un(UnOp::Abs), FIRST) => j = ins.a,
                (Op::Un(UnOp::Abs), SECOND) => {
                    j = ins.a;
                    neg = !neg;
                }
                (Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax), FIRST) => j = ins.a,
                (Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax), SECOND) => j = ins.b,
                (Op::Select, FIRST) => j = ins.b,
                (Op::Select, SECOND) => j = ins.c,
                _ => return (j, neg),
            }
        }
    }

    fn offset_atom(ssa: &[Ins], ch: &[u8], j: u32) -> Option<(OffsetAtom, bool)> {
        let (k, neg) = Self::peel_sign(ssa, ch, j);
        match ssa[k as usize].op {
            Op::Const(v) if v.is_finite() => Some((OffsetAtom::Const(if neg { -v } else { v }), false)),
            Op::Var(Var::Param(p)) => Some((OffsetAtom::Param(p), neg)),
            _ => None,
        }
    }

    /// Peels additive constant/param shifts off `j`, returning `(base, neg, terms_added_to_base)`.
    fn peel_affine(ssa: &[Ins], ch: &[u8], j: u32) -> (u32, bool, [(OffsetAtom, bool); 2], u8) {
        let mut terms = [(OffsetAtom::Const(0.0), false); 2];
        let mut n = 0u8;
        let (mut cur, mut neg) = Self::peel_sign(ssa, ch, j);
        while n < 2 {
            let ins = ssa[cur as usize];
            match ins.op {
                Op::Bin(BinOp::Add) => {
                    if let Some((atom, aneg)) = Self::offset_atom(ssa, ch, ins.a) {
                        terms[n as usize] = (atom, neg ^ aneg);
                        n += 1;
                        let (next, flip) = Self::peel_sign(ssa, ch, ins.b);
                        cur = next;
                        neg ^= flip;
                        continue;
                    }
                    if let Some((atom, aneg)) = Self::offset_atom(ssa, ch, ins.b) {
                        terms[n as usize] = (atom, neg ^ aneg);
                        n += 1;
                        let (next, flip) = Self::peel_sign(ssa, ch, ins.a);
                        cur = next;
                        neg ^= flip;
                        continue;
                    }
                }
                Op::Bin(BinOp::Sub) => {
                    if let Some((atom, aneg)) = Self::offset_atom(ssa, ch, ins.b) {
                        terms[n as usize] = (atom, !neg ^ aneg);
                        n += 1;
                        let (next, flip) = Self::peel_sign(ssa, ch, ins.a);
                        cur = next;
                        neg ^= flip;
                        continue;
                    }
                    if let Some((atom, aneg)) = Self::offset_atom(ssa, ch, ins.a) {
                        terms[n as usize] = (atom, neg ^ aneg);
                        n += 1;
                        let (next, flip) = Self::peel_sign(ssa, ch, ins.b);
                        cur = next;
                        neg = !neg ^ flip;
                        continue;
                    }
                }
                _ => {}
            }
            break;
        }
        (cur, neg, terms, n)
    }

    /// Structurally matches `a - b` (up to `depth` nested `Min`/`Max`/`Emax` with a shared
    /// sibling), recording constant/param offset terms into `out` and setting `hull_zero`
    /// whenever a `Min`/`Max`/`Emax` shared-sibling step is taken. `ch` as `peel_sign`.
    fn diff_into(ssa: &[Ins], ch: &[u8], a: u32, b: u32, depth: u8, out: &mut [(OffsetAtom, bool); 4], n: &mut u8, hull_zero: &mut bool) -> bool {
        let (ba, na, ta, lena) = Self::peel_affine(ssa, ch, a);
        let (bb, nb, tb, lenb) = Self::peel_affine(ssa, ch, b);
        if na != nb {
            return false;
        }
        let saved_n = *n;
        let saved_hz = *hull_zero;
        if (*n as usize) + (lena as usize) + (lenb as usize) > 4 {
            return false;
        }
        for &(atom, neg) in &ta[..lena as usize] {
            out[*n as usize] = (atom, neg);
            *n += 1;
        }
        for &(atom, neg) in &tb[..lenb as usize] {
            out[*n as usize] = (atom, !neg);
            *n += 1;
        }
        if ba == bb {
            return true;
        }
        if depth > 0 {
            let (ia, ib) = (ssa[ba as usize], ssa[bb as usize]);
            if same_extremum(ia.op, ib.op) {
                let pairs = [((ia.a, ib.a), (ia.b, ib.b)), ((ia.a, ib.b), (ia.b, ib.a))];
                for ((same_a, same_b), (rem_a, rem_b)) in pairs {
                    let (sa, sna) = Self::peel_sign(ssa, ch, same_a);
                    let (sb, snb) = Self::peel_sign(ssa, ch, same_b);
                    if sa == sb && sna == snb {
                        // With `na == nb == true`, `(-ia) - (-ib) = ib - ia`, so swap order.
                        let (da, db) = if na { (rem_b, rem_a) } else { (rem_a, rem_b) };
                        let mut sub_terms = [(OffsetAtom::Const(0.0), false); 4];
                        let mut sub_n = 0u8;
                        let mut sub_hz = true;
                        // Only merge when outer affine terms are empty, so `hull(0, sub)`
                        // applies cleanly without mixing outer shifts.
                        if Self::diff_into(ssa, ch, da, db, depth - 1, &mut sub_terms, &mut sub_n, &mut sub_hz) && lena == 0 && lenb == 0 && (*n as usize) + (sub_n as usize) <= 4 {
                            for &t in &sub_terms[..sub_n as usize] {
                                out[*n as usize] = t;
                                *n += 1;
                            }
                            *hull_zero = true;
                            return true;
                        }
                    }
                }
            }
        }
        *n = saved_n;
        *hull_zero = saved_hz;
        false
    }

    /// Dynamic opposite-sign tightening at an undecided `Max(a, b)` instruction `i` using
    /// branch choices `ch[..i]` already proven over the box. Flattens the `Max`-spine
    /// (including `-Min`) and tightens whenever any positive and negative conjunct match.
    pub(crate) fn opposite_max_ch(&self, ctx: &crate::eval::Ctx, ch: &[u8], i: usize, a: crate::interval::I, b: crate::interval::I, v: crate::interval::I) -> crate::interval::I {
        if !(a.is_finite() && b.is_finite()) {
            return v;
        }
        let ssa = &self.ssa;
        let ins = ssa[i];
        let mut conj = [(0u32, false); 16];
        let mut nc = 0usize;
        let mut has_pos = false;
        let mut has_neg = false;
        let mut stack = [(ins.a, false), (ins.b, false), (0, false), (0, false), (0, false), (0, false), (0, false), (0, false)];
        let mut sp = 2usize;
        while sp > 0 && nc < 16 {
            sp -= 1;
            let (node, neg) = stack[sp];
            let (inner, flip) = Self::peel_sign(ssa, ch, node);
            let neg = neg ^ flip;
            let cur = ssa[inner as usize];
            if sp + 2 <= stack.len() && ((!neg && matches!(cur.op, Op::Bin(BinOp::Max))) || (neg && matches!(cur.op, Op::Bin(BinOp::Min)))) && ch[inner as usize] == BOTH {
                stack[sp] = (cur.a, neg);
                stack[sp + 1] = (cur.b, neg);
                sp += 2;
            } else {
                conj[nc] = (inner, neg);
                nc += 1;
                if neg {
                    has_neg = true;
                } else {
                    has_pos = true;
                }
            }
        }
        if !(has_pos && has_neg) {
            return v;
        }
        // Pre-peel each conjunct once (O(nc) instead of O(nc^2) repeated peeling).
        let mut peeled = [(0u32, false, [(OffsetAtom::Const(0.0), false); 2], 0u8); 16];
        for k in 0..nc {
            peeled[k] = Self::peel_affine(ssa, ch, conj[k].0);
        }
        let mut out = v;
        for p in 0..nc {
            let (np, negp) = conj[p];
            let (bp, bnegp, ..) = peeled[p];
            let op_p = ssa[bp as usize].op;
            for q in (p + 1)..nc {
                let (nq, negq) = conj[q];
                if negp == negq {
                    continue;
                }
                let (bq, bnegq, ..) = peeled[q];
                if bnegp != bnegq {
                    continue;
                }
                if bp != bq && !same_extremum(op_p, ssa[bq as usize].op) {
                    continue;
                }
                let (pos_node, neg_node) = if !negp { (np, nq) } else { (nq, np) };
                let mut terms = [(OffsetAtom::Const(0.0), false); 4];
                let mut n = 0u8;
                let mut hull_zero = false;
                if Self::diff_into(ssa, ch, pos_node, neg_node, 3, &mut terms, &mut n, &mut hull_zero) {
                    let opp = Opposite { ins: i as u32, is_max: true, hull_zero, n, terms };
                    out = opp.tighten(ctx, a, b, out);
                    if out.lo >= 0.0 {
                        return out;
                    }
                }
            }
        }
        out
    }

    /// Recognizes `Max(a, b)` / `Min(a, b)` with opposite-signed structurally matching operands
    /// (`a` and `-b` differing by constant/param offsets, including one-branch-shared `Min`/`Max`).
    pub(super) fn opposite_of_ins(ssa: &[Ins], i: usize, ins: &Ins) -> Option<Opposite> {
        let is_max = match ins.op {
            Op::Bin(BinOp::Max) => true,
            Op::Bin(BinOp::Min) => false,
            _ => return None,
        };
        let (_, na) = Self::peel_sign(ssa, &[], ins.a);
        let (_, nb) = Self::peel_sign(ssa, &[], ins.b);
        if na == nb {
            return None;
        }
        // `a + b` = `pos_arg - neg_inner` where `pos_arg` has `neg == false` and `neg_arg = -neg_inner`.
        let (pos_arg, neg_arg) = if !na { (ins.a, ins.b) } else { (ins.b, ins.a) };
        let (neg_inner, _) = Self::peel_sign(ssa, &[], neg_arg);
        let mut terms = [(OffsetAtom::Const(0.0), false); 4];
        let mut n = 0u8;
        let mut hull_zero = false;
        if Self::diff_into(ssa, &[], pos_arg, neg_inner, 3, &mut terms, &mut n, &mut hull_zero) { Some(Opposite { ins: i as u32, is_max, hull_zero, n, terms }) } else { None }
    }
}
