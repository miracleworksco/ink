use super::{Ins, Op, Tape};
use crate::graph::BinOp;
use std::sync::Arc;

impl Tape {
    /// One tape reading what each of several does (over x, y, z alike): what they share, as a paint's channels
    /// share its wrapped lettering, is one instruction, run and narrowed once for all. Its outputs (`outputs`)
    /// are their values; its root sums them only so every pass keeps each live, and means nothing.
    pub fn many(tapes: &[&Tape]) -> Tape {
        assert!(!tapes.is_empty(), "a tape of none");
        if let [t] = tapes {
            return (*t).clone();
        }
        let (mut ssa, mut fixed, mut pmask) = (Vec::new(), Vec::new(), Vec::new());
        let (mut grids, mut forms, mut opaque): (Vec<Arc<crate::grid::GridData>>, Vec<Arc<Tape>>, Vec<u32>) = Default::default();
        let (mut pread, mut plist, mut lists) = (Vec::new(), Vec::new(), rustc_hash::FxHashMap::default());
        let mut index: rustc_hash::FxHashMap<([u64; 2], [u32; 3], bool, u64), u32> = Default::default();
        let mut outputs = Vec::with_capacity(tapes.len());
        for (k, t) in tapes.iter().enumerate() {
            let grid: Vec<u32> = t.grids.iter().map(|g| at(&mut grids, g, Arc::ptr_eq)).collect();
            let form: Vec<u32> = t.forms.iter().map(|f| at(&mut forms, f, alike)).collect();
            t.opaque.iter().for_each(|o| _ = at(&mut opaque, o, |a, b| a == b));
            let t_outs: Vec<usize> = if t.outputs.is_empty() { vec![t.ssa.len() - 1] } else { t.outputs.iter().map(|&o| o as usize).collect() };
            let keep: Option<Vec<bool>> = (!t.outputs.is_empty()).then(|| {
                let mut live = vec![false; t.ssa.len()];
                for &o in &t_outs {
                    live[o] = true;
                }
                for i in (0..t.ssa.len()).rev() {
                    if live[i] {
                        let (args, n) = t.ssa[i].args();
                        for &a in &args[..n] {
                            live[a as usize] = true;
                        }
                    }
                }
                live
            });
            let mut here = Vec::with_capacity(t.ssa.len());
            for (i, ins) in t.ssa.iter().enumerate() {
                if keep.as_ref().is_some_and(|m| !m[i]) {
                    here.push(u32::MAX);
                    continue;
                }
                let op = match ins.op {
                    Op::Grid(g, m) => Op::Grid(grid[g as usize], m),
                    Op::CornerReach(a, b) => Op::CornerReach(form[a as usize], form[b as usize]),
                    op => op,
                };
                let ([a, b, c], n) = ins.args();
                let mut args = [a, b, c].map(|a| here.get(a as usize).copied().unwrap_or(0));
                args[n..].fill(0);
                if let Op::Read = op {
                    args[2] = form[ins.c as usize];
                }
                let (f, p) = (t.fixed.get(i).copied().unwrap_or(false), t.pmask.get(i).copied().unwrap_or(0));
                let mut push_ins = || {
                    let j = ssa.len() as u32;
                    ssa.push(Ins { op, out: j, a: args[0], b: args[1], c: args[2] });
                    fixed.push(f);
                    pmask.push(p);
                    let ps = t.params_of(i);
                    if !ps.is_empty() {
                        let start = t.pread.binary_search_by_key(&(i as u32), |e| e.0).map(|e| t.pread[e].1).unwrap();
                        let to = *lists.entry((k, start)).or_insert_with(|| {
                            plist.extend_from_slice(ps);
                            (plist.len() - ps.len()) as u32
                        });
                        pread.push((j, to, ps.len() as u32));
                    }
                    j
                };
                let j = if matches!(op, Op::Const(v) if v.is_nan()) { push_ins() } else { *index.entry((Tape::op_words(op).into(), args, f, p)).or_insert_with(push_ins) };
                here.push(j);
            }
            for o in t_outs {
                outputs.push(here[o]);
            }
        }
        let mut t = Self::from_outputs(ssa, outputs, &mut fixed, &mut pmask);
        (t.fixed, t.pmask, t.pread, t.plist) = (fixed, pmask, pread, plist);
        (t.grids, t.forms, t.opaque) = (grids, forms, opaque);
        t
    }

    pub(super) fn from_outputs(mut ssa: Vec<Ins>, outputs: Vec<u32>, fixed: &mut Vec<bool>, pmask: &mut Vec<u64>) -> Tape {
        if outputs.is_empty() {
            return Self::from_ssa(ssa, outputs);
        }
        // Not shared with any instruction alike: the root is the last.
        let mut sum = outputs[0];
        for &o in &outputs[1..] {
            let j = ssa.len() as u32;
            ssa.push(Ins { op: Op::Bin(BinOp::Add), out: j, a: sum, b: o, c: 0 });
            fixed.push(false);
            pmask.push(0);
            sum = j;
        }
        Self::from_ssa(ssa, outputs)
    }

    /// Which instruction each output is; the last alone for a tape of one.
    pub fn output_ids(&self) -> Vec<usize> {
        match self.outputs.is_empty() {
            true => vec![self.code.len() - 1],
            false => self.outputs.iter().map(|&o| o as usize).collect(),
        }
    }

    /// The slot holding each output after a run (`many`); the root's alone for a tape of one.
    pub fn outputs(&self) -> Vec<usize> {
        match self.outputs.is_empty() {
            true => vec![self.out_slot()],
            false => self.outputs.iter().map(|&o| self.code[o as usize].out as usize).collect(),
        }
    }
}

fn at<T: Clone>(list: &mut Vec<T>, x: &T, same: impl Fn(&T, &T) -> bool) -> u32 {
    match list.iter().position(|y| same(x, y)) {
        Some(k) => k as u32,
        None => {
            list.push(x.clone());
            list.len() as u32 - 1
        }
    }
}

/// `Tape::same`, with forms alike rather than one: each tape compiled its own.
fn alike(a: &Arc<Tape>, b: &Arc<Tape>) -> bool {
    let ins = |i: &Ins| (Tape::op_words(i.op), i.out, i.a, i.b, i.c);
    Arc::ptr_eq(a, b)
        || (a.ssa.len() == b.ssa.len()
            && a.ssa.iter().zip(&b.ssa).all(|(x, y)| ins(x) == ins(y))
            && a.grids.len() == b.grids.len()
            && a.grids.iter().zip(&b.grids).all(|(x, y)| Arc::ptr_eq(x, y))
            && a.forms.len() == b.forms.len()
            && a.forms.iter().zip(&b.forms).all(|(x, y)| alike(x, y))
            && (&a.opaque, &a.fixed, &a.pmask, &a.pread, &a.plist, &a.slopes, &a.outputs) == (&b.opaque, &b.fixed, &b.pmask, &b.pread, &b.plist, &b.slopes, &b.outputs))
}
