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
    pub(super) fn affine(&mut self, g: &ink_core::graph::Graph, node: NodeId) -> Option<[I; 4]> {
        use ink_core::graph::{BinOp as B, Node, UnOp as U};
        use ink_core::interval::{add_o, bin, mul_o, sub_o};
        if let Some(&a) = self.affine.get(&node) {
            return a;
        }
        let (o, l) = (I::point(0.0), I::point(1.0));
        let a = (|| {
            Some(match g.nodes[node as usize] {
                Node::Const(v) => [I::point(v), o, o, o],
                Node::Var(Var::X) => [o, l, o, o],
                Node::Var(Var::Y) => [o, o, l, o],
                Node::Var(Var::Z) => [o, o, o, l],
                Node::Un(U::Neg, a) => self.affine(g, a)?.map(|v| I::new(-v.hi, -v.lo)),
                Node::Tag(_, a) | Node::Real(a) => self.affine(g, a)?,
                Node::Bin(op @ (B::Add | B::Sub), a, b) => {
                    let (a, b) = (self.affine(g, a)?, self.affine(g, b)?);
                    [0, 1, 2, 3].map(|i| if op == B::Add { add_o(a[i], b[i]) } else { sub_o(a[i], b[i]) })
                }
                Node::Bin(B::Mul, a, b) => match (g.as_const(a), g.as_const(b)) {
                    (Some(k), _) => self.affine(g, b)?.map(|v| mul_o(I::point(k), v)),
                    (_, Some(k)) => self.affine(g, a)?.map(|v| mul_o(I::point(k), v)),
                    _ => return None,
                },
                Node::Bin(B::Div, a, b) => {
                    let k = g.as_const(b).filter(|&k| k != 0.0)?;
                    self.affine(g, a)?.map(|v| bin(B::Div, v, I::point(k)).0)
                }
                _ => return None,
            })
        })();
        self.affine.insert(node, a);
        a
    }

    pub(super) fn side(&mut self, g: &ink_core::graph::Graph, node: NodeId) -> Option<Side> {
        use ink_core::graph::{BinOp as B, Node, UnOp as U};
        if let Some(&s) = self.side.get(&node) {
            return s;
        }
        let zero = |v: I| v.lo == 0.0 && v.hi == 0.0;
        let s = match self.affine(g, node) {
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
                Node::Un(U::Neg, a) => self.side(g, a).map(Side::flip),
                Node::Tag(_, a) | Node::Lipschitz(a, ..) => self.side(g, a),
                // Emax has the sign of max. Only the distance past an exterior corner differs.
                Node::Bin(op @ (B::Max | B::Emax | B::Min), a, b) => {
                    let (sa, sb) = (self.side(g, a), self.side(g, b));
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
                    (Some(_), _) => self.side(g, b),
                    (_, Some(_)) => self.side(g, a),
                    _ => None,
                },
                Node::Bin(B::Div, a, b) if positive(g, b).is_some() => self.side(g, a),
                Node::Select(_, a, b) => Some(self.side(g, a)?).filter(|&s| self.side(g, b) == Some(s)),
                _ => None,
            },
        };
        self.side.insert(node, s);
        s
    }

    pub(super) fn rewrite(&mut self, g: &mut ink_core::graph::Graph, a: NodeId) -> NodeId {
        use ink_core::graph::{BinOp as B, Node, UnOp as U};
        if let Some(&n) = self.done.get(&a) {
            return n;
        }
        let n = match g.nodes[a as usize] {
            Node::Bin(op @ (B::Max | B::Emax | B::Min), p, q) => {
                let off = Some(if op == B::Min { Side::Above } else { Side::Below });
                match (self.side(g, p) == off, self.side(g, q) == off) {
                    (true, true) => a,
                    (true, false) => self.rewrite(g, q),
                    (false, true) => self.rewrite(g, p),
                    (false, false) => {
                        let (p, q) = (self.rewrite(g, p), self.rewrite(g, q));
                        g.bin(op, p, q)
                    }
                }
            }
            Node::Un(U::Neg, p) => {
                let p = self.rewrite(g, p);
                g.neg(p)
            }
            Node::Tag(t, p) => {
                let p = self.rewrite(g, p);
                let name = g.tag_names[t as usize].clone();
                g.tag(&name, p)
            }
            Node::Lipschitz(p, _, _) => {
                let q = self.rewrite(g, p);
                if q == p { a } else { q }
            }
            Node::Bin(op @ (B::Mul | B::Div), p, q) if positive(g, q).is_some() => {
                let p = self.rewrite(g, p);
                g.bin(op, p, q)
            }
            Node::Bin(B::Mul, p, q) if positive(g, p).is_some() => {
                let q = self.rewrite(g, q);
                g.mul(p, q)
            }
            Node::Select(c, p, q) => {
                let (c, p, q) = (self.rewrite(g, c), self.rewrite(g, p), self.rewrite(g, q));
                g.select(c, p, q)
            }
            // Only Doc::allowed's zero-centred uncertainty goes back on the turned
            // field. A written shift, even a parameter, can open a real bore.
            Node::Bin(B::Add, p, q) => {
                let allowance = |n: NodeId| matches!(g.nodes[n as usize], Node::Var(Var::Param(k)) if self.allowances.binary_search_by_key(&(k as usize), |a| a.0).is_ok());
                if let Some((u, f)) = [(p, q), (q, p)].into_iter().find(|&(u, _)| allowance(u)) {
                    let f = self.rewrite(g, f);
                    g.add(f, u)
                } else {
                    a
                }
            }
            _ => a,
        };
        self.done.insert(a, n);
        n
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
        let g = self.field(g, env)?;
        let g = OffAxis { allowances: &self.allowances, ..Default::default() }.rewrite(&mut self.g, g);
        let (x, y, z) = (self.g.var(Var::X), self.g.var(Var::Y), self.g.var(Var::Z));
        let r = self.hypot(x, y);
        let zero = self.g.constant(0.0);
        Ok(Value::Field(self.g.subst(g, &[(Var::X, r), (Var::Y, z), (Var::Z, zero)]), None))
    }
}
