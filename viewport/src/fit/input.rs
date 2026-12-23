//! The cut: a body's box halved down to cells where its surface may be, each box bounded on its
//! tape narrowed for it (`narrow`), and a box short enough fitted whole above the cell.

use super::boxes::{self, Part};
use super::eval::{Batch, LANES};
use super::memo::ExactAxisMemo;
use super::narrow::{ABOVE, Kept, Memo, Narrow, Programs, SHORT, let_go};
use super::plain::eval_tape_plain;
use super::shorten::shorten_into;
use super::tree::Lent;
use super::{BodyIn, InCell, Options, Step};
use crate::ink_open::program::Program;
use ink::eval::{Ctx, eval_interval};
use ink::interval::I;
use ink::tape::{BOTH, Tape};
use std::borrow::Cow;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

type V = [f64; 3];

pub fn fittable(s: &[Step]) -> bool {
    s.iter().all(|x| x.op != 4 && x.op <= 24)
}

#[inline]
fn split_mid(lo: f64, hi: f64) -> f64 {
    ((lo as f32) * 0.5 + (hi as f32) * 0.5) as f64
}

/// True iff halving `[lo0, hi0]` and `[lo1, hi1]` via `split_mid` produces bit-identical widths
/// down to cell size `s`, guaranteeing `split()` and `above()` take identical paths on both halves.
fn mirror_axis_exact(lo0: f64, hi0: f64, lo1: f64, hi1: f64, s: f64, rem: u8) -> bool {
    let w0 = hi0 - lo0;
    if w0 != hi1 - lo1 {
        return false;
    }
    if w0 <= s {
        return true;
    }
    if rem == 0 {
        return false;
    }
    let m0 = split_mid(lo0, hi0);
    let m1 = split_mid(lo1, hi1);
    let ok0 = m0 > lo0 && m0 < hi0;
    let ok1 = m1 > lo1 && m1 < hi1;
    if ok0 != ok1 {
        return false;
    }
    if !ok0 {
        return true;
    }
    mirror_axis_exact(lo0, m0, lo1, m1, s, rem - 1) && mirror_axis_exact(m0, hi0, m1, hi1, s, rem - 1)
}

#[inline]
fn locate_split_dyadic(lo: f64, hi: f64, sub_lo: f32, sub_hi: f32) -> Option<(u8, u32)> {
    let (mut l, mut h) = (lo, hi);
    let (mut depth, mut idx) = (0u8, 0u32);
    while (l as f32) != sub_lo || (h as f32) != sub_hi {
        if depth >= 24 {
            return None;
        }
        let m = split_mid(l, h);
        if !(m > l && m < h) {
            return None;
        }
        let mf = m as f32;
        if sub_hi <= mf {
            h = m;
            idx <<= 1;
        } else if sub_lo >= mf {
            l = m;
            idx = (idx << 1) | 1;
        } else {
            return None;
        }
        depth += 1;
    }
    Some((depth, idx))
}

#[inline]
fn apply_split_dyadic(lo: f64, hi: f64, depth: u8, idx: u32) -> (f32, f32) {
    let (mut l, mut h) = (lo, hi);
    for step in 0..depth {
        let m = split_mid(l, h);
        if (idx >> (depth - 1 - step)) & 1 == 0 {
            h = m;
        } else {
            l = m;
        }
    }
    (l as f32, h as f32)
}

struct Cut<'a> {
    ctx: &'a Ctx,
    s: f64,
    o: &'a Options,
    late: &'a Late<'a>,
    kept: &'a Kept<'a>,
    programs: &'a Programs,
    next_id: AtomicU32,
    exact_memo: ExactAxisMemo,
    far: Option<Vec<usize>>,
}

#[derive(Default)]
struct Out {
    cells: Vec<InCell>,
    fitted: Vec<(InCell, Part)>,
}

impl Out {
    fn append(&mut self, o: &mut Out) {
        self.cells.append(&mut o.cells);
        self.fitted.append(&mut o.fitted);
    }
}

/// The copies of a repeat a box is fitted with at most, each on its side of a seam (repeat.rs).
const REPEATS: usize = 4;

fn above(lo: V, hi: V, s: f64, levels: u32) -> Option<u32> {
    let e: V = std::array::from_fn(|a| hi[a] - lo[a]);
    let (long, short) = (e[0].max(e[1]).max(e[2]), e[0].min(e[1]).min(e[2]));
    let l = (1..=levels.min(64)).find(|&l| long <= s * f64::from(l).exp2())?;
    (short > s * f64::from(l - 1).exp2()).then_some(l)
}

/// A box's formula with its repeats as the box has them (repeat.rs: one copy's steps, or a few
/// copies' joined), and the formula's own, for its slope (`gather`).
struct Formula<'n, 't> {
    steps: Arc<Vec<Step>>,
    /// 3-bit mask of spatial coordinates read by `steps`.
    axes: u8,
    /// Stable integer key for `ExactAxisMemo` (present for uncollapsed `Narrow` formulas, zero
    /// interning required).
    memo_id: Option<u32>,
    /// Made when a leaf cell is first given it: a formula shortened for a box (`cells`) may be
    /// fitted whole, or cut to nothing, below it.
    program: OnceLock<u32>,
    /// Uncollapsed `Narrow` whose program supplies `raw_program` (lazily interned only when a leaf
    /// cell is emitted).
    raw_narrow: &'n Narrow<'t>,
    /// Its repeats written out for the box (or a box above it): not the tape's own steps.
    collapsed: bool,
    /// The steps as each box below one a repeat was collapsed for is bounded (`below`).
    batch: OnceLock<Option<Batch>>,
}

impl<'n, 't> Formula<'n, 't> {
    fn new(memo_id: Option<u32>, steps: Arc<Vec<Step>>, raw_narrow: &'n Narrow<'t>, collapsed: bool) -> Formula<'n, 't> {
        let axes = boxes::active_axes(&steps);
        Formula { steps, axes, memo_id, program: OnceLock::new(), raw_narrow, collapsed, batch: OnceLock::new() }
    }

    fn program(&self, ctx: &Ctx, programs: &Programs) -> u32 {
        if !self.collapsed {
            return self.raw_narrow.intern_id(ctx, programs);
        }
        *self.program.get_or_init(|| programs.intern(self.steps.clone()).0)
    }

    fn raw_program(&self, ctx: &Ctx, programs: &Programs) -> u32 {
        self.raw_narrow.intern_id(ctx, programs)
    }

    fn batch(&self, ctx: &Ctx) -> Option<&Batch> {
        if !self.collapsed {
            return self.raw_narrow.batch(ctx);
        }
        self.batch.get_or_init(|| Batch::new(&self.steps)).as_ref()
    }
}

/// How the cut halves a box: along its longest side (the far plan's, `scene::far_cut`), at the
/// middle in f32; and whether it is a cell, its side a cell's or no float between its ends.
fn split(c: &Cut, lo: V, hi: V, depth: usize) -> (usize, f64, bool) {
    let (axis, leaf) = match &c.far {
        Some(plan) => plan.get(depth).map_or((0, true), |&a| (a, false)),
        None => {
            let a = (0..3).max_by(|&a, &b| (hi[a] - lo[a]).total_cmp(&(hi[b] - lo[b])).then(b.cmp(&a))).unwrap();
            (a, hi[a] - lo[a] <= c.s || depth >= 64)
        }
    };
    let mid = split_mid(lo[axis], hi[axis]);
    (axis, mid, leaf || !(mid > lo[axis] && mid < hi[axis]))
}

/// The level a box not a cell is fitted whole at, above the cell, where its formula is short
/// enough (`cells`).
fn fitted_above(c: &Cut, lo: V, hi: V) -> Option<u32> {
    above(lo, hi, c.s, c.o.levels).filter(|_| c.o.surfaces > 0 && c.far.is_none())
}

fn halves(lo: V, hi: V, axis: usize, mid: f64) -> [(V, V); 2] {
    let (mut a0, mut a1) = (hi, lo);
    (a0[axis], a1[axis]) = (mid, mid);
    [(lo, a0), (a1, hi)]
}

fn straddles(r: I) -> bool {
    !(r.lo > 0. || r.hi < 0.)
}

/// The cut below the box `lo`..`hi`: its cells, and the boxes fitted whole above the cell. Below
/// a repeat collapsed for a box above (`from`), the box is bounded on the collapsed formula, by
/// that box's pass where it was (`known`, `below`).
#[allow(clippy::too_many_arguments)]
fn cells<'a, 't>(n: &Arc<Narrow<'t>>, c: &Cut<'a>, lo: V, hi: V, depth: usize, out: &mut Out, t: &mut Option<Lent<'a>>, from: Option<&Formula<'_, 't>>, known: bool) {
    thread_local! {
        static CHOICES: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
        static SHORT_BUF: std::cell::RefCell<Vec<Step>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    if c.late.is_late() {
        return;
    }
    let (axis, mid, leaf) = split(c, lo, hi, depth);
    let mut plain_undecided = false;
    let narrowed;
    let n = if let Some(b) = from.and_then(|f| f.batch(c.ctx)) {
        if !known && !straddles(b.bound::<1>(&[lo], &[hi])[0]) {
            return;
        }
        n
    } else {
        let can_narrow = n.has_branch || n.tape.affine_eligible();
        let want_narrow = !n.tape.forms.is_empty() || (can_narrow && ((!leaf && n.tape.len() > SHORT) || (leaf && n.tape.len() > ABOVE && from.is_none())));
        let bx = std::array::from_fn(|a| I::new(lo[a], hi[a]));
        narrowed = if !want_narrow {
            let r = if n.fast_plain { eval_tape_plain(&n.tape, c.ctx, bx, None) } else { eval_interval(&n.tape, c.ctx, bx, None) };
            let ok = straddles(r);
            if ok && n.fast_plain && !n.has_branch {
                plain_undecided = true;
            }
            ok.then(|| n.clone())
        } else {
            CHOICES.with(|ch| {
                let (mut spare, mut lent) = (Vec::new(), ch.try_borrow_mut());
                let ch = lent.as_deref_mut().unwrap_or(&mut spare);
                ch.clear();
                ch.resize(n.tape.len(), BOTH);
                let used_plain = n.fast_plain && !n.tape.affine_eligible();
                let r = if used_plain { eval_tape_plain(&n.tape, c.ctx, bx, Some(&mut ch[..])) } else { eval_interval(&n.tape, c.ctx, bx, Some(&mut ch[..])) };
                if !straddles(r) {
                    return None;
                }
                if used_plain && ch.iter().all(|&x| x == BOTH) {
                    plain_undecided = true;
                    return Some(n.clone());
                }
                // (A leaf's tape is only lowered, and one given its formula by a box above is not.)
                Some(if leaf && from.is_some() { n.clone() } else { n.narrowed(ch, c.kept, &c.next_id, leaf) })
            })
        };
        let Some(n) = &narrowed else { return };
        n
    };
    let own = std::cell::OnceCell::new();
    let collapse = || {
        own.get_or_init(|| {
            let (steps_, _) = n.lowered(c.ctx);
            if n.floor
                && !steps_.is_empty()
                && let Some(q) = crate::repeat::collapse(steps_, &[steps_.len() as u32 - 1], lo, hi, REPEATS, false)
            {
                return Formula::new(None, Arc::new(q.code), n, true);
            }
            Formula::new(Some(n.id), steps_.clone(), n, false)
        })
    };
    let mine = || from.unwrap_or_else(collapse);
    let cell = || {
        let f = mine();
        InCell { lo: lo.map(|v| v as f32), hi: hi.map(|v| v as f32), program: f.program(c.ctx, c.programs), raw_program: f.raw_program(c.ctx, c.programs) }
    };
    if leaf {
        out.cells.push(cell());
        return;
    }
    // A collapsed repeat's formula, shortened for the box, is the formula of each box below it:
    // its copies far from the box, and their branches, are bounded and cut no more.
    let mut shorter = None;
    let mut tape_batch: Option<Batch> = None;
    let mut use_narrow_batch = false;
    // (A repeat's tape too long to fit above the cell may be short where collapsed for the box.)
    if let Some(l) = fitted_above(c, lo, hi).filter(|_| from.is_some() || n.tape.len() <= ABOVE || n.floor && mine().collapsed) {
        let (flo, fhi) = (lo.map(|v| v as f32), hi.map(|v| v as f32));
        // (Shortened for the box, as a cell's is: a fillet's `corner-reach` lowered is thousands of
        // steps, and a repeat's copies were written out for a box above.)
        let f = mine();
        let done = SHORT_BUF.with(|buf_cell| {
            let (mut spare, mut lent) = (Vec::new(), buf_cell.try_borrow_mut());
            let buf = lent.as_deref_mut().unwrap_or(&mut spare);
            // If `eval_tape_plain` just evaluated this exact `[flo, fhi]` box on the uncollapsed
            // tape and found zero decided branches (and straddling), `shorten_into` is guaranteed
            // to return `Some((&f.steps, false))` without running the interval pass a second time.
            let same_f32_box = (flo[0] as f64) == lo[0]
                && (flo[1] as f64) == lo[1]
                && (flo[2] as f64) == lo[2]
                && (fhi[0] as f64) == hi[0]
                && (fhi[1] as f64) == hi[1]
                && (fhi[2] as f64) == hi[2];
            let (short, shortened) = if plain_undecided && from.is_none() && !f.collapsed && same_f32_box {
                (f.steps.as_slice(), false)
            } else {
                let Some(pair) = shorten_into(&f.steps, flo, fhi, true, buf) else {
                    return true;
                };
                pair
            };
            let borrowed = !shortened;
            let short_axes = if borrowed { f.axes } else { boxes::active_axes(short) };
            if f.collapsed && short.len() * 10 < f.steps.len() * 8 {
                shorter = Some(Formula::new(None, Arc::new(short.to_vec()), f.raw_narrow, true));
            }
            if short.len() <= ABOVE {
                let axes = short_axes;
                let prog_id = borrowed.then_some(f.memo_id).flatten();
                let mut fit = || {
                    let leaf = boxes::cell_size(axes, flo, fhi) / f64::from(l).exp2();
                    let t = t.get_or_insert_with(|| c.kept.memo.tables.lend());
                    boxes::fit_exact(short, flo, fhi, (c.o.tol * leaf).max(c.o.least), c.o.surfaces, t)
                };
                // (A formula that reads one or two coordinates is fitted alike along the others.)
                let built = if axes != 0b111 && axes != 0 {
                    let hit = match prog_id {
                        Some(id) => c.exact_memo.get_prog(id, axes, l, flo, fhi),
                        None => c.exact_memo.get(short, axes, l, flo, fhi),
                    };
                    hit.unwrap_or_else(|| {
                        let built = fit();
                        match prog_id {
                            Some(id) => c.exact_memo.put_prog(id, axes, l, flo, fhi, &built),
                            None => c.exact_memo.put(short, axes, l, flo, fhi, &built),
                        }
                        built
                    })
                } else {
                    fit()
                };
                match built.state {
                    1 if built.atoms.len() <= c.o.surfaces => {
                        // Exact-fitted boxes above the cell never read `program`/`raw_program`
                        // during fitting (only `b.full == 0` is needed as a valid slot index).
                        out.fitted.push((InCell { lo: flo, hi: fhi, program: 0, raw_program: 0 }, Part { lo: flo, hi: fhi, built }));
                        return true;
                    }
                    2 => return true,
                    _ => {}
                }
            }
            // (A tape that needs no corner narrowed out, nor repeat collapsed, is cut to the boxes
            // below as `below` cuts a collapsed repeat's, each but the cells bounded and narrowed by
            // its tape as before: what the boxes between would narrow it to, they narrow it to.)
            if from.is_none() && !f.collapsed && n.tape.forms.is_empty() && !n.floor {
                if borrowed {
                    use_narrow_batch = true;
                } else {
                    tape_batch = Batch::new(short);
                }
            }
            false
        });
        if done {
            return;
        }
    }
    // (A repeat's copies written out for this box are the copies of each box below it: kept, not
    // made again in each.)
    let from = shorter.as_ref().or(from).or_else(|| own.get().filter(|f| f.collapsed && !f.steps.iter().any(|x| x.op == 14)));
    // When splitting along an axis unreferenced by the active formula (`from` when carried, else
    // `n.tape`), solve the first half once and mirror its emitted cells and exact-fitted boxes
    // onto the second half.
    let active_axes = match from {
        Some(f) if f.batch(c.ctx).is_some() => f.axes,
        Some(f) => n.axes | f.axes,
        None => n.axes,
    };
    let inactive_split = c.far.is_none() && (active_axes & (1 << axis)) == 0;
    if inactive_split {
        let [(lo0, hi0), (lo1, hi1)] = halves(lo, hi, axis, mid);
        if mirror_axis_exact(lo0[axis], hi0[axis], lo1[axis], hi1[axis], c.s, 6) {
            let mut sub = Out::default();
            cells(n, c, lo0, hi0, depth + 1, &mut sub, t, from, false);
            if c.late.is_late() {
                return;
            }
            // The first half's span of a box below it, in the second half.
            let moved = |lo: f32, hi: f32| locate_split_dyadic(lo0[axis], hi0[axis], lo, hi).map(|(d, idx)| apply_split_dyadic(lo1[axis], hi1[axis], d, idx));
            let mut mirrored_cells = Vec::with_capacity(sub.cells.len());
            let mut mirrored_fitted = Vec::with_capacity(sub.fitted.len());
            let mut ok = true;
            for cell in &sub.cells {
                let Some((mlo, mhi)) = moved(cell.lo[axis], cell.hi[axis]) else {
                    ok = false;
                    break;
                };
                let mut m = *cell;
                (m.lo[axis], m.hi[axis]) = (mlo, mhi);
                mirrored_cells.push(m);
            }
            if ok {
                for (cell, part) in &sub.fitted {
                    let Some((mlo, mhi)) = moved(cell.lo[axis], cell.hi[axis]) else {
                        ok = false;
                        break;
                    };
                    let (mut mc, mut mp) = (*cell, part.clone());
                    (mc.lo[axis], mc.hi[axis]) = (mlo, mhi);
                    (mp.lo[axis], mp.hi[axis]) = (mlo, mhi);
                    mirrored_fitted.push((mc, mp));
                }
            }
            out.append(&mut sub);
            if ok {
                out.cells.append(&mut mirrored_cells);
                out.fitted.append(&mut mirrored_fitted);
                return;
            }
            cells(n, c, lo1, hi1, depth + 1, out, t, from, false);
            return;
        }
    }
    if let Some(f) = from.filter(|f| f.batch(c.ctx).is_some()) {
        return below(n, c, lo, hi, depth, (axis, mid), out, t, f.batch(c.ctx).unwrap(), f, true);
    }
    if use_narrow_batch && let Some(b) = n.batch(c.ctx) {
        return below(n, c, lo, hi, depth, (axis, mid), out, t, b, mine(), false);
    }
    if let Some(b) = &tape_batch {
        return below(n, c, lo, hi, depth, (axis, mid), out, t, b, mine(), false);
    }
    let [(lo0, hi0), (lo1, hi1)] = halves(lo, hi, axis, mid);
    if depth < 12 {
        let (mut x, mut y) = (Out::default(), Out::default());
        rayon::join(|| cells(n, c, lo0, hi0, depth + 1, &mut x, t, from, false), || cells(n, c, lo1, hi1, depth + 1, &mut y, &mut None, from, false));
        out.append(&mut x);
        out.append(&mut y);
    } else {
        cells(n, c, lo0, hi0, depth + 1, out, t, from, false);
        cells(n, c, lo1, hi1, depth + 1, out, t, from, false);
    }
}

/// A box the cut makes below another: where it is, how deep, and whether it is a cell.
type Sub = (V, V, usize, bool);

/// The boxes a box not a cell is cut into, to `levels` halvings down, stopping at cells, boxes
/// fitted above the cell, or splits along an inactive axis (so `cells` mirrors them in O(1)).
#[allow(clippy::too_many_arguments)]
fn kids(c: &Cut, lo: V, hi: V, depth: usize, (axis, mid): (usize, f64), levels: usize, active_axes: u8, out: &mut [Sub; LANES], n_out: &mut usize) {
    for (lo, hi) in halves(lo, hi, axis, mid) {
        let (axis, mid, leaf) = split(c, lo, hi, depth + 1);
        let inactive = c.far.is_none() && (active_axes & (1 << axis)) == 0;
        if leaf || levels == 1 || inactive || fitted_above(c, lo, hi).is_some() {
            out[*n_out] = (lo, hi, depth + 1, leaf);
            *n_out += 1;
        } else {
            kids(c, lo, hi, depth + 1, (axis, mid), levels - 1, active_axes, out, n_out);
        }
    }
}

/// The cut below a box a repeat was collapsed for (`f`), or one below it: nothing is narrowed or
/// collapsed there, and nothing fitted but where a box is fitted above the cell, so the boxes to
/// that or the cells, eight at most, are bounded together on the collapsed formula (`b`), and
/// those between not at all. Not `carried`, `f` is the box's own formula, its cells' (`cells`
/// cuts each other box below it from its tape).
#[allow(clippy::too_many_arguments)]
fn below<'a, 't>(
    n: &Arc<Narrow<'t>>,
    c: &Cut<'a>,
    lo: V,
    hi: V,
    depth: usize,
    cut: (usize, f64),
    out: &mut Out,
    t: &mut Option<Lent<'a>>,
    b: &Batch,
    f: &Formula<'_, 't>,
    carried: bool,
) {
    let from = carried.then_some(f);
    let active_axes = if carried { f.axes } else { 0b111 };
    let mut ks: [Sub; LANES] = [([0.0; 3], [0.0; 3], 0, false); LANES];
    let mut n_ks = 0usize;
    kids(c, lo, hi, depth, cut, 3, active_axes, &mut ks, &mut n_ks);
    let last = n_ks - 1;
    // (Two or four lanes where the box is cut into as few: a lane past the boxes is the last's.)
    let (l, h): ([V; LANES], [V; LANES]) = (std::array::from_fn(|k| ks[k.min(last)].0), std::array::from_fn(|k| ks[k.min(last)].1));
    let mut r = [I::point(0.0); LANES];
    match n_ks {
        ..=2 => {
            let v = b.bound::<2>(&[l[0], l[1]], &[h[0], h[1]]);
            r[..n_ks].copy_from_slice(&v[..n_ks]);
        }
        3 | 4 => {
            let v = b.bound::<4>(&[l[0], l[1], l[2], l[3]], &[h[0], h[1], h[2], h[3]]);
            r[..n_ks].copy_from_slice(&v[..n_ks]);
        }
        _ => {
            r = b.bound::<LANES>(&l, &h);
        }
    }
    let mut live: [Sub; LANES] = [([0.0; 3], [0.0; 3], 0, false); LANES];
    let mut n_live = 0usize;
    let mut non_leaf = 0usize;
    for i in 0..n_ks {
        if straddles(r[i]) {
            live[n_live] = ks[i];
            non_leaf += (!ks[i].3) as usize;
            n_live += 1;
        }
    }
    let cell =
        |(lo, hi, _, _): Sub| InCell { lo: lo.map(|v| v as f32), hi: hi.map(|v| v as f32), program: f.program(c.ctx, c.programs), raw_program: f.raw_program(c.ctx, c.programs) };
    if depth < 12 && non_leaf > 1 {
        use rayon::prelude::*;
        let outs: Vec<Out> = live[..n_live]
            .par_iter()
            .map(|&k| {
                let mut o = Out::default();
                if k.3 {
                    o.cells.push(cell(k));
                } else {
                    cells(n, c, k.0, k.1, k.2, &mut o, &mut None, from, carried);
                }
                o
            })
            .collect();
        for mut o in outs {
            out.append(&mut o);
        }
    } else {
        for &k in &live[..n_live] {
            if k.3 {
                out.cells.push(cell(k));
            } else {
                cells(n, c, k.0, k.1, k.2, out, t, from, carried);
            }
        }
    }
}

pub struct Late<'a> {
    at: Option<std::time::Instant>,
    cancel: Option<&'a std::sync::atomic::AtomicBool>,
    stopped: std::sync::atomic::AtomicBool,
}

impl<'a> Late<'a> {
    pub fn new(at: Option<std::time::Instant>) -> Late<'a> {
        Late { at, cancel: None, stopped: Default::default() }
    }

    pub fn or_cancelled(self, cancel: Option<&'a std::sync::atomic::AtomicBool>) -> Late<'a> {
        Late { cancel, ..self }
    }

    pub fn stop(&self) {
        self.stopped.store(true, Relaxed);
    }

    pub fn is_late(&self) -> bool {
        if self.stopped.load(Relaxed) {
            return true;
        }
        let late = self.at.is_some_and(|t| std::time::Instant::now() >= t) || self.cancel.is_some_and(|c| c.load(Relaxed));
        if late {
            self.stopped.store(true, Relaxed);
        }
        late
    }
}

pub fn lowered(tape: &Tape, ctx: &Ctx) -> Vec<Step> {
    Program::steps_from_tape(tape, ctx)
}

#[allow(clippy::too_many_arguments)]
pub fn body_until(name: &str, tape: &Tape, ctx: &Ctx, lo: V, hi: V, s: f64, o: &Options, late: Option<&Late>, memo: &Memo) -> Option<BodyIn> {
    body_until_lowered(name, tape, None, ctx, lo, hi, s, o, late, memo)
}

#[allow(clippy::too_many_arguments)]
pub fn body_until_lowered(
    name: &str,
    tape: &Tape,
    lowered: Option<Arc<Vec<Step>>>,
    ctx: &Ctx,
    lo: V,
    hi: V,
    s: f64,
    o: &Options,
    late: Option<&Late>,
    memo: &Memo,
) -> Option<BodyIn> {
    let never = Late::new(None);
    let late = late.unwrap_or(&never);
    let next_id = AtomicU32::new(1);
    let root = Narrow::new_with_lowered(Cow::Borrowed(tape), &next_id, lowered);
    let programs = Programs::default();
    let mut b = BodyIn { name: name.into(), lo: lo.map(|v| v as f32), hi: hi.map(|v| v as f32), programs: vec![], cells: vec![], full: 0, fitted: vec![] };
    if !fittable(&root.lowered(ctx).0) {
        b.programs.push(vec![Step { op: 0, v: 1.0, ..Default::default() }]);
        return Some(b);
    }
    // Always intern the root program at index 0 (`b.full = 0`).
    let _ = root.intern_id(ctx, &programs);
    let kept = Kept { memo, mine: AtomicUsize::new(0) };
    let mut out = Out::default();
    cells(
        &root,
        &Cut { ctx, s, o, late, kept: &kept, programs: &programs, next_id, exact_memo: ExactAxisMemo::new(), far: crate::scene::far_cut(lo, hi, s) },
        lo,
        hi,
        0,
        &mut out,
        &mut None,
        None,
        false,
    );
    let_go(root, 0);
    drop(kept);
    if late.is_late() {
        return None;
    }
    (b.cells, b.fitted) = out.fitted.into_iter().unzip();
    b.cells.append(&mut out.cells);
    b.programs = programs.done();
    Some(b)
}

pub fn guess_cells(lo: V, hi: V, s: f64) -> f64 {
    let e: V = std::array::from_fn(|k| (hi[k] - lo[k]).max(s));
    2.0 * (e[0] * e[1] + e[1] * e[2] + e[2] * e[0]) / (s * s)
}
