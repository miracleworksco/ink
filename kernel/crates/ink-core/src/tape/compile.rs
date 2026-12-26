use super::instruction::{APART, FRAME, JUMP, KINDS, REMAINDER, SELECT, SLOPE, SPACE, TIME};
use super::program::{Opposite, UnitRemainder};
use super::{Ins, Op, Tape};
use crate::graph::{BinOp, Fingerprint, Graph, Node, NodeId, UnOp, Var};

static BUILT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A commutative operation's operands alike up to names (Graph::tied) by
/// `named_shape`, so the tape and its param numbering do not depend on which the
/// graph made first, nor where the model declared them.
fn ordered(g: &Graph, n: NodeId, memo: &mut rustc_hash::FxHashMap<NodeId, u128>) -> [NodeId; 3] {
    let (ch, _) = g.nodes[n as usize].children();
    if g.tied(n) && named_shape(g, ch[1], memo) < named_shape(g, ch[0], memo) { [ch[1], ch[0], 0] } else { ch }
}

fn named_shape(g: &Graph, n: NodeId, memo: &mut rustc_hash::FxHashMap<NodeId, u128>) -> u128 {
    let mut stack = vec![(n, false)];
    while let Some((m, operands_done)) = stack.pop() {
        if memo.contains_key(&m) {
            continue;
        }
        let node = g.nodes[m as usize];
        let (cs, k) = node.children();
        if !operands_done {
            stack.push((m, true));
            stack.extend(cs[..k].iter().filter(|c| !memo.contains_key(c)).map(|&c| (c, false)));
            continue;
        }
        let h = |c: NodeId| memo[&c];
        let mut f = Fingerprint::default();
        match node {
            Node::Var(Var::Param(p)) => match g.param_names.get(p as usize).filter(|s| !s.is_empty()) {
                Some(name) => f.word(1).str(name),
                None => f.word(2).word(p as u64),
            },
            Node::Tag(t, a) => f.word(3).str(&g.tag_names[t as usize]).key(h(a)),
            Node::Bin(op @ (BinOp::Add | BinOp::Mul | BinOp::Min | BinOp::Max | BinOp::Emax), a, b) => {
                let (x, y) = (h(a).min(h(b)), h(a).max(h(b)));
                f.word(4).word(op as u64).key(x).key(y)
            }
            _ => {
                f.word(5).key(g.shape(m));
                cs[..k].iter().for_each(|&c| _ = f.key(h(c)));
                &mut f
            }
        };
        memo.insert(m, f.value());
    }
    memo[&n]
}

impl Tape {
    /// So the tape of an expression is the same however the graph holding it was
    /// built, and whatever else it holds.
    pub fn new(g: &Graph, root: NodeId) -> Tape {
        Self::from_roots(g, &[root])
    }

    /// Like `Tape::many` for expressions in one graph. Compile their shared nodes once,
    /// keeping outputs in the order requested, including repeats.
    pub fn from_roots(g: &Graph, roots: &[NodeId]) -> Tape {
        Self::with_nodes(g, roots).0
    }

    /// The graph node behind each instruction, for what a tape does not keep: a
    /// constant's real value, a root read as a number.
    pub fn with_nodes(g: &Graph, roots: &[NodeId]) -> (Tape, Vec<NodeId>) {
        assert!(!roots.is_empty(), "a tape of none");
        let mut idx: rustc_hash::FxHashMap<NodeId, u32> = rustc_hash::FxHashMap::default();
        let mut ids: Vec<NodeId> = Vec::new();
        let mut memo: rustc_hash::FxHashMap<NodeId, u128> = rustc_hash::FxHashMap::default();
        let mut swapped: rustc_hash::FxHashSet<NodeId> = rustc_hash::FxHashSet::default();
        let mut stack: Vec<(NodeId, [NodeId; 3], usize)> = roots.iter().rev().map(|&r| (r, ordered(g, r, &mut memo), 0)).collect();
        while let Some((n, ch, k)) = stack.last_mut() {
            let count = g.nodes[*n as usize].children().1;
            if *k < count {
                let c = ch[*k];
                *k += 1;
                if !idx.contains_key(&c) {
                    stack.push((c, ordered(g, c, &mut memo), 0));
                }
            } else {
                let (n, ch) = (*n, *ch);
                stack.pop();
                if ch != g.nodes[n as usize].children().0 {
                    swapped.insert(n);
                }
                if let std::collections::hash_map::Entry::Vacant(e) = idx.entry(n) {
                    e.insert(ids.len() as u32);
                    ids.push(n);
                }
            }
        }
        let mut ssa = Vec::with_capacity(ids.len());
        let mut forms: Vec<std::sync::Arc<Tape>> = Vec::new();
        let mut form_index: rustc_hash::FxHashMap<NodeId, u32> = rustc_hash::FxHashMap::default();
        let mut form_of = |node: NodeId| {
            *form_index.entry(node).or_insert_with(|| {
                forms.push(std::sync::Arc::new(Tape::new(g, node)));
                (forms.len() - 1) as u32
            })
        };
        let mut grids: Vec<u32> = Vec::new();
        let mut grid = |gi: u32| match grids.iter().position(|&x| x == gi) {
            Some(k) => k as u32,
            None => {
                grids.push(gi);
                (grids.len() - 1) as u32
            }
        };
        let mut tags: Vec<u32> = Vec::new();
        for (i, &id) in ids.iter().enumerate() {
            let m = |n: NodeId| idx[&n];
            let out = i as u32;
            let ins = match g.nodes[id as usize] {
                Node::Const(v) => Ins { op: Op::Const(v), out, a: 0, b: 0, c: 0 },
                Node::Var(v) => Ins { op: Op::Var(v), out, a: 0, b: 0, c: 0 },
                Node::Un(o, a) => Ins { op: Op::Un(o), out, a: m(a), b: 0, c: 0 },
                Node::Bin(o, a, b) if swapped.contains(&id) => Ins { op: Op::Bin(o), out, a: m(b), b: m(a), c: 0 },
                Node::Bin(o, a, b) => Ins { op: Op::Bin(o), out, a: m(a), b: m(b), c: 0 },
                Node::Select(c, a, b) => Ins { op: Op::Select, out, a: m(c), b: m(a), c: m(b) },
                Node::Tag(t, a) => {
                    tags.push(t);
                    Ins { op: Op::Tag(t), out, a: m(a), b: 0, c: 0 }
                }
                Node::Grid(gi, mask, c) => Ins { op: Op::Grid(grid(gi), mask), out, a: m(c[0]), b: m(c[1]), c: m(c[2]) },
                Node::Read(gi, path, a, at) => {
                    let f = form_of(g.read_form_of(gi, path));
                    Ins { op: Op::Read, out, a: m(a), b: m(at), c: f }
                }
                Node::Lipschitz(a, k, f) => Ins { op: Op::Lipschitz, out, a: m(a), b: m(k), c: m(f) },
                Node::Frame(c) => Ins { op: Op::Frame, out, a: m(c[0]), b: m(c[1]), c: m(c[2]) },
                Node::Deriv(a, f, k) => Ins { op: Op::Deriv(k), out, a: m(a), b: m(f), c: 0 },
                Node::Real(a) => Ins { op: Op::Real, out, a: m(a), b: 0, c: 0 },
                Node::Within(l, h, v, id) => Ins { op: Op::Within(id), out, a: m(l), b: m(h), c: m(v) },
                Node::CornerReach(ci, r, guard, at) => {
                    let (a, b) = g.corners[ci as usize];
                    let (fa, fb) = (form_of(a), form_of(b));
                    Ins { op: Op::CornerReach(fa, fb), out, a: m(r), b: m(at), c: m(guard) }
                }
            };
            ssa.push(ins);
        }
        let (mut fixed, mut pmask, pread, plist) = Self::fixed_of(&ssa);
        let outputs = if roots.len() == 1 { Vec::new() } else { roots.iter().map(|r| idx[r]).collect() };
        let mut t = Self::from_outputs(ssa, outputs, &mut fixed, &mut pmask);
        (t.fixed, t.pmask, t.pread, t.plist) = (fixed, pmask, pread, plist);
        t.forms = forms;
        t.grids = grids.iter().map(|&gi| g.grids[gi as usize].clone()).collect();
        t.opaque = g.opaque.iter().copied().filter(|o| tags.contains(o)).collect();
        (t, ids)
    }

    /// Built whole from values: written a slice at a time it was read back wider
    /// than written, which stalled (a tenth of the Falcon swerve check's time).
    #[inline(always)]
    pub fn reads(ssa: &[Ins], i: usize) -> ([u32; 6], usize) {
        Self::reads_of(ssa, &ssa[i])
    }

    /// `reads` of an instruction not yet written: `ssa` holds those it reads.
    #[inline(always)]
    pub(crate) fn reads_of(ssa: &[Ins], ins: &Ins) -> ([u32; 6], usize) {
        // args() leaves 0 past its count, as the array's tail is.
        let ([a, b, c], k) = ins.args();
        match ins.op {
            Op::Read | Op::CornerReach(..) => {
                let ([x, y, z], _) = ssa[ins.b as usize].args();
                if k == 2 { ([a, b, x, y, z, 0], 5) } else { ([a, b, c, x, y, z], 6) }
            }
            _ => ([a, b, c, 0, 0, 0], k),
        }
    }

    #[inline(always)]
    pub(crate) fn strip_tags(ssa: &[Ins], mut j: u32) -> u32 {
        while let Op::Tag(_) = ssa[j as usize].op {
            j = ssa[j as usize].a;
        }
        j
    }

    pub(crate) fn strip_value(ssa: &[Ins], mut j: u32) -> u32 {
        while matches!(ssa[j as usize].op, Op::Tag(_) | Op::Real) {
            j = ssa[j as usize].a;
        }
        j
    }

    pub fn built() -> usize {
        BUILT.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(super) fn from_ssa(ssa: Vec<Ins>, outputs: Vec<u32>) -> Tape {
        let mut built = Built::with_capacity(ssa.len());
        ssa.iter().for_each(|ins| built.add(&ssa, ins, ins.op.kind()));
        built.finish(ssa, outputs)
    }

    pub(super) fn fixed_of(ssa: &[Ins]) -> (Vec<bool>, Vec<u64>, Vec<(u32, u32, u32)>, Vec<u32>) {
        let n = ssa.len();
        let (mut fixed, mut pmask) = (vec![false; n], vec![0u64; n]);
        for (i, ins) in ssa.iter().enumerate() {
            let (args, k) = ins.args();
            fixed[i] = match ins.op {
                Op::Const(_) | Op::Var(Var::Param(_)) => true,
                Op::Un(_) | Op::Bin(_) | Op::Select | Op::Tag(_) => args[..k].iter().all(|&a| fixed[a as usize]),
                Op::Var(_) | Op::Grid(..) | Op::Read | Op::Lipschitz | Op::Frame | Op::Deriv(_) | Op::Real | Op::Within(_) | Op::CornerReach(..) => false,
            };
            pmask[i] = match ins.op {
                Op::Var(Var::Param(p)) => 1 << (p % 64),
                _ if fixed[i] => args[..k].iter().fold(0, |m, &a| m | pmask[a as usize]),
                _ => 0,
            };
        }
        let (mut range, mut plist) = (vec![(0u32, 0u32); n], Vec::new());
        for (i, ins) in ssa.iter().enumerate().filter(|&(i, _)| fixed[i] && pmask[i] != 0) {
            let (args, k) = ins.args();
            let mut u: Vec<u32> = match ins.op {
                Op::Var(Var::Param(p)) => vec![p],
                _ => args[..k]
                    .iter()
                    .flat_map(|&a| {
                        let (s, l) = range[a as usize];
                        plist[s as usize..(s + l) as usize].iter().copied()
                    })
                    .collect(),
            };
            u.sort_unstable();
            u.dedup();
            range[i] = match args[..k].iter().map(|&a| range[a as usize]).find(|r| r.1 as usize == u.len()) {
                Some(r) => r,
                None => {
                    let start = plist.len() as u32;
                    plist.extend(&u);
                    (start, u.len() as u32)
                }
            };
        }
        let pread = (0..n).filter(|&i| range[i].1 > 0).map(|i| (i as u32, range[i].0, range[i].1)).collect();
        (fixed, pmask, pread, plist)
    }
}

/// What a tape's evaluators need read off its instructions, an instruction at a
/// time: simplifying a tape builds it as it keeps each, with no walk of its own.
/// Each op is read as its kind (`KINDS`), with no branch on it but for the rare
/// (a frame read, a min or max, a difference).
pub(super) struct Built {
    kinds: Vec<u8>,
    /// The last instruction to read each; one read by none, itself.
    last: Vec<u32>,
    /// Bit 0 reads x, y or z; bit 1 reads t.
    reads: Vec<u8>,
    order_of: Vec<u32>,
    apart: Vec<(u32, u32, bool)>,
    remainders: Vec<(u32, u32)>,
    unit_remainders: Vec<UnitRemainder>,
    opposites: Vec<Opposite>,
    jumps: Vec<u32>,
    abs: Vec<u32>,
    work: [usize; 3],
    spatial_minmax: u32,
    derivs: bool,
    has_trig: bool,
}

thread_local! {
    static BUILD_SCRATCH: std::cell::Cell<(Vec<u8>, Vec<u32>, Vec<u8>, Vec<u32>, Vec<u32>, Vec<u32>)> =
        const { std::cell::Cell::new((Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new())) };
}

impl Built {
    pub(super) fn with_capacity(n: usize) -> Built {
        let (mut kinds, mut last, mut reads, mut order_of, slot, free) = BUILD_SCRATCH.try_with(std::cell::Cell::take).unwrap_or_default();
        kinds.clear();
        kinds.reserve(n);
        last.clear();
        last.reserve(n);
        reads.clear();
        reads.reserve(n);
        order_of.clear();
        order_of.reserve(n);
        // Park `slot` and `free` back until `finish`.
        if slot.capacity() > 0 || free.capacity() > 0 {
            let _ = BUILD_SCRATCH.try_with(|c| c.set((Vec::new(), Vec::new(), Vec::new(), Vec::new(), slot, free)));
        }
        Built {
            kinds,
            last,
            reads,
            order_of,
            apart: Vec::new(),
            remainders: Vec::new(),
            unit_remainders: Vec::new(),
            opposites: Vec::new(),
            jumps: Vec::new(),
            abs: Vec::new(),
            work: [0; 3],
            spatial_minmax: 0,
            derivs: false,
            has_trig: false,
        }
    }

    /// The next instruction, `ins`, of kind `kind` (`Op::kind`), every one before it
    /// in `ssa` added already.
    #[inline(always)]
    pub(super) fn add(&mut self, ssa: &[Ins], ins: &Ins, kind: u8) {
        let i = self.last.len();
        let kd = KINDS[kind as usize];
        (0..3).for_each(|k| self.work[k] += kd.work[k] as usize);
        self.kinds.push(kind);
        self.last.push(i as u32);
        let f = kd.flags;
        self.reads.push((f & SPACE != 0) as u8 | ((f & TIME != 0) as u8) << 1);
        let r = if f & FRAME != 0 {
            let (args, k) = Tape::reads_of(ssa, ins);
            args[..k].iter().fold(self.reads[i], |r, &a| r | self.reads[a as usize])
        } else {
            // An operand past its count reads this instruction, as yet its own.
            let at = |j: usize, a: u32| if j < kd.args as usize { a as usize } else { i };
            self.reads[i] | self.reads[at(0, ins.a)] | self.reads[at(1, ins.b)] | self.reads[at(2, ins.c)]
        };
        self.reads[i] = r;
        // One switching in space alone is no jump along t or a param; one t moves
        // through space forks only where its branches meet on it (join::meet). Params
        // are left out: a jump costs every interval run its fast paths.
        if f & JUMP != 0 || f & SELECT != 0 && self.reads[ins.a as usize] != 1 {
            self.jumps.push(i as u32);
        }
        self.derivs |= f & SLOPE != 0;
        self.has_trig |= matches!(ins.op, Op::Un(UnOp::Sin | UnOp::Cos));
        if matches!(ins.op, Op::Un(UnOp::Abs)) {
            self.abs.push(i as u32);
        }
        let order = if f & APART != 0 {
            let order = Tape::apart_of_ins(ssa, ins).map(|(c, neg)| {
                self.apart.push((i as u32, c, neg));
                c
            });
            if order.is_none()
                && let Some(opp) = Tape::opposite_of_ins(ssa, i, ins)
            {
                self.opposites.push(opp);
            }
            let space = |a: u32| self.reads[a as usize] & 1 != 0;
            self.spatial_minmax += (order.is_none() && space(ins.a) && space(ins.b)) as u32;
            order
        } else if f & REMAINDER != 0 {
            let p = Tape::remainder_of_ins(ssa, ins).inspect(|&p| self.remainders.push((i as u32, p)));
            if p.is_none()
                && let Some(ur) = Tape::unit_remainder_of_ins(ssa, i, ins)
            {
                self.unit_remainders.push(ur);
            }
            p
        } else {
            None
        };
        self.order_of.push(order.unwrap_or(u32::MAX));
        if f & FRAME != 0 {
            let (args, k) = Tape::reads_of(ssa, ins);
            args[..k].iter().for_each(|&a| self.last[a as usize] = i as u32);
        } else {
            // An order is read as a third operand: a min or max has two.
            let (c, k) = (order.unwrap_or(ins.c), kd.args as usize + order.is_some() as usize);
            for (j, a) in [ins.a, ins.b, c].into_iter().enumerate() {
                self.last[if j < k { a as usize } else { i }] = i as u32;
            }
        }
    }

    pub(super) fn finish(self, ssa: Vec<Ins>, outputs: Vec<u32>) -> Tape {
        BUILT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Built { kinds, mut last, reads, order_of, mut apart, mut remainders, unit_remainders, opposites, jumps, abs, work, spatial_minmax, derivs, has_trig } = self;
        let n = ssa.len();
        debug_assert_eq!(last.len(), n);
        last[n - 1] = u32::MAX;
        outputs.iter().for_each(|&o| last[o as usize] = u32::MAX);

        // A value's slot is freed where it is last read, and the last freed taken
        // first. Free slots are a stack written at every operand, raised only by one
        // freed: no branch on which.
        let (_, _, _, _, mut slot, mut free) = BUILD_SCRATCH.try_with(std::cell::Cell::take).unwrap_or_default();
        slot.clear();
        slot.resize(n, 0);
        free.clear();
        free.resize(n + 8, 0);
        let mut top = 0usize;
        let mut nslots = 0u32;
        let mut code = ssa.clone();
        for i in 0..n {
            let kd = KINDS[kinds[i] as usize];
            let ins = &ssa[i];
            if kd.flags & FRAME != 0 {
                let (args, k) = Tape::reads(&ssa, i);
                for j in 0..k {
                    let a = args[j] as usize;
                    if last[a] == i as u32 && !args[..j].contains(&args[j]) {
                        free[top] = slot[a];
                        top += 1;
                    }
                }
            } else {
                let order = order_of[i];
                let has = order != u32::MAX;
                let args = [ins.a, ins.b, if has { order } else { ins.c }];
                let k = kd.args as usize + has as usize;
                for j in 0..3 {
                    let a = if j < k { args[j] as usize } else { i };
                    let once = (j < 1 || args[0] != args[j]) && (j < 2 || args[1] != args[j]);
                    free[top] = slot[a];
                    top += (j < k && once && last[a] == i as u32) as usize;
                }
            }
            let reuse = top > 0;
            let s = if reuse { free[top.saturating_sub(1)] } else { nslots };
            top -= reuse as usize;
            nslots += !reuse as u32;
            slot[i] = s;
            let c = &mut code[i];
            let k = kd.args as usize;
            let rename = |j: usize, a: u32| {
                let r = slot[if j < k { a as usize } else { 0 }];
                if j < k { r } else { a }
            };
            (c.a, c.b, c.c, c.out) = (rename(0, c.a), rename(1, c.b), rename(2, c.c), s);
        }
        for e in &mut apart {
            e.1 = slot[e.1 as usize];
            code[e.0 as usize].c = (e.1 << 2) | 1 | ((e.2 as u32) << 1);
        }
        for e in &mut remainders {
            e.1 = slot[e.1 as usize];
            code[e.0 as usize].c = e.1 + 1;
        }
        let mut slopes = Vec::new();
        if derivs {
            slopes = vec![false; n];
            for i in (0..n).rev() {
                if let Op::Deriv(k) = ssa[i].op
                    && k < 3
                {
                    slopes[ssa[i].b as usize] = true;
                }
                if slopes[i] {
                    let (args, k) = ssa[i].args();
                    args[..k].iter().for_each(|&a| slopes[a as usize] = true);
                }
            }
        }
        let rotations = if has_trig { Tape::find_rotations(&ssa) } else { Vec::new() };
        if n <= 65536 {
            let _ = BUILD_SCRATCH.try_with(|c| c.set((kinds, last, reads, order_of, slot, free)));
        }
        Tape {
            ssa,
            code,
            nslots: nslots as usize,
            grids: Vec::new(),
            opaque: Vec::new(),
            fixed: Vec::new(),
            pmask: Vec::new(),
            pread: Vec::new(),
            plist: Vec::new(),
            slopes,
            forms: Vec::new(),
            jumps,
            abs,
            joins: Default::default(),
            promises: Default::default(),
            axes: Default::default(),
            levels: Default::default(),
            meets: Default::default(),
            seams: Default::default(),
            apart,
            remainders,
            unit_remainders,
            opposites,
            rotations,
            work,
            spatial_minmax,
            outputs,
        }
    }
}
