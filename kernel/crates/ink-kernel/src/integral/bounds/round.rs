use super::{Terms, span};
use crate::integral::faces::{Region, Round};
use ink_core::graph::{BinOp, UnOp};
use ink_core::interval::{I, add_o, add_up, div_o, mul_o, mul_up, un};
use ink_core::tape::Op;

impl Terms<'_> {
    /// Where the length of the values a and e, negated if `flip`, is below `t`: a round face where both are linear,
    /// else the face of their emax `j`, which is that length where both are over 0.
    pub(super) fn corner(&self, j: usize, [a, e]: [usize; 2], flip: bool, t: I, closed: bool, r: &mut Region) -> u32 {
        let (a, e) = (self.choices.map_or(a, |ch| self.t.picked(ch, a)), self.choices.map_or(e, |ch| self.t.picked(ch, e)));
        if !self.linear(a) || !self.linear(e) || !t.is_finite() {
            return self.leaf(j, flip, t, closed, r);
        }
        let slack = add_up(self.off(a), self.off(e));
        let k = add_o(un(UnOp::Neg, t), I::new(-slack, slack));
        r.form(Round { s: if flip { -1.0 } else { 1.0 }, rows: [self.row(a), self.row(e), [0.0; 4]], n: 2, q: [0.0; 3], k, nonneg_u: [false; 3] }, closed)
    }

    /// The value `j`, negated if `flip`, less `t`, as `s |L(x)| + q . (x - c) + k` with L and q linear over the box:
    /// a sum, by numbers, of linear terms and one root of a sum of squares of linear terms. What its slopes'
    /// rounding leaves each term off linear widens k.
    pub(super) fn round(&self, j: usize, flip: bool, t: I) -> Option<Round> {
        let (mut k, mut q, mut wide) = (un(UnOp::Neg, t), [I::point(0.0); 3], 0.0);
        let mut round: Option<(I, usize)> = None;
        let mut stack = [(0usize, I::point(0.0)); 16];
        let (mut top, mut steps) = (1, 0);
        stack[0] = (j, I::point(if flip { -1.0 } else { 1.0 }));
        while top > 0 {
            top -= 1;
            let (j, coef) = stack[top];
            let j = self.choices.map_or(j, |ch| self.t.picked(ch, j));
            steps += 1;
            if steps > 32 || top + 2 > stack.len() {
                return None;
            }
            if let Some(v) = self.point(j) {
                k = add_o(k, mul_o(coef, v));
                continue;
            }
            if self.linear(j) {
                k = add_o(k, mul_o(coef, self.at[j]));
                for axis in 0..3 {
                    q[axis] = add_o(q[axis], mul_o(coef, self.over[j].d[axis]));
                }
                continue;
            }
            let ins = self.t.ssa[j];
            let (a, b) = (ins.a as usize, ins.b as usize);
            let mut push = |j: usize, coef: I| {
                stack[top] = (j, coef);
                top += 1;
            };
            match ins.op {
                Op::Tag(_) | Op::Lipschitz | Op::Real => push(a, coef),
                Op::Un(UnOp::Neg) => push(a, un(UnOp::Neg, coef)),
                Op::Bin(op @ (BinOp::Add | BinOp::Sub)) => {
                    push(a, coef);
                    push(b, if op == BinOp::Sub { un(UnOp::Neg, coef) } else { coef });
                }
                Op::Bin(BinOp::Mul) if a != b && self.number(b).is_some() => push(a, mul_o(coef, self.number(b)?)),
                Op::Bin(BinOp::Mul) if a != b && self.number(a).is_some() => push(b, mul_o(coef, self.number(a)?)),
                Op::Bin(BinOp::Div) if self.number(b).is_some() => push(a, div_o(coef, self.number(b)?)),
                Op::Un(UnOp::Sqrt) if round.is_none() => round = Some((coef, a)),
                _ => return None,
            }
        }
        let (coef, sum) = round?;
        let s = coef.mid();
        // Collect the squared operands under the root.
        let (mut sq_ops, mut sq_n) = ([0usize; 3], 0usize);
        let mut squares = [sum, 0, 0];
        let mut left = 1;
        while left > 0 {
            left -= 1;
            let j = self.choices.map_or(squares[left], |ch| self.t.through(ch, squares[left]));
            let ins = self.t.ssa[j];
            match ins.op {
                Op::Tag(_) => {
                    squares[left] = ins.a as usize;
                    left += 1;
                }
                Op::Bin(BinOp::Add) if left + 2 <= squares.len() => {
                    (squares[left], squares[left + 1]) = (ins.a as usize, ins.b as usize);
                    left += 2;
                }
                Op::Un(UnOp::Square) | Op::Bin(BinOp::Mul) if sq_n < 3 && (matches!(ins.op, Op::Un(_)) || ins.a == ins.b) => {
                    sq_ops[sq_n] = self.choices.map_or(ins.a as usize, |ch| self.t.picked(ch, ins.a as usize));
                    sq_n += 1;
                }
                _ => return None,
            }
        }
        // Try exact / lower-only linear rows first.
        let (mut rows, mut n, mut nonneg_u) = ([[0.0; 4]; 3], 0, [false; 3]);
        let mut all_linear = true;
        for &u in &sq_ops[..sq_n] {
            let picked = if self.linear(u) {
                Some((u, false))
            } else if s > 0.0 && coef.lo > 0.0 {
                let u_ins = self.t.ssa[u];
                if matches!(u_ins.op, Op::Bin(BinOp::Max | BinOp::Emax)) {
                    let ca = self.choices.map_or(u_ins.a as usize, |ch| self.t.picked(ch, u_ins.a as usize));
                    let cb = self.choices.map_or(u_ins.b as usize, |ch| self.t.picked(ch, u_ins.b as usize));
                    if self.linear(ca) && self.point(ca).is_none() {
                        Some((ca, true))
                    } else if self.linear(cb) && self.point(cb).is_none() {
                        Some((cb, true))
                    } else if self.linear(ca) {
                        Some((ca, true))
                    } else if self.linear(cb) {
                        Some((cb, true))
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            let Some((lin, is_lower)) = picked else {
                all_linear = false;
                break;
            };
            rows[n] = self.row(lin);
            wide = add_up(wide, self.off(lin));
            nonneg_u[n] = is_lower;
            n += 1;
        }
        if !all_linear {
            // Convex 2D norm with a shared finite nonlinear subexpression `Y` (e.g. `fillet-intersect`
            // on a curved corner: `X_0 = max(u, c*v) >= u`, `X_1 = max((v - c*u)/s, 0) >= (v - c*u)/s`):
            // choose a verified unit vector `(al, be)` cancelling `Y` to yield a pure linear lower bound.
            if sq_n == 2 && coef.lo > 0.0 && coef.lo.is_finite() {
                return self.elim_round([sq_ops[0], sq_ops[1]], coef.lo, q, k);
            }
            return None;
        }
        let lower_only = nonneg_u[..n].iter().any(|&b| b);
        let s = if lower_only { coef.lo } else { coef.mid() };
        // For an exact round, the length is at most its rows' sizes' sum, so `(coef.hi - coef.lo) * most`
        // bounds `(coef - s) |X|`. For a lower-only round (`s = coef.lo > 0`), `coef |X| >= s |X| >= s (u . L)`
        // holds unconditionally without bounding `|X|` from above. Every product/sum rounds strictly up
        // so tiny/subnormal errors never underflow to zero before scaling by `s`.
        let mut slack = mul_up(s.abs(), wide);
        if !lower_only {
            let mut most = wide;
            for r in &rows[..n] {
                most = add_up(most, r[0].abs());
                for a in 0..3 {
                    most = add_up(most, mul_up(r[1 + a].abs(), self.reach[a]));
                }
            }
            slack = add_up(slack, mul_up(span(coef), most));
        }
        for axis in 0..3 {
            slack = add_up(slack, mul_up(span(q[axis]), self.reach[axis]));
        }
        let q = q.map(|d| d.mid());
        let k = add_o(k, I::new(-slack, slack));
        (n >= 2 && s != 0.0 && s.is_finite() && k.is_finite() && q.iter().all(|x| x.is_finite()) && rows[..n].iter().flatten().all(|x| x.is_finite())).then_some(Round {
            s,
            rows,
            n,
            q,
            k,
            nonneg_u,
        })
    }

    /// Decompose `u` (unwrapping one outer `Max`/`Emax` as a lower bound if needed) as
    /// `a_y * Y + c_lin + d_lin . (x - c)` with at most one shared finite nonlinear node `Y`.
    fn split_nonlinear(&self, u: usize) -> Option<(usize, I, I, [I; 3], bool)> {
        let u = self.choices.map_or(u, |ch| self.t.picked(ch, u));
        let (root, is_max) = match self.t.ssa[u].op {
            Op::Bin(BinOp::Max | BinOp::Emax) => {
                let ca = self.choices.map_or(self.t.ssa[u].a as usize, |ch| self.t.picked(ch, self.t.ssa[u].a as usize));
                let cb = self.choices.map_or(self.t.ssa[u].b as usize, |ch| self.t.picked(ch, self.t.ssa[u].b as usize));
                // Pick the nonlinear branch if one is linear/constant (e.g. `max(u, c*v)` or `max(w, 0)`).
                if !self.linear(ca) {
                    (ca, true)
                } else if !self.linear(cb) {
                    (cb, true)
                } else {
                    return None;
                }
            }
            _ => (u, false),
        };
        let mut stack = [(root, I::point(1.0)); 16];
        let (mut top, mut steps) = (1usize, 0usize);
        let mut y_node: Option<usize> = None;
        let mut y_coef = I::point(0.0);
        let mut c_lin = I::point(0.0);
        let mut d_lin = [I::point(0.0); 3];
        while top > 0 {
            top -= 1;
            let (j, coef) = stack[top];
            let j = self.choices.map_or(j, |ch| self.t.picked(ch, j));
            steps += 1;
            if steps > 32 || top + 2 > stack.len() {
                return None;
            }
            if let Some(v) = self.point(j) {
                c_lin = add_o(c_lin, mul_o(coef, v));
                continue;
            }
            if self.linear(j) {
                c_lin = add_o(c_lin, mul_o(coef, self.at[j]));
                for axis in 0..3 {
                    d_lin[axis] = add_o(d_lin[axis], mul_o(coef, self.over[j].d[axis]));
                }
                continue;
            }
            let ins = self.t.ssa[j];
            let (a, b) = (ins.a as usize, ins.b as usize);
            match ins.op {
                Op::Tag(_) | Op::Lipschitz => {
                    stack[top] = (a, coef);
                    top += 1;
                }
                Op::Un(UnOp::Neg) => {
                    stack[top] = (a, un(UnOp::Neg, coef));
                    top += 1;
                }
                Op::Bin(op @ (BinOp::Add | BinOp::Sub)) => {
                    stack[top] = (a, coef);
                    stack[top + 1] = (b, if op == BinOp::Sub { un(UnOp::Neg, coef) } else { coef });
                    top += 2;
                }
                Op::Bin(BinOp::Mul) if a != b && self.number(b).is_some() => {
                    stack[top] = (a, mul_o(coef, self.number(b)?));
                    top += 1;
                }
                Op::Bin(BinOp::Mul) if a != b && self.number(a).is_some() => {
                    stack[top] = (b, mul_o(coef, self.number(a)?));
                    top += 1;
                }
                Op::Bin(BinOp::Div) if self.number(b).is_some() => {
                    stack[top] = (a, div_o(coef, self.number(b)?));
                    top += 1;
                }
                _ => {
                    if !self.over[j].v.is_finite() {
                        return None;
                    }
                    match y_node {
                        None => {
                            y_node = Some(j);
                            y_coef = coef;
                        }
                        Some(prev) if prev == j => {
                            y_coef = add_o(y_coef, coef);
                        }
                        _ => return None,
                    }
                }
            }
        }
        let y = y_node?;
        (y_coef.is_finite() && c_lin.is_finite() && d_lin.iter().all(|x| x.is_finite())).then_some((y, y_coef, c_lin, d_lin, is_max))
    }

    /// Eliminate a shared finite nonlinear subexpression `Y` between two operands of a convex 2D
    /// norm `s * sqrt(X_0^2 + X_1^2) + q . (x - c) + k` (`s > 0`), producing a lower-only linear
    /// plane (`Round` with `n = 0`, `nonneg_u[0] = true`).
    fn elim_round(&self, ops: [usize; 2], s: f64, q: [I; 3], k: I) -> Option<Round> {
        let (y0, a0, c0, d0, max0) = self.split_nonlinear(ops[0])?;
        let (y1, a1, c1, d1, max1) = self.split_nonlinear(ops[1])?;
        if y0 != y1 {
            return None;
        }
        let (mut al, mut be) = (-a1.mid(), a0.mid());
        if (max0 && al < 0.0) || (max1 && be < 0.0) {
            (al, be) = (-al, -be);
        }
        if (max0 && al < 0.0) || (max1 && be < 0.0) {
            return None;
        }
        let norm = al.hypot(be);
        if !(norm > 0.0 && norm.is_finite()) {
            return None;
        }
        (al, be) = (al / norm, be / norm);
        let norm2_hi = |u: f64, v: f64| add_o(un(UnOp::Square, I::point(u)), un(UnOp::Square, I::point(v))).hi;
        if !(norm2_hi(al, be) <= 1.0) {
            let sc = norm2_hi(al, be).sqrt();
            if !(sc > 0.0 && sc.is_finite()) {
                return None;
            }
            let shrink = 1.0 - 8.0 * f64::EPSILON;
            (al, be) = ((al / sc) * shrink, (be / sc) * shrink);
            if !(norm2_hi(al, be) <= 1.0) {
                return None;
            }
        }
        let (al_iv, be_iv, s_iv) = (I::point(al), I::point(be), I::point(s));
        let rem = add_o(mul_o(al_iv, a0), mul_o(be_iv, a1));
        let y_err = mul_o(rem, self.over[y0].v);
        let c_norm = add_o(add_o(mul_o(al_iv, c0), mul_o(be_iv, c1)), y_err);
        let k_tot = add_o(k, mul_o(s_iv, c_norm));
        let mut d_tot = [I::point(0.0); 3];
        let mut slack = 0.0;
        for axis in 0..3 {
            let d_norm = add_o(mul_o(al_iv, d0[axis]), mul_o(be_iv, d1[axis]));
            d_tot[axis] = add_o(q[axis], mul_o(s_iv, d_norm));
            slack = add_up(slack, mul_up(span(d_tot[axis]), self.reach[axis]));
        }
        let q_out = d_tot.map(|d| d.mid());
        let k_out = add_o(k_tot, I::new(-slack, slack));
        (k_out.is_finite() && q_out.iter().all(|x| x.is_finite())).then_some(Round { s: 1.0, rows: [[0.0; 4]; 3], n: 0, q: q_out, k: k_out, nonneg_u: [true, false, false] })
    }
}
