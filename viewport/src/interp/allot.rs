use super::ir::Made;
use super::{A, B, NONE, NOP, OUT, PIECE, PINNED, RELOAD, SLOTS, SPILL, SWAP, WORD};

pub const NO_STORE: u32 = 248;

struct Regs {
    reg: Vec<u32>,
    held: Vec<usize>,
    free: Vec<u32>,
    reads_at: Vec<Vec<usize>>,
    spilled: Vec<bool>,
}

impl Regs {
    fn give(&mut self, v: usize, r: u32) {
        self.reg[v] = r;
        self.held[r as usize] = v;
    }

    fn take_back(&mut self, v: usize) {
        let r = self.reg[v];
        self.free.push(r);
        self.held[r as usize] = usize::MAX;
        self.reg[v] = u32::MAX;
    }

    fn get(&mut self, n: usize, keep: &[usize], spill: bool) -> Option<u32> {
        if let Some(r) = self.free.pop() {
            return Some(r);
        }
        if !spill {
            return None;
        }
        let next = |v: usize| {
            let at = &self.reads_at[v];
            at.get(at.partition_point(|&k| k < n)).copied().unwrap_or(usize::MAX)
        };
        let r = (PINNED..self.held.len()).filter(|&r| self.held[r] != usize::MAX && !keep.contains(&self.held[r])).max_by_key(|&r| next(self.held[r]))?;
        let v = self.held[r];
        self.spilled[v] = true;
        self.reg[v] = u32::MAX;
        self.held[r] = usize::MAX;
        Some(r as u32)
    }
}

pub(super) fn allot(Made { m, last, kind }: Made, regs: usize, paint: Option<&[i32; 6]>, spill: bool) -> Result<Vec<u32>, String> {
    let end = m.ins.len();
    let regs = regs.min(NO_STORE as usize);
    let coord = |v: usize| v < PINNED;
    let mut stored = vec![false; m.values];
    for &v in last.iter().chain(m.ins.iter().flat_map(|x| x.reads.iter().flatten())) {
        stored[v] = true;
    }
    let mut until = vec![0usize; m.values];
    for (n, x) in m.ins.iter().enumerate() {
        if let Some(v) = x.out {
            until[v] = until[v].max(n);
        }
        for v in x.reads.iter().flatten() {
            until[*v] = until[*v].max(n);
        }
    }
    for &v in &last {
        until[v] = end;
    }
    let mut reads_at = vec![Vec::new(); if spill { m.values } else { 0 }];
    if spill {
        for (n, x) in m.ins.iter().enumerate() {
            for &v in x.reads.iter().flatten() {
                if reads_at[v].last() != Some(&n) {
                    reads_at[v].push(n);
                }
            }
        }
        for &v in &last {
            reads_at[v].push(end);
        }
    }
    let mut r = Regs {
        reg: vec![u32::MAX; m.values],
        held: vec![usize::MAX; regs.max(PINNED)],
        free: (PINNED as u32..regs as u32).rev().collect(),
        reads_at,
        spilled: vec![false; m.values],
    };
    until[..PINNED].fill(end);
    for v in 0..PINNED {
        r.give(v, v as u32);
    }
    let full = || format!("a formula of {end} instructions needs more than the interpreter's {regs} registers");
    let mut items: Vec<[u32; 2]> = Vec::with_capacity(2 * end + 16);
    let mut made = vec![(usize::MAX, 0u32, usize::MAX); m.values];
    let mut reloads: Vec<(usize, usize)> = Vec::new();
    let mut pieces: Vec<(usize, usize)> = Vec::new();
    let mut open: Vec<(usize, usize, usize, Vec<usize>)> = Vec::new();
    let reload = |r: &mut Regs, items: &mut Vec<[u32; 2]>, reloads: &mut Vec<(usize, usize)>, n: usize, v: usize, keep: &[usize]| -> Result<u32, String> {
        debug_assert!(r.spilled[v], "value {v} read where it is in no register and no slot");
        let to = r.get(n, keep, true).ok_or_else(full)?;
        reloads.push((items.len(), v));
        items.push([RELOAD | to << OUT, 0]);
        r.give(v, to);
        Ok(to)
    };
    for (n, x) in m.ins.iter().enumerate() {
        let mut operands = [0; 3];
        let mut count = 0;
        for &v in x.reads.iter().flatten() {
            operands[count] = v;
            count += 1;
        }
        let ops = &operands[..count];
        if spill {
            for &v in ops {
                if r.reg[v] == u32::MAX {
                    reload(&mut r, &mut items, &mut reloads, n, v, ops)?;
                    if let Some((head, _, _, back)) = open.last_mut()
                        && made[v].2 < *head
                    {
                        back.push(v);
                    }
                }
            }
        }
        let field = |k: usize| x.reads[k].map_or(0, |v| r.reg[v]);
        let (a, b, c) = (field(0), field(1), field(2));
        let w1 = match x.op {
            24 => c,
            25 => x.w1 | c,
            _ => x.w1,
        };
        for &v in ops {
            if until[v] == n && r.reg[v] != u32::MAX && !coord(v) {
                r.take_back(v);
            }
        }
        let mut out = NO_STORE;
        if let Some(v) = x.out
            && stored[v]
        {
            out = r.get(n, ops, spill).ok_or_else(full)?;
            r.give(v, out);
            made[v] = (items.len(), out, n);
            if until[v] == n {
                r.take_back(v);
            }
        }
        if x.op == PIECE {
            open.push((n, items.len(), n + (x.flags >> OUT) as usize, Vec::new()));
        }
        items.push([x.op | x.flags | if x.op == PIECE { 0 } else { out << OUT | a << A | b << B }, w1]);
        while open.last().is_some_and(|o| o.2 == n) {
            let (_, head, _, back) = open.pop().unwrap();
            for v in back {
                if r.reg[v] != u32::MAX {
                    r.take_back(v);
                }
            }
            pieces.push((head, items.len() - 1));
        }
    }
    for &v in &last {
        if r.reg[v] == u32::MAX {
            reload(&mut r, &mut items, &mut reloads, end, v, &last)?;
        }
    }
    let mut slot = vec![u32::MAX; m.values];
    let mut slots = 0u32;
    if spill {
        let mut order: Vec<usize> = (0..m.values).filter(|&v| r.spilled[v]).collect();
        order.sort_by_key(|&v| made[v].2);
        let mut busy = std::collections::BinaryHeap::new();
        let mut idle: Vec<u32> = Vec::new();
        for v in order {
            while let Some(&std::cmp::Reverse((u, s))) = busy.peek() {
                if u > made[v].2 {
                    break;
                }
                busy.pop();
                idle.push(s);
            }
            let s = idle.pop().unwrap_or_else(|| {
                slots += 1;
                slots - 1
            });
            slot[v] = s;
            busy.push(std::cmp::Reverse((until[v], s)));
        }
    }
    if slots >= 1 << (32 - SLOTS) {
        return Err(format!("a formula of {end} instructions spills {slots} values, more than a program's head can say"));
    }
    for &(i, v) in &reloads {
        items[i][1] = slot[v];
    }
    let mut store = vec![u32::MAX; items.len()];
    for v in (0..m.values).filter(|&v| r.spilled[v]) {
        store[made[v].0] = v as u32;
    }
    let mut code = Vec::with_capacity(2 * items.len() + 16);
    let (mut at, mut last_at) = (vec![0usize; items.len()], vec![0usize; items.len()]);
    for (i, w) in items.iter().enumerate() {
        at[i] = code.len() / 2;
        code.extend(w);
        if store[i] != u32::MAX {
            let v = store[i] as usize;
            code.extend([SPILL | NO_STORE << OUT | made[v].1 << A, slot[v]]);
        }
        last_at[i] = code.len() / 2 - 1;
    }
    for &(head, last) in &pieces {
        code[2 * at[head]] = PIECE | (code[2 * at[head]] & (SWAP | WORD)) | ((last_at[last] - at[head]) as u32) << OUT;
    }
    let at_end = |v: usize| r.reg[v];
    let mut head = vec![(code.len() / 2) as u32, NONE | kind << 8 | slots << SLOTS, u32::MAX, u32::MAX];
    if paint.is_none() && kind == 0 {
        head[1] = at_end(last[0]) | slots << SLOTS;
    }
    if let Some(roots) = paint {
        let mut k = 0;
        let mut ch = [NONE; 6];
        for (c, &r) in roots.iter().enumerate() {
            if r >= 0 {
                ch[c] = at_end(last[k]);
                k += 1;
            }
        }
        head[2] = ch[0] | ch[1] << 8 | ch[2] << 16 | ch[3] << 24;
        head[3] = ch[4] | ch[5] << 8 | 0xffff << 16;
    }
    for _ in 0..8 {
        code.extend([NOP, 0]);
    }
    Ok([head, code].concat())
}
