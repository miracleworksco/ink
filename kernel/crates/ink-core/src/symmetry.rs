//! `turn_symmetry` reports a provable order n such that f, as a function of reals, is
//! unchanged by a turn of 2 pi / n about z, up to `slack`: a fold mod(a, P) requires
//! m P within 1e-9 rad of 2 pi and no more than it, so m folds fall short of
//! the circle by 2 pi - m P (up to 1e-9 rad). A turn crossing atan2's seam costs
//! another slack, so the point moves at most 2 r slack along its circle. A P
//! over 2 pi / m is no such fold: m of them overrun the circle, the last cut
//! off at the seam, so what the fold holds in its last m P - 2 pi is read at
//! every boundary of two folds but the seam, however thin, and no turn of a
//! point by a slack finds it there (`cover` reads it on both sides of the seam:
//! a larger shape, which a search may stand for it). Only one fold is allowed:
//! two are each off by their own error, and what combines them may change by
//! any amount. Copies at float angles are not exactly symmetric in reals: order 1.

mod analysis;
mod axis;
mod polar;
#[cfg(test)]
mod tests;

pub use axis::{Nearly, nearly_about, own_axis};
pub use polar::polar;

use crate::graph::{BinOp, Graph, Node, NodeId, UnOp, Var};
use crate::interval::I;
use analysis::{Analysis, Class};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Of(u64),
    Every,
}

impl Order {
    pub fn gcd(self, o: Order) -> Order {
        match (self, o) {
            (Order::Every, o) | (o, Order::Every) => o,
            (Order::Of(mut a), Order::Of(mut b)) => {
                while b != 0 {
                    (a, b) = (b, a % b);
                }
                Order::Of(a)
            }
        }
    }
}

const NONE: Order = Order::Of(1);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Symmetry {
    pub order: Order,
    pub slack: f64,
}

pub fn turn_symmetry(g: &Graph, root: NodeId) -> Symmetry {
    let a = Analysis::run(g, &value_nodes(g, root), [0.0; 2], None, false);
    let order = match a.class[&root] {
        // Two folds are each off by their own error after a turn, and what combines
        // them may change by any amount. An exact fold and an inexact fold do not
        // share one shifted-rotation angle either: the exact fold is invariant only
        // at the exact angle, the inexact fold only at its pitch, and they differ.
        Class::Inv(_) if a.folds.len() > 1 => NONE,
        Class::Inv(_) if a.exact_folds && !a.folds.is_empty() => NONE,
        Class::Inv(o) => o,
        _ => NONE,
    };
    Symmetry { order, slack: if order == NONE { 0.0 } else { a.slack } }
}

/// A cover of f (`cover`): S = min(f, f'), with the symmetry a search over one
/// fold's turn charges it.
#[derive(Clone, Debug, PartialEq)]
pub struct Cover {
    pub shape: NodeId,
    /// f with each of `folds` read `by` on (`read_on`).
    pub other: NodeId,
    pub folds: Vec<NodeId>,
    pub by: f64,
    pub symmetry: Symmetry,
}

/// A cover of f: S = min(f, f') no greater than f, which f's turns by 2 pi / n stay
/// within the slack of, where f's one fold of the angle overruns the circle
/// (n P = 2 pi + e, e under 1e-9) and so has no turn symmetry. f' reads the fold's
/// arg a = k atan2 + h a turn on, at a + k TAU.
///
/// In real numbers f = H(p, mod(a, P)), H unchanged by any turn of p with its
/// second argument held (what `turn_symmetry` shows of every other node), and
/// F(u) = H(p, mod(u + h, P)) repeats by P. Take u in (-pi, pi] with F(u) solid,
/// turned by 2 pi j / n = j P - j e / n (0 <= j < n). Where u + j P is within
/// (-pi, pi], f there is F(u): j e / n from the point turned. Past pi, atan2 reads
/// it a turn back, and f' at u + j P - 2 pi + (2 pi - TAU) reads F(u + j P) = F(u):
/// j e / n + (2 pi - TAU) from it. So each point of f's solid turned by 2 pi j / n
/// lies within r (|e| + 2 pi - TAU) of S's solid along its circle, under the
/// 2 r slack a search charges (slack bounds |n P - TAU| and 2 eps TAU besides).
/// Nothing here asks e's sign: a pitch read a few ulps either side of the one
/// analysed is covered alike, under the same charge.
///
/// This is a statement about real numbers, as every proof is (an interval bound
/// holds for the real result). In binary64 neither f nor any turn symmetry
/// survives a turn at the scale floats lose: an angle near pi is a multiple of
/// 2^-51, and an offset h of 2^53 rounds the angle to an even integer. A float
/// read of a point is a witness to confirm, never a proof.
///
/// A search may stand S for f over one fold's turn, charged its slack, only where
/// S makes the claim harder (a larger solid: disjoint, a clearance) and reads it
/// as the slack allows (a clearance through unions, disjoint as f alone), and
/// only its yes is f's. None where f has no such
/// fold, or reads it through a grid or a corner test, which a rewrite does not
/// reach, or folds the same arg anywhere the analysis did not read as this fold.
pub fn cover(g: &mut Graph, root: NodeId) -> Option<Cover> {
    let nodes = value_nodes(g, root);
    let a = Analysis::run(g, &nodes, [0.0; 2], None, true);
    let order = match a.class[&root] {
        Class::Inv(o @ Order::Of(n)) if n > 1 && a.folds.len() == 1 && !a.exact_folds => o,
        _ => return None,
    };
    let first = *a.overran.first()?;
    if order != Order::Of(first.turns) || a.overran.iter().any(|o| o.arg != first.arg || o.k != first.k) {
        return None;
    }
    let (folds, slack): (Vec<NodeId>, f64) = (a.overran.iter().map(|o| o.fold).collect(), a.slack);
    if self::folds(g, root).iter().any(|f| f.1 == first.arg && !folds.contains(&f.0)) {
        return None;
    }
    let unreached = nodes.iter().any(|&n| matches!(g.nodes[n as usize], Node::Read(..) | Node::CornerReach(..)) && value_nodes(g, n).iter().any(|m| folds.contains(m)));
    if unreached {
        return None;
    }
    let by = first.k * std::f64::consts::TAU;
    let other = read_on(g, root, &folds, by);
    Some(Cover { shape: g.min(root, other), other, folds, by, symmetry: Symmetry { order, slack } })
}

/// Each fold in f, `a - P floor(a / P)` or `a - floor(a + c)`: the node, its arg a
/// and its pitch P (None for 1), whatever a and P are.
pub fn folds(g: &Graph, root: NodeId) -> Vec<(NodeId, NodeId, Option<NodeId>)> {
    value_nodes(g, root)
        .into_iter()
        .filter_map(|n| match g.nodes[n as usize] {
            Node::Bin(BinOp::Sub, a, m) => Some((n, a, pitch_of(g, a, m)?)),
            _ => None,
        })
        .collect()
}

/// f with each of these folds reading its arg a at a + by, and nothing else changed.
pub fn read_on(g: &mut Graph, root: NodeId, folds: &[NodeId], by: f64) -> NodeId {
    let turn = g.constant(by);
    let mut to_folds: HashMap<NodeId, NodeId> = HashMap::new();
    for &f in folds {
        let Node::Bin(BinOp::Sub, a, _) = g.nodes[f as usize] else { continue };
        let on = g.add(a, turn);
        to_folds.insert(f, g.replace(f, &[(a, on)].into()));
    }
    g.replace(root, &to_folds)
}

/// The pitch of a fold a - m: Some(P) for m = P floor(a / P), None (a pitch of 1)
/// for m = floor(a), floor(a + c) or floor(a - c), c a constant.
fn pitch_of(g: &Graph, a: NodeId, m: NodeId) -> Option<Option<NodeId>> {
    let n = &g.nodes;
    let unit = |d: NodeId| match n[d as usize] {
        _ if d == a => true,
        Node::Bin(BinOp::Add, u, v) => (u == a && g.as_const(v).is_some()) || (v == a && g.as_const(u).is_some()),
        Node::Bin(BinOp::Sub, u, c) => u == a && g.as_const(c).is_some(),
        _ => false,
    };
    match n[m as usize] {
        Node::Un(UnOp::Floor, d) if unit(d) => Some(None),
        Node::Bin(BinOp::Mul, m1, m2) => [(m1, m2), (m2, m1)].into_iter().find_map(|(p, f)| {
            let Node::Un(UnOp::Floor, d) = n[f as usize] else { return None };
            matches!(n[d as usize], Node::Bin(BinOp::Div, a2, p2) if a2 == a && p2 == p).then_some(Some(p))
        }),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub struct Carried {
    pub invariant: std::collections::HashSet<NodeId>,
    pub coupling: Option<Coupling>,
}

#[derive(Clone, Debug)]
pub struct Coupling {
    pub k: I,
    pub drives: Vec<(NodeId, I)>,
    pub seam: f64,
}

pub fn carried(g: &Graph, root: NodeId, centre: [f64; 2], drive: Option<Var>) -> Carried {
    let ids = value_nodes(g, root);
    let a = Analysis::run(g, &ids, centre, drive, false);
    let invariant = ids.into_iter().filter(|id| matches!(a.class[id], Class::Inv(Order::Every)) && g.depends_on(*id, |v| matches!(v, Var::X | Var::Y))).collect();
    Carried { invariant, coupling: a.coupling.map(|c| c.1) }
}

pub fn centres(g: &Graph, root: NodeId) -> [Vec<f64>; 2] {
    let mut out = [vec![0.0], vec![0.0]];
    for id in value_nodes(g, root) {
        if let Some((i, c)) = about(g, id) {
            out[i].push(c);
        }
    }
    for c in &mut out {
        c.sort_by(f64::total_cmp);
        c.dedup();
    }
    out
}

fn about(g: &Graph, id: NodeId) -> Option<(usize, f64)> {
    let axis = |v: NodeId| match g.nodes[v as usize] {
        Node::Var(Var::X) => Some(0),
        Node::Var(Var::Y) => Some(1),
        _ => None,
    };
    match g.nodes[id as usize] {
        Node::Bin(BinOp::Sub, v, c) => Some((axis(v)?, g.as_const(c)?)),
        Node::Bin(BinOp::Add, u, v) => match (axis(u), axis(v)) {
            (Some(i), _) => Some((i, -g.as_const(v)?)),
            (_, Some(i)) => Some((i, -g.as_const(u)?)),
            _ => None,
        },
        _ => None,
    }
}

fn value_children(n: Node) -> ([NodeId; 3], usize) {
    match n {
        Node::Tag(_, a) | Node::Lipschitz(a, ..) | Node::Deriv(a, ..) | Node::Read(_, _, a, _) | Node::Real(a) => ([a, 0, 0], 1),
        Node::Frame(_) => ([0; 3], 0),
        n => n.children(),
    }
}

fn value_nodes(g: &Graph, root: NodeId) -> Vec<NodeId> {
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if seen.insert(n) {
            let node = g.nodes[n as usize];
            let (ch, k) = value_children(node);
            stack.extend(&ch[..k]);
            if let Node::CornerReach(ci, _, _, at) = node {
                let (a, b) = g.corners[ci as usize];
                stack.extend([a, b]);
                if let Node::Frame(fc) = g.nodes[at as usize] {
                    stack.extend(fc);
                }
            }
        }
    }
    let mut out: Vec<NodeId> = seen.into_iter().collect();
    out.sort_unstable();
    out
}
