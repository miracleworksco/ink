use super::{
    ALIAS, BinOp, FIXED, Graph, MARKED, NUMBER, Node, NodeId, OWNED, PARTIAL, REAL, UnOp, Var, bin_f64, exact_bin, exact_un, lost, un_f64, undefined_bin, undefined_un, wild,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Const(u64),
    Var(Var),
    Un(UnOp, NodeId),
    Bin(BinOp, NodeId, NodeId),
    Select(NodeId, NodeId, NodeId),
    Tag(u32, NodeId),
    Grid(u32, u8, [NodeId; 3]),
    Read(u32, u32, NodeId, NodeId),
    Lipschitz(NodeId, NodeId, NodeId),
    Frame([NodeId; 3]),
    Deriv(NodeId, NodeId, u8),
    Real(NodeId),
    Within(u64),
    CornerReach(u32, NodeId, NodeId, NodeId),
}

impl Graph {
    pub fn new() -> Self {
        Self::default()
    }

    pub(super) fn intern(&mut self, n: Node) -> NodeId {
        // An inexact constant is its own node only among numbers of constants and
        // params; as any other operand it is the shared constant of its float, so every
        // other node is the one it would be without it.
        let (ch, k) = n.children();
        let mut or_flags = 0u8;
        let mut and_fixed = FIXED;
        for &c in &ch[..k] {
            let f = self.flags[c as usize];
            or_flags |= f;
            and_fixed &= f;
        }
        if or_flags & (REAL | ALIAS) == 0 {
            return self.intern_value(n);
        }
        let fixed = and_fixed != 0 && matches!(n, Node::Un(..) | Node::Bin(..) | Node::Select(..) | Node::Tag(..));
        let n = if !fixed && or_flags & REAL != 0 {
            let spatial = ch[..k].iter().any(|&c| self.vars(c) & super::VAR_SPATIAL != 0);
            n.map(|c| if self.flagged(c, REAL) { self.beside(c, spatial) } else { c })
        } else {
            n
        };
        if or_flags & ALIAS != 0 {
            // Aliases distinguish design reads, never mathematical variables: every
            // numerical node and tape still has one copy of each input.
            let numeric = n.map(|c| self.numeric(c));
            let domain = self.domains.node(n);
            let value = self.intern_value(numeric);
            return self.with_domain(value, domain);
        }
        self.intern_value(n)
    }

    /// Unwraps a domain-alias node to its underlying mathematical node.
    pub fn numeric(&self, n: NodeId) -> NodeId {
        if self.flagged(n, ALIAS) { self.domains.original[&n] } else { n }
    }

    pub(super) fn flagged(&self, n: NodeId, flag: u8) -> bool {
        self.flags[n as usize] & flag != 0
    }

    fn intern_value(&mut self, n: Node) -> NodeId {
        // One probe of the index whether the node is new or not: the new one's id is the next.
        let id = self.nodes.len() as NodeId;
        let nodes = &self.nodes;
        // Avoid constructing a second general key on hits for arithmetic.
        let found = match n {
            Node::Bin(op, a, b) => {
                self.index.get_or_insert(super::index::hash(&Key::Bin(op, a, b)), id, |m| matches!(nodes[m as usize], Node::Bin(o, x, y) if (o, x, y) == (op, a, b)))
            }
            Node::Un(op, a) => self.index.get_or_insert(super::index::hash(&Key::Un(op, a)), id, |m| matches!(nodes[m as usize], Node::Un(o, x) if (o, x) == (op, a))),
            _ => {
                let key = Self::key_of(n);
                self.index.get_or_insert(super::index::hash(&key), id, |m| Self::key_of(nodes[m as usize]) == key)
            }
        };
        match found {
            Some(found) => found,
            None => self.push_node(n),
        }
    }

    /// The node the index found with this key (`var_node`, `marker`).
    pub(super) fn indexed(&self, key: Key) -> Option<NodeId> {
        self.index.get(super::index::hash(&key), |m| Self::key_of(self.nodes[m as usize]) == key)
    }

    pub(super) fn key_of(n: Node) -> Key {
        match n {
            Node::Const(v) => Key::Const(if v == 0.0 { 0 } else { v.to_bits() }),
            Node::Var(v) => Key::Var(v),
            Node::Un(o, a) => Key::Un(o, a),
            Node::Bin(o, a, b) => Key::Bin(o, a, b),
            Node::Select(c, a, b) => Key::Select(c, a, b),
            Node::Tag(t, a) => Key::Tag(t, a),
            Node::Grid(g, m, c) => Key::Grid(g, m, c),
            Node::Read(g, d, a, at) => Key::Read(g, d, a, at),
            Node::Lipschitz(a, k, f) => Key::Lipschitz(a, k, f),
            Node::Frame(c) => Key::Frame(c),
            Node::Deriv(a, f, k) => Key::Deriv(a, f, k),
            Node::Real(a) => Key::Real(a),
            Node::Within(.., id) => Key::Within(id),
            Node::CornerReach(ci, r, g, at) => Key::CornerReach(ci, r, g, at),
        }
    }

    /// A new node, past every one made: whoever calls it has indexed it, or keeps it
    /// apart.
    pub(super) fn push_node(&mut self, n: Node) -> NodeId {
        let id = self.nodes.len() as NodeId;
        let shape = self.shape_of(n);
        let (ch, k) = n.children();
        let mut or_flags = 0u8;
        let mut and_fixed = FIXED;
        let mut child_vars = 0u8;
        for &c in &ch[..k] {
            let f = self.flags[c as usize];
            or_flags |= f;
            and_fixed &= f;
            child_vars |= self.vars(c);
        }
        let fixed = match n {
            Node::Const(_) | Node::Var(Var::Param(_)) => true,
            Node::Un(..) | Node::Bin(..) | Node::Select(..) | Node::Tag(..) => and_fixed != 0,
            _ => false,
        };
        let partial = (or_flags & PARTIAL != 0) || matches!(n, Node::Bin(BinOp::Div | BinOp::Pow, ..) | Node::Un(UnOp::Ln | UnOp::Sqrt, _));
        let marked = match n {
            Node::Var(Var::Param(k)) => self.markers.contains(&k),
            Node::CornerReach(ci, ..) => {
                or_flags & MARKED != 0 || {
                    let (a, b) = self.corners[ci as usize];
                    self.flagged(a, MARKED) || self.flagged(b, MARKED)
                }
            }
            _ => or_flags & MARKED != 0,
        };
        let vars = match n {
            Node::Var(v) => super::var_bit(v),
            Node::CornerReach(ci, r, g, at) => {
                let (a, b) = self.corners[ci as usize];
                let Node::Frame(fc) = self.nodes[at as usize] else { return self.push_node_finish(id, n, shape, fixed, partial, marked, super::VAR_UNKNOWN) };
                let sub = self.vars(a) | self.vars(b);
                let mut out = self.vars(r) | self.vars(g) | (sub & !super::VAR_SPATIAL);
                for (j, &c) in fc.iter().enumerate() {
                    if sub & (1 << j) != 0 {
                        out |= self.vars(c);
                    }
                }
                out
            }
            _ => child_vars,
        };
        self.push_node_finish(id, n, shape, fixed, partial, marked, vars)
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn push_node_finish(&mut self, id: NodeId, n: Node, shape: u128, fixed: bool, partial: bool, marked: bool, vars: u8) -> NodeId {
        self.var_mask.push(vars);
        let domain = self.domains.node(n);
        self.domains.of.push(domain);
        self.nodes.push(n);
        self.flags.push(if fixed { FIXED } else { 0 } | if partial { PARTIAL } else { 0 } | if marked { MARKED } else { 0 });
        self.shapes.push(shape);
        id
    }

    /// What `var_mask` holds of a node, `VAR_UNKNOWN` past it.
    pub(super) fn vars(&self, n: NodeId) -> u8 {
        self.var_mask.get(n as usize).map_or(super::VAR_UNKNOWN, |v| v & !super::WRITTEN)
    }

    pub fn constant(&mut self, v: f64) -> NodeId {
        self.note(v, wild(v));
        self.number(v)
    }

    pub(super) fn number(&mut self, v: f64) -> NodeId {
        let v = if v == 0.0 { 0.0 } else { v };
        let slot = if v == 0.0 {
            Some(0)
        } else if v == 1.0 {
            Some(1)
        } else if v == -1.0 {
            Some(2)
        } else {
            None
        };
        if let Some(s) = slot {
            let cached = self.quick.0[s];
            if cached != u32::MAX {
                return cached;
            }
            let id = self.intern_value(Node::Const(v));
            self.quick.0[s] = id;
            return id;
        }
        self.intern_value(Node::Const(v))
    }

    /// A 0 floats lost as -0 has bits that are not 0's.
    pub fn note(&self, v: f64, outside: bool) {
        use std::sync::atomic::Ordering::Relaxed;
        if outside {
            let _ = self.wild.compare_exchange(0, if v == 0.0 { (-0.0f64).to_bits() } else { v.to_bits() }, Relaxed, Relaxed);
        }
    }

    pub fn wild(&self) -> Option<f64> {
        let b = self.wild.load(std::sync::atomic::Ordering::Relaxed);
        (b != 0).then(|| f64::from_bits(b))
    }

    pub fn own(&mut self, v: f64) -> NodeId {
        let made = self.nodes.len() as NodeId;
        let id = self.number(v);
        if wild(v) && !self.flagged(id, OWNED) {
            self.flags[id as usize] |= OWNED;
            self.owned_late += u32::from(id < made);
        }
        id
    }

    /// What decides a fold besides the nodes it reads: nodes are never changed once
    /// made, save owned (`own`), so the same work under the same rules makes the same
    /// node, and can be kept where it left them so.
    pub fn rules(&self) -> (bool, u32) {
        (self.strict, self.owned_late)
    }

    pub(super) fn folded(&mut self, v: f64, args: &[NodeId], vals: &[f64], scales: bool) -> NodeId {
        if args.iter().all(|&a| self.flagged(a, OWNED)) {
            return self.own(v);
        }
        self.note(v, lost(v, vals, scales));
        self.number(v)
    }

    pub fn var_node(&self, v: Var) -> Option<NodeId> {
        self.indexed(Key::Var(v))
    }

    pub fn var(&mut self, v: Var) -> NodeId {
        let slot = match v {
            Var::X => Some(3),
            Var::Y => Some(4),
            Var::Z => Some(5),
            Var::T => Some(6),
            Var::Param(_) => None,
        };
        if let Some(s) = slot {
            let cached = self.quick.0[s];
            if cached != u32::MAX {
                return cached;
            }
            let id = self.intern_value(Node::Var(v));
            self.quick.0[s] = id;
            return id;
        }
        self.intern_value(Node::Var(v))
    }

    /// Made a marker before anything reads it, so every node that does is marked.
    pub fn marker(&mut self, k: u32) -> NodeId {
        debug_assert!(self.indexed(Key::Var(Var::Param(k))).is_none(), "param {k} was read before it was a marker");
        self.markers.insert(k);
        self.var(Var::Param(k))
    }

    pub fn fixed_scalar(&self, id: NodeId) -> bool {
        self.flagged(id, FIXED)
    }

    pub fn as_const(&self, id: NodeId) -> Option<f64> {
        if self.domains.of[id as usize] != 0 {
            return None;
        }
        self.constant_value(id)
    }

    /// Use `as_const` when replacing a design expression with a number.
    pub fn constant_value(&self, id: NodeId) -> Option<f64> {
        match self.nodes[id as usize] {
            Node::Const(v) => Some(v),
            _ => None,
        }
    }

    /// A constant that is its float and no more: not a number known more exactly, nor one that reads anything.
    pub fn float(&self, id: NodeId) -> Option<f64> {
        self.as_const(id).filter(|_| !self.flagged(id, super::EXACT | super::REAL))
    }

    /// Constants fold, except into an undefined case: that stays an operation, so it
    /// is reported where a value depends on it, not where it is discarded.
    pub fn un(&mut self, op: UnOp, a: NodeId) -> NodeId {
        let value = self.un_value(op, self.numeric(a));
        self.keeping_inputs(value, &[a])
    }

    /// Where one reads x, y, z or t, an exact 0: 1e16 + (x - x + 0.5) less 1e16 is
    /// 0.5, not 1e16 less 1e16 in floats.
    fn zero_of(&mut self, of: &[NodeId]) -> NodeId {
        match of.iter().all(|&n| self.flagged(n, FIXED)) {
            true => self.constant(0.0),
            false => self.exact_number(0.0),
        }
    }

    pub(super) fn hides(&self, n: NodeId) -> bool {
        let f = self.flags[n as usize];
        let lacking = f & (FIXED | PARTIAL) == FIXED | PARTIAL;
        if lacking && !self.strict {
            self.dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        f & MARKED != 0 || (self.strict && lacking)
    }

    /// Whether what was made since it last said the same is as `strict` would have made it.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// `roots` say where something is, not how a field runs: a root of a negative in
    /// them, or arithmetic on infinity, has no result (`is_number`), through every
    /// rewrite. `since`: how many nodes there were before they were made.
    pub fn read_as_numbers(&mut self, roots: &[NodeId], since: usize) {
        let mut stack = roots.to_vec();
        let mut seen = super::HashSet::default();
        while let Some(n) = stack.pop() {
            let node = self.nodes[n as usize];
            if matches!(node, Node::Const(_) | Node::Var(_)) || !seen.insert(n) {
                continue;
            }
            let (ch, k) = node.children();
            if self.vars(n) & super::VAR_SPATIAL == 0 && self.may_be_no_number(node) {
                self.mark_number(n, since);
            }
            stack.extend(&ch[..k]);
        }
    }

    fn may_be_no_number(&self, node: Node) -> bool {
        let infinite = |n: NodeId| match self.nodes[n as usize] {
            Node::Const(v) => v.is_infinite(),
            Node::Un(UnOp::Exp, _) => true,
            _ => self.flagged(n, PARTIAL),
        };
        match node {
            Node::Un(op, a) => op == UnOp::Sqrt || infinite(a),
            Node::Bin(_, a, b) => infinite(a) || infinite(b),
            _ => false,
        }
    }

    fn mark_number(&mut self, n: NodeId, since: usize) {
        for n in [n, self.numeric(n)] {
            if !self.flagged(n, NUMBER) {
                self.flags[n as usize] |= NUMBER;
                self.owned_late += u32::from((n as usize) < since);
            }
        }
    }

    /// What `make` makes of a node rewritten: a number still, if it was one.
    pub(super) fn as_was(&mut self, was: NodeId, make: impl FnOnce(&mut Self) -> NodeId) -> NodeId {
        if !self.is_number(was) {
            return make(self);
        }
        let (strict, since) = (std::mem::replace(&mut self.strict, true), self.nodes.len());
        let n = make(self);
        self.strict = strict;
        if self.may_be_no_number(self.nodes[n as usize]) {
            self.mark_number(n, since);
        }
        n
    }

    pub fn is_number(&self, n: NodeId) -> bool {
        self.flagged(n, NUMBER)
    }

    pub fn may_lack_a_result(&self, n: NodeId) -> bool {
        self.flagged(n, PARTIAL)
    }

    pub(super) fn un_value(&mut self, op: UnOp, a: NodeId) -> NodeId {
        if let Some(v) = self.constant_value(a)
            && undefined_un(op, v).is_none()
            && !(self.strict && op == UnOp::Sqrt && self.negative(a))
        {
            if self.is_exact(a) {
                if let Some(x) = exact_un(op, v) {
                    return self.exact_number(x);
                }
                let band = crate::interval::un(op, crate::interval::I::point(v));
                if let Some(n) = self.exact_band(band, un_f64(op, v), Node::Un(op, a)) {
                    return n;
                }
                let a = self.real(a);
                return self.intern(Node::Un(op, a));
            }
            let r = self.folded(un_f64(op, v), &[a], &[v], matches!(op, UnOp::Square | UnOp::Exp));
            return self.fold_real(r, Ok(op), &[a]).unwrap_or(r);
        }
        match (op, self.nodes[a as usize]) {
            (UnOp::Neg, Node::Un(UnOp::Neg, inner)) => return inner,
            (UnOp::Abs, Node::Un(UnOp::Abs, _)) => return a,
            _ => {}
        }
        self.intern(Node::Un(op, a))
    }

    pub fn bin(&mut self, op: BinOp, a: NodeId, b: NodeId) -> NodeId {
        let value = self.bin_value(op, self.numeric(a), self.numeric(b));
        self.keeping_inputs(value, &[a, b])
    }

    pub(super) fn bin_value(&mut self, op: BinOp, a: NodeId, b: NodeId) -> NodeId {
        use BinOp::*;
        let (ca, cb) = (self.constant_value(a), self.constant_value(b));
        let (ea, eb) = (self.is_exact(a), self.is_exact(b));
        if let (Some(x), Some(y)) = (ca, cb) {
            if (ea || eb) && !self.no_float(a) && !self.no_float(b) && undefined_bin(op, x, y).is_none() {
                // Arithmetic on a term of x, y, z or t: exact, or the band its rounding leaves.
                if let Some(v) = exact_bin(op, x, y) {
                    return self.exact_number(v);
                }
                let (band, _) = crate::interval::bin(op, crate::interval::I::point(x), crate::interval::I::point(y));
                if let Some(n) = self.exact_band(band, bin_f64(op, x, y), Node::Bin(op, a, b)) {
                    return n;
                }
                let a = self.real(a);
                return self.intern(Node::Bin(op, a, b));
            }
            return match undefined_bin(op, x, y) {
                None => {
                    let r = self.folded(bin_f64(op, x, y), &[a, b], &[x, y], matches!(op, Mul | Div | Pow | Emax));
                    self.fold_real(r, Err(op), &[a, b]).unwrap_or(r)
                }
                Some(_) => self.intern(Node::Bin(op, a, b)),
            };
        }
        // An exact 0 adds nothing and keeps what it meets real; an exact constant beside
        // a param reads it as a real number, so floats never decide their sum.
        let (za, zb) = (ea && ca == Some(0.0), eb && cb == Some(0.0));
        match op {
            Add | Sub if zb => return self.real(a),
            Add if za => return self.real(b),
            Sub if za => {
                let b = self.real(b);
                return self.un(UnOp::Neg, b);
            }
            Mul if (za && !self.hides(b)) || (zb && !self.hides(a)) => return if za { a } else { b },
            _ => {}
        }
        let (a, b) = match (ea, eb) {
            (true, false) if self.flagged(b, FIXED) => (a, self.real(b)),
            (false, true) if self.flagged(a, FIXED) => (self.real(a), b),
            _ => (a, b),
        };
        // Keep folded fractions exact across motion scales, offsets, and clamps.
        let (a, b) = (self.motion_fraction(a, b), self.motion_fraction(b, a));
        // An inexact constant is no identity: times a written 1.00000000000000001 is not the number itself.
        let plain = |n: NodeId| self.constant_value(n).filter(|_| !self.flagged(n, REAL));
        let (ca, cb) = (plain(a), plain(b));
        match op {
            Add => {
                if ca == Some(0.0) {
                    return b;
                }
                if cb == Some(0.0) {
                    return a;
                }
            }
            Sub => {
                if cb == Some(0.0) {
                    return a;
                }
                if ca == Some(0.0) {
                    return self.un(UnOp::Neg, b);
                }
                if a == b && !self.hides(a) {
                    return self.zero_of(&[a]);
                }
            }
            Mul => {
                if ca == Some(1.0) {
                    return b;
                }
                if cb == Some(1.0) {
                    return a;
                }
                if ca == Some(0.0) && !self.hides(b) {
                    return self.zero_of(&[b]);
                }
                if cb == Some(0.0) && !self.hides(a) {
                    return self.zero_of(&[a]);
                }
                if ca == Some(-1.0) {
                    return self.un(UnOp::Neg, b);
                }
                if cb == Some(-1.0) {
                    return self.un(UnOp::Neg, a);
                }
            }
            Div => {
                if cb == Some(1.0) {
                    return a;
                }
            }
            Min | Max => {
                if a == b {
                    return a;
                }
            }
            Pow => {
                if cb == Some(1.0) {
                    return a;
                }
                if cb == Some(2.0) {
                    return self.un(UnOp::Square, a);
                }
            }
            Atan2 | Emax => {}
        }
        // Commutative: operands ordered by their expressions' hashes (which read no
        // param's number), then by node (`tied`).
        let order = |n: NodeId| (self.shapes[n as usize], n);
        let (a, b) = if matches!(op, Add | Mul | Min | Max | Emax) && order(b) < order(a) { (b, a) } else { (a, b) };
        self.intern(Node::Bin(op, a, b))
    }

    pub(crate) fn tied(&self, n: NodeId) -> bool {
        matches!(self.nodes[n as usize], Node::Bin(BinOp::Add | BinOp::Mul | BinOp::Min | BinOp::Max | BinOp::Emax, a, b) if a != b && self.shapes[a as usize] == self.shapes[b as usize])
    }

    pub fn select(&mut self, c: NodeId, a: NodeId, b: NodeId) -> NodeId {
        if let Some(v) = self.constant_value(c) {
            let below = self.stands_for(c).and_then(|e| e.ratio).map_or(v < 0.0, |r| r.n < 0);
            let chosen = if below { a } else { b };
            return self.keeping_inputs(chosen, &[c, chosen]);
        }
        let (nc, na, nb) = (self.numeric(c), self.numeric(a), self.numeric(b));
        // Either way the same, unless the condition reads a marker (`hides`).
        let value = if na == nb && !self.hides(nc) {
            na
        } else if (self.has_folded_fraction(na) || self.has_folded_fraction(nb))
            && [nc, na, nb].into_iter().any(|n| !self.flagged(n, FIXED) && self.value_depends_on(n, |var| matches!(var, Var::T | Var::Param(_))))
        {
            let (na, nb) = (self.recover_folded_fraction(na), self.recover_folded_fraction(nb));
            if na == nb && !self.hides(nc) { na } else { self.intern(Node::Select(nc, na, nb)) }
        } else {
            self.intern(Node::Select(nc, na, nb))
        };
        self.keeping_inputs(value, &[c, a, b])
    }

    pub fn tag_id(&self, name: &str) -> Option<u32> {
        self.tag_index.get(name).copied()
    }

    pub fn tag(&mut self, name: &str, a: NodeId) -> NodeId {
        let t = match self.tag_index.get(name) {
            Some(&i) => i,
            None => {
                let i = self.tag_names.len() as u32;
                let owned = name.to_string();
                self.tag_names.push(owned.clone());
                self.tag_index.insert(owned, i);
                i
            }
        };
        self.intern(Node::Tag(t, a))
    }

    pub fn name_param(&mut self, k: u32, name: &str) {
        let k = k as usize;
        if self.param_names.len() <= k {
            self.param_names.resize(k + 1, String::new());
        }
        self.param_names[k] = name.to_string();
    }

    pub fn tag_opaque(&mut self, name: &str, a: NodeId) -> NodeId {
        let n = self.tag(name, a);
        if let Node::Tag(t, _) = self.nodes[n as usize]
            && !self.opaque.contains(&t)
        {
            self.opaque.push(t);
        }
        n
    }

    /// A k that is not positive promises nothing.
    pub fn lipschitz(&mut self, a: NodeId, k: NodeId) -> NodeId {
        let value = if self.as_const(a).is_some() || self.as_const(k).is_some_and(|k| !(k > 0.0)) {
            a
        } else {
            let xyz = [Var::X, Var::Y, Var::Z].map(|v| self.var(v));
            let frame = self.intern(Node::Frame(xyz));
            self.intern(Node::Lipschitz(a, k, frame))
        };
        self.keeping_inputs(value, &[a, k])
    }

    pub fn add(&mut self, a: NodeId, b: NodeId) -> NodeId {
        self.bin(BinOp::Add, a, b)
    }
    pub fn sub(&mut self, a: NodeId, b: NodeId) -> NodeId {
        self.bin(BinOp::Sub, a, b)
    }
    pub fn mul(&mut self, a: NodeId, b: NodeId) -> NodeId {
        self.bin(BinOp::Mul, a, b)
    }
    pub fn max(&mut self, a: NodeId, b: NodeId) -> NodeId {
        self.bin(BinOp::Max, a, b)
    }
    pub fn min(&mut self, a: NodeId, b: NodeId) -> NodeId {
        self.bin(BinOp::Min, a, b)
    }
    pub fn neg(&mut self, a: NodeId) -> NodeId {
        self.un(UnOp::Neg, a)
    }

    pub fn corner_reach(&mut self, a: NodeId, b: NodeId, r: NodeId, guard: NodeId) -> NodeId {
        let (an, bn) = (self.numeric(a), self.numeric(b));
        let ci = self.intern_corner(an, bn);
        let coords = [Var::X, Var::Y, Var::Z].map(|v| self.var(v));
        let at = self.intern(Node::Frame(coords));
        let node = self.intern(Node::CornerReach(ci, r, guard, at));
        self.keeping_inputs(node, &[node, a, b])
    }

    pub(super) fn intern_corner(&mut self, a: NodeId, b: NodeId) -> u32 {
        if let Some(&ci) = self.corner_index.get(&(a, b)) {
            return ci;
        }
        let ci = self.corners.len() as u32;
        self.corners.push((a, b));
        self.corner_index.insert((a, b), ci);
        ci
    }
}
