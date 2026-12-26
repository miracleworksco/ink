use super::{Graph, Node, NodeId, VAR_PARAM, VAR_SPATIAL, VAR_T, VAR_UNKNOWN, VAR_X, VAR_Y, VAR_Z, Var};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

impl Graph {
    /// `n` with the tags round it peeled off: the node they name.
    #[inline]
    pub fn peel_tags(&self, mut n: NodeId) -> NodeId {
        while let Node::Tag(_, a) = self.nodes[n as usize] {
            n = a;
        }
        n
    }

    /// Whether `a` and `b` are one expression, but for their tags and for the params that `alike` says stand for each other.
    /// (`bin` orders the terms of a sum by what they are, whatever their params' numbers.)
    pub fn same_but_params(&self, a: NodeId, b: NodeId, alike: impl Fn(u32, u32) -> bool) -> bool {
        let (mut todo, mut seen) = (vec![(a, b)], HashSet::default());
        while let Some((a, b)) = todo.pop() {
            let (a, b) = (self.peel_tags(a), self.peel_tags(b));
            if a == b || !seen.insert((a, b)) {
                continue;
            }
            let bare = |n: NodeId| match self.nodes[n as usize].map(|_| 0) {
                Node::Within(lo, hi, v, _) => Node::Within(lo, hi, v, 0),
                n => n,
            };
            let same = match (bare(a), bare(b)) {
                (Node::Var(Var::Param(j)), Node::Var(Var::Param(k))) => alike(j, k),
                // One float can stand for two decimals written apart.
                (Node::Const(x), Node::Const(y)) => x.to_bits() == y.to_bits() && self.real_of(a) == self.real_of(b),
                (x, y) => x == y,
            };
            if !same {
                return false;
            }
            let ((ca, n), (cb, _)) = (self.nodes[a as usize].children(), self.nodes[b as usize].children());
            todo.extend(ca[..n].iter().copied().zip(cb[..n].iter().copied()));
        }
        true
    }

    /// Sorted ascending: a valid evaluation order.
    pub fn reachable(&self, roots: &[NodeId]) -> Vec<NodeId> {
        self.reach(roots, true, true)
    }

    pub fn pieces(&self, roots: &[NodeId]) -> Vec<NodeId> {
        SEEN.with_borrow_mut(|seen| {
            seen.start(self.nodes.len());
            let mut stack: Vec<NodeId> = roots.to_vec();
            while let Some(n) = stack.pop() {
                if !seen.insert(n) {
                    continue;
                }
                let (ch, k) = match self.nodes[n as usize] {
                    Node::Select(_, a, b) => ([a, b, 0], 2),
                    Node::Deriv(..) | Node::CornerReach(..) => ([0; 3], 0),
                    node => node.children(),
                };
                stack.extend(ch[..k].iter().filter(|&&c| !seen.contains(c)));
            }
            seen.take_sorted()
        })
    }

    #[inline]
    pub(super) fn spatial_invariant(&self, n: NodeId) -> bool {
        let f = self.flags[n as usize];
        (f & super::FIXED != 0 && f & super::PARTIAL == 0) || matches!(self.nodes[n as usize], Node::Const(_) | Node::Var(Var::T | Var::Param(_)))
    }

    /// Reachable nodes for a `spatial_only` rewrite: skips invariant subtrees and writes
    /// their identity mapping directly into `memo`.
    pub(super) fn reach_spatial(&self, root: NodeId, memo: &mut [NodeId]) -> Vec<NodeId> {
        SEEN.with_borrow_mut(|seen| {
            seen.start(self.nodes.len());
            let mut stack: Vec<NodeId> = vec![root];
            while let Some(n) = stack.pop() {
                if !seen.insert(n) {
                    continue;
                }
                let node = self.nodes[n as usize];
                let (ch, k) = match node {
                    Node::Read(_, _, _, at) => ([at, 0, 0], 1),
                    node => node.children(),
                };
                for &c in &ch[..k] {
                    if self.spatial_invariant(c) {
                        memo[c as usize] = c;
                    } else if !seen.contains(c) {
                        stack.push(c);
                    }
                }
            }
            seen.take_sorted()
        })
    }

    pub(super) fn reach(&self, roots: &[NodeId], values: bool, corners: bool) -> Vec<NodeId> {
        SEEN.with_borrow_mut(|seen| {
            seen.start(self.nodes.len());
            let mut stack: Vec<NodeId> = roots.to_vec();
            while let Some(n) = stack.pop() {
                if !seen.insert(n) {
                    continue;
                }
                let node = self.nodes[n as usize];
                let (ch, k) = match node {
                    Node::Read(_, _, _, at) if !values => ([at, 0, 0], 1),
                    node => node.children(),
                };
                stack.extend(ch[..k].iter().filter(|&&c| !seen.contains(c)));
                if corners && let Node::CornerReach(ci, ..) = node {
                    let (a, b) = self.corners[ci as usize];
                    stack.extend([a, b].into_iter().filter(|&c| !seen.contains(c)));
                }
            }
            seen.take_sorted()
        })
    }

    pub fn sources(&self, roots: &[NodeId]) -> Vec<std::sync::Arc<crate::grid::Source>> {
        let mut read = vec![false; self.grids.len()];
        for n in self.reachable(roots) {
            if let Node::Grid(g, ..) | Node::Read(g, ..) = self.nodes[n as usize] {
                read[g as usize] = true;
            }
        }
        let mut out: Vec<std::sync::Arc<crate::grid::Source>> = Vec::new();
        for (g, _) in read.iter().enumerate().filter(|r| *r.1) {
            if let Some(s) = self.grids[g].source()
                && !out.iter().any(|o| std::sync::Arc::ptr_eq(o, s))
            {
                out.push(s.clone());
            }
        }
        out
    }

    pub fn depends_on(&self, root: NodeId, pred: impl Fn(Var) -> bool) -> bool {
        let m = self.vars(root);
        if m & VAR_UNKNOWN == 0 {
            // x, y, z and t are known by `var_mask` alone; which params, only by walking.
            let named = (m & VAR_X != 0 && pred(Var::X)) || (m & VAR_Y != 0 && pred(Var::Y)) || (m & VAR_Z != 0 && pred(Var::Z)) || (m & VAR_T != 0 && pred(Var::T));
            if named || m & VAR_PARAM == 0 {
                return named;
            }
        }
        self.reads_dyn(root, &pred, true)
    }

    /// Every k with `depends_on(root, |v| v == Var::Param(k))`, ascending, from one walk:
    /// asking it of many params costs one walk, not one each. The walk skips what
    /// `var_mask` says reads no param.
    pub fn params_depended_on(&self, root: NodeId) -> Vec<u32> {
        let may_read = |n: NodeId| self.vars(n) & (VAR_PARAM | VAR_UNKNOWN) != 0;
        if !may_read(root) {
            return Vec::new();
        }
        let spatial = |n: NodeId| match self.vars(n) {
            m if m & VAR_UNKNOWN == 0 => m & VAR_SPATIAL,
            _ => [Var::X, Var::Y, Var::Z].iter().enumerate().fold(0, |acc, (j, &s)| acc | u8::from(self.reads_dyn(n, &|v| v == s, true)) << j),
        };
        let mut out = SEEN.with_borrow_mut(|seen| {
            seen.start(self.nodes.len());
            let mut out = Vec::new();
            let mut stack = vec![root];
            while let Some(n) = stack.pop() {
                if !seen.insert(n) {
                    continue;
                }
                let mut push = |c: NodeId| {
                    if !seen.contains(c) && may_read(c) {
                        stack.push(c);
                    }
                };
                match self.nodes[n as usize] {
                    Node::Var(Var::Param(k)) => out.push(k),
                    // A corner reads its frame's x, y and z only where its corners read them.
                    Node::CornerReach(ci, r, g, at) => {
                        let (a, b) = self.corners[ci as usize];
                        let Node::Frame(fc) = self.nodes[at as usize] else { unreachable!("a corner's coordinates are a frame") };
                        let sub = spatial(a) | spatial(b);
                        [a, b, r, g].into_iter().for_each(&mut push);
                        (0..3).filter(|j| sub & (1 << j) != 0).for_each(|j| push(fc[j]));
                    }
                    node => {
                        let (ch, k) = node.children();
                        ch[..k].iter().copied().for_each(push);
                    }
                }
            }
            seen.clear();
            out
        });
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Reads x, y or z (`depends_on`).
    pub fn depends_on_spatial(&self, root: NodeId) -> bool {
        self.reads_any(root, VAR_X | VAR_Y | VAR_Z, |v| matches!(v, Var::X | Var::Y | Var::Z))
    }

    /// Reads t (`depends_on`).
    pub fn depends_on_t(&self, root: NodeId) -> bool {
        self.reads_any(root, VAR_T, |v| v == Var::T)
    }

    /// Reads x, y, z or t (`depends_on`).
    pub fn depends_on_spatial_or_t(&self, root: NodeId) -> bool {
        self.reads_any(root, VAR_X | VAR_Y | VAR_Z | VAR_T, |v| matches!(v, Var::X | Var::Y | Var::Z | Var::T))
    }

    /// `depends_on` of variables none of which is a param, `bits` their `var_mask`.
    fn reads_any(&self, root: NodeId, bits: u8, pred: impl Fn(Var) -> bool) -> bool {
        match self.vars(root) {
            m if m & VAR_UNKNOWN != 0 => self.reads_dyn(root, &pred, true),
            m => m & bits != 0,
        }
    }

    pub fn value_depends_on(&self, root: NodeId, pred: impl Fn(Var) -> bool) -> bool {
        // A value reads at most what its bounds do (`depends_on`).
        let m = self.vars(root);
        if m & VAR_UNKNOWN == 0
            && !((m & VAR_X != 0 && pred(Var::X)) || (m & VAR_Y != 0 && pred(Var::Y)) || (m & VAR_Z != 0 && pred(Var::Z)) || (m & VAR_T != 0 && pred(Var::T)) || m & VAR_PARAM != 0)
        {
            return false;
        }
        self.reads_dyn(root, &pred, false)
    }

    pub(super) fn reads_dyn(&self, root: NodeId, pred: &dyn Fn(Var) -> bool, bounds: bool) -> bool {
        // Memoized post-order (bits 0-2: reads X/Y/Z; bit 3: a matching non-spatial
        // var): avoids exponential re-traversal through nested CornerReach sub-graphs.
        let mut memo: HashMap<NodeId, u8> = HashMap::default();
        let mut stack = vec![(root, false)];
        while let Some((n, done)) = stack.pop() {
            if memo.contains_key(&n) {
                continue;
            }
            if done {
                let m = match self.nodes[n as usize] {
                    Node::Var(Var::X) => 1,
                    Node::Var(Var::Y) => 2,
                    Node::Var(Var::Z) => 4,
                    Node::Var(v) => u8::from(pred(v)) << 3,
                    Node::Lipschitz(a, ..) | Node::Deriv(a, ..) if !bounds => memo[&a],
                    Node::CornerReach(ci, r, g, at) => {
                        let (a, b) = self.corners[ci as usize];
                        let Node::Frame(fc) = self.nodes[at as usize] else { unreachable!("a corner's coordinates are a frame") };
                        let sub = memo[&a] | memo[&b];
                        let mut out = memo[&r] | memo[&g] | (sub & 8);
                        for (j, &c) in fc.iter().enumerate() {
                            if sub & (1 << j) != 0 {
                                out |= memo[&c];
                            }
                        }
                        out
                    }
                    node => {
                        let (ch, k) = node.children();
                        ch[..k].iter().fold(0u8, |acc, &c| acc | memo[&c])
                    }
                };
                memo.insert(n, m);
            } else {
                stack.push((n, true));
                match self.nodes[n as usize] {
                    Node::Lipschitz(a, ..) | Node::Deriv(a, ..) if !bounds => {
                        if !memo.contains_key(&a) {
                            stack.push((a, false));
                        }
                    }
                    Node::CornerReach(ci, r, g, at) => {
                        let (a, b) = self.corners[ci as usize];
                        let Node::Frame(fc) = self.nodes[at as usize] else { unreachable!("a corner's coordinates are a frame") };
                        for c in [a, b, r, g, fc[0], fc[1], fc[2]] {
                            if !memo.contains_key(&c) {
                                stack.push((c, false));
                            }
                        }
                    }
                    node => {
                        let (ch, k) = node.children();
                        for &c in &ch[..k] {
                            if !memo.contains_key(&c) {
                                stack.push((c, false));
                            }
                        }
                    }
                }
            }
        }
        let m = memo[&root];
        (m & 1 != 0 && pred(Var::X)) || (m & 2 != 0 && pred(Var::Y)) || (m & 4 != 0 && pred(Var::Z)) || (m & 8 != 0)
    }
}

thread_local! {
    /// `reach`'s marks, kept for the thread's next walk: clearing a walk's marks costs
    /// what it marked, not the graph's size.
    static SEEN: std::cell::RefCell<Seen> = const { std::cell::RefCell::new(Seen { words: Vec::new(), touched: Vec::new() }) };
}

/// A set of node ids as bits, and the words it set.
struct Seen {
    words: Vec<u64>,
    touched: Vec<u32>,
}

impl Seen {
    /// Empty, with room for `nodes` ids: a walk a panic left (`take_sorted` not
    /// reached) is cleared here.
    fn start(&mut self, nodes: usize) {
        self.clear();
        let need = nodes.div_ceil(64);
        if self.words.len() < need {
            self.words.resize(need, 0);
        }
    }

    #[inline]
    fn contains(&self, n: NodeId) -> bool {
        self.words[n as usize >> 6] & (1 << (n & 63)) != 0
    }

    /// Whether `n` was new.
    #[inline]
    fn insert(&mut self, n: NodeId) -> bool {
        let (w, bit) = (n as usize >> 6, 1u64 << (n & 63));
        let word = &mut self.words[w];
        if *word & bit != 0 {
            return false;
        }
        if *word == 0 {
            self.touched.push(w as u32);
        }
        *word |= bit;
        true
    }

    fn clear(&mut self) {
        for w in self.touched.drain(..) {
            self.words[w as usize] = 0;
        }
    }

    /// The ids held, ascending, and the set emptied.
    fn take_sorted(&mut self) -> Vec<NodeId> {
        self.touched.sort_unstable();
        let mut out = Vec::with_capacity(self.touched.iter().map(|&w| self.words[w as usize].count_ones() as usize).sum());
        for &w in &self.touched {
            let mut bits = std::mem::take(&mut self.words[w as usize]);
            while bits != 0 {
                out.push(w << 6 | bits.trailing_zeros());
                bits &= bits - 1;
            }
        }
        self.touched.clear();
        out
    }
}
