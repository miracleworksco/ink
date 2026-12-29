//! A formula of x, y and z, written of the distance from an axis, the angle about it and the place along it.

use crate::V3;
use crate::graph::{BinOp, Fingerprint, Graph, Node, NodeId, UnOp, Var};
use crate::interval::{self, I, add_o, hull, mag, mul_o, sub_o};
use std::collections::HashMap;

/// A circle whose middle is no farther than this from the axis, mm, and whose own axis is no more askew, reads as round about
/// it, and what it is off by, small, beside that.
const OFF: f64 = 0.1;
const ASKEW: f64 = 1e-5;

/// `a cos + b sin + c z + d` of the point, those cosine and sine times its distance from the axis.
type Line = [I; 4];

/// `f` at `r (X cos Y, X sin Y, Z) + t`, as a formula of X, Y and Z: the distance from an axis, the angle about it and the
/// place along it. Squares that add up to a circle about that axis are written as one of its distance, which reads no angle:
/// as sums of squares of x and y a range of angles blurs it, and a gap all round it takes as many arcs as that is thin.
pub fn polar(g: &mut Graph, f: NodeId, r: [V3; 3], t: V3) -> NodeId {
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (c, s) = (g.un(UnOp::Cos, y), g.un(UnOp::Sin, y));
    let on = [g.mul(x, c), g.mul(x, s), z];
    let at: [NodeId; 3] = std::array::from_fn(|i| {
        let start = g.constant(t[i]);
        (0..3).fold(start, |sum, k| {
            let by = g.constant(r[i][k]);
            let m = g.mul(by, on[k]);
            g.add(sum, m)
        })
    });
    let f = g.subst(f, &[(Var::X, at[0]), (Var::Y, at[1]), (Var::Z, at[2])]);
    let mut lines = Lines { on, seen: HashMap::new() };
    let mut round = HashMap::new();
    for n in g.reachable(&[f]) {
        if let Some(to) = lines.circle(g, n, x) {
            round.insert(n, to);
        }
    }
    if round.is_empty() { f } else { g.replace_equal(f, &round) }
}

struct Lines {
    on: [NodeId; 3],
    seen: HashMap<NodeId, Option<Line>>,
}

impl Lines {
    /// A number, and how far it may be off its float.
    fn number(g: &Graph, n: NodeId) -> Option<I> {
        let all = |c: &[NodeId]| c.iter().map(|&c| Self::number(g, c)).collect::<Option<Vec<I>>>();
        match g.nodes[n as usize] {
            Node::Const(c) => Some(I::point(c)),
            Node::Real(a) | Node::Tag(_, a) => Self::number(g, a),
            Node::Within(lo, hi, ..) => all(&[lo, hi]).map(|v| hull(v[0], v[1])),
            Node::Un(op, a) => all(&[a]).map(|v| interval::un(op, v[0])),
            Node::Bin(op, a, b) => all(&[a, b]).map(|v| interval::bin(op, v[0], v[1]).0),
            _ => None,
        }
        .filter(|v| v.is_finite())
    }

    fn line(&mut self, g: &Graph, n: NodeId) -> Option<Line> {
        if let Some(l) = self.seen.get(&n) {
            return *l;
        }
        let o = I::point(0.0);
        let l = if let Some(k) = self.on.iter().position(|&v| v == n) {
            Some(std::array::from_fn(|i| if i == k { I::point(1.0) } else { o }))
        } else if !g.depends_on_spatial(n) {
            Self::number(g, n).map(|c| [o, o, o, c])
        } else {
            match g.nodes[n as usize] {
                Node::Tag(_, a) => self.line(g, a),
                Node::Un(UnOp::Neg, a) => self.line(g, a).map(|a| a.map(|a| -a)),
                Node::Bin(op @ (BinOp::Add | BinOp::Sub), a, b) => {
                    let (a, b) = (self.line(g, a)?, self.line(g, b)?);
                    Some(std::array::from_fn(|i| if op == BinOp::Add { add_o(a[i], b[i]) } else { sub_o(a[i], b[i]) }))
                }
                Node::Bin(op @ (BinOp::Mul | BinOp::Div), a, b) => {
                    let (line, by) = match (Self::number(g, b), Self::number(g, a)) {
                        (Some(by), _) => (self.line(g, a)?, by),
                        (None, Some(by)) if op == BinOp::Mul => (self.line(g, b)?, by),
                        _ => return None,
                    };
                    Some(line.map(|a| interval::bin(op, a, by).0))
                }
                _ => None,
            }
        };
        self.seen.insert(n, l);
        l
    }

    /// A sum of squares of lines that is one of the distance from the axis but for little, as that.
    fn circle(&mut self, g: &mut Graph, n: NodeId, x: NodeId) -> Option<NodeId> {
        let mut lines = Vec::new();
        let mut todo = vec![n];
        while let Some(n) = todo.pop() {
            match g.nodes[n as usize] {
                Node::Bin(BinOp::Add, a, b) if todo.len() + lines.len() < 4 => todo.extend([a, b]),
                Node::Un(UnOp::Square, a) => lines.push(self.line(g, a)?),
                _ => return None,
            }
        }
        if lines.len() < 2 {
            return None;
        }
        // The sum of what one coefficient of each line comes to with another.
        let sum = |i: usize, k: usize| lines.iter().fold(I::point(0.0), |s, l| add_o(s, mul_o(l[i], l[k])));
        let twice = |a: I| mul_o(I::point(2.0), a);
        let (a, b, cross) = (sum(0, 0), sum(1, 1), mag(sum(0, 1)));
        let all = add_o(hull(a, b), I::new(-cross, cross));
        let lean = [twice(sum(0, 2)), twice(sum(1, 2))];
        let off = [twice(sum(0, 3)), twice(sum(1, 3))];
        if !(all.lo > 0.0 && all.hi - all.lo <= ASKEW * all.lo && lean.iter().all(|l| mag(*l) <= ASKEW * all.lo) && off.iter().all(|o| mag(*o) <= 2.0 * OFF * all.lo)) {
            return None;
        }
        let mut made = 0;
        let mut number = |g: &mut Graph, v: I| {
            made += 1;
            // (Each a number of its own: what stands for the turn's share of it is another at every angle.)
            let id = Fingerprint::default().str("polar").word(n as u64).word(made).value() as u64;
            if v.lo == v.hi { g.constant(v.lo) } else { g.within(v.lo, v.hi, v.mid(), id) }
        };
        let [px, py, z] = self.on;
        let far = g.un(UnOp::Square, x);
        let high = g.un(UnOp::Square, z);
        let (px_z, py_z) = (g.mul(px, z), g.mul(py, z));
        let mut out = number(g, sum(3, 3));
        for (by, of) in [(all, far), (off[0], px), (off[1], py), (lean[0], px_z), (lean[1], py_z), (sum(2, 2), high), (twice(sum(2, 3)), z)] {
            if by.lo != 0.0 || by.hi != 0.0 {
                let by = number(g, by);
                let m = g.mul(by, of);
                out = g.add(out, m);
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval::{Ctx, eval_interval, eval_point};
    use crate::tape::Tape;

    /// A ring `off` from the axis, lying as `turn` has it, less a slab: as it stands, and as it is asked.
    fn ring(off: f64, turn: f64) -> (Graph, NodeId, NodeId, [V3; 3], V3) {
        let mut g = Graph::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let c = g.constant(off);
        let u = g.sub(x, c);
        let (u2, v2) = (g.un(UnOp::Square, u), g.un(UnOp::Square, y));
        let s = g.add(u2, v2);
        let far = g.un(UnOp::Sqrt, s);
        let (r, h) = (g.constant(5.0), g.constant(4.0));
        let hole = g.sub(r, far);
        let slab = g.sub(x, h);
        let end = g.sub(z, h);
        let f = g.max(hole, slab);
        let f = g.max(f, end);
        let (cos, sin) = (turn.cos(), turn.sin());
        let r = [[cos, -sin, 0.0], [sin, cos, 0.0], [0.0, 0.0, 1.0]];
        let t = [0.0, 0.0, 1.5];
        let p = polar(&mut g, f, r, t);
        (g, f, p, r, t)
    }

    #[test]
    fn a_formula_about_an_axis_is_the_one_it_was() {
        for (off, turn) in [(0.0, 0.0), (0.003, 0.7), (-0.05, 2.0), (3.0, 1.0)] {
            let (g, f, p, r, t) = ring(off, turn);
            let (f, p) = (Tape::new(&g, f), Tape::new(&g, p));
            let ctx = Ctx::new(0.0, vec![]);
            for n in 0..500 {
                let h = |k: u32| (n as f64 * [0.618, 0.414, 0.732][k as usize]).fract();
                let (far, a, z) = (12.0 * h(0), 6.2 * h(1), 8.0 * h(2) - 4.0);
                let x = [far * a.cos(), far * a.sin(), z];
                let own: V3 = std::array::from_fn(|i| t[i] + (0..3).map(|k| r[i][k] * x[k]).sum::<f64>());
                let (was, is) = (eval_point(&f, &ctx, own), eval_point(&p, &ctx, [far, a, z]));
                assert!((was - is).abs() < 1e-9, "{off} {turn} at {own:?}: {was} {is}");
                let b = [I::new(far - 1e-3, far + 1e-3), I::new(a - 0.1, a + 0.1), I::new(z - 1e-3, z + 1e-3)];
                assert!(eval_interval(&p, &ctx, b, None).contains(was), "{off} {turn} at {own:?}");
            }
        }
    }

    /// A bore 0.003 off the axis, seen whole at once, is where it is to little more.
    #[test]
    fn a_bore_reads_the_same_all_round() {
        let (g, _, p, ..) = ring(0.003, 0.7);
        let b = [I::new(4.99, 4.9901), I::new(2.0, 4.0), I::new(0.0, 0.0)];
        let v = eval_interval(&Tape::new(&g, p), &Ctx::new(0.0, vec![]), b, None);
        // (Written of x and y it would be blurred by millimetres.)
        assert!(v.lo > 0.004 && v.hi < 0.016, "{v:?}");
    }
}
