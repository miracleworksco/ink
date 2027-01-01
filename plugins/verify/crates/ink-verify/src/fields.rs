//! A scene's shapes as the kernel's graph nodes.

use ink_core::graph::{Graph, NodeId, Var};
use std::sync::Mutex;

pub struct Fields {
    pub(crate) graph: Mutex<Graph>,
    /// Each unique shape's local field.
    pub(crate) shapes: Vec<NodeId>,
}

impl Fields {
    pub fn new(graph: Graph, shapes: Vec<NodeId>) -> Self {
        Self { graph: Mutex::new(graph), shapes }
    }
}

/// World field `f(R^T (x - t))` of a local field placed by rotation `r` and translation `t`.
pub(crate) fn placed(g: &mut Graph, f: NodeId, r: [[NodeId; 3]; 3], t: [NodeId; 3]) -> NodeId {
    let p = [g.var(Var::X), g.var(Var::Y), g.var(Var::Z)];
    let d: [NodeId; 3] = std::array::from_fn(|j| g.sub(p[j], t[j]));
    let map: Vec<(Var, NodeId)> = [Var::X, Var::Y, Var::Z]
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            let terms: [NodeId; 3] = std::array::from_fn(|j| g.mul(r[j][i], d[j]));
            let sum = g.add(terms[0], terms[1]);
            (v, g.add(sum, terms[2]))
        })
        .collect();
    g.subst(f, &map)
}
