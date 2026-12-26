//! A shape's own axis of turn symmetry, and the solids that nearly share it.

use super::{NONE, Order, Symmetry, turn_symmetry};
use crate::V3;
use crate::graph::{BinOp, Graph, Node, NodeId, UnOp, Var};
use std::collections::HashMap;

pub fn own_axis(g: &mut Graph, f: NodeId, axis: usize) -> Option<(V3, Symmetry)> {
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|k| g.var(k));
    let onto_z = match axis {
        0 => [(Var::X, z), (Var::Y, x), (Var::Z, y)],
        1 => [(Var::X, y), (Var::Y, z), (Var::Z, x)],
        _ => [(Var::X, x), (Var::Y, y), (Var::Z, z)],
    };
    let h = if axis == 2 { f } else { g.subst(f, &onto_z) };
    let moved = |g: &Graph, v: NodeId| -> Option<Option<(NodeId, f64)>> {
        let mut found: Option<(NodeId, f64)> = None;
        let mut bare = false;
        for n in g.reachable(&[h]) {
            let (c, m) = g.nodes[n as usize].children();
            if !c[..m].contains(&v) {
                continue;
            }
            let by = match g.nodes[n as usize] {
                Node::Bin(BinOp::Sub, a, b) if a == v && b != v => g.constant_value(b),
                Node::Bin(BinOp::Add, a, b) if a == v && b != v => g.constant_value(b).map(|c| -c),
                Node::Bin(BinOp::Add, a, b) if b == v && a != v => g.constant_value(a).map(|c| -c),
                _ => None,
            };
            match by {
                Some(c) if found.is_none_or(|f| f.0 == n) => found = Some((n, c)),
                Some(_) => return None,
                None => bare = true,
            }
        }
        match (found, bare) {
            (Some(_), true) => None,
            (found, _) => Some(found),
        }
    };
    let (mx, my) = (moved(g, x)?, moved(g, y)?);
    let map: HashMap<NodeId, NodeId> = mx.iter().map(|m| (m.0, x)).chain(my.iter().map(|m| (m.0, y))).collect();
    let about = if map.is_empty() { h } else { g.replace(h, &map) };
    let (a, b) = (mx.map_or(0.0, |m| m.1), my.map_or(0.0, |m| m.1));
    let mut at = [0.0; 3];
    at[(axis + 1) % 3] = a;
    at[(axis + 2) % 3] = b;
    Some((at, turn_symmetry(g, about)))
}

pub struct Nearly {
    pub at: V3,
    pub symmetry: Symmetry,
    pub core: NodeId,
    pub added: Option<NodeId>,
    pub cut: Option<NodeId>,
}

/// `line`: a point of the line it turns about, whose own round solid is the core before one beside it.
pub fn nearly_about(g: &mut Graph, f: NodeId, axis: usize, line: V3) -> Option<Nearly> {
    fn flatten(g: &Graph, op: BinOp, n: NodeId, out: &mut Vec<NodeId>) {
        match g.nodes[g.peel_tags(n) as usize] {
            Node::Bin(o, a, b) if o == op => {
                flatten(g, op, a, out);
                flatten(g, op, b, out);
            }
            _ => out.push(n),
        }
    }
    let shown = |s: &Symmetry| s.order != NONE;
    let mut operands = Vec::new();
    flatten(g, BinOp::Max, f, &mut operands);
    let cut = |n: NodeId| match g.nodes[g.peel_tags(n) as usize] {
        Node::Un(UnOp::Neg, c) => Some(c),
        _ => None,
    };
    let cuts: Vec<NodeId> = operands.iter().filter_map(|&n| cut(n)).collect();
    let kept: Vec<NodeId> = operands.iter().copied().filter(|&n| cut(n).is_none()).collect();
    let base = match kept.as_slice() {
        [] => return None,
        [one] => *one,
        _ if cuts.is_empty() => f,
        [first, rest @ ..] => rest.iter().fold(*first, |m, &n| g.max(m, n)),
    };
    let mut cut_solids = Vec::new();
    cuts.iter().for_each(|&c| flatten(g, BinOp::Min, c, &mut cut_solids));
    let mut solids = Vec::new();
    flatten(g, BinOp::Min, base, &mut solids);
    let beside = |at: &V3| (1..3).map(|k| (at[(axis + k) % 3] - line[(axis + k) % 3]).abs()).fold(0.0, f64::max) > 1e-9;
    let rank = |(at, s): &(V3, Symmetry)| (beside(at), s.order == Order::Of(2));
    let round: Vec<(usize, (V3, Symmetry))> = solids.iter().enumerate().filter_map(|(i, &s)| own_axis(g, s, axis).filter(|(_, s)| shown(s)).map(|r| (i, r))).collect();
    let (seed, (at, mut symmetry)) = round.into_iter().min_by_key(|(_, r)| rank(r))?;
    let mut core = solids[seed];
    let mut added: Option<NodeId> = None;
    for (i, &s) in solids.iter().enumerate() {
        if i == seed {
            continue;
        }
        let with = g.min(core, s);
        match own_axis(g, with, axis) {
            Some((a, sym)) if a == at && shown(&sym) => (core, symmetry) = (with, sym),
            _ => added = Some(added.map_or(s, |p| g.min(p, s))),
        }
    }
    let mut cut: Option<NodeId> = None;
    // What a cut takes from the core it takes from what is added too.
    let mut bounds = Vec::new();
    for &c in &cut_solids {
        let out = g.neg(c);
        let with = g.max(core, out);
        match own_axis(g, with, axis) {
            Some((a, sym)) if a == at && shown(&sym) => {
                (core, symmetry) = (with, sym);
                bounds.push(out);
            }
            _ => cut = Some(cut.map_or(c, |u| g.min(u, c))),
        }
    }
    let added = added.map(|p| {
        bounds.push(g.neg(core));
        bounds.iter().fold(p, |p, &out| g.max(p, out))
    });
    let cut = cut.map(|u| {
        let whole = added.map_or(core, |p| g.min(core, p));
        g.max(whole, u)
    });
    Some(Nearly { at, symmetry, core, added, cut })
}
