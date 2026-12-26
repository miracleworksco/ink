//! Whole steps a shape repeats: a belt whose teeth are drawn from how far it has run less the whole pitches in that is
//! the same belt a pitch on, though the number it is drawn from has dropped by one.
use super::{BinOp, Graph, Node, NodeId, UnOp};
use crate::eval::exact_float;
use num_rational::BigRational as Q;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Stands for pi in a `Step`'s factors.
const PI: NodeId = NodeId::MAX;

/// How much a value moves when a whole number it reads is one more: `q` times each node to its power. As real numbers.
#[derive(Clone, PartialEq)]
struct Step {
    q: Q,
    by: BTreeMap<NodeId, i32>,
}

fn whole(n: i64) -> Q {
    Q::from_integer(n.into())
}

impl Step {
    fn of(q: Q) -> Self {
        Self { q, by: BTreeMap::new() }
    }

    fn none(&self) -> bool {
        self.q == whole(0)
    }

    fn times(&self, o: &Step, power: i32) -> Option<Step> {
        let q = if power > 0 { &self.q * &o.q } else { (!o.none()).then(|| &self.q / &o.q)? };
        let mut by = self.by.clone();
        for (&n, p) in &o.by {
            *by.entry(n).or_insert(0) += power * p;
        }
        by.retain(|_, p| *p != 0);
        Some(Step { q, by })
    }

    fn plus(&self, o: &Step, sign: i64) -> Option<Step> {
        match (self.none(), o.none()) {
            (_, true) => Some(self.clone()),
            (true, _) => Some(Step { q: &o.q * whole(sign), by: o.by.clone() }),
            _ if self.by == o.by => Some(Step { q: &self.q + &o.q * whole(sign), by: self.by.clone() }),
            _ => None,
        }
        .map(|s| if s.none() { Step::of(whole(0)) } else { s })
    }
}

impl Graph {
    /// `n` as a product: a factor it is no product of is itself.
    fn factors(&self, n: NodeId) -> Option<Step> {
        if let Some(c) = self.float(n) {
            return exact_float(c).map(Step::of);
        }
        match self.nodes[n as usize] {
            Node::Un(UnOp::Neg, a) => Some(Step { q: -self.factors(a)?.q, ..self.factors(a)? }),
            Node::Tag(_, a) | Node::Real(a) => self.factors(a),
            Node::Bin(BinOp::Mul, a, b) => self.factors(a)?.times(&self.factors(b)?, 1),
            Node::Bin(BinOp::Div, a, b) => self.factors(a)?.times(&self.factors(b)?, -1),
            _ => Some(Step { q: whole(1), by: BTreeMap::from([(n, 1)]) }),
        }
    }

    /// Whether `root` is the same real number, at every point and moment, wherever the whole number `k` is one more or
    /// less. False includes unproved cases.
    pub fn same_a_step_on(&self, root: NodeId, k: NodeId) -> bool {
        self.same_after(root, k, Step::of(whole(1)))
    }

    /// A constant pitch in a fold is only a candidate. The whole field must repeat
    /// when the coordinate advances by that pitch, including outside the fold.
    pub fn repeat_pitch(&self, root: NodeId, coordinate: NodeId) -> Option<f64> {
        crate::symmetry::folds(self, root).into_iter().find_map(|(_, _, pitch)| {
            let p = match pitch {
                Some(id) => self.as_const(id)?,
                None => 1.0,
            };
            let step = Step::of(exact_float(p)?);
            (p > 0.0 && self.same_after(root, coordinate, step)).then_some(p)
        })
    }

    fn same_after(&self, root: NodeId, k: NodeId, by: Step) -> bool {
        let still = || Some(Step::of(whole(0)));
        let mut steps: HashMap<NodeId, Option<Step>> = HashMap::new();
        // Half a turn negates both coordinates of a rotated section. Keep this distinct from an
        // unknown change until an even operation removes the sign, whatever the section's axes.
        let mut negated = HashSet::new();
        for n in self.reachable(&[root]) {
            let (args, count) = self.nodes[n as usize].children();
            let of = |a: NodeId| steps.get(&a).cloned().flatten();
            let step = if n == k {
                Some(by.clone())
            } else {
                let all_still = args[..count].iter().all(|&a| of(a).is_some_and(|s| s.none()));
                match self.nodes[n as usize] {
                    // Its value is 0; what its coordinates are, a corner asks of it (below).
                    Node::Frame(_) => still(),
                    Node::CornerReach(c, _, _, at) => {
                        let (a, b) = self.corners[c as usize];
                        let frame = self.nodes[at as usize].children();
                        let reads = frame.0[..frame.1].iter().copied().chain([a, b]);
                        (all_still && reads.into_iter().all(|a| of(a).is_some_and(|s| s.none()))).then(still).flatten()
                    }
                    Node::Tag(_, a) | Node::Real(a) | Node::Lipschitz(a, ..) | Node::Read(_, _, a, _) | Node::Deriv(a, ..) => of(a),
                    _ if all_still => still(),
                    Node::Un(UnOp::Abs | UnOp::Square, a) if negated.contains(&a) => still(),
                    Node::Un(op, a) => of(a).and_then(|s| match op {
                        UnOp::Neg => Some(Step { q: -s.q, by: s.by }),
                        UnOp::Floor => (s.by.is_empty() && s.q.is_integer()).then_some(s),
                        UnOp::Rad => s.times(&Step { q: whole(1) / whole(180), by: BTreeMap::from([(PI, 1)]) }, 1),
                        UnOp::Deg => s.times(&Step { q: whole(1) / whole(180), by: BTreeMap::from([(PI, 1)]) }, -1),
                        UnOp::Sin | UnOp::Cos if s.by == BTreeMap::from([(PI, 1)]) && s.q.is_integer() => {
                            if (s.q / whole(2)).is_integer() {
                                still()
                            } else {
                                negated.insert(n);
                                None
                            }
                        }
                        _ => None,
                    }),
                    Node::Bin(op, a, b) => of(a).zip(of(b)).and_then(|(x, y)| match op {
                        BinOp::Add => x.plus(&y, 1),
                        BinOp::Sub => x.plus(&y, -1),
                        BinOp::Mul if y.none() => x.times(&self.factors(b)?, 1),
                        BinOp::Mul if x.none() => y.times(&self.factors(a)?, 1),
                        BinOp::Div if y.none() => x.times(&self.factors(b)?, -1),
                        BinOp::Min | BinOp::Max => (x == y).then_some(x),
                        _ => None,
                    }),
                    Node::Select(c, a, b) => of(a).zip(of(b)).filter(|(x, y)| x == y && of(c).is_some_and(|s| s.none())).map(|(x, _)| x),
                    _ => None,
                }
            };
            if n != k && step.is_none() {
                let flips = |a| negated.contains(&a);
                let fixed = |a| of(a).is_some_and(|s| s.none());
                if match self.nodes[n as usize] {
                    Node::Tag(_, a) | Node::Real(a) | Node::Un(UnOp::Neg, a) => flips(a),
                    Node::Bin(BinOp::Add | BinOp::Sub, a, b) => flips(a) && flips(b),
                    Node::Bin(BinOp::Mul, a, b) => flips(a) && fixed(b) || fixed(a) && flips(b),
                    _ => false,
                } {
                    negated.insert(n);
                }
            }
            steps.insert(n, step);
        }
        steps.get(&root).cloned().flatten().is_some_and(|s| s.none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::Var;

    #[test]
    fn a_wrap_a_shape_repeats_is_the_same_a_step_on_and_no_other_is() {
        let mut g = Graph::new();
        let (x, t, p) = (g.var(Var::X), g.var(Var::T), g.var(Var::Param(0)));
        let wrapped = |g: &mut Graph, a: NodeId, m: NodeId| {
            let q = g.bin(BinOp::Div, a, m);
            let k = g.un(UnOp::Floor, q);
            let turns = g.bin(BinOp::Mul, m, k);
            (g.sub(a, turns), k)
        };
        let two = g.constant(2.032);
        for (outer, inner, same) in [(p, p, true), (two, two, true), (two, p, false)] {
            let (run, k) = wrapped(&mut g, t, inner);
            let along = g.sub(x, run);
            let (tooth, _) = wrapped(&mut g, along, outer);
            assert_eq!(g.same_a_step_on(tooth, k), same);
            assert!(!g.same_a_step_on(along, k));
        }
        let (tooth, _) = wrapped(&mut g, x, two);
        assert_eq!(g.repeat_pitch(tooth, x), Some(2.032));
        let taper = g.add(x, tooth);
        assert_eq!(g.repeat_pitch(taper, x), None);
        let full = g.constant(360.0);
        let half = g.constant(180.0);
        for (turn, same) in [(full, true), (half, false)] {
            let (a, k) = wrapped(&mut g, t, turn);
            let r = g.un(UnOp::Rad, a);
            let s = g.un(UnOp::Sin, r);
            assert_eq!(g.same_a_step_on(s, k), same);
            let c = g.un(UnOp::Cos, r);
            let cross = g.bin(BinOp::Mul, c, x);
            let tilted = g.add(s, cross);
            let even = g.un(UnOp::Abs, tilted);
            assert!(g.same_a_step_on(even, k));
            let shifted = g.add(tilted, two);
            let off_centre = g.un(UnOp::Abs, shifted);
            assert_eq!(g.same_a_step_on(off_centre, k), same);
        }
    }
}
