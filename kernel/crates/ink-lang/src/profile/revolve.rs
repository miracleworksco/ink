//! `revolve-z`: a profile turned about the z axis, after dropping the terms that only bound it at negative x, where no radius reaches.

use super::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Side {
    Below,
    Above,
}

impl Side {
    pub(super) fn flip(self) -> Side {
        if self == Side::Below { Side::Above } else { Side::Below }
    }
}

#[derive(Default)]
pub(super) struct OffAxis<'a> {
    allowances: &'a [(usize, f64)],
    pub(super) affine: HashMap<NodeId, Option<[I; 4]>>,
    pub(super) side: HashMap<NodeId, Option<Side>>,
    pub(super) done: HashMap<NodeId, NodeId>,
}

pub(super) fn positive(g: &ink_core::graph::Graph, n: NodeId) -> Option<f64> {
    g.as_const(n).filter(|&k| k > 0.0 && k.is_finite())
}

impl OffAxis<'_> {
    fn compute_analysis(&mut self, g: &ink_core::graph::Graph, root: NodeId) {
        use ink_core::graph::{BinOp as B, Node, UnOp as U};
        use ink_core::interval::{add_o, bin, mul_o, sub_o};
        let (o, l) = (I::point(0.0), I::point(1.0));
        let zero = |v: I| v.lo == 0.0 && v.hi == 0.0;
        let ids = g.reachable(&[root]);
        for &node in &ids {
            if !self.affine.contains_key(&node) {
                let a = match g.nodes[node as usize] {
                    Node::Const(v) => Some([I::point(v), o, o, o]),
                    Node::Var(Var::X) => Some([o, l, o, o]),
                    Node::Var(Var::Y) => Some([o, o, l, o]),
                    Node::Var(Var::Z) => Some([o, o, o, l]),
                    Node::Un(U::Neg, a) => self.affine.get(&a).copied().flatten().map(|v| v.map(|c| I::new(-c.hi, -c.lo))),
                    Node::Tag(_, a) | Node::Real(a) => self.affine.get(&a).copied().flatten(),
                    Node::Bin(op @ (B::Add | B::Sub), a, b) => self
                        .affine
                        .get(&a)
                        .copied()
                        .flatten()
                        .zip(self.affine.get(&b).copied().flatten())
                        .map(|(a, b)| [0, 1, 2, 3].map(|i| if op == B::Add { add_o(a[i], b[i]) } else { sub_o(a[i], b[i]) })),
                    Node::Bin(B::Mul, a, b) => match (g.as_const(a), g.as_const(b)) {
                        (Some(k), _) => self.affine.get(&b).copied().flatten().map(|v| v.map(|c| mul_o(I::point(k), c))),
                        (_, Some(k)) => self.affine.get(&a).copied().flatten().map(|v| v.map(|c| mul_o(I::point(k), c))),
                        _ => None,
                    },
                    Node::Bin(B::Div, a, b) => {
                        g.as_const(b).filter(|&k| k != 0.0).and_then(|k| self.affine.get(&a).copied().flatten().map(|v| v.map(|c| bin(B::Div, c, I::point(k)).0)))
                    }
                    _ => None,
                };
                self.affine.insert(node, a);
            }
            if !self.side.contains_key(&node) {
                let s = match self.affine.get(&node).copied().flatten() {
                    Some([c, kx, ky, kz]) if zero(ky) && zero(kz) => {
                        if kx.hi < 0.0 && c.hi <= 0.0 {
                            Some(Side::Below)
                        } else if kx.lo > 0.0 && c.lo >= 0.0 {
                            Some(Side::Above)
                        } else {
                            None
                        }
                    }
                    Some(_) => None,
                    None => match g.nodes[node as usize] {
                        Node::Un(U::Neg, a) => self.side.get(&a).copied().flatten().map(Side::flip),
                        Node::Tag(_, a) | Node::Lipschitz(a, ..) => self.side.get(&a).copied().flatten(),
                        // Emax has the sign of max. Only the distance past an exterior corner differs.
                        Node::Bin(op @ (B::Max | B::Emax | B::Min), a, b) => {
                            let (sa, sb) = (self.side.get(&a).copied().flatten(), self.side.get(&b).copied().flatten());
                            let (all, any) = if op == B::Min { (Side::Above, Side::Below) } else { (Side::Below, Side::Above) };
                            if sa == Some(any) || sb == Some(any) {
                                Some(any)
                            } else if sa == Some(all) && sb == Some(all) {
                                Some(all)
                            } else {
                                None
                            }
                        }
                        Node::Bin(B::Mul, a, b) => match (positive(g, a), positive(g, b)) {
                            (Some(_), _) => self.side.get(&b).copied().flatten(),
                            (_, Some(_)) => self.side.get(&a).copied().flatten(),
                            _ => None,
                        },
                        Node::Bin(B::Div, a, b) if positive(g, b).is_some() => self.side.get(&a).copied().flatten(),
                        Node::Select(_, a, b) => self.side.get(&a).copied().flatten().filter(|&s| self.side.get(&b).copied().flatten() == Some(s)),
                        _ => None,
                    },
                };
                self.side.insert(node, s);
            }
        }
    }

    pub(super) fn rewrite(&mut self, g: &mut ink_core::graph::Graph, root: NodeId) -> NodeId {
        use ink_core::graph::{BinOp as B, Node, UnOp as U};
        self.compute_analysis(g, root);
        let mut stack: Vec<(NodeId, bool)> = vec![(root, false)];
        while let Some((a, ready)) = stack.pop() {
            if self.done.contains_key(&a) {
                continue;
            }
            let node = g.nodes[a as usize];
            if !ready {
                match node {
                    Node::Bin(op @ (B::Max | B::Emax | B::Min), p, q) => {
                        let off = Some(if op == B::Min { Side::Above } else { Side::Below });
                        match (self.side.get(&p).copied().flatten() == off, self.side.get(&q).copied().flatten() == off) {
                            (true, true) => {
                                self.done.insert(a, a);
                            }
                            (true, false) => {
                                stack.push((a, true));
                                if !self.done.contains_key(&q) {
                                    stack.push((q, false));
                                }
                            }
                            (false, true) => {
                                stack.push((a, true));
                                if !self.done.contains_key(&p) {
                                    stack.push((p, false));
                                }
                            }
                            (false, false) => {
                                stack.push((a, true));
                                if !self.done.contains_key(&q) {
                                    stack.push((q, false));
                                }
                                if !self.done.contains_key(&p) {
                                    stack.push((p, false));
                                }
                            }
                        }
                    }
                    Node::Un(U::Neg, p) | Node::Tag(_, p) | Node::Lipschitz(p, _, _) => {
                        stack.push((a, true));
                        if !self.done.contains_key(&p) {
                            stack.push((p, false));
                        }
                    }
                    Node::Bin(B::Mul | B::Div, p, q) if positive(g, q).is_some() => {
                        stack.push((a, true));
                        if !self.done.contains_key(&p) {
                            stack.push((p, false));
                        }
                    }
                    Node::Bin(B::Mul, p, q) if positive(g, p).is_some() => {
                        stack.push((a, true));
                        if !self.done.contains_key(&q) {
                            stack.push((q, false));
                        }
                    }
                    Node::Select(c, p, q) => {
                        stack.push((a, true));
                        for child in [q, p, c] {
                            if !self.done.contains_key(&child) {
                                stack.push((child, false));
                            }
                        }
                    }
                    Node::Bin(B::Add, p, q) => {
                        let allowance = |n: NodeId| matches!(g.nodes[n as usize], Node::Var(Var::Param(k)) if self.allowances.binary_search_by_key(&(k as usize), |a| a.0).is_ok());
                        if let Some((_, f)) = [(p, q), (q, p)].into_iter().find(|&(u, _)| allowance(u)) {
                            stack.push((a, true));
                            if !self.done.contains_key(&f) {
                                stack.push((f, false));
                            }
                        } else {
                            self.done.insert(a, a);
                        }
                    }
                    _ => {
                        self.done.insert(a, a);
                    }
                }
                continue;
            }
            let n = match node {
                Node::Bin(op @ (B::Max | B::Emax | B::Min), p, q) => {
                    let off = Some(if op == B::Min { Side::Above } else { Side::Below });
                    match (self.side.get(&p).copied().flatten() == off, self.side.get(&q).copied().flatten() == off) {
                        (true, true) => a,
                        (true, false) => self.done[&q],
                        (false, true) => self.done[&p],
                        (false, false) => g.bin(op, self.done[&p], self.done[&q]),
                    }
                }
                Node::Un(U::Neg, p) => g.neg(self.done[&p]),
                Node::Tag(t, p) => {
                    let name = g.tag_names[t as usize].clone();
                    g.tag(&name, self.done[&p])
                }
                Node::Lipschitz(p, _, _) => {
                    let q = self.done[&p];
                    if q == p { a } else { q }
                }
                Node::Bin(op @ (B::Mul | B::Div), p, q) if positive(g, q).is_some() => g.bin(op, self.done[&p], q),
                Node::Bin(B::Mul, p, q) if positive(g, p).is_some() => g.mul(p, self.done[&q]),
                Node::Select(c, p, q) => g.select(self.done[&c], self.done[&p], self.done[&q]),
                // Only Doc::allowed's zero-centred uncertainty goes back on the turned
                // field. A written shift, even a parameter, can open a real bore.
                Node::Bin(B::Add, p, q) => {
                    let allowance = |n: NodeId| matches!(g.nodes[n as usize], Node::Var(Var::Param(k)) if self.allowances.binary_search_by_key(&(k as usize), |a| a.0).is_ok());
                    if let Some((u, f)) = [(p, q), (q, p)].into_iter().find(|&(u, _)| allowance(u)) { g.add(self.done[&f], u) } else { a }
                }
                _ => a,
            };
            self.done.insert(a, n);
        }
        self.done[&root]
    }
}

impl Doc {
    pub(crate) fn eval_revolve(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let [g] = args else {
            return Err(self.err_hint(
                e,
                "revolve-z takes one profile",
                Some("usage: (revolve-z g): the 2D profile g(x, y) turned about the z axis, x the radius and y the height".into()),
            ));
        };
        let g_orig = self.field(g, env)?;
        let g = OffAxis { allowances: &self.allowances, ..Default::default() }.rewrite(&mut self.g, g_orig);
        let (x, y, z) = (self.g.var(Var::X), self.g.var(Var::Y), self.g.var(Var::Z));
        let r = self.hypot(x, y);
        let zero = self.g.constant(0.0);
        let out = self.g.subst(g, &[(Var::X, r), (Var::Y, z), (Var::Z, zero)]);
        self.record_revolve(g_orig, out);
        Ok(Value::Field(out, None))
    }
}
