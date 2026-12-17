use super::compile::Built;
use super::instruction::{KINDS, STAYS};
use super::{Ins, Op, Tape, kept};
use crate::graph::{BinOp, UnOp, Var};
use crate::interval::I;

/// From one measurement: an AndyMark wheel's mass held 39 GB keeping every box's
/// own tape, and 24.9, 21.8 and 7.5 GB at 3/4, 1/2 and 1/4 (438, 672, 879 s),
/// over 20 minutes always sharing; the catalog's sample took 704, 683 and 701 s
/// at all, 1/2 and 1/4, 1,392 s always sharing. 1/4 kept that mass under 16 GB.
pub const OWN_TAPE_AT_MOST: f64 = 0.25;

pub const BOTH: u8 = 0;
pub const FIRST: u8 = 1;
pub const SECOND: u8 = 2;

impl Tape {
    /// The tape simplified by them has the output's sign (below, at or above 0) at
    /// every point of the region, not its value.
    pub fn sign_choices(&self, vals: &[I], choices: &mut [u8]) -> bool {
        thread_local! {
            static WAY: std::cell::Cell<Vec<u8>> = const { std::cell::Cell::new(Vec::new()) };
        }
        let mut way = WAY.with(std::cell::Cell::take);
        let any = self.sign_choices_with(vals, choices, &mut way);
        WAY.with(|w| w.set(way));
        any
    }

    fn sign_choices_with(&self, vals: &[I], choices: &mut [u8], way: &mut Vec<u8>) -> bool {
        let n = self.ssa.len();
        // 0 not reached yet (dead, if never), 1 its sign reaching the output's, 2 not.
        way.clear();
        way.resize(n, 0);
        way[n - 1] = 1;
        let mut any = false;
        for i in (0..n).rev() {
            let (ins, w) = (&self.ssa[i], way[i]);
            if w == 0 {
                continue;
            }
            let (a, b) = (vals[ins.a as usize], vals[ins.b as usize]);
            let pick = match ins.op {
                _ if w != 1 => None,
                // A promise bounds the original field. Drop the wrapper when
                // keeping just the sign so its faces can be pruned separately.
                Op::Lipschitz if matches!(self.ssa[ins.a as usize].op, Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax)) => Some(ins.a),
                Op::Bin(BinOp::Min) if b.lo > 0.0 && !(a.lo > 0.0) => Some(ins.a),
                Op::Bin(BinOp::Min) if a.lo > 0.0 && !(b.lo > 0.0) => Some(ins.b),
                Op::Bin(BinOp::Max | BinOp::Emax) if b.hi < 0.0 && !(a.hi < 0.0) => Some(ins.a),
                Op::Bin(BinOp::Max | BinOp::Emax) if a.hi < 0.0 && !(b.hi < 0.0) => Some(ins.b),
                _ => None,
            };
            if let Some(k) = pick {
                choices[i] = if k == ins.a { FIRST } else { SECOND };
                any = true;
                way[k as usize] = way[k as usize].max(1);
                continue;
            }
            let (args, k) = Self::reads(&self.ssa, i);
            for &x in &args[..k] {
                let keeps = w == 1
                    && match ins.op {
                        Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) | Op::Un(UnOp::Neg) | Op::Tag(_) => true,
                        Op::Bin(BinOp::Mul) => ins.a != ins.b && vals[if x == ins.a { ins.b } else { ins.a } as usize].lo > 0.0,
                        _ => false,
                    };
                way[x as usize] = way[x as usize].max(if keeps { 1 } else { 2 });
            }
        }
        any
    }

    /// Each value is visited once each way, so a shared term is listed once, and the
    /// walk is as long as the tape. A Lipschitz promise is one term.
    pub fn conjuncts(&self) -> Vec<(usize, bool, u8)> {
        self.conjuncts_in(false)
    }

    /// The conjuncts, those under a Lipschitz promise too (an extrusion's faces), when
    /// `promises`.
    pub fn conjuncts_in(&self, promises: bool) -> Vec<(usize, bool, u8)> {
        let n = self.ssa.len();
        let reads = self.axes();
        let mut seen = vec![[false; 2]; n];
        let (mut out, mut stack) = (Vec::new(), vec![(n - 1, true)]);
        while let Some((i, below)) = stack.pop() {
            if std::mem::replace(&mut seen[i][below as usize], true) {
                continue;
            }
            let ins = &self.ssa[i];
            match (ins.op, below) {
                (Op::Bin(BinOp::Max | BinOp::Emax), true) | (Op::Bin(BinOp::Min), false) => stack.extend([(ins.a as usize, below), (ins.b as usize, below)]),
                (Op::Un(UnOp::Neg), _) => stack.push((ins.a as usize, !below)),
                (Op::Tag(_) | Op::Real, _) => stack.push((ins.a as usize, below)),
                (Op::Lipschitz, _) if promises => stack.push((ins.a as usize, below)),
                _ => out.push((i, below, reads[i])),
            }
        }
        out
    }

    pub fn through(&self, choices: &[u8], mut j: usize) -> usize {
        loop {
            j = match (self.ssa[j].op, self.pick(choices, j)) {
                (Op::Tag(_), _) => self.ssa[j].a as usize,
                (_, Some(a)) => a as usize,
                _ => return j,
            };
        }
    }

    pub fn picked(&self, choices: &[u8], mut j: usize) -> usize {
        while let Some(a) = self.pick(choices, j) {
            j = a as usize;
        }
        j
    }

    pub fn pick(&self, choices: &[u8], i: usize) -> Option<u32> {
        let ins = &self.ssa[i];
        match (ins.op, choices[i]) {
            (Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax), FIRST) => Some(ins.a),
            (Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax), SECOND) => Some(ins.b),
            (Op::Lipschitz, FIRST) => Some(ins.a),
            (Op::Select, FIRST) => Some(ins.b),
            (Op::Select, SECOND) => Some(ins.c),
            _ => None,
        }
    }

    pub fn live_into(&self, choices: &[u8], live: &mut Vec<bool>) -> usize {
        self.walk::<false>(choices, live, &mut Vec::new()).0
    }

    /// Back from the outputs, each live instruction marks what it reads under its
    /// choice (`Kind::reach`), with no branch on what it is: an operand not read marks
    /// a slot past the end, a store alone, so it waits on none before it. With `LIST`,
    /// `list[at..n]` holds the live in order (`at` returned).
    #[inline(always)]
    fn walk<const LIST: bool>(&self, choices: &[u8], live: &mut Vec<bool>, list: &mut Vec<u32>) -> (usize, usize) {
        let n = self.ssa.len();
        live.clear();
        live.resize(n + 1, false);
        if LIST && list.len() < n {
            list.resize(n, 0);
        }
        let (ssa, ch, lv) = (&self.ssa[..n], &choices[..n], &mut live[..n + 1]);
        lv[n - 1] = true;
        for &o in &self.outputs {
            lv[o as usize] = true;
        }
        let (mut kept, mut at) = (0usize, n);
        for i in (0..n).rev() {
            if !lv[i] {
                continue;
            }
            let ins = &ssa[i];
            let m = KINDS[ins.op.kind() as usize].reach[ch[i].min(3) as usize];
            lv[if m & 1 != 0 { ins.a as usize } else { n }] = true;
            lv[if m & 2 != 0 { ins.b as usize } else { n }] = true;
            lv[if m & 4 != 0 { ins.c as usize } else { n }] = true;
            kept += (m & STAYS != 0) as usize;
            if LIST {
                at -= 1;
                list[at] = i as u32;
            }
        }
        live.truncate(n);
        (kept, at)
    }

    pub fn live(&self, choices: &[u8]) -> Vec<bool> {
        let mut live = Vec::new();
        self.live_into(choices, &mut live);
        live
    }

    /// Walk liveness into `live` (without building a live list) and canonicalize `choices` by
    /// resetting dead instructions' choices to `BOTH`. Returns `kept`.
    pub fn live_into_canonical(&self, choices: &mut [u8], live: &mut Vec<bool>) -> usize {
        let (kept, _) = self.walk::<false>(choices, live, &mut Vec::new());
        for (c, &l) in choices.iter_mut().zip(live.iter()) {
            if !l {
                *c = BOTH;
            }
        }
        kept
    }

    /// Walk liveness into `live` and topological live indices into `list[at..n]`, and canonicalize
    /// `choices` by resetting dead instructions' choices to `BOTH` so memo caches merge boxes that
    /// differ only in unreachable branches. Returns `(kept, at)`.
    pub fn live_list_canonical(&self, choices: &mut [u8], live: &mut Vec<bool>, list: &mut Vec<u32>) -> (usize, usize) {
        let (kept, at) = self.walk::<true>(choices, live, list);
        for (c, &l) in choices.iter_mut().zip(live.iter()) {
            if !l {
                *c = BOTH;
            }
        }
        (kept, at)
    }

    /// Simplify using the `(kept, list_slice)` already computed by [`Self::live_list_canonical`],
    /// avoiding a second liveness walk.
    pub fn simplify_from_list(&self, choices: &[u8], kept: usize, live_list: &[u32]) -> Tape {
        thread_local! {
            static REMAP: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        REMAP
            .try_with(|cell| match cell.try_borrow_mut() {
                Ok(mut r) => self.simplify_from_list_in(choices, kept, live_list, &mut r),
                Err(_) => self.simplify_from_list_in(choices, kept, live_list, &mut Vec::new()),
            })
            .unwrap_or_else(|_| self.simplify_from_list_in(choices, kept, live_list, &mut Vec::new()))
    }

    pub fn narrowed(self: &std::sync::Arc<Self>, choices: &[u8]) -> std::sync::Arc<Tape> {
        if choices.iter().all(|&c| c == BOTH) {
            return self.clone();
        }
        thread_local! {
            static CANON: std::cell::RefCell<(Vec<u8>, Vec<bool>, Vec<u32>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new(), Vec::new())) };
        }
        CANON
            .try_with(|cell| match cell.try_borrow_mut() {
                Ok(mut s) => {
                    let (ch, live, list) = &mut *s;
                    ch.clear();
                    ch.extend_from_slice(choices);
                    let (kept, at) = self.live_list_canonical(ch, live, list);
                    let n = self.ssa.len();
                    if kept == n {
                        return self.clone();
                    }
                    kept::Kept::global().get(self, kept::Ask::Narrowed, ch, || self.simplify_from_list(ch, kept, &list[at..n]))
                }
                Err(_) => kept::Kept::global().get(self, kept::Ask::Narrowed, choices, || self.simplify(choices)),
            })
            .unwrap_or_else(|_| kept::Kept::global().get(self, kept::Ask::Narrowed, choices, || self.simplify(choices)))
    }

    /// Single-pass liveness + optional narrowing: walks liveness once into `live` (canonicalizing
    /// `choices`), and builds/looks up the narrowed tape only when `should_shrink(kept)` holds.
    /// Returns `(tape, kept, shrunk)`.
    pub fn narrowed_if_shrunk(
        self: &std::sync::Arc<Self>,
        choices: &mut [u8],
        live: &mut Vec<bool>,
        should_shrink: impl FnOnce(usize) -> bool,
    ) -> (std::sync::Arc<Tape>, usize, bool) {
        thread_local! {
            static LIST: std::cell::Cell<Vec<u32>> = const { std::cell::Cell::new(Vec::new()) };
        }
        let n = self.ssa.len();
        let mut list = LIST.try_with(std::cell::Cell::take).unwrap_or_default();
        let (kept, at) = self.live_list_canonical(choices, live, &mut list);
        let out = if kept < n && should_shrink(kept) {
            let sub = kept::Kept::global().get(self, kept::Ask::Narrowed, choices, || self.simplify_from_list(choices, kept, &list[at..n]));
            (sub, kept, true)
        } else {
            (self.clone(), kept, false)
        };
        if list.capacity() <= 65536 {
            let _ = LIST.try_with(|c| c.set(list));
        }
        out
    }

    /// A search keeps a tape per box: where simplifying takes little away, a near
    /// copy.
    pub fn narrowed_much(self: &std::sync::Arc<Self>, choices: &[u8]) -> std::sync::Arc<Tape> {
        if choices.iter().all(|&c| c == BOTH) {
            return self.clone();
        }
        let n = self.ssa.len();
        let max_kept = (OWN_TAPE_AT_MOST * n as f64) as usize;
        let mut ch = choices.to_vec();
        let mut live = Vec::new();
        self.narrowed_if_shrunk(&mut ch, &mut live, |kept| kept <= max_kept).0
    }

    pub fn kept_cone(self: &std::sync::Arc<Self>, i: usize) -> std::sync::Arc<Tape> {
        kept::Kept::global().get(self, kept::Ask::Cone, &(i as u32).to_le_bytes(), || self.cone(i))
    }

    /// Each instruction kept is read for the evaluators as it is written
    /// (`compile::Built`), over scratch the thread keeps: a mesh simplifies a tape of
    /// thousands per box.
    pub fn simplify(&self, choices: &[u8]) -> Tape {
        thread_local! {
            static SCRATCH: std::cell::RefCell<(Vec<bool>, Vec<u32>, Vec<u32>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new(), Vec::new())) };
        }
        SCRATCH
            .try_with(|cell| match cell.try_borrow_mut() {
                Ok(mut s) => self.simplify_with(choices, &mut s),
                Err(_) => self.simplify_with(choices, &mut Default::default()),
            })
            .unwrap_or_else(|_| self.simplify_with(choices, &mut Default::default()))
    }

    fn simplify_with(&self, choices: &[u8], (live, remap, list): &mut (Vec<bool>, Vec<u32>, Vec<u32>)) -> Tape {
        let n = self.ssa.len();
        let (kept, at) = self.walk::<true>(choices, live, list);
        self.simplify_from_list_in(choices, kept, &list[at..n], remap)
    }

    fn simplify_from_list_in(&self, choices: &[u8], kept: usize, live_list: &[u32], remap: &mut Vec<u32>) -> Tape {
        let n = self.ssa.len();
        // Only an operand read is renamed, each written before.
        if remap.len() < n {
            remap.resize(n, 0);
        }
        // Each live instruction is written, kept or not, the next written over it if
        // not: no branch on which, nor on what it reads. Branching on it was
        // slower.
        thread_local! {
            static SIMP_TMP: std::cell::Cell<(Vec<u32>, Vec<u8>)> = const { std::cell::Cell::new((Vec::new(), Vec::new())) };
        }
        let (mut ids, mut kinds) = SIMP_TMP.try_with(std::cell::Cell::take).unwrap_or_default();
        if ids.len() < kept + 1 {
            ids.resize(kept + 1, 0);
        }
        if kinds.len() < kept + 1 {
            kinds.resize(kept + 1, 0);
        }
        let blank = Ins { op: Op::Const(0.0), out: 0, a: 0, b: 0, c: 0 };
        let mut out = vec![blank; kept + 1];
        let mut k = 0;
        for &i in live_list {
            let i = i as usize;
            let mut ins = self.ssa[i];
            let kind = ins.op.kind();
            let m = KINDS[kind as usize].reach[choices[i].min(3) as usize];
            let read = |j: u8, a: u32| {
                let on = m >> j & 1 != 0;
                let r = remap[if on { a as usize } else { 0 }];
                if on { r } else { 0 }
            };
            let r = [read(0, ins.a), read(1, ins.b), read(2, ins.c)];
            ins.a = if m & 1 != 0 { r[0] } else { ins.a };
            ins.b = if m & 2 != 0 { r[1] } else { ins.b };
            ins.c = if m & 4 != 0 { r[2] } else { ins.c };
            ins.out = k as u32;
            (out[k], ids[k], kinds[k]) = (ins, i as u32, kind);
            let stays = m & STAYS != 0;
            // Picked, it reads its one operand alone, and is it.
            remap[i] = if stays { k as u32 } else { r[0] | r[1] | r[2] };
            k += stays as usize;
        }
        out.truncate(kept);
        let mut built = Built::with_capacity(kept);
        (0..kept).for_each(|k| built.add(&out[..k], &out[k], kinds[k]));
        // Every instruction kept is read by the root or an output, so none follows
        // the last of them. Held in its own length, not its parent's: many simplified
        // tapes would hold their parents'.
        debug_assert_eq!(self.outputs.iter().map(|&o| remap[o as usize]).chain(std::iter::once(remap[n - 1])).max().unwrap() as usize + 1, out.len());
        debug_assert_eq!(out.len(), kept);
        // What is fixed stays as it was: arithmetic on a branch picked for the region
        // still means real arithmetic (select(x, c, 2)^2 for x < 0 is c^2 in reals).
        let outputs = self.outputs.iter().map(|&o| remap[o as usize]).collect();
        let tape = self.finish_built(out, &ids[..kept], outputs, built);
        if kept <= 65536 {
            let _ = SIMP_TMP.try_with(|c| c.set((ids, kinds)));
        }
        tape
    }

    pub fn cone(&self, i: usize) -> Tape {
        self.cone_max(&[i])
    }

    pub fn cone_max(&self, roots: &[usize]) -> Tape {
        self.cone_terms(&roots.iter().map(|&r| (r, true)).collect::<Vec<_>>())
    }

    pub fn cone_terms(&self, roots: &[(usize, bool)]) -> Tape {
        self.cone_over(&self.ssa, roots)
    }

    /// The value with each of `vars` a coordinate read where it was computed, without
    /// what only they read: the same function of them it is of what they compute.
    pub fn with_vars(&self, vars: &[(usize, Var)]) -> Tape {
        let mut ssa = self.ssa.clone();
        for &(i, v) in vars {
            debug_assert!(!self.fixed[i], "a fixed value is no coordinate");
            ssa[i] = Ins { op: Op::Var(v), out: i as u32, a: 0, b: 0, c: 0 };
        }
        self.cone_over(&ssa, &[(ssa.len() - 1, true)])
    }

    /// This tape then `more`, which read instructions by index; the last is the value.
    pub fn appended(&self, more: &[Ins]) -> Tape {
        let ids: Vec<u32> = (0..self.ssa.len() as u32).collect();
        let ssa = self.ssa.iter().chain(more).enumerate().map(|(n, &ins)| Ins { out: n as u32, ..ins }).collect();
        let mut t = self.finish_derived(ssa, &ids, Vec::new());
        for i in ids.len()..t.ssa.len() {
            t.fixed[i] = matches!(t.ssa[i].op, Op::Const(_));
        }
        t
    }

    fn cone_over(&self, from: &[Ins], roots: &[(usize, bool)]) -> Tape {
        // Dense over the instructions, which read only those before them: each reached
        // is numbered in order, the arguments it reads renumbered before it.
        const NONE: u32 = u32::MAX;
        let mut remap = vec![NONE; from.len()];
        let mut stack: Vec<u32> = Vec::new();
        for &(r, _) in roots {
            if remap[r] == NONE {
                remap[r] = 0;
                stack.push(r as u32);
            }
        }
        while let Some(j) = stack.pop() {
            let (args, k) = from[j as usize].args();
            for &a in &args[..k] {
                if remap[a as usize] == NONE {
                    remap[a as usize] = 0;
                    stack.push(a);
                }
            }
        }
        let mut ids: Vec<u32> = Vec::new();
        for (j, r) in remap.iter_mut().enumerate() {
            if *r != NONE {
                *r = ids.len() as u32;
                ids.push(j as u32);
            }
        }
        let mut ssa: Vec<Ins> = ids
            .iter()
            .enumerate()
            .map(|(n, &j)| {
                let mut ins = from[j as usize].remap_args(|a| remap[a as usize]);
                ins.out = n as u32;
                ins
            })
            .collect();
        let term = |ssa: &mut Vec<Ins>, (r, up): (usize, bool)| {
            let r = remap[r];
            if up {
                return r;
            }
            let n = ssa.len() as u32;
            ssa.push(Ins { op: Op::Un(UnOp::Neg), out: n, a: r, b: 0, c: 0 });
            n
        };
        let mut out = term(&mut ssa, roots[0]);
        for &r in &roots[1..] {
            let b = term(&mut ssa, r);
            let n = ssa.len() as u32;
            ssa.push(Ins { op: Op::Bin(BinOp::Max), out: n, a: out, b, c: 0 });
            out = n;
        }
        // As this tape has them: a simplified tape's are not recomputable.
        self.finish_derived(ssa, &ids, Vec::new())
    }

    pub fn with_consts(&self, values: &[(usize, f64)]) -> Tape {
        if values.is_empty() {
            return self.clone();
        }
        let mut ssa = self.ssa.clone();
        for &(i, v) in values {
            ssa[i] = Ins { op: Op::Const(v), out: i as u32, a: 0, b: 0, c: 0 };
        }
        let mut t = Tape::from_ssa(ssa, self.outputs.clone());
        (t.fixed, t.pmask) = (self.fixed.clone(), self.pmask.clone());
        for &(i, _) in values {
            (t.fixed[i], t.pmask[i]) = (true, 0);
        }
        (t.pread, t.plist) = self.reread((0..self.ssa.len()).filter(|i| !values.iter().any(|v| v.0 == *i)).map(|i| (i as u32, i)));
        self.copy_tables(&mut t);
        t
    }

    #[inline(always)]
    fn copy_tables(&self, t: &mut Tape) {
        t.grids = self.grids.clone();
        t.opaque = self.opaque.clone();
        if !self.forms.is_empty() && t.ssa.iter().any(|ins| matches!(ins.op, Op::Read | Op::CornerReach(..))) {
            t.forms = self.forms.clone();
        }
    }

    #[inline(always)]
    fn finish_derived(&self, ssa: Vec<Ins>, ids: &[u32], outputs: Vec<u32>) -> Tape {
        let mut built = Built::with_capacity(ssa.len());
        ssa.iter().for_each(|ins| built.add(&ssa, ins, ins.op.kind()));
        self.finish_built(ssa, ids, outputs, built)
    }

    #[inline(always)]
    fn finish_built(&self, ssa: Vec<Ins>, ids: &[u32], outputs: Vec<u32>, built: Built) -> Tape {
        let len = ssa.len();
        let mut t = built.finish(ssa, outputs);
        t.fixed = ids.iter().map(|&i| self.fixed[i as usize]).collect();
        t.pmask = ids.iter().map(|&i| self.pmask[i as usize]).collect();
        if len > ids.len() {
            t.fixed.resize(len, false);
            t.pmask.resize(len, 0);
        }
        (t.pread, t.plist) = self.reread(ids.iter().enumerate().map(|(k, &i)| (k as u32, i as usize)));
        self.copy_tables(&mut t);
        t
    }

    fn reread(&self, kept: impl Iterator<Item = (u32, usize)>) -> (Vec<(u32, u32, u32)>, Vec<u32>) {
        if self.pread.is_empty() {
            return Default::default();
        }
        let (mut pread, mut plist, mut at) = (Vec::new(), Vec::new(), rustc_hash::FxHashMap::default());
        let (mut j, mut last) = (0, None);
        for (n, old) in kept {
            debug_assert!(last.is_none_or(|l| l < old), "kept out of order");
            last = Some(old);
            while j < self.pread.len() && (self.pread[j].0 as usize) < old {
                j += 1;
            }
            if j < self.pread.len() && self.pread[j].0 as usize == old {
                let (_, start, len) = self.pread[j];
                let to = *at.entry(start).or_insert_with(|| {
                    plist.extend_from_slice(&self.plist[start as usize..(start + len) as usize]);
                    (plist.len() - len as usize) as u32
                });
                pread.push((n, to, len));
            }
        }
        (pread, plist)
    }

    /// 200 an instruction it reads and 600 one it keeps, counted as `Op::work` is.
    pub fn simplify_work(&self, simple: &Tape) -> usize {
        200 * self.len() + 600 * simple.len()
    }
}
