//! A formula of one graph written in another.
use super::{Graph, Node, NodeId, Var};
use rustc_hash::FxHashMap as HashMap;

impl Graph {
    /// What `roots` of `from` are with these params, made here: at one moment `t`, or at every one. The names are left out.
    pub fn graft(&mut self, from: &Graph, roots: &[NodeId], t: Option<f64>, params: &[f64]) -> Vec<NodeId> {
        let mut to: HashMap<NodeId, NodeId> = HashMap::default();
        for id in from.reach(roots, false, true) {
            let at = |n: NodeId| to[&n];
            let new = match from.nodes[id as usize] {
                Node::Const(v) => self.number(v),
                Node::Var(v @ (Var::X | Var::Y | Var::Z)) => self.var(v),
                Node::Var(Var::T) => {
                    if let Some(t) = t {
                        self.number(t)
                    } else {
                        self.var(Var::T)
                    }
                }
                Node::Var(Var::Param(k)) => self.number(params[k as usize]),
                Node::Un(op, a) => self.un(op, at(a)),
                Node::Bin(op, a, b) => self.bin(op, at(a), at(b)),
                Node::Select(c, a, b) => self.select(at(c), at(a), at(b)),
                Node::Tag(_, a) => at(a),
                Node::Grid(g, m, c) => {
                    let g = self.grid_number(&from.grids[g as usize]);
                    self.intern(Node::Grid(g, m, c.map(at)))
                }
                Node::Read(g, path, _, f) => {
                    let Node::Frame(c) = from.nodes[f as usize] else { unreachable!("a read's coordinates are a frame") };
                    let (g, path) = (self.grid_number(&from.grids[g as usize]), self.path(from.paths[path as usize].clone()));
                    self.read(g, path, c.map(at))
                }
                Node::Lipschitz(a, ..) if self.as_const(at(a)).is_some() => at(a),
                Node::Real(a) => self.real(at(a)),
                Node::CornerReach(ci, r, g, p) => {
                    let (a, b) = from.corners[ci as usize];
                    let ci = self.intern_corner(self.numeric(at(a)), self.numeric(at(b)));
                    self.intern(Node::CornerReach(ci, at(r), at(g), at(p)))
                }
                node @ (Node::Lipschitz(..) | Node::Frame(_) | Node::Deriv(..) | Node::Within(..)) => self.intern(node.map(at)),
            };
            to.insert(id, new);
        }
        roots.iter().map(|r| to[r]).collect()
    }
}
