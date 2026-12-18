use super::{B_CONST, B_MOMENT, JOIN, MOMENT, OUT, PIECE, PINNED, SWAP, WORD};
use crate::compiled::{Changing, arity, grid_of, plain};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Opnd {
    Value(usize),
    Const(f32),
    Moment(u32),
}

#[derive(Clone, Debug)]
pub(super) struct Ins {
    pub op: u32,
    pub flags: u32,
    pub out: Option<usize>,
    pub reads: [Option<usize>; 3],
    pub w1: u32,
}

pub(super) struct Maker<'a> {
    f: &'a Changing,
    moment: u32,
    at: HashMap<u32, u32>,
    pub ins: Vec<Ins>,
    pub values: usize,
    of: Vec<usize>,
    again: Vec<bool>,
}

pub(super) const AGAIN: usize = 4;
pub(super) const AGAINS: [usize; 3] = [AGAIN, 16, 64];

fn again(f: &Changing, limit: usize) -> Vec<bool> {
    if limit == 0 {
        return f.code.iter().map(|s| matches!(s.op, 1..=3)).collect();
    }
    let mut cost: Vec<Option<usize>> = vec![None; f.code.len()];
    for (i, s) in f.code.iter().enumerate() {
        if f.kinds[i] != 2 {
            continue;
        }
        cost[i] = match s.op {
            1..=3 => Some(0),
            5 | 6 | 8 | 15..=20 => {
                let mut c = Some(1usize);
                for &j in &[s.a, s.b][..arity(s.op)] {
                    let j = j as usize;
                    if f.kinds[j] != 2 {
                        continue;
                    }
                    c = c.map(|n| n + cost[j].unwrap_or(0));
                }
                c.filter(|&n| n <= limit)
            }
            _ => None,
        };
    }
    cost.iter().map(Option::is_some).collect()
}

impl<'a> Maker<'a> {
    fn new(f: &'a Changing, moment: u32, paint: Option<&[i32; 6]>, repeat: usize) -> Maker<'a> {
        let at = f.moment_frontier(paint).enumerate().map(|(k, i)| (i, k as u32)).collect();
        Maker { f, moment, at, ins: Vec::new(), values: PINNED, of: vec![usize::MAX; f.code.len()], again: again(f, repeat) }
    }

    fn opnd(&mut self, j: u32) -> Opnd {
        let j = j as usize;
        match self.f.kinds[j] {
            0 => Opnd::Const(plain(self.f.code[j].v)),
            1 => Opnd::Moment(self.moment + self.at[&(j as u32)]),
            _ if matches!(self.f.code[j].op, 1..=3) => Opnd::Value(self.f.code[j].op as usize - 1),
            _ if self.again[j] => Opnd::Value(self.emit(j)),
            _ => {
                assert!(self.of[j] != usize::MAX, "step {j} read before it is made");
                Opnd::Value(self.of[j])
            }
        }
    }

    fn load(&mut self, o: Opnd) -> usize {
        match o {
            Opnd::Value(v) => v,
            Opnd::Const(k) => self.fresh(0, k.to_bits()),
            Opnd::Moment(w) => self.fresh(MOMENT, w),
        }
    }

    fn fresh(&mut self, op: u32, w1: u32) -> usize {
        let v = self.values;
        self.values += 1;
        self.ins.push(Ins { op, flags: 0, out: Some(v), reads: [None; 3], w1 });
        v
    }

    fn step(&mut self, i: usize) {
        if !self.again[i] {
            self.of[i] = self.emit(i);
        }
    }

    fn emit(&mut self, i: usize) -> usize {
        let s = self.f.code[i];
        let mut o = [Opnd::Const(0.0); 3];
        for (operand, &j) in o.iter_mut().zip(&[s.a, s.b, s.c][..arity(s.op)]) {
            *operand = self.opnd(j);
        }
        let out = self.values;
        self.values += 1;
        let mut ins = Ins { op: s.op, flags: 0, out: Some(out), reads: [None; 3], w1: 0 };
        match s.op {
            5..=14 => ins.reads[0] = Some(self.load(o[0])),
            15..=23 => {
                let (mut a, mut b) = (o[0], o[1]);
                if !matches!(a, Opnd::Value(_)) && matches!(b, Opnd::Value(_)) {
                    (a, b) = (b, a);
                    if !matches!(s.op, 15 | 17) {
                        ins.flags = SWAP;
                    }
                }
                ins.reads[0] = Some(self.load(a));
                match b {
                    Opnd::Value(v) => ins.reads[1] = Some(v),
                    Opnd::Const(k) => (ins.flags, ins.w1) = (ins.flags | B_CONST, k.to_bits()),
                    Opnd::Moment(w) => (ins.flags, ins.w1) = (ins.flags | B_MOMENT, w),
                }
            }
            24 | 25 => {
                for (k, &x) in o.iter().enumerate() {
                    ins.reads[k] = Some(self.load(x));
                }
                if s.op == 25 {
                    let (g, m) = grid_of(s.v);
                    ins.w1 = m << 8 | (g as u32) << 11;
                }
            }
            op => panic!("step {op} in space"),
        }
        self.ins.push(ins);
        out
    }
}

fn schedule(f: &Changing, steps: &[usize], again: &[bool]) -> Vec<usize> {
    let steps: Vec<usize> = steps.iter().copied().filter(|&i| !again[i]).collect();
    if steps.is_empty() {
        return Vec::new();
    }
    let mut mine = vec![false; f.code.len()];
    for &i in &steps {
        mine[i] = true;
    }
    let mut pending = Vec::new();
    let mut reads = |i: usize, out: &mut Vec<usize>| {
        out.clear();
        let s = f.code[i];
        pending.extend([s.a, s.b, s.c][..arity(s.op)].iter().map(|&j| j as usize));
        while let Some(j) = pending.pop() {
            if f.kinds[j] == 2 && again[j] {
                let x = f.code[j];
                pending.extend([x.a, x.b, x.c][..arity(x.op)].iter().map(|&k| k as usize));
            } else if mine[j] && !out.contains(&j) {
                out.push(j);
            }
        }
    };
    let mut label = vec![1u32; f.code.len()];
    let mut read = vec![false; f.code.len()];
    let mut ops = Vec::new();
    for &i in &steps {
        reads(i, &mut ops);
        ops.sort_unstable_by_key(|&j| std::cmp::Reverse(label[j]));
        label[i] = ops.iter().enumerate().map(|(k, &j)| label[j] + k as u32).max().unwrap_or(1);
        for &j in &ops {
            read[j] = true;
        }
    }
    let mut out = Vec::with_capacity(steps.len());
    let mut done = vec![false; f.code.len()];
    let mut st = Vec::new();
    for &root in steps.iter().filter(|&&i| !read[i]) {
        st.push((root, false));
        while let Some((i, expanded)) = st.pop() {
            if done[i] {
                continue;
            }
            if expanded {
                done[i] = true;
                out.push(i);
                continue;
            }
            st.push((i, true));
            reads(i, &mut ops);
            ops.sort_by_key(|&j| label[j]);
            st.extend(ops.iter().copied().filter(|&j| !done[j]).map(|j| (j, false)));
        }
    }
    debug_assert_eq!(out.len(), steps.len());
    out
}

fn reach(f: &Changing, roots: &[usize]) -> Vec<bool> {
    let mut seen = vec![false; f.code.len()];
    let mut st: Vec<usize> = roots.to_vec();
    while let Some(i) = st.pop() {
        if f.kinds[i] != 2 || std::mem::replace(&mut seen[i], true) {
            continue;
        }
        let x = f.code[i];
        st.extend([x.a, x.b, x.c][..arity(x.op)].iter().map(|&j| j as usize));
    }
    seen
}

pub(super) struct Made<'a> {
    pub m: Maker<'a>,
    pub last: Vec<usize>,
    pub kind: u32,
}

pub(super) fn make<'a>(f: &'a Changing, moment: u32, paint: Option<&[i32; 6]>, apart: bool, all: bool, repeat: usize) -> Made<'a> {
    let mut m = Maker::new(f, moment, paint, repeat);
    let mut kind = 0u32;
    let mut last: Vec<usize> = Vec::new();
    let only = |roots: &[usize]| -> Vec<usize> {
        let r = reach(f, roots);
        (0..f.code.len()).filter(|&i| r[i]).collect()
    };
    if let Some(roots) = paint {
        let r: Vec<usize> = roots.iter().filter(|&&r| r >= 0).map(|&r| r as usize).collect();
        for i in schedule(f, &only(&r), &m.again) {
            m.step(i);
        }
        for &r in roots {
            if r >= 0 {
                let o = m.opnd(r as u32);
                last.push(m.load(o));
            }
        }
    } else {
        let partition = (!all).then(|| f.owners()).filter(|p| p.0 != 0);
        if let Some((op, pieces, owner, chain)) = partition {
            kind = op;
            let indexed = f.indexed();
            let apart = apart || indexed;
            let mut bits = vec![0u32; f.code.len()];
            let mut first = vec![usize::MAX; f.code.len()];
            let closures: Vec<Vec<bool>> = if indexed { vec![] } else { pieces.iter().map(|&root| reach(f, &[root as usize])).collect() };
            for (k, c) in closures.iter().enumerate() {
                for i in (0..f.code.len()).filter(|&i| c[i]) {
                    bits[i] |= 1u32 << k.min(31);
                    first[i] = first[i].min(k);
                }
            }
            let shared: Vec<usize> = if apart { vec![] } else { (0..f.code.len()).filter(|&i| owner[i] == Some(usize::MAX) && !chain[i]).collect() };
            let guard = |m: &mut Maker, (flags, bit): (u32, u32), steps: &[usize]| -> usize {
                let head = m.ins.len();
                m.ins.push(Ins { op: PIECE, flags, out: None, reads: [None; 3], w1: bit });
                for i in schedule(f, steps, &m.again) {
                    m.step(i);
                }
                head
            };
            let close = |m: &mut Maker, head: usize| {
                let skip = (m.ins.len() - head - 1) as u32;
                m.ins[head].flags |= skip << OUT;
            };
            let mut word = None;
            for (k, &root) in pieces.iter().enumerate() {
                if indexed && k % 32 == 0 {
                    word = Some(guard(&mut m, (SWAP | WORD, (k / 32) as u32), &[]));
                }
                let mut masks: Vec<u32> = shared.iter().filter(|&&i| first[i] == k).map(|&i| bits[i]).collect();
                masks.sort_unstable_by_key(|b| (std::cmp::Reverse(b.count_ones()), *b));
                masks.dedup();
                for mask in masks {
                    let steps: Vec<usize> = shared.iter().copied().filter(|&i| first[i] == k && bits[i] == mask).collect();
                    let head = guard(&mut m, (0, mask), &steps);
                    close(&mut m, head);
                }
                let own: Vec<usize> = if indexed {
                    f.closures()[k].iter().map(|&i| i as usize).collect()
                } else {
                    (0..f.code.len()).filter(|&i| !chain[i] && if apart { closures[k][i] } else { owner[i] == Some(k) }).collect()
                };
                let head = guard(&mut m, if indexed { (SWAP, k as u32) } else { (0, 1u32 << k.min(31)) }, &own);
                let o = m.opnd(root);
                let v = m.load(o);
                m.ins.push(Ins { op: JOIN, flags: 0, out: None, reads: [Some(v), None, None], w1: 0 });
                close(&mut m, head);
                if apart {
                    m.of.fill(usize::MAX);
                }
                if (k % 32 == 31 || k + 1 == pieces.len())
                    && let Some(w) = word.take()
                {
                    close(&mut m, w);
                }
            }
        } else {
            for i in schedule(f, &only(&[f.code.len() - 1]), &m.again) {
                m.step(i);
            }
            let o = m.opnd(f.code.len() as u32 - 1);
            last.push(m.load(o));
        }
    }
    Made { m, last, kind }
}
