//! Intersect a folded helical profile with a periodic one in (radius, phase).
//! The phase is the actual remainder computed by the first field. Only the
//! sine and cosine of the second phase are needed, so integer turns drop out.

use ink_core::eval::{Ctx, eval_interval_every};
use ink_core::graph::{BinOp as B, UnOp as U, Var};
use ink_core::interval::{self, I, add_o, div_o, mul_o, sub_o, un};
use ink_core::tape::{Ins, Op, Tape};
use std::f64::consts::{PI, TAU};

// Never apply real-number identities across a fixed (rounded f64) operation.
// Its value can still enter the enclosure as a coefficient.
fn real(t: &Tape, j: u32) -> Option<Ins> {
    (!t.fixed[j as usize]).then(|| t.ssa[j as usize])
}

/// sin(h)cos(a) - cos(h)sin(a), cos(h)cos(a) + sin(h)sin(a).
fn difference(t: &Tape, i: Ins) -> Option<(u32, u32)> {
    let trig = |j: u32, op| {
        let t = real(t, j)?;
        matches!(t.op, Op::Un(u) if u == op).then_some(t.a)
    };
    let product = |j: u32, u, v| {
        let m = real(t, j)?;
        if !matches!(m.op, Op::Bin(B::Mul)) {
            return None;
        }
        [(m.a, m.b), (m.b, m.a)].into_iter().find_map(|(x, y)| Some((trig(x, u)?, trig(y, v)?)))
    };
    let abs = real(t, i.a)?;
    let cos = real(t, i.b)?;
    if !matches!(abs.op, Op::Un(U::Abs)) || !matches!(cos.op, Op::Bin(B::Add)) {
        return None;
    }
    let sin = real(t, abs.a)?;
    if !matches!(sin.op, Op::Bin(B::Sub)) {
        return None;
    }
    let (h, a) = product(sin.a, U::Sin, U::Cos)?;
    let pair = |j, u| product(j, u, u).is_some_and(|p| p == (h, a) || p == (a, h));
    (product(sin.b, U::Cos, U::Sin)? == (h, a) && (pair(cos.a, U::Cos) && pair(cos.b, U::Sin) || pair(cos.b, U::Cos) && pair(cos.a, U::Sin))).then_some((h, a))
}

/// The matrix on (x,y) must be a proper rotation. Peel only exact signs,
/// zero addends and unit factors (e.g. from composing the two placements).
fn turn(t: &Tape, over: &[I], base: Ins, other: Ins) -> Option<(u32, f64, I)> {
    let coefficient = |mut j: u32, op| {
        let mut sign = 1.;
        loop {
            let i = real(t, j)?;
            let (a, b) = (over[i.a as usize], over[i.b as usize]);
            match i.op {
                Op::Un(u) if u == op => return Some((i.a, sign)),
                Op::Un(U::Neg) => {
                    sign = -sign;
                    j = i.a
                }
                Op::Bin(B::Add) if a == I::point(0.) => j = i.b,
                Op::Bin(B::Add) if b == I::point(0.) => j = i.a,
                Op::Bin(B::Mul) if a.lo == a.hi && a.lo.abs() == 1. => {
                    sign *= a.lo;
                    j = i.b
                }
                Op::Bin(B::Mul) if b.lo == b.hi && b.lo.abs() == 1. => {
                    sign *= b.lo;
                    j = i.a
                }
                _ => return None,
            }
        }
    };
    let row = |j: u32, along, across| {
        let sum = real(t, j)?;
        if !matches!(sum.op, Op::Bin(B::Add)) {
            return None;
        }
        let factor = |m: u32, x| {
            let p = real(t, m)?;
            if !matches!(p.op, Op::Bin(B::Mul)) {
                return None;
            }
            if p.a == x {
                Some(p.b)
            } else if p.b == x {
                Some(p.a)
            } else {
                None
            }
        };
        [(sum.a, sum.b), (sum.b, sum.a)].into_iter().find_map(|(a, b)| {
            let (d, c) = coefficient(factor(a, along)?, U::Cos)?;
            let (e, s) = coefficient(factor(b, across)?, U::Sin)?;
            (d == e).then_some((d, c, s))
        })
    };
    let (x, y) = (base.b, base.a);
    let (d, c, s) = row(other.b, x, y)?;
    (row(other.a, y, x)? == (d, c, -s)).then_some((d, -s * c, if c < 0. { I::new(PI, PI.next_up()) } else { I::point(0.) }))
}

fn radius(t: &Tape, i: Ins, angle: Ins) -> Option<usize> {
    if !matches!(i.op, Op::Un(U::Sqrt)) || t.fixed[i.out as usize] {
        return None;
    }
    let sum = real(t, i.a)?;
    let (a, b) = (real(t, sum.a)?, real(t, sum.b)?);
    (matches!(sum.op, Op::Bin(B::Add))
        && matches!(a.op, Op::Un(U::Square))
        && matches!(b.op, Op::Un(U::Square))
        && ((a.a, b.a) == (angle.a, angle.b) || (a.a, b.a) == (angle.b, angle.a)))
        .then_some(i.out as usize)
}

/// The folded phase p - pitch * floor(p/pitch + shift).
fn fold(t: &Tape, over: &[I], i: Ins) -> Option<(I, I)> {
    if !matches!(i.op, Op::Bin(B::Sub)) || t.fixed[i.out as usize] {
        return None;
    }
    let m = real(t, i.b)?;
    if !matches!(m.op, Op::Bin(B::Mul)) {
        return None;
    }
    [(m.a, m.b), (m.b, m.a)].into_iter().find_map(|(p, j)| {
        let f = real(t, j)?;
        let add = real(t, f.a)?;
        let pitch = over[p as usize];
        if pitch.lo <= 0. || !matches!(f.op, Op::Un(U::Floor)) || !matches!(add.op, Op::Bin(B::Add)) {
            return None;
        }
        [(add.a, add.b), (add.b, add.a)].into_iter().find_map(|(k, s)| {
            let div = real(t, k)?;
            (matches!(div.op, Op::Bin(B::Div)) && div.a == i.a && div.b == p).then(|| (pitch, mul_o(pitch, sub_o(I::new(0., 1.), over[s as usize]))))
        })
    })
}

const ZERO: I = I { lo: 0., hi: 0. };
const ONE: I = I { lo: 1., hi: 1. };
const TURN: I = I { lo: TAU, hi: TAU.next_up() };

/// Affine enclosure in z, one drive, the base azimuth, the integer winding
/// across atan2's cut, and a constant. Unsupported inputs keep their full range.
#[derive(Clone, Copy)]
struct Form([I; 5]);

impl Form {
    fn sub(self, b: Self) -> Self {
        Self(std::array::from_fn(|k| sub_o(self.0[k], b.0[k])))
    }
    fn scale(self, w: I) -> Self {
        Self(self.0.map(|x| mul_o(x, w)))
    }
    fn constant(x: I) -> Self {
        Self([ZERO, ZERO, ZERO, ZERO, x])
    }
}

fn phase(t: &Tape, over: &[I], base: Ins, other: Ins, args: (u32, u32), fold: Ins, pitch: I) -> Option<(I, I)> {
    let (angle, sign, offset) = turn(t, over, base, other)?;
    let d = add_o(mul_o(I::point(sign), over[angle as usize]), offset);
    // other = base + d + 2 pi n, off the axis. Bound every possible n,
    // including both sides of every cut, before dropping its whole turns.
    let winding = div_o(sub_o(sub_o(over[other.out as usize], over[base.out as usize]), d), TURN);
    let mut drive = None;
    let mut z = ZERO;
    let mut forms: Vec<Form> = Vec::with_capacity(t.len());
    for (j, i) in t.ssa.iter().enumerate() {
        let (a, b) = (i.a as usize, i.b as usize);
        let c = Form::constant(over[j]);
        let form = match i.op {
            Op::Var(Var::Z) => {
                z = over[j];
                Form([ONE, ZERO, ZERO, ZERO, ZERO])
            }
            Op::Var(Var::T | Var::Param(_)) if over[j].lo != over[j].hi && *drive.get_or_insert(j) == j => Form([ZERO, ONE, ZERO, ZERO, ZERO]),
            _ if t.fixed[j] => c,
            _ if i.out == base.out => Form([ZERO, ZERO, ONE, ZERO, ZERO]),
            _ if i.out == other.out => Form([ZERO, ZERO, ONE, TURN, offset]).sub(forms[angle as usize].scale(I::point(-sign))),
            Op::Real | Op::Tag(_) => forms[a],
            Op::Un(U::Neg) => forms[a].scale(-ONE),
            Op::Un(U::Rad) => forms[a].scale(interval::RAD),
            Op::Un(U::Deg) => forms[a].scale(interval::DEG),
            Op::Bin(B::Sub) => forms[a].sub(forms[b]),
            Op::Bin(B::Add) => forms[a].sub(forms[b].scale(-ONE)),
            Op::Bin(B::Mul) if over[a].lo == over[a].hi => forms[b].scale(over[a]),
            Op::Bin(B::Mul) if over[b].lo == over[b].hi => forms[a].scale(over[b]),
            Op::Bin(B::Div) if !over[b].contains(0.) => forms[a].scale(div_o(ONE, over[b])),
            _ => c,
        };
        forms.push(form);
    }
    // For q = p - pitch*j, k*q = k*p modulo 2 pi. Keep every
    // discrepancy between the actual coefficients, even for a near match.
    let k = div_o(TURN, pitch);
    let delta = forms[args.0 as usize].sub(forms[args.1 as usize]).sub(forms[fold.a as usize].scale(k));
    let mut residual = ZERO;
    for (j, (mut c, v)) in delta.0.into_iter().zip([z, drive.map_or(ZERO, |i| over[i]), over[base.out as usize], winding, ONE]).enumerate() {
        if !c.is_finite() || !v.is_finite() {
            return None;
        }
        if j >= 3 {
            c = sub_o(c, mul_o(TURN, I::point((c.mid() / TAU).round())))
        }
        residual = add_o(residual, mul_o(c, v));
    }
    (residual.is_finite() && residual.hi - residual.lo < TAU).then_some((k, residual))
}

pub(super) fn holds(t: &Tape, ctx: &Ctx, b: [I; 3], limit: crate::stop::Limit, budget: usize, tested: &mut usize) -> Option<()> {
    let ssa = &t.ssa;
    if !ssa.iter().any(|i| matches!(i.op, Op::Un(U::Floor))) {
        return None;
    }
    let mut angles = ssa.iter().copied().filter(|i| matches!(i.op, Op::Bin(B::Atan2)) && !t.fixed[i.out as usize]);
    let angles = [angles.next()?, angles.next()?, angles.next()?];
    let (tri, args) = angles.into_iter().find_map(|i| Some((i, difference(t, i)?)))?;
    let mut raw = angles.into_iter().filter(|i| i.out != tri.out);
    let (a, beta) = (raw.next()?, raw.next()?);
    let over = eval_interval_every(t, ctx, b);
    if !over.iter().all(|x| x.is_finite()) {
        return None;
    }
    let (q, (pitch, range)) = ssa.iter().copied().find_map(|i| Some((i, fold(t, &over, i)?)))?;
    let (k, residual) = phase(t, &over, a, beta, args, q, pitch).or_else(|| phase(t, &over, beta, a, args, q, pitch))?;
    let norm = |angle| ssa.iter().find_map(|&i| radius(t, i, angle));
    let radii = [norm(a)?, norm(beta)?];
    let r = over[radii[0]];
    if !range.is_finite() || !k.is_finite() {
        return None;
    }
    let mut vals = over.clone();
    let mut todo = vec![[r, range]];
    while let Some(mut cell) = todo.pop() {
        if *tested >= budget || limit.reached() {
            return None;
        }
        *tested += 1;
        let [r, w] = cell;
        // Keep the whole Boolean expression: clips and unrelated features
        // are bounded over the original box, never repeated with the thread.
        for (j, i) in ssa.iter().enumerate() {
            let (a, b) = (i.a as usize, i.b as usize);
            vals[j] = match i.op {
                _ if t.fixed[j] => over[j],
                _ if radii.contains(&j) => r,
                _ if i.out == q.out => w,
                _ if i.out == tri.out && r.lo > 0. => {
                    let u = add_o(mul_o(k, w), residual);
                    interval::bin(B::Atan2, un(U::Abs, un(U::Sin, u)), un(U::Cos, u)).0
                }
                Op::Un(u) => un(u, vals[a]),
                Op::Bin(op) => interval::bin(op, vals[a], vals[b]).0,
                Op::Tag(_) | Op::Real | Op::Lipschitz => vals[a],
                _ => over[j],
            };
        }
        if vals[t.len() - 1].none_inside() {
            continue;
        }
        let axis = usize::from(w.hi - w.lo > r.hi - r.lo);
        let x = cell[axis];
        let mid = x.mid();
        if !(x.lo < mid && mid < x.hi) {
            return None;
        }
        cell[axis].hi = mid;
        todo.push(cell);
        cell[axis] = I::new(mid, x.hi);
        todo.push(cell);
    }
    (!limit.reached()).then_some(())
}
