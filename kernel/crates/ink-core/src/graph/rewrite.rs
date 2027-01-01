use super::{BinOp, Graph, Node, NodeId, UnOp, Var};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

thread_local! {
    /// `rebuild_as`'s memos, each as long as the graph it last rewrote: one per rewrite
    /// in progress on the thread (a corner's rewrite runs inside another).
    static MEMOS: std::cell::RefCell<Vec<Vec<NodeId>>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl Graph {
    /// Kept while its `rules` hold: a body placed twice at one frame is rewritten once.
    pub fn subst(&mut self, root: NodeId, map: &[(Var, NodeId)]) -> NodeId {
        let (key, rules) = ((root, map.to_vec()), self.rules());
        if let Some(&(n, kept)) = self.substs.get(&key)
            && kept == rules
        {
            return n;
        }
        let nodes: HashMap<NodeId, NodeId> = map.iter().map(|(v, n)| (self.intern(Node::Var(*v)), *n)).collect();
        let value = self.rebuild(root, &nodes);
        let value = self.mapped_domain(root, value, map);
        // Done again under the rules it changed, it could own more.
        if self.rules() == rules {
            self.substs.insert(key, (value, rules));
        }
        value
    }

    pub fn replace(&mut self, root: NodeId, map: &std::collections::HashMap<NodeId, NodeId>) -> NodeId {
        let value = self.rebuild(root, map);
        self.keeping_inputs(value, &[value, root])
    }

    /// `root` as it folds outside `strict`: a negative root 0, and 0 times what may have no result.
    pub fn refolded(&mut self, root: NodeId) -> NodeId {
        let strict = std::mem::replace(&mut self.strict, false);
        let t = self.var(Var::T);
        let value = self.replace(root, &std::collections::HashMap::from([(t, t)]));
        self.strict = strict;
        value
    }

    pub fn replace_equal(&mut self, root: NodeId, map: &std::collections::HashMap<NodeId, NodeId>) -> NodeId {
        let value = self.rebuild_as(root, map, false, None, true);
        self.keeping_inputs(value, &[value, root])
    }

    pub fn untagged(&mut self, root: NodeId) -> NodeId {
        let value = self.rebuild_as(root, &HashMap::default(), true, None, false);
        self.keeping_inputs(value, &[root])
    }

    /// A promise holds for every t and param, so it survives coordinates replaced.
    /// It is dropped where a t or param is replaced by an expression of x, y or z,
    /// or any other node is: x (cos^2 p + sin^2 p) is 1-Lipschitz,
    /// x (1000 + sin^2 p) is not.
    pub(super) fn rebuild<S: std::hash::BuildHasher>(&mut self, root: NodeId, map: &std::collections::HashMap<NodeId, NodeId, S>) -> NodeId {
        self.rebuild_as(root, map, false, None, false)
    }

    pub fn with_emax(&mut self, root: NodeId, maxes: &HashMap<NodeId, Vec<Vec<NodeId>>>) -> NodeId {
        let value = self.rebuild_as(root, &HashMap::default(), false, Some(maxes), false);
        self.keeping_inputs(value, &[value, root])
    }

    fn rebuild_as<S: std::hash::BuildHasher>(
        &mut self,
        root: NodeId,
        map: &std::collections::HashMap<NodeId, NodeId, S>,
        untag: bool,
        emax: Option<&HashMap<NodeId, Vec<Vec<NodeId>>>>,
        equal: bool,
    ) -> NodeId {
        let is_spatial_var = |id: NodeId| matches!(self.nodes[id as usize], Node::Var(Var::X | Var::Y | Var::Z));
        let spatial_only = !untag && emax.is_none() && map.keys().all(|&from| is_spatial_var(from));
        let has_spatial = map.keys().any(|&from| is_spatial_var(from));
        // A corner reads its two shapes at points of its own frame, which is moved with the coordinates: a shape written
        // where they go to is not what is there, and the shape itself is.
        let in_corner = |k: NodeId, v: NodeId| matches!(self.nodes[k as usize], Node::Var(_)) || !self.depends_on_spatial(v);
        let non_spatial_map: Option<HashMap<NodeId, NodeId>> =
            (!spatial_only && has_spatial).then(|| map.iter().filter(|&(&k, &v)| !is_spatial_var(k) && in_corner(k, v)).map(|(&k, &v)| (k, v)).collect());
        if spatial_only && self.spatial_invariant(root) {
            return root;
        }
        // Each node's rewrite, by its id: `ids` ascends, so a node's children are written
        // before it reads them.
        let mut kept = MEMOS.with_borrow_mut(Vec::pop).unwrap_or_default();
        if kept.len() < self.nodes.len() {
            kept.resize(self.nodes.len(), 0);
        }
        let memo = &mut kept[..];
        let ids = if spatial_only { self.reach_spatial(root, memo) } else { self.reach(&[root], false, !has_spatial) };
        let mut breaks: HashSet<NodeId> = HashSet::default();
        // A coordinate replaced by what jumps: a promise whose k reads x, y or z is not
        // kept, since a way between two points' images need not lie in the image. Asked
        // only of a promise met.
        let mut jumps: Option<bool> = None;
        for &id in &ids {
            if (!spatial_only || matches!(self.nodes[id as usize], Node::Var(_)))
                && let Some(&to) = map.get(&id).or_else(|| self.flagged(id, super::ALIAS).then(|| map.get(&self.domains.original[&id])).flatten())
            {
                let kept = match self.nodes[id as usize] {
                    Node::Var(Var::X | Var::Y | Var::Z) => true,
                    Node::Var(_) => !self.depends_on(to, |v| matches!(v, Var::X | Var::Y | Var::Z)),
                    _ => false,
                };
                if !kept && !equal {
                    breaks.insert(id);
                }
                // A coordinate replaced by params is still a coordinate: arithmetic on it is
                // real.
                let to = if matches!(self.nodes[id as usize], Node::Var(Var::X | Var::Y | Var::Z)) && self.as_const(to).is_none() { self.real(to) } else { to };
                memo[id as usize] = to;
                continue;
            }
            let (ch, k) = match self.nodes[id as usize] {
                Node::Read(_, _, _, at) => ([at, 0, 0], 1),
                node => node.children(),
            };
            if !breaks.is_empty() && ch[..k].iter().any(|c| breaks.contains(c)) {
                breaks.insert(id);
            }
            let new = match self.nodes[id as usize] {
                Node::Const(_) | Node::Var(_) => id,
                // An operation that read a spatial value keeps its real meaning where its
                // operands became constants (`un_real`): x - y along x = y is 0.
                Node::Un(op, a) => {
                    let a = memo[a as usize];
                    let real = !self.fixed_scalar(id) && self.fixed_scalar(a);
                    self.as_was(id, |g| if real { g.un_real(op, a) } else { g.un(op, a) })
                }
                Node::Bin(..) if let Some(groups) = emax.and_then(|m| m.get(&id)) => {
                    breaks.insert(id);
                    let maxes: Vec<NodeId> = groups.iter().map(|grp| grp[1..].iter().fold(memo[grp[0] as usize], |acc, &o| self.bin(BinOp::Max, acc, memo[o as usize]))).collect();
                    maxes[1..].iter().fold(maxes[0], |acc, &m| self.bin(BinOp::Emax, acc, m))
                }
                Node::Bin(op, a, b) => {
                    let (a, b) = (memo[a as usize], memo[b as usize]);
                    let real = !self.fixed_scalar(id) && self.fixed_scalar(a) && self.fixed_scalar(b);
                    self.as_was(id, |g| if real { g.bin_real(op, a, b) } else { g.bin(op, a, b) })
                }
                Node::Real(a) => {
                    let a = memo[a as usize];
                    self.real(a)
                }
                Node::Within(..) => id,
                Node::CornerReach(ci, r, g, at) => {
                    let (r, g, at) = (memo[r as usize], memo[g as usize], memo[at as usize]);
                    let ci = if spatial_only {
                        ci
                    } else if let Some(nsm) = &non_spatial_map {
                        let (a, b) = self.corners[ci as usize];
                        let a = self.rebuild_as(a, nsm, untag, emax, equal);
                        let b = self.rebuild_as(b, nsm, untag, emax, equal);
                        let (a, b) = (self.numeric(a), self.numeric(b));
                        self.intern_corner(a, b)
                    } else {
                        let (a, b) = self.corners[ci as usize];
                        let (a, b) = (self.numeric(memo[a as usize]), self.numeric(memo[b as usize]));
                        self.intern_corner(a, b)
                    };
                    self.intern(Node::CornerReach(ci, r, g, at))
                }
                Node::Select(c, a, b) => {
                    let (c, a, b) = (memo[c as usize], memo[a as usize], memo[b as usize]);
                    self.select(c, a, b)
                }
                Node::Tag(_, a) if untag => memo[a as usize],
                Node::Tag(t, a) => {
                    let a = memo[a as usize];
                    self.intern(Node::Tag(t, a))
                }
                Node::Grid(g, m, c) => {
                    let c = c.map(|n| memo[n as usize]);
                    self.intern(Node::Grid(g, m, c))
                }
                Node::Read(g, path, _, at) => {
                    let Node::Frame(c) = self.nodes[at as usize] else { unreachable!("a read's coordinates are a frame") };
                    let c = c.map(|n| memo[n as usize]);
                    self.read(g, path, c)
                }
                Node::Lipschitz(a, k, f) => {
                    let leaps = self.depends_on_spatial(k)
                        && *jumps.get_or_insert_with(|| {
                            map.iter().any(|(&from, &to)| {
                                matches!(self.nodes[from as usize], Node::Var(Var::X | Var::Y | Var::Z))
                                    && self.reachable(&[to]).iter().any(|&n| matches!(self.nodes[n as usize], Node::Select(..) | Node::Un(UnOp::Floor, _)))
                            })
                        });
                    let (a, k, f) = (memo[a as usize], memo[k as usize], memo[f as usize]);
                    if self.as_const(a).is_some() || breaks.contains(&id) || leaps { a } else { self.intern(Node::Lipschitz(a, k, f)) }
                }
                Node::Frame(c) => {
                    let c = c.map(|n| memo[n as usize]);
                    self.intern(Node::Frame(c))
                }
                // Rewritten, a is no longer f's derivative (a warp's chain rule changes it).
                // Along t the mark stays on the rewritten f, which is what jumps.
                Node::Deriv(a0, f0, k) => {
                    let (a, f) = (memo[a0 as usize], memo[f0 as usize]);
                    if a == a0 && f == f0 {
                        id
                    } else if untag || (k >= 3 && self.depends_on(f, |v| matches!(v, Var::T | Var::Param(_)))) {
                        self.intern(Node::Deriv(a, f, k))
                    } else {
                        a
                    }
                }
            };
            memo[id as usize] = new;
        }
        let value = memo[root as usize];
        MEMOS.with_borrow_mut(|m| m.push(kept));
        value
    }
}
