//! A graph written in blocks and read again on several threads (`crate::save`): its nodes packed, each
//! child by how far back it stands; its index made again. One that samples a grid is not written: a grid is known
//! by where it stands, and read back it would be another.

use super::index::{self, NodeIndex, Slots};
use super::motion::Domains;
use super::shapes::Shapes;
use super::{ALIAS, BinOp, EXACT, Graph, Node, NodeId, Quick, REAL, UnOp, Var, WRITTEN};
use crate::save::{Loader, Save, Saver, threads};
use std::mem::MaybeUninit;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

pub(super) const BLOCK: usize = 1 << 15;
/// The first block's place among the parts: its sizes stand first, then all but its arrays.
const BLOCKS: usize = 2;
/// Of node kinds (`put`): the operations of one operand and of two, each at its `index`.
const UN: u8 = 16;
const BIN: u8 = 32;

/// A small whole number: seven bits a byte, the last under 0x80.
#[inline]
fn number(out: &mut Vec<u8>, mut n: u32) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

/// Node `id`, packed. None where a child does not stand before it.
fn put(out: &mut Vec<u8>, id: NodeId, n: Node) -> Option<()> {
    let (kind, first, second) = match n {
        Node::Const(_) => (0, None, None),
        Node::Var(Var::X) => (1, None, None),
        Node::Var(Var::Y) => (2, None, None),
        Node::Var(Var::Z) => (3, None, None),
        Node::Var(Var::T) => (4, None, None),
        Node::Var(Var::Param(k)) => (5, Some(k), None),
        Node::Un(op, _) => (UN + op.index() as u8, None, None),
        Node::Bin(op, ..) => (BIN + op.index() as u8, None, None),
        Node::Select(..) => (6, None, None),
        Node::Tag(t, _) => (7, Some(t), None),
        Node::Grid(g, m, _) => (8, Some(g), Some(m as u32)),
        Node::Read(g, p, ..) => (9, Some(g), Some(p)),
        Node::Lipschitz(..) => (10, None, None),
        Node::Frame(_) => (11, None, None),
        Node::Deriv(_, _, k) => (12, Some(k as u32), None),
        Node::Real(_) => (13, None, None),
        Node::Within(..) => (14, None, None),
        Node::CornerReach(ci, ..) => (15, Some(ci), None),
    };
    out.push(kind);
    first.into_iter().chain(second).for_each(|k| number(out, k));
    match n {
        Node::Const(v) => out.extend_from_slice(&v.to_bits().to_le_bytes()),
        Node::Within(.., of) => out.extend_from_slice(&of.to_le_bytes()),
        _ => {}
    }
    let (ch, k) = n.children();
    for &c in &ch[..k] {
        number(out, id.checked_sub(c).filter(|&back| back > 0)?);
    }
    Some(())
}

struct Packed<'a>(&'a [u8]);

impl Packed<'_> {
    #[inline]
    fn byte(&mut self) -> Option<u8> {
        let (&b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(b)
    }
    #[inline]
    fn number(&mut self) -> Option<u32> {
        let (mut n, mut at) = (0u32, 0);
        loop {
            let b = self.byte()?;
            n |= ((b & 0x7f) as u32).checked_shl(at)?;
            if b < 0x80 {
                return Some(n);
            }
            at += 7;
        }
    }
    #[inline]
    fn word(&mut self) -> Option<u64> {
        let (w, rest) = self.0.split_first_chunk::<8>()?;
        self.0 = rest;
        Some(u64::from_le_bytes(*w))
    }
    #[inline]
    fn node(&mut self, id: NodeId) -> Option<Node> {
        let kind = self.byte()?;
        let c = |me: &mut Self| me.number().filter(|&back| back > 0).and_then(|back| id.checked_sub(back));
        Some(match kind {
            0 => Node::Const(f64::from_bits(self.word()?)),
            1 => Node::Var(Var::X),
            2 => Node::Var(Var::Y),
            3 => Node::Var(Var::Z),
            4 => Node::Var(Var::T),
            5 => Node::Var(Var::Param(self.number()?)),
            6 => Node::Select(c(self)?, c(self)?, c(self)?),
            7 => Node::Tag(self.number()?, c(self)?),
            8 => Node::Grid(self.number()?, self.number()? as u8, [c(self)?, c(self)?, c(self)?]),
            9 => Node::Read(self.number()?, self.number()?, c(self)?, c(self)?),
            10 => Node::Lipschitz(c(self)?, c(self)?, c(self)?),
            11 => Node::Frame([c(self)?, c(self)?, c(self)?]),
            12 => {
                let k = self.number()? as u8;
                Node::Deriv(c(self)?, c(self)?, k)
            }
            13 => Node::Real(c(self)?),
            14 => {
                let of = self.word()?;
                Node::Within(c(self)?, c(self)?, c(self)?, of)
            }
            15 => Node::CornerReach(self.number()?, c(self)?, c(self)?, c(self)?),
            BIN.. => Node::Bin(*BinOp::ALL.get((kind - BIN) as usize)?, c(self)?, c(self)?),
            UN.. => Node::Un(*UnOp::ALL.get((kind - UN) as usize)?, c(self)?),
        })
    }
}

/// Whether a node with these flags and variables is found by its key (`intern_value`), not kept apart.
fn indexed((flags, vars): (&u8, &u8)) -> bool {
    flags & (EXACT | REAL | ALIAS) == 0 && vars & WRITTEN == 0
}

/// A block's place in each of the graph's arrays.
struct Room<'a> {
    first: usize,
    nodes: &'a mut [MaybeUninit<Node>],
    shapes: &'a mut Vec<u128>,
    domains: &'a mut [MaybeUninit<u32>],
    flags: &'a mut [MaybeUninit<u8>],
    vars: &'a mut [MaybeUninit<u8>],
}

impl Room<'_> {
    /// Every place in it written, or None. `found`: each indexed node's word in the index, by the part of `slots` it is in.
    fn fill(self, bytes: &[u8], slots: &Slots, found: &mut [Vec<u64>]) -> Option<()> {
        let n = self.nodes.len();
        let mut p = Packed(bytes);
        for (i, at) in self.nodes.iter_mut().enumerate() {
            at.write(p.node((self.first + i) as NodeId)?);
        }
        self.domains.iter_mut().for_each(|d| _ = d.write(0));
        for _ in 0..p.number()? {
            let i = p.number()? as usize;
            self.domains.get_mut(i)?.write(p.number()?);
        }
        let (flags, rest) = p.0.split_at_checked(n)?;
        let (vars, shapes) = rest.split_at_checked(n)?;
        let (shapes, []) = shapes.as_chunks::<16>() else { return None };
        if shapes.len() != n {
            return None;
        }
        self.flags.iter_mut().zip(flags).for_each(|(at, &b)| _ = at.write(b));
        self.vars.iter_mut().zip(vars).for_each(|(at, &b)| _ = at.write(b));
        self.shapes.extend(shapes.iter().copied().map(u128::from_le_bytes));
        for (i, (node, made)) in self.nodes.iter().zip(flags.iter().zip(vars)).enumerate() {
            if indexed(made) {
                // SAFETY: each of `self.nodes` was written above.
                let node = unsafe { node.assume_init_read() };
                let word = index::word(index::hash(&Graph::key_of(node)), (self.first + i) as NodeId);
                found[slots.part(word)].push(word);
            }
        }
        Some(())
    }
}

impl Graph {
    /// This graph in parts, each to be given back by its place (`load`). None: it holds what cannot be read back.
    pub fn save(&self) -> Option<Vec<Vec<u8>>> {
        let n = self.nodes.len();
        let Domains { of, has_drives, sets, ids: _, original, aliases } = &self.domains;
        let whole = [self.shapes.len(), self.flags.len(), self.var_mask.len(), of.len()].iter().all(|&l| l == n);
        if !whole || !self.grids.is_empty() || self.flags.iter().zip(&self.var_mask).filter(|&made| indexed(made)).count() != self.index.len() {
            return None;
        }
        let mut w = Saver::new(&());
        let w = &mut w;
        (n, self.index.len()).save(w);
        let sizes = w.done().ok()?;
        (self.quick.0, self.strict, self.owned_late, self.wild.load(Relaxed)).save(w);
        crate::saved!(to w; self.exact_index, self.inexact_index, self.reals, self.markers, self.stood_for, self.written);
        crate::saved!(to w; has_drives, sets, original, aliases);
        crate::saved!(to w; self.tag_names, self.param_names, self.opaque, self.corners);
        self.substs.save(w);
        let made: Vec<(NodeId, Node)> = self.constructions.iter().map(|(&k, &v)| (k, v)).collect();
        let mut packed = Vec::new();
        // What a node was made as may read nodes made after it: packed as past them all.
        made.iter().try_for_each(|&(_, node)| put(&mut packed, n as NodeId, node))?;
        made.iter().map(|m| m.0).collect::<Vec<_>>().save(w);
        w.bytes(&packed);
        let maps = w.done().ok()?;
        let next = AtomicUsize::new(0);
        let blocks = n.div_ceil(BLOCK);
        let made = threads(blocks, || {
            let mut mine = Vec::new();
            loop {
                let b = next.fetch_add(1, Relaxed);
                if b >= blocks {
                    return Some(mine);
                }
                let at = b * BLOCK..n.min((b + 1) * BLOCK);
                let mut out = Vec::with_capacity(at.len() * 28);
                self.nodes[at.clone()].iter().enumerate().try_for_each(|(i, &node)| put(&mut out, (at.start + i) as NodeId, node))?;
                let read = || of[at.clone()].iter().enumerate().filter(|d| *d.1 != 0);
                number(&mut out, read().count() as u32);
                read().for_each(|(i, &d)| (number(&mut out, i as u32), number(&mut out, d)).0);
                out.extend_from_slice(&self.flags[at.clone()]);
                out.extend_from_slice(&self.var_mask[at.clone()]);
                self.shapes.block(b).iter().for_each(|s| out.extend_from_slice(&s.to_le_bytes()));
                mine.push((b, out));
            }
        });
        let mut parts = vec![Vec::new(); blocks + BLOCKS];
        (parts[0], parts[1]) = (sizes, maps);
        for (b, out) in made.into_iter().collect::<Option<Vec<_>>>()?.into_iter().flatten() {
            parts[b + BLOCKS] = out;
        }
        Some(parts)
    }

    /// The graph whose `save` made these parts, each read where it is unpacked: `part` puts one in the bytes it is
    /// given, over what they held. None where one is not what was made. (Each thread reads into bytes of its own
    /// again and again: to take and free a megabyte a block costs more than to unpack it, every thread waiting.)
    pub fn load(part: &(dyn Fn(usize, &mut Vec<u8>) -> Option<()> + Sync)) -> Option<Graph> {
        let mut sizes = Vec::new();
        part(0, &mut sizes)?;
        let (n, found) = <(usize, usize)>::load(&mut Loader::new(&sizes, &()))?;
        NodeId::try_from(n).ok()?;
        std::thread::scope(|s| {
            let arrays = s.spawn(|| Graph::arrays(n, found, part));
            let mut g = Graph::default();
            let mut maps = Vec::new();
            part(1, &mut maps)?;
            g.maps(n, &maps)?;
            let made = arrays.join().ok()??;
            g.domains.of = made.domains.of;
            Some(Graph { nodes: made.nodes, shapes: made.shapes, flags: made.flags, var_mask: made.var_mask, index: made.index, ..g })
        })
    }

    /// All it holds but an entry for each node.
    fn maps(&mut self, n: usize, bytes: &[u8]) -> Option<()> {
        let r = &mut Loader::new(bytes, &());
        let (quick, wild): (_, u64);
        (quick, self.strict, self.owned_late, wild) = Save::load(r)?;
        (self.quick, self.wild) = (Quick(quick), AtomicU64::new(wild));
        (self.exact_index, self.inexact_index, self.reals, self.markers) = Save::load(r)?;
        (self.stood_for, self.written) = Save::load(r)?;
        (self.domains.has_drives, self.domains.sets, self.domains.original, self.domains.aliases) = Save::load(r)?;
        self.domains.ids = self.domains.sets.iter().enumerate().map(|(i, s)| (s.clone(), i as u32 + 1)).collect();
        (self.tag_names, self.param_names, self.opaque, self.corners) = Save::load(r)?;
        self.tag_index = self.tag_names.iter().enumerate().map(|(i, t)| (t.clone(), i as u32)).collect();
        self.corner_index = self.corners.iter().enumerate().map(|(i, &c)| (c, i as u32)).collect();
        self.substs = Save::load(r)?;
        let made = Vec::<NodeId>::load(r)?;
        let mut packed = Packed(r.bytes()?);
        for id in made {
            self.constructions.insert(id, packed.node(n as NodeId)?);
        }
        (packed.0.is_empty() && r.is_done()).then_some(())
    }

    /// An entry for each of its `n` nodes, and its index of `found` of them.
    fn arrays(n: usize, found: usize, part: &(dyn Fn(usize, &mut Vec<u8>) -> Option<()> + Sync)) -> Option<Graph> {
        let mut g = Graph::default();
        g.nodes.reserve_exact(n);
        let blocks = n.div_ceil(BLOCK);
        let mut shapes = vec![Vec::new(); blocks];
        g.domains.of.reserve_exact(n);
        g.flags.reserve_exact(n);
        g.var_mask.reserve_exact(n);
        let arrays = (g.nodes.spare_capacity_mut()[..n].chunks_mut(BLOCK).zip(&mut shapes))
            .zip(g.domains.of.spare_capacity_mut()[..n].chunks_mut(BLOCK).zip(g.flags.spare_capacity_mut()[..n].chunks_mut(BLOCK)))
            .zip(g.var_mask.spare_capacity_mut()[..n].chunks_mut(BLOCK));
        let rooms = arrays.enumerate().map(|(b, (((nodes, shapes), (domains, flags)), vars))| Room { first: b * BLOCK, nodes, shapes, domains, flags, vars });
        let slots = Slots::holding(found);
        let rooms = Mutex::new(rooms);
        let words = threads(blocks, || {
            let mut words: Vec<Vec<u64>> = (0..slots.parts()).map(|_| Vec::with_capacity(found / slots.parts() / 4)).collect();
            let mut bytes = Vec::new();
            loop {
                let Some(room) = rooms.lock().unwrap_or_else(|e| e.into_inner()).next() else { return Some(words) };
                part(room.first / BLOCK + BLOCKS, &mut bytes)?;
                room.fill(&bytes, &slots, &mut words)?;
            }
        });
        let words = words.into_iter().collect::<Option<Vec<_>>>()?;
        g.shapes = Shapes::from_blocks(shapes);
        // SAFETY: each block filled its own places in all four, every one of them, or this returned above.
        unsafe {
            g.nodes.set_len(n);
            g.domains.of.set_len(n);
            g.flags.set_len(n);
            g.var_mask.set_len(n);
        }
        g.index = NodeIndex::of(&words, &slots);
        (g.index.len() == found).then_some(g)
    }
}
