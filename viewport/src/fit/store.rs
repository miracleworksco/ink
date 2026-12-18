//! A body's fitted boxes written out as the renderer reads them (`Dump`): each tree stored once,
//! each quadric and atom once, and each refused box's slope.

use super::algebra::{Form, Poly};
use super::boxes::Part;
use super::tree::Built;
use super::{BodyIn, InCell, Step};
use crate::ink_open::program::{Node, Program};
use crate::scene::{self, Dump, Fast};
use std::collections::HashMap;
use std::hash::BuildHasher;

/// A box's program as stored: a tree, or refused (marched by its slope).
#[derive(Clone, Copy)]
pub(super) enum Item<'a> {
    Tree(&'a Built),
    Refused,
}

fn quad_key(p: &Poly) -> Option<[u64; 10]> {
    (!p.iter().all(|&v| v == 0.0)).then(|| p.map(f64::to_bits))
}

type AtomKey = (u64, Option<[u64; 10]>, Option<[u64; 10]>);

fn atom_key(f: &Form) -> AtomKey {
    (f.k.to_bits(), quad_key(&f.p), if f.k != 0.0 { quad_key(&f.q) } else { None })
}

impl PartialEq for Item<'_> {
    fn eq(&self, o: &Self) -> bool {
        match (self, o) {
            (Item::Tree(a), Item::Tree(b)) => a.ops == b.ops && a.atoms.iter().map(atom_key).eq(b.atoms.iter().map(atom_key)),
            (Item::Refused, Item::Refused) => true,
            _ => false,
        }
    }
}
impl Eq for Item<'_> {}

impl std::hash::Hash for Item<'_> {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        match self {
            Item::Tree(t) => {
                h.write_u8(0);
                h.write(&t.ops);
                for f in &t.atoms {
                    h.write_u64(f.k.to_bits());
                    std::hash::Hash::hash(&quad_key(&f.p), h);
                    if f.k != 0.0 {
                        std::hash::Hash::hash(&quad_key(&f.q), h);
                    }
                }
            }
            Item::Refused => h.write_u8(1),
        }
    }
}

pub(super) fn built_hash(built: &Built) -> u64 {
    Fast.hash_one(Item::Tree(built))
}

/// A cell's slope bound: its formula's there, or where that has none (a box of two copies joined
/// has none of its own, across the seam), the formula's it was made from (repeat::slope).
pub(super) fn cell_slope(b: &BodyIn, c: &InCell) -> f32 {
    let (lo, hi) = (c.lo.map(f64::from), c.hi.map(f64::from));
    let own = if c.program != c.raw_program { steps_lipschitz(&b.programs[c.program as usize], lo, hi) } else { f64::NAN };
    let l = if own.is_finite() && own > 0.0 {
        own
    } else {
        let raw = &b.programs[c.raw_program as usize];
        let p = Program { code: raw.iter().map(|x| Node { op: x.op, a: x.a as usize, b: x.b as usize, c: x.c as usize, v: x.v }).collect() };
        crate::repeat::slope(&p, lo, hi)
    };
    l as f32
}

/// `Program::lipschitz` of the steps, over a thread's scratch.
pub(super) fn steps_lipschitz(s: &[Step], lo: [f64; 3], hi: [f64; 3]) -> f64 {
    use crate::compiled::{BINARY, UNARY};
    use ink_core::interval::{G, I, g_bin_into, g_select_into, g_set_const_range, g_un_into, lipschitz};
    thread_local! {
        static SCRATCH: std::cell::RefCell<Vec<G>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    SCRATCH.with(|v| {
        let mut v = v.borrow_mut();
        v.clear();
        v.resize(s.len(), G::constant(0.0));
        for (k, x) in s.iter().enumerate() {
            let (made, rest) = v.split_at_mut(k);
            let out = &mut rest[0];
            match x.op {
                0 => g_set_const_range(out, I::point(x.v)),
                4 => g_set_const_range(out, I::point(0.0)),
                1..=3 => *out = G::coordinate(I::new(lo[x.op as usize - 1], hi[x.op as usize - 1]), x.op as usize - 1),
                5..=14 => g_un_into(UNARY[x.op as usize - 5], &made[x.a as usize], out),
                15..=23 => g_bin_into(BINARY[x.op as usize - 15], &made[x.a as usize], &made[x.b as usize], out),
                24 => g_select_into(&made[x.a as usize], &made[x.b as usize], &made[x.c as usize], x.b == x.c, out),
                op => panic!("a step of kind {op} in a fitted body"),
            }
        }
        lipschitz(&v[s.len() - 1])
    })
}

pub(super) struct Store {
    full: u32,
    lo: [f32; 3],
    hi: [f32; 3],
    programs: Vec<scene::Program>,
    quads: Vec<scene::Quad>,
    atoms: Vec<scene::Atom>,
    atom_idx: Vec<u32>,
    ops: Vec<u8>,
    qmap: HashMap<[u64; 10], i32, Fast>,
    amap: HashMap<(i32, i32, u64), u32, Fast>,
    /// Each tree's programs by its hash (`Item`'s), compared with what is stored (`same`).
    made: HashMap<u64, Vec<u32>, Fast>,
    refused: Option<u32>,
    pub(super) cells: Vec<scene::Cell>,
}

impl Store {
    pub(super) fn new(b: &BodyIn) -> Store {
        Store {
            full: b.full,
            lo: b.lo,
            hi: b.hi,
            programs: Vec::new(),
            quads: Vec::new(),
            atoms: Vec::new(),
            atom_idx: Vec::new(),
            ops: Vec::new(),
            qmap: HashMap::default(),
            amap: HashMap::default(),
            made: HashMap::default(),
            refused: None,
            cells: Vec::with_capacity(b.cells.len()),
        }
    }

    fn quad(&mut self, p: &Poly) -> i32 {
        let Some(key) = quad_key(p) else { return -1 };
        let quads = &mut self.quads;
        *self.qmap.entry(key).or_insert_with(|| {
            quads.push(scene::Quad { c: *p });
            quads.len() as i32 - 1
        })
    }

    /// The stored tree `p` is `t`: its ops and its atoms' keys.
    fn same(&self, p: u32, t: &Built) -> bool {
        let g = &self.programs[p as usize];
        let quad = |q: i32| (q >= 0).then(|| self.quads[q as usize].c.map(f64::to_bits));
        g.closed == 3
            && g.count as usize == t.ops.len()
            && g.qcount as usize == t.atoms.len()
            && self.ops[g.offset as usize..][..t.ops.len()] == t.ops[..]
            && t.atoms.iter().zip(&self.atom_idx[g.qoffset as usize..]).all(|(f, &a)| {
                let a = &self.atoms[a as usize];
                atom_key(f) == (a.k.to_bits(), quad(a.p), quad(a.q))
            })
    }

    /// The one program every refused box shares (zeroed: the renderer marches it).
    fn refused(&mut self) -> u32 {
        let programs = &mut self.programs;
        *self.refused.get_or_insert_with(|| {
            programs.push(bytemuck::Zeroable::zeroed());
            programs.len() as u32 - 1
        })
    }

    /// The tree `t`'s program (its hash `h`, `built_hash`), stored where it is not yet.
    fn tree(&mut self, t: &Built, h: u64) -> u32 {
        if let Some(&p) = self.made.get(&h).and_then(|ps| ps.iter().find(|&&p| self.same(p, t))) {
            return p;
        }
        self.programs.push(scene::Program {
            offset: self.ops.len() as i32,
            count: t.ops.len() as i32,
            slots: 0,
            root: 0,
            qoffset: self.atom_idx.len() as i32,
            qcount: t.atoms.len() as i32,
            closed: 3,
        });
        self.ops.extend_from_slice(&t.ops);
        for f in &t.atoms {
            let a = scene::Atom { p: self.quad(&f.p), q: if f.k != 0.0 { self.quad(&f.q) } else { -1 }, k: f.k };
            let atoms = &mut self.atoms;
            self.atom_idx.push(*self.amap.entry((a.p, a.q, a.k.to_bits())).or_insert_with(|| {
                atoms.push(a);
                atoms.len() as u32 - 1
            }));
        }
        let p = self.programs.len() as u32 - 1;
        self.made.entry(h).or_default().push(p);
        p
    }

    /// Stores boxes fitted above the cell, in order; how many hold the surface.
    pub(super) fn push_fitted(&mut self, fitted: &[Part]) -> usize {
        let mut boxes = 0usize;
        for part in fitted {
            let t = &part.built;
            let program = match t.state {
                2 => continue,
                0 => self.refused(),
                _ => self.tree(t, built_hash(t)),
            };
            boxes += 1;
            self.cells.push(scene::Cell { lo: part.lo, hi: part.hi, program, lipschitz: 0.0 });
        }
        boxes
    }

    /// Each of a run's programs (an item and its hash) as stored.
    pub(super) fn number<'a>(&mut self, items: impl IntoIterator<Item = (Item<'a>, u64)>) -> Vec<u32> {
        items
            .into_iter()
            .map(|(item, h)| match item {
                Item::Refused => self.refused(),
                Item::Tree(t) => self.tree(t, h),
            })
            .collect()
    }

    pub(super) fn finish(mut self) -> Dump {
        // Drop deduplication hash maps before shrinking output Vecs so freed pages can be reused.
        drop(self.qmap);
        drop(self.amap);
        drop(self.made);
        self.cells.shrink_to_fit();
        self.programs.shrink_to_fit();
        self.quads.shrink_to_fit();
        self.atoms.shrink_to_fit();
        self.atom_idx.shrink_to_fit();
        self.ops.shrink_to_fit();
        let body = scene::Body { start: 0, count: self.cells.len() as u32, full: self.full, lo: self.lo, hi: self.hi };
        Dump {
            lo: self.lo,
            hi: self.hi,
            cell: 0.0,
            compiled: HashMap::new(),
            bodies: vec![body],
            instances: Vec::new(),
            cells: self.cells,
            programs: self.programs,
            quads: self.quads,
            atoms: self.atoms,
            atom_idx: self.atom_idx,
            ops: self.ops,
        }
    }
}
