//! A build's scratch, kept between builds: a thread's `Table`, lent from a body's `Tables` while
//! a fit lasts and given back after, so a long formula's grown lists are made once.

use super::super::Step;
use super::super::algebra::{Form, Poly, deg_of};
use super::{Dec, Fac, NO_Q, Node, One, Piece, Pp};
use std::cell::{Cell, RefCell};

#[derive(Default)]
pub struct Table {
    pub(super) pp: Pp,
    pub(super) cur: Vec<Piece>,
    pub(super) spare: Lists,
    /// The cell is a stand-in's (`Options::rough`).
    pub(in crate::fit) rough: bool,
    pub(in crate::fit) bounds: crate::fit::shorten::Bounds,
    /// Formulas done with, for their room.
    pub(in crate::fit) formulas: Vec<Vec<Step>>,
}
#[derive(Default)]
pub(super) struct Lists {
    pub(super) decs: Vec<Dec>,
    pub(super) fac_pool: Vec<i32>,
    pub(super) jets: Vec<Poly>,
    pub(super) qs: Vec<Poly>,
    pub(super) facs: Vec<Fac>,
    pub(super) x: Vec<Piece>,
    pub(super) nodes: Vec<Node>,
    pub(super) node_map: std::collections::HashMap<(u8, i32, i32), i32, ink_core::hash::MixHash>,
    pub(super) out_atoms: Vec<Form>,
    /// Each of `out_atoms`' bits, as `neg` looks an atom up among them.
    pub(super) out_bits: Vec<[u64; 21]>,
    pub(super) memo: Vec<i32>,
    pub(super) seen: Vec<bool>,
    pub(super) forced: Vec<bool>,
    pub(super) outer: RefCell<Vec<[f64; 27]>>,
    pub(super) outer_axes: RefCell<Vec<u8>>,
    pub(super) inner: RefCell<Vec<[f64; 64]>>,
    pub(super) inner_axes: RefCell<Vec<u8>>,
    pub(super) sample_stack: RefCell<Vec<u32>>,
    pub(super) pt: RefCell<[[f64; 3]; 27]>,
    pub(super) pt_ready: Cell<bool>,
    pub(super) truth_vals: Vec<[f64; 27]>,
    pub(super) truth_axes: Vec<u8>,
    pub(super) need_jet: Vec<bool>,
    pub(super) vis: Vec<bool>,
    pub(super) btodo: Vec<i32>,
    pub(super) bat: Vec<i32>,
    pub(super) bslot: Vec<i32>,
    pub(super) bval: Vec<[u64; 4]>,
    pub(super) todo: Vec<usize>,
    pub(super) need: Vec<usize>,
    pub(super) d: Vec<Dec>,
    pub(super) da: Vec<Dec>,
    pub(super) db: Vec<Dec>,
    pub(super) sel_e: Vec<Dec>,
    pub(super) sel_wd: Vec<Dec>,
    pub(super) made0: Vec<Piece>,
    pub(super) made1: Vec<Piece>,
    pub(super) real: Vec<bool>,
    pub(super) rises: Vec<u8>,
}

impl Lists {
    pub(super) fn reset(&mut self, n: usize) {
        self.decs.clear();
        self.fac_pool.clear();
        self.jets.clear();
        self.qs.clear();
        self.facs.clear();
        self.x.clear();
        self.nodes.clear();
        self.nodes.extend([Node { kind: 0, a: 0, b: 0 }, Node { kind: 1, a: 0, b: 0 }]);
        if !self.node_map.is_empty() {
            self.node_map.clear();
        }
        self.out_atoms.clear();
        self.out_bits.clear();
        self.memo.clear();
        self.memo.resize(2 * n, -1);
        self.seen.clear();
        self.seen.resize(n, false);
        self.forced.clear();
        self.forced.resize(2 * n, false);
        self.outer.get_mut().clear();
        self.outer_axes.get_mut().clear();
        self.inner.get_mut().clear();
        self.inner_axes.get_mut().clear();
        self.pt_ready.set(false);
        self.todo.clear();
        self.need.clear();
    }

    #[inline(always)]
    pub(super) fn q_of(&self, o: &One) -> &Poly {
        static ZERO: Poly = [0.0; 10];
        if o.q_idx == NO_Q { &ZERO } else { &self.qs[o.q_idx as usize] }
    }

    #[inline(always)]
    pub(super) fn push_q(&mut self, q: Poly) -> u32 {
        let id = self.qs.len() as u32;
        self.qs.push(q);
        id
    }

    #[inline(always)]
    pub(super) fn form_of(&self, o: &One) -> Form {
        Form { p: o.p, q: *self.q_of(o), k: o.k }
    }

    #[inline(always)]
    pub(super) fn one_from_form(&mut self, f: Form) -> One {
        let q_idx = if f.k != 0.0 { self.push_q(f.q) } else { NO_Q };
        One { p: f.p, k: f.k, q_idx, deg: deg_of(&f.p), jet: false, bad: false }
    }

    #[inline(always)]
    pub(super) fn decs_of(&self, p: &Piece) -> &[Dec] {
        &self.decs[p.d_off as usize..(p.d_off + p.d_len) as usize]
    }

    #[inline(always)]
    pub(super) fn push_decs(&mut self, ds: &[Dec]) -> (u32, u32) {
        if ds.is_empty() {
            return (0, 0);
        }
        let off = self.decs.len() as u32;
        self.decs.extend_from_slice(ds);
        (off, ds.len() as u32)
    }

    #[inline(always)]
    pub(super) fn facs_of(&self, p: &Piece) -> &[i32] {
        &self.fac_pool[p.fac_off as usize..(p.fac_off + p.fac_len) as usize]
    }

    #[inline(always)]
    pub(super) fn push_facs(&mut self, fs: &[i32]) -> (u32, u32) {
        if fs.is_empty() {
            return (0, 0);
        }
        let off = self.fac_pool.len() as u32;
        self.fac_pool.extend_from_slice(fs);
        (off, fs.len() as u32)
    }

    #[inline(always)]
    pub(super) fn jet_of(&self, p: &Piece) -> &Poly {
        static ZERO: Poly = [0.0; 10];
        if p.j_idx == u32::MAX { &ZERO } else { &self.jets[p.j_idx as usize] }
    }

    #[inline(always)]
    pub(super) fn push_jet(&mut self, j: Poly) -> u32 {
        let id = self.jets.len() as u32;
        self.jets.push(j);
        id
    }
}
/// (Boxed: a table is some kilobytes, and every thread's cut asks for one, one at a time.)
#[derive(Default)]
#[allow(clippy::vec_box)]
pub struct Tables(pub(super) std::sync::Mutex<Vec<Box<Table>>>);

impl Tables {
    pub fn lend(&self) -> Lent<'_> {
        let kept = self.0.lock().unwrap_or_else(|e| e.into_inner()).pop();
        Lent { tables: self, t: Some(kept.unwrap_or_default()) }
    }
}

pub struct Lent<'a> {
    tables: &'a Tables,
    /// (None once given back.)
    t: Option<Box<Table>>,
}

impl std::ops::Deref for Lent<'_> {
    type Target = Table;
    fn deref(&self) -> &Table {
        self.t.as_ref().expect("lent")
    }
}

impl std::ops::DerefMut for Lent<'_> {
    fn deref_mut(&mut self) -> &mut Table {
        self.t.as_mut().expect("lent")
    }
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        if let Some(t) = self.t.take() {
            self.tables.0.lock().unwrap_or_else(|e| e.into_inner()).push(t);
        }
    }
}
