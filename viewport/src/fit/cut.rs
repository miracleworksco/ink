//! The cut: a body's box halved down to cells where its surface may be. Each box's formula is
//! shortened for it from the box's above (`shorten`), eight boxes at a time; one short enough is
//! fitted whole above the cell, and a cell is fitted where it is reached.

use super::boxes::{self, Box3, Work};
use super::memo::{AxisMemo, ExactAxisMemo, emit_cached};
use super::model::LANES;
use super::store::{built_hash, cell_slope};
use super::stream::Fits;
use super::tree::Tables;
use super::{Options, Step};
use crate::ink_open::program::Program;
use ink::eval::Ctx;
use ink::tape::Tape;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

type V = [f32; 3];

pub fn fittable(s: &[Step]) -> bool {
    s.iter().all(|x| x.op != 4 && x.op <= 24)
}

#[inline]
fn middle(lo: f32, hi: f32) -> f32 {
    lo * 0.5 + hi * 0.5
}

/// True iff halving `[lo0, hi0]` and `[lo1, hi1]` gives bit-identical widths down to cell size `s`,
/// so that both halves are cut alike.
fn mirror_axis_exact((lo0, hi0): (f32, f32), (lo1, hi1): (f32, f32), s: f64, rem: u8) -> bool {
    let w0 = hi0 as f64 - lo0 as f64;
    if w0 != hi1 as f64 - lo1 as f64 {
        return false;
    }
    if w0 <= s {
        return true;
    }
    if rem == 0 {
        return false;
    }
    let (m0, m1) = (middle(lo0, hi0), middle(lo1, hi1));
    let (ok0, ok1) = (m0 > lo0 && m0 < hi0, m1 > lo1 && m1 < hi1);
    if ok0 != ok1 {
        return false;
    }
    !ok0 || (mirror_axis_exact((lo0, m0), (lo1, m1), s, rem - 1) && mirror_axis_exact((m0, hi0), (m1, hi1), s, rem - 1))
}

/// Where `lo..hi`, a piece of `of` halved some times, lies in `to` halved alike.
fn moved(lo: f32, hi: f32, of: (f32, f32), to: (f32, f32)) -> Option<(f32, f32)> {
    let ((mut l, mut h), (mut a, mut b)) = (of, to);
    for _ in 0..24 {
        if (l, h) == (lo, hi) {
            return Some((a, b));
        }
        let (m, n) = (middle(l, h), middle(a, b));
        if !(l < m && m < h && a < n && n < b) {
            return None;
        }
        if hi <= m {
            (h, b) = (m, n);
        } else if lo >= m {
            (l, a) = (m, n);
        } else {
            return None;
        }
    }
    None
}

/// The longest formula fitted whole above the cell.
const ABOVE: usize = 256;

/// The copies of a repeat a box is fitted with at most, each on its side of a seam (repeat.rs).
const REPEATS: usize = 4;

struct Cut<'a> {
    s: f64,
    o: &'a Options,
    late: &'a Late<'a>,
    tables: &'a Tables,
    exact: ExactAxisMemo,
    axis: AxisMemo,
    far: Option<Vec<usize>>,
}

/// A box of the cut: how deep in it, and whether it is a cell.
#[derive(Clone, Copy)]
struct Sub {
    lo: V,
    hi: V,
    depth: usize,
    leaf: bool,
}

fn widest(lo: V, hi: V) -> f64 {
    (0..3).map(|a| hi[a] as f64 - lo[a] as f64).fold(0.0, f64::max)
}

impl Cut<'_> {
    /// How the cut halves a box: along its longest side (the far plan's, `scene::far_cut`), at the
    /// middle; and whether it is a cell, its side a cell's or no float between its ends.
    fn split(&self, lo: V, hi: V, depth: usize) -> (usize, f32, bool) {
        let side = |a: usize| hi[a] as f64 - lo[a] as f64;
        let (axis, leaf) = match &self.far {
            Some(plan) => plan.get(depth).map_or((0, true), |&a| (a, false)),
            None => {
                let a = (0..3).max_by(|&a, &b| side(a).total_cmp(&side(b)).then(b.cmp(&a))).unwrap();
                (a, side(a) <= self.s || depth >= 64)
            }
        };
        let mid = middle(lo[axis], hi[axis]);
        (axis, mid, leaf || !(mid > lo[axis] && mid < hi[axis]))
    }

    fn sub(&self, lo: V, hi: V, depth: usize) -> Sub {
        Sub { lo, hi, depth, leaf: self.split(lo, hi, depth).2 }
    }

    /// The level a box not a cell is fitted whole at, above the cell, where its formula is short
    /// enough: near enough a cube of so many cells.
    fn above(&self, lo: V, hi: V) -> Option<u32> {
        if self.o.surfaces == 0 || self.far.is_some() {
            return None;
        }
        let shortest = (0..3).map(|a| hi[a] as f64 - lo[a] as f64).fold(f64::INFINITY, f64::min);
        let l = (1..=self.o.levels.min(64)).find(|&l| widest(lo, hi) <= self.s * f64::from(l).exp2())?;
        (shortest > self.s * f64::from(l - 1).exp2()).then_some(l)
    }

    /// The boxes a box not a cell is cut into, to `levels` halvings down, stopping at cells, at
    /// boxes to be tried above the cell, and at a halving along an axis the formula does not read
    /// (`axes`: `walk` moves one half to the other).
    fn kids(&self, b: Sub, axes: u8, levels: usize, out: &mut Vec<Sub>) {
        let (axis, mid, _) = self.split(b.lo, b.hi, b.depth);
        for (lo, hi) in halves(b.lo, b.hi, axis, mid) {
            let (axis, _, leaf) = self.split(lo, hi, b.depth + 1);
            let sub = Sub { lo, hi, depth: b.depth + 1, leaf };
            if leaf || levels == 1 || (self.far.is_none() && axes & (1 << axis) == 0) || self.above(lo, hi).is_some() {
                out.push(sub);
            } else {
                self.kids(sub, axes, levels - 1, out);
            }
        }
    }

    /// The cut from the box `b` down. `ssa` is its formula, as short as it was worth making; `raw`
    /// the formula that was made from where its repeats have been written out, for its slope.
    fn walk(&self, ssa: &[Step], raw: Option<&[Step]>, b: Sub, w: &mut Work, out: &mut Fits) {
        if self.late.is_late() {
            return;
        }
        let Sub { lo, hi, depth, .. } = b;
        let apart;
        let (ssa, raw) = match ssa.iter().any(|x| x.op == 14).then(|| crate::repeat::collapse(ssa, &[ssa.len() as u32 - 1], lo.map(f64::from), hi.map(f64::from), REPEATS, false)) {
            Some(Some(q)) => match w.shortened(&q.code, &[(lo, hi)], 1) {
                [Some((short, was)), ..] => {
                    apart = if was { short } else { q.code };
                    (&apart[..], raw.or(Some(ssa)))
                }
                _ => return,
            },
            _ => (ssa, raw),
        };
        let axes = boxes::active_axes(ssa);
        if b.leaf {
            return self.cell(ssa, raw, axes, lo, hi, w, out);
        }
        if let Some(l) = self.above(lo, hi).filter(|_| ssa.len() <= ABOVE) {
            // (A formula that reads one or two coordinates is fitted alike along the others.)
            let flat = axes != 0b111 && axes != 0;
            let kept = if flat { self.exact.get(ssa, axes, l, lo, hi) } else { None };
            let built = kept.unwrap_or_else(|| {
                let leaf = boxes::cell_size(axes, lo, hi) / f64::from(l).exp2();
                let built = boxes::fit_exact(ssa, lo, hi, (self.o.tol * leaf).max(self.o.least), self.o.surfaces, w);
                if flat {
                    self.exact.put(ssa, axes, l, lo, hi, &built);
                }
                built
            });
            match built.state {
                1 if built.atoms.len() <= self.o.surfaces => {
                    out.count += 1;
                    return out.push(lo, hi, &built, built_hash(&built), 0.0);
                }
                2 => return,
                _ => {}
            }
        }
        let (axis, mid, _) = self.split(lo, hi, depth);
        if self.far.is_none() && axes & (1 << axis) == 0 {
            let [first, second] = halves(lo, hi, axis, mid);
            let (from, to) = ((first.0[axis], first.1[axis]), (second.0[axis], second.1[axis]));
            if mirror_axis_exact(from, to, self.s, 6) {
                let mut half = Fits::default();
                self.over(ssa, raw, &[self.sub(first.0, first.1, depth + 1)], w, &mut half);
                let twice = half.mirror(axis, |lo, hi| moved(lo, hi, from, to));
                out.append(half);
                if !twice {
                    self.over(ssa, raw, &[self.sub(second.0, second.1, depth + 1)], w, out);
                }
                return;
            }
        }
        let mut kids = Vec::with_capacity(8);
        self.kids(b, axes, 3, &mut kids);
        self.over(ssa, raw, &kids, w, out);
    }

    /// The cut from each of `kids` down, that may hold the surface, `ssa` the formula of the box
    /// they are in.
    fn over(&self, ssa: &[Step], raw: Option<&[Step]>, kids: &[Sub], w: &mut Work, out: &mut Fits) {
        let mut live: Vec<(Sub, Option<Vec<Step>>)> = Vec::with_capacity(kids.len());
        for ks in kids.chunks(LANES) {
            let mut at: [Box3; LANES] = [(ks[0].lo, ks[0].hi); LANES];
            for (at, k) in at.iter_mut().zip(ks) {
                *at = (k.lo, k.hi);
            }
            // (A cell is fitted with its formula; a box above it only makes shorter ones of it.)
            let least = if ks.iter().any(|k| k.leaf) { 1 } else { (ssa.len() / 16).max(1) };
            for (&k, short) in ks.iter().zip(w.shortened(ssa, &at[..ks.len()], least)) {
                match short {
                    Some((s, true)) => live.push((k, Some(s))),
                    Some((s, false)) => {
                        w.give_back(s);
                        live.push((k, None));
                    }
                    None => {}
                }
            }
        }
        if live.len() > 1 && widest(kids[0].lo, kids[0].hi) > 2.0 * self.s {
            use rayon::prelude::*;
            let made: Vec<Fits> = live
                .into_par_iter()
                .with_max_len(1)
                .map(|(k, s)| {
                    let mut out = Fits::default();
                    self.walk(s.as_deref().unwrap_or(ssa), raw, k, &mut self.tables.lend(), &mut out);
                    out
                })
                .collect();
            made.into_iter().for_each(|m| out.append(m));
        } else {
            for (k, s) in live {
                self.walk(s.as_deref().unwrap_or(ssa), raw, k, w, out);
                if let Some(s) = s {
                    w.give_back(s);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cell(&self, ssa: &[Step], raw: Option<&[Step]>, axes: u8, lo: V, hi: V, w: &mut Work, out: &mut Fits) {
        out.count += 1;
        let mut slope = None;
        let mut slope = |refused: bool| if refused { *slope.get_or_insert_with(|| cell_slope(ssa, raw, lo, hi)) } else { 0.0 };
        if axes != 0b111
            && let Some(kept) = self.axis.get(ssa, axes, lo, hi)
        {
            return emit_cached(&kept, axes, lo, hi, |lo, hi, built, hash| out.push(lo, hi, built, hash, slope(built.state == 0)));
        }
        let parts = boxes::fit_cell(ssa, lo, hi, self.o, w);
        if axes != 0b111 {
            self.axis.put(ssa, axes, lo, hi, &parts);
        }
        for p in &parts {
            out.push(p.lo, p.hi, &p.built, built_hash(&p.built), slope(p.built.state == 0));
        }
    }
}

fn halves(lo: V, hi: V, axis: usize, mid: f32) -> [Box3; 2] {
    let (mut a, mut b) = (hi, lo);
    (a[axis], b[axis]) = (mid, mid);
    [(lo, a), (b, hi)]
}

pub struct Late<'a> {
    at: Option<std::time::Instant>,
    cancel: Option<&'a AtomicBool>,
    abandoned: Option<&'a AtomicBool>,
    stopped: AtomicBool,
}

impl<'a> Late<'a> {
    pub fn new(at: Option<std::time::Instant>) -> Late<'a> {
        Late { at, cancel: None, abandoned: None, stopped: Default::default() }
    }

    pub fn or_cancelled(self, cancel: Option<&'a AtomicBool>) -> Late<'a> {
        Late { cancel, ..self }
    }

    // A rejected preview stops its own fits even when a sibling shares the caller's flag.
    pub(crate) fn or_abandoned(self, abandoned: &'a AtomicBool) -> Self {
        Self { abandoned: Some(abandoned), ..self }
    }

    pub fn stop(&self) {
        self.stopped.store(true, Relaxed);
    }

    pub fn is_late(&self) -> bool {
        if self.stopped.load(Relaxed) {
            return true;
        }
        let late = self.at.is_some_and(|t| std::time::Instant::now() >= t) || self.cancel.is_some_and(|c| c.load(Relaxed)) || self.abandoned.is_some_and(|c| c.load(Relaxed));
        if late {
            self.stopped.store(true, Relaxed);
        }
        late
    }
}

pub fn lowered(tape: &Tape, ctx: &Ctx) -> Vec<Step> {
    Program::steps_from_tape(tape, ctx)
}

/// What a body is fitted from: its formula lowered, and the box it is in.
pub struct Source {
    pub steps: Arc<Vec<Step>>,
    pub lo: [f64; 3],
    pub hi: [f64; 3],
}

/// The body's fits, in cells `s` wide: none where stopped.
pub(super) fn cut(body: &Source, s: f64, o: &Options, late: &Late, tables: &Tables) -> Option<Fits> {
    let mut out = Fits::default();
    if fittable(&body.steps) {
        let c = Cut { s, o, late, tables, exact: ExactAxisMemo::new(), axis: AxisMemo::new(), far: crate::scene::far_cut(body.lo, body.hi, s) };
        let whole = c.sub(body.lo.map(|v| v as f32), body.hi.map(|v| v as f32), 0);
        c.over(&body.steps, None, &[whole], &mut tables.lend(), &mut out);
    }
    (!late.is_late()).then_some(out)
}

pub fn guess_cells(lo: [f64; 3], hi: [f64; 3], s: f64) -> f64 {
    let e: [f64; 3] = std::array::from_fn(|k| (hi[k] - lo[k]).max(s));
    2.0 * (e[0] * e[1] + e[1] * e[2] + e[2] * e[0]) / (s * s)
}
