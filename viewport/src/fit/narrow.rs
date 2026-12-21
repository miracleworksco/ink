//! The tapes a cut narrows a body's to, box by box (each min, max and select a box decides
//! simplified away), kept to be narrowed again below while a memory budget lasts; and the
//! programs they lower to, each interned once.

use super::Step;
use super::eval::Batch;
use super::plain::is_fast_plain;
use super::tree::Tables;
use crate::ink_open::program::Program;
use ink::eval::Ctx;
use ink::graph::{BinOp, UnOp, Var};
use ink::tape::{BOTH, Op, Tape};
use ink_core::hash::{Fx, MixHash};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, Weak};

fn bits(x: &Step) -> (u8, u32, u32, u32, u64) {
    (x.op, x.a, x.b, x.c, x.v.to_bits())
}

/// 3-bit mask of spatial coordinates (`x=1`, `y=2`, `z=4`) read by `tape` or any nested form.
fn tape_axes(tape: &Tape) -> u8 {
    let mut mask = 0u8;
    for ins in &tape.ssa {
        match ins.op {
            Op::Var(Var::X) => mask |= 1,
            Op::Var(Var::Y) => mask |= 2,
            Op::Var(Var::Z) => mask |= 4,
            Op::CornerReach(fa, fb) => {
                mask |= tape_axes(&tape.forms[fa as usize]) | tape_axes(&tape.forms[fb as usize]);
            }
            _ => {}
        }
        if mask == 0b111 {
            break;
        }
    }
    mask
}

type SparseChoiceKey = Box<[(u32, u8)]>;
type NarrowScratch = (Vec<bool>, Vec<(u32, u8)>);

pub(super) struct Narrow<'t> {
    pub(super) id: u32,
    pub(super) tape: Cow<'t, Tape>,
    /// Whether the tape takes a floor: a repeat's (repeat.rs), collapsed where a box has few copies.
    pub(super) floor: bool,
    /// True iff `eval_tape_plain` is bit-identical to `ink::eval::eval_interval_plain_in`.
    pub(super) fast_plain: bool,
    /// True iff `tape` contains any op that can record a non-`BOTH` choice (`Min`, `Max`, `Emax`,
    /// `Select`, `Abs`). Branchless tapes never simplify and skip choice tracking completely.
    pub(super) has_branch: bool,
    /// 3-bit mask of spatial coordinates read by `tape` (or its nested forms).
    pub(super) axes: u8,
    /// Lowers straight into `Vec<Step>` without keeping a 40 B/node `Program` copy.
    /// `interned` registers into `Programs` lazily only when a leaf cell references this tape.
    program: OnceLock<(Arc<Vec<Step>>, OnceLock<u32>)>,
    batch: OnceLock<Option<Batch>>,
    /// Sparse `(step_index, choice)` keys for `ch[i] != BOTH` (10-100x smaller than dense `Vec<u8>`
    /// on large tapes like `mk5n.frame`).
    kids: Mutex<HashMap<SparseChoiceKey, Kid<'t>, MixHash>>,
}

#[derive(Default)]
pub(super) struct Programs(Mutex<Made>);

#[derive(Default)]
struct Made {
    by: HashMap<u64, Vec<u32>, MixHash>,
    all: Vec<Arc<Vec<Step>>>,
}

impl Programs {
    pub(super) fn intern(&self, s: Arc<Vec<Step>>) -> (u32, Arc<Vec<Step>>) {
        use std::hash::{Hash, Hasher};
        let mut h = Fx::<true>::default();
        for x in s.iter() {
            bits(x).hash(&mut h);
        }
        let h = h.finish();
        let mut g = self.0.lock().unwrap();
        let Made { by, all } = &mut *g;
        let same = |p: &Vec<Step>| p.iter().map(bits).eq(s.iter().map(bits));
        if let Some(&k) = by.get(&h).and_then(|ks| ks.iter().find(|&&k| same(&all[k as usize]))) {
            return (k, all[k as usize].clone());
        }
        all.push(s);
        let k = all.len() as u32 - 1;
        by.entry(h).or_default().push(k);
        (k, all[k as usize].clone())
    }

    pub(super) fn done(self) -> Vec<Vec<Step>> {
        self.0.into_inner().unwrap().all.into_iter().map(|a| Arc::try_unwrap(a).unwrap_or_else(|a| (*a).clone())).collect()
    }
}

enum Kid<'t> {
    Kept(Arc<Narrow<'t>>),
    Seen(Weak<Narrow<'t>>),
}

impl<'t> Kid<'t> {
    fn get(&self) -> Option<Arc<Narrow<'t>>> {
        match self {
            Kid::Kept(n) => Some(n.clone()),
            Kid::Seen(n) => n.upgrade(),
        }
    }
}

pub struct Memo {
    live: AtomicUsize,
    most: usize,
    pub(super) tables: Tables,
}

impl Default for Memo {
    fn default() -> Memo {
        Memo { live: AtomicUsize::new(0), most: 750_000, tables: Tables::default() }
    }
}

pub(super) struct Kept<'m> {
    pub(super) memo: &'m Memo,
    pub(super) mine: AtomicUsize,
}

impl Kept<'_> {
    fn take(&self, steps: usize) -> bool {
        if self.memo.live.fetch_add(steps, Relaxed) + steps > self.memo.most {
            self.memo.live.fetch_sub(steps, Relaxed);
            return false;
        }
        self.mine.fetch_add(steps, Relaxed);
        true
    }
}

impl Drop for Kept<'_> {
    fn drop(&mut self) {
        self.memo.live.fetch_sub(*self.mine.get_mut(), Relaxed);
    }
}

/// A tape this long or shorter is simplified only where that takes much away.
pub(super) const SHORT: usize = 48;

/// The longest formula fitted whole above the cell.
pub(super) const ABOVE: usize = 256;

impl<'t> Narrow<'t> {
    pub(super) fn new(tape: Cow<'t, Tape>, next_id: &AtomicU32) -> Arc<Narrow<'t>> {
        Self::new_with_lowered(tape, next_id, None)
    }

    pub(super) fn new_with_lowered(tape: Cow<'t, Tape>, next_id: &AtomicU32, lowered: Option<Arc<Vec<Step>>>) -> Arc<Narrow<'t>> {
        let floor = tape.ssa.iter().any(|x| matches!(x.op, Op::Un(UnOp::Floor)));
        let fast_plain = !floor && is_fast_plain(&tape);
        let has_branch = tape.ssa.iter().any(|x| matches!(x.op, Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) | Op::Select | Op::Un(UnOp::Abs)));
        let axes = tape_axes(&tape);
        let id = next_id.fetch_add(1, Relaxed);
        let program = OnceLock::new();
        if let Some(steps) = lowered {
            let _ = program.set((steps, OnceLock::new()));
        }
        Arc::new(Narrow { id, tape, floor, fast_plain, has_branch, axes, program, batch: OnceLock::new(), kids: Mutex::default() })
    }

    pub(super) fn lowered(&self, ctx: &Ctx) -> &(Arc<Vec<Step>>, OnceLock<u32>) {
        self.program.get_or_init(|| (Arc::new(Program::steps_from_tape(&self.tape, ctx)), OnceLock::new()))
    }

    pub(super) fn intern_id(&self, ctx: &Ctx, programs: &Programs) -> u32 {
        let (s, slot) = self.lowered(ctx);
        *slot.get_or_init(|| programs.intern(s.clone()).0)
    }

    pub(super) fn batch(&self, ctx: &Ctx) -> Option<&Batch> {
        self.batch.get_or_init(|| Batch::new(&self.lowered(ctx).0)).as_ref()
    }

    /// Whether the tape `ch` leaves (`kept` of its steps, `live` each) is worth simplifying to:
    /// a box's tape is evaluated again in each box below it, and lowered where it is fitted, and
    /// a near copy costs a simplify, a lowering and its memory for little. It is always worth it
    /// where it brings the tape down to what is fitted above the cell, or drops a fillet's
    /// `corner-reach` (lowered, the whole gradient of both sides: thousands of steps).
    fn worth(&self, kept: usize, live: &[bool], leaf: bool) -> bool {
        let old = self.tape.len();
        let corner = || !self.tape.forms.is_empty() && self.tape.ssa.iter().zip(live).any(|(x, &l)| !l && matches!(x.op, Op::CornerReach(..)));
        if old > ABOVE && kept <= ABOVE {
            return true;
        }
        if corner() {
            return true;
        }
        // (A cell's formula is shortened for it before it is fitted, boxes::fit_cell.)
        if leaf && old <= ABOVE {
            return false;
        }
        old > SHORT && kept * 10 < old * 8
    }

    pub(super) fn narrowed(self: &Arc<Self>, ch: &mut [u8], kept: &Kept, next_id: &AtomicU32, leaf: bool) -> Arc<Narrow<'t>> {
        thread_local! {
            static SCRATCH: std::cell::RefCell<NarrowScratch> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
        }
        if ch.iter().all(|&x| x == BOTH) {
            return self.clone();
        }
        SCRATCH.with(|l| {
            let (mut spare, mut lent) = ((Vec::new(), Vec::new()), l.try_borrow_mut());
            let (live, sparse) = lent.as_deref_mut().unwrap_or(&mut spare);
            let k = self.tape.live_into_canonical(ch, live);
            // Check worthiness BEFORE locking `self.kids` or building a key: ~77% of calls keep
            // `self` and need zero locking or hashing.
            if !self.worth(k, live, leaf) {
                return self.clone();
            }
            sparse.clear();
            for (idx, &c) in ch.iter().enumerate() {
                if c != BOTH {
                    sparse.push((idx as u32, c));
                }
            }
            if sparse.is_empty() {
                return self.clone();
            }
            if let Some(n) = self.kids.lock().unwrap().get(sparse.as_slice()).and_then(Kid::get) {
                return n;
            }
            let n = Narrow::new(Cow::Owned(self.tape.simplify(ch)), next_id);
            let mut kids = self.kids.lock().unwrap();
            if let Some(made) = kids.get(sparse.as_slice()).and_then(Kid::get) {
                return made;
            }
            let keep = kept.take(n.tape.len());
            kids.insert(sparse.as_slice().into(), if keep { Kid::Kept(n.clone()) } else { Kid::Seen(Arc::downgrade(&n)) });
            n
        })
    }
}

/// The memo of narrowed tapes let go of on every thread: a large body's is millions of
/// allocations, and freed on one thread it held the others idle for a second. Its first few
/// branchings are spread (`splits` of them above), however long the one-kid chain to them.
pub(super) fn let_go(n: Arc<Narrow>, splits: usize) {
    use rayon::prelude::*;
    let Ok(n) = Arc::try_unwrap(n) else { return };
    let kids: Vec<Arc<Narrow>> = n.kids.into_inner().unwrap_or_else(|e| e.into_inner()).into_values().filter_map(|k| if let Kid::Kept(k) = k { Some(k) } else { None }).collect();
    if splits < 5 && kids.len() > 1 {
        kids.into_par_iter().for_each(|k| let_go(k, splits + 1));
    } else {
        kids.into_iter().for_each(|k| let_go(k, splits));
    }
}
