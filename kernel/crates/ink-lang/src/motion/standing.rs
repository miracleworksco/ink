//! What a moving shape stays within, the same at every moment: a rail without its bolt holes and ends, a round thing
//! that slides as the strip it sweeps. What keeps clear of that at one moment keeps clear of the shape at all of them.

use ink_core::graph::{BinOp, Graph, Node, UnOp};
use std::collections::HashMap;

/// A field that reads no t and is nowhere above `f` at any moment. None where `f` shows none.
pub(super) fn standing(g: &mut Graph, f: u32) -> Option<u32> {
    below(g, f, false, &mut HashMap::new())
}

/// The same of `n`, or of `-n` where `neg`.
fn below(g: &mut Graph, n: u32, neg: bool, seen: &mut HashMap<(u32, bool), Option<u32>>) -> Option<u32> {
    if !g.depends_on_t(n) {
        return Some(if neg { g.neg(n) } else { n });
    }
    if let Some(&s) = seen.get(&(n, neg)) {
        return s;
    }
    let s = match g.nodes[n as usize] {
        Node::Tag(_, a) | Node::Lipschitz(a, ..) => below(g, a, neg, seen),
        Node::Un(UnOp::Neg, a) => below(g, a, !neg, seen),
        // Whatever moves in it, no less than 0.
        Node::Un(UnOp::Square | UnOp::Abs, _) if !neg => Some(g.constant(0.0)),
        Node::Un(UnOp::Sqrt, a) if !neg => below(g, a, false, seen).map(|a| {
            let zero = g.constant(0.0);
            let a = g.max(a, zero);
            g.un(UnOp::Sqrt, a)
        }),
        Node::Bin(op @ (BinOp::Add | BinOp::Sub), a, b) => {
            let (a, b) = (below(g, a, neg, seen), below(g, b, neg != (op == BinOp::Sub), seen));
            a.zip(b).map(|(a, b)| g.bin(BinOp::Add, a, b))
        }
        // The greater of two is no less than either, so one alone will do. A Euclidean max is no less than the plain one.
        Node::Bin(op @ (BinOp::Max | BinOp::Min | BinOp::Emax), a, b) if !(neg && op == BinOp::Emax) => {
            let (a, b) = (below(g, a, neg, seen), below(g, b, neg, seen));
            match (a, b) {
                (Some(a), Some(b)) if (op == BinOp::Min) == neg => Some(g.max(a, b)),
                (a, b) if (op == BinOp::Min) == neg => a.or(b),
                (a, b) => a.zip(b).map(|(a, b)| g.min(a, b)),
            }
        }
        _ => None,
    };
    seen.insert((n, neg), s);
    s
}
