//! What is found of a moving pair from its two parts' fields and boxes alone, every pair beside the others.
//!
//! First a look: at the moments the boxes come closest, how near the parts are, and whether they clash there. A
//! clash at one moment is one over the motion. A look that finds none shows nothing, and only orders what follows:
//! the pairs far apart first, the near ones last.
//!
//! Then, of a pair seen apart, a proof (`Plan::clear`): where and when its boxes meet, halved in space and time until
//! each piece reads clear. What is left needs its motion read (a frame the pair shares, a
//! period), which is worked out for one pair at a time.

use super::*;
use crate::Claim;
use crate::claims::Prepared;
use ink_core::eval::{eval_interval, eval_points};
use ink_core::interval::{I, add_up};
use ink_core::tape::{BOTH, Tape};
use ink_kernel::query::{Ended, Verdict};
use ink_kernel::ranged::{self, ProofOptions};
use ink_kernel::stop::reached;
use std::sync::Arc;

/// Moments looked at for one pair, besides the motion's two ends.
const LOOKS: usize = 6;
/// Two looks at one pair lie at least this share of the motion apart.
const APART: f64 = 1.0 / 32.0;
/// Boxes a look's proof of a clash may read.
const LOOK_BOXES: usize = 1 << 12;
/// Boxes one may read to find that a pair is too close to call at a moment.
const LEVEL_BOXES: usize = 1 << 18;
/// Cells of space and time one pair's proof may read.
const CELLS: usize = 1 << 17;
/// Parts seen nearer than this many times the accuracy fit each other (a shaft in its bearing): what a turn blurs
/// is wider than the gap over all but the shortest stretch.
const FIT: f64 = 4.0;
/// Points a side of the first grid over where two boxes meet.
const GRID: usize = 5;

/// What the looks at one pair found: the least its field was seen at (about how far apart its parts are, below 0
/// where they share a point), the moment they clash at, and one a search left undecided at its finest size.
#[derive(Clone, Copy)]
pub(super) struct Look {
    pub gap: f64,
    pub clash: Option<f64>,
    pub level: Option<f64>,
}

pub(super) type Piece = ((f64, f64), (V3, V3));

/// Where two parts' boxes meet within `span`: each stretch of it they do, and the box they share there.
pub(super) fn met(a: &[Piece], b: &[Piece], span: (f64, f64)) -> Vec<Piece> {
    crate::motion::meets(a, b).map(|(s, at)| ((s.0.max(span.0), s.1.min(span.1)), at)).filter(|(s, _)| s.0 <= s.1).collect()
}

/// The motion's two ends, where a joint often rests, and the moments the boxes overlap deepest, each with where they
/// do. Of overlaps as deep, the earliest.
pub(super) fn closest(met: &[Piece], span: (f64, f64)) -> Vec<(f64, (V3, V3))> {
    let deep = |(lo, hi): &(V3, V3)| (0..3).map(|k| hi[k] - lo[k]).fold(f64::INFINITY, f64::min);
    let mut by: Vec<&Piece> = met.iter().collect();
    by.sort_by(|p, q| deep(&q.1).total_cmp(&deep(&p.1)).then(p.0.0.total_cmp(&q.0.0)));
    let mut out: Vec<(f64, (V3, V3))> = Vec::new();
    out.extend(met.first().filter(|m| m.0.0 == span.0).map(|m| (span.0, m.1)));
    out.extend(met.last().filter(|m| m.0.1 == span.1 && span.0 < span.1).map(|m| (span.1, m.1)));
    let ends = out.len();
    for &&(s, at) in &by {
        if out.len() == ends + LOOKS {
            break;
        }
        let t = ink_core::eval::span_mid(s);
        if out.iter().all(|o| (o.0 - t).abs() >= APART * (span.1 - span.0)) {
            out.push((t, at));
        }
    }
    out
}

/// The least of a field over a box, by points alone: a grid, then ever closer about the lowest.
pub(super) fn lowest(tape: &Tape, ctx: &Ctx, (lo, hi): (V3, V3)) -> f64 {
    let mut out = Vec::new();
    let mut pts: Vec<V3> = (0..GRID.pow(3)).map(|n| std::array::from_fn(|k| lo[k] + (hi[k] - lo[k]) * ((n / GRID.pow(k as u32) % GRID) as f64 + 0.5) / GRID as f64)).collect();
    let mut step: V3 = std::array::from_fn(|k| 0.5 * (hi[k] - lo[k]) / GRID as f64);
    let (mut at, mut best) = ([0.0; 3], f64::INFINITY);
    for _ in 0..8 {
        eval_points(tape, ctx, &pts, &mut out);
        for (p, &x) in pts.iter().zip(&out) {
            if x < best {
                (at, best) = (*p, x);
            }
        }
        if best == f64::INFINITY {
            break;
        }
        pts = (0..27).filter(|n| *n != 13).map(|n: usize| std::array::from_fn(|k| (at[k] + step[k] * ((n / 3usize.pow(k as u32) % 3) as f64 - 1.0)).clamp(lo[k], hi[k]))).collect();
        step = step.map(|s| 0.6 * s);
    }
    best
}

/// A pair as the looks and the cover read it.
pub(super) struct Asked {
    pub ready: Prepared,
    /// What each claim comes to.
    pub sides: Vec<Side>,
    /// Where and when a point of `covered` may break one.
    pub met: Vec<Piece>,
}

/// No point of `covered` lies within `gap` of `grown`, or is inside `covered` at all where there is no `grown`: two
/// parts that may touch are asked as the one field of what they share.
#[derive(Clone)]
pub(super) struct Side {
    pub grown: Option<Arc<Tape>>,
    pub covered: Arc<Tape>,
    pub gap: f64,
    /// 0 on a contact zone's face is outside it, where the parts may overlap: only above 0 is clear of both.
    pub strict: bool,
}

/// A pair to be asked, before its tapes.
pub(super) struct Draft {
    pub ready: Prepared,
    pub boxes: [Arc<crate::view::Pieces>; 2],
}

/// Each draft's pair as it is read over `span`, all beside each other.
pub(super) fn drawn(v: &mut ModelView, drafts: Vec<Option<(Draft, (f64, f64))>>) -> Vec<Option<Asked>> {
    use rayon::prelude::*;
    let fields: Vec<_> = drafts
        .into_iter()
        .map(|d| {
            let (d, span) = d?;
            let sides: Option<Vec<_>> = d.ready.claims().iter().map(|c| side(&mut v.doc.g, c)).collect();
            Some((d, span, sides?))
        })
        .collect();
    let g = &v.doc.g;
    let draw = |(d, span, sides): (Draft, (f64, f64), Vec<(Option<u32>, u32, f64, bool)>)| {
        let tape = |f: u32| Arc::new(Tape::new(g, f));
        let half = 0.5 * sides.iter().map(|s| s.2).fold(0.0, f64::max);
        let grown = |p: &[Piece]| -> Vec<Piece> { p.iter().map(|&(s, (lo, hi))| (s, (lo.map(|x| -add_up(-x, half)), hi.map(|x| add_up(x, half))))).collect() };
        // A point of either part closer than the gap to the other lies in both boxes grown by it.
        let met = match half > 0.0 {
            true => grown(&met(&grown(&d.boxes[0]), &grown(&d.boxes[1]), span)),
            false => met(&d.boxes[0], &d.boxes[1], span),
        };
        let sides = sides.into_iter().map(|(a, b, gap, strict)| Side { grown: a.map(tape), covered: tape(b), gap, strict }).collect();
        Asked { ready: d.ready, sides, met }
    };
    fields.into_par_iter().map(|f| f.filter(|_| !reached()).map(draw)).collect()
}

/// A claim as fields: what is grown and what is covered, the gap, and whether 0 is too close.
fn side(g: &mut ink_core::graph::Graph, c: &Claim) -> Option<(Option<u32>, u32, f64, bool)> {
    match *c {
        Claim::Disjoint(a, b) => Some((None, g.max(a, b), 0.0, false)),
        Claim::Subset(a, b) => Some((None, claims::subset_field(g, a, b), 0.0, true)),
        Claim::Clearance(a, b, gap) if gap > 0.0 => Some((Some(a), b, gap, false)),
        _ => None,
    }
}

/// The boxes items are known to lie in over the motion, by the field each is placed as: of each whose place and shape
/// are numbers a box found once bounds, over every allowance they read.
pub(super) fn known(v: &mut ModelView, items: &[Item], over: &[Arc<crate::view::Pieces>]) -> HashMap<u32, Arc<crate::view::Pieces>> {
    let certified = v.certified();
    let fields: Vec<_> = items.iter().zip(over).filter(|(_, o)| !o.is_empty()).map(|(it, o)| (v.doc.placed_field(it), o)).collect();
    let plain = |f: &[u32]| v.doc.solves_read(f).is_empty() && claims::banded_reads(v, f).iter().all(|b| b.1.is_finite()) && !v.inexact(f, &certified).any();
    fields.into_iter().filter(|(f, _)| plain(std::slice::from_ref(f))).map(|(f, o)| (f, o.clone())).collect()
}

impl Plan {
    /// What of `ks` can be looked at: None where a part has no box, or a search beyond one moment's is needed to say
    /// what it is there (a solve along t, a sampled shape).
    pub(super) fn askable(&self, v: &mut ModelView, ks: &[usize], res: Option<f64>) -> Vec<Option<Asked>> {
        let Some(span) = v.motion else { return ks.iter().map(|_| None).collect() };
        let drafts = ks
            .iter()
            .map(|&k| {
                let (a, b) = placed_fields(v, &self.items, self.candidates[k]);
                let boxes = [v.known.get(&a)?.clone(), v.known.get(&b)?.clone()];
                let claim = claims::pair_claim(&mut v.doc.g, (a, b), self.zones[k]);
                let ready = Prepared::of(v, vec![claim], claims::ClaimOptions { accuracy: Some(self.tols[k]), res, ..Default::default() }, None)?;
                Some((Draft { ready, boxes }, span))
            })
            .collect();
        drawn(v, drafts)
    }

    pub(super) fn looks(&self, v: &ModelView, asked: &[Option<Asked>]) -> Vec<Option<Look>> {
        use rayon::prelude::*;
        let Some(span) = v.motion else { return vec![None; asked.len()] };
        let finest = v.finest();
        let look = |a: &Asked| {
            let tape = &a.sides[0].covered;
            let (at, tol) = (|t: f64| a.ready.at(t), a.ready.tol());
            let mut seen: Vec<(f64, f64, (V3, V3))> = closest(&a.met, span).into_iter().take_while(|_| !reached()).map(|(t, r)| (lowest(tape, &at(t), r), t, r)).collect();
            seen.sort_by(|p, q| p.0.total_cmp(&q.0));
            let mut look = Look { gap: seen.first()?.0, clash: None, level: None };
            let opts = ProofOptions { res: None, finest: if tol > 0.0 { 0.5 * tol } else { finest }, depth: 0, tol, boxes: LOOK_BOXES };
            seen.retain(|s| s.0 < 0.0);
            // Of a clash, the earliest of the moments a motion is sampled at that shows it: when it begins.
            let first = |t: f64, opts: &ProofOptions| {
                let hits = |t: f64| {
                    let (_, (lo, hi)) = a.met[a.met.partition_point(|m| m.0.1 < t)..].first().filter(|m| m.0.0 <= t)?;
                    ranged::prove(tape, &at(t), *lo, *hi, opts).disproven().then_some(t)
                };
                claims::samples(span).into_iter().take_while(|&s| s < t && !reached()).find_map(hits).unwrap_or(t)
            };
            for boxes in [LOOK_BOXES, LEVEL_BOXES] {
                for (_, t, (lo, hi)) in seen.iter().take(if boxes == LOOK_BOXES { usize::MAX } else { 1 }).take_while(|_| !reached()) {
                    match ranged::prove(tape, &at(*t), *lo, *hi, &ProofOptions { boxes, ..opts }).verdict {
                        Verdict::Disproven { .. } => return Some(Look { clash: Some(first(*t, &opts)), ..look }),
                        Verdict::Unknown { ended: Ended::Finest, .. } => look.level = look.level.or(Some(*t)),
                        _ => {}
                    }
                }
                if look.level.is_some() {
                    break;
                }
            }
            Some(look)
        };
        asked.par_iter().map(|a| look(a.as_ref()?)).collect()
    }

    /// Whether each pair looked at and seen apart is proven clear, outright, over the whole motion (`covered`).
    pub(super) fn clear(&self, asked: &[Option<Asked>], looks: &[Option<Look>]) -> Vec<bool> {
        use rayon::prelude::*;
        asked.par_iter().zip(looks).map(|(a, look)| a.as_ref().zip(*look).is_some_and(|(a, l)| l.gap > FIT * a.ready.tol() && covered(a))).collect()
    }
}

/// Whether every side of a pair is shown to hold, outright, over cells of space and time that cover where and when it
/// may not: in each, no point of `covered`, or none of `grown` within the gap. The answer is kept by all it is worked
/// out from: the sides' tapes, the numbers they read, and where and when they are read.
pub(super) fn covered(a: &Asked) -> bool {
    let (Some(first), Some(last)) = (a.met.first(), a.met.last()) else { return covered_now(a) };
    let tapes: Vec<&Tape> = a.sides.iter().flat_map(|s| s.grown.iter().chain([&s.covered])).map(|t| &**t).collect();
    let (key, _) = crate::cache::ask_region(crate::code(), "covered", &tapes, &a.ready.over((first.0.0, last.0.1)), first.1, |fp| {
        fp.word(a.sides.len() as u64);
        for Side { grown, covered: _, gap, strict } in &a.sides {
            fp.word(grown.is_some() as u64).f64(*gap).word(*strict as u64);
        }
        fp.word(a.met.len() as u64);
        for ((from, to), (lo, hi)) in &a.met {
            [from, to].into_iter().chain(lo).chain(hi).for_each(|x| _ = fp.f64(*x));
        }
    });
    let limit = ink_kernel::stop::Limit::current();
    crate::cache::answer_if(key, || covered_now(a), |_| !limit.reached())
}

pub(super) fn covered_now(a: &Asked) -> bool {
    struct Cell {
        s: (f64, f64),
        b: [I; 3],
        of: Side,
    }
    // The part of `b` the boxes share at some moment of `s`.
    let within = |s: (f64, f64), b: [I; 3]| -> Option<[I; 3]> {
        let first = a.met.partition_point(|m| m.0.1 < s.0);
        let (lo, hi) = a.met[first..].iter().take_while(|m| m.0.0 <= s.1).map(|m| m.1).reduce(ink_core::v3::box_union)?;
        let b: [I; 3] = std::array::from_fn(|k| I::new(b[k].lo.max(lo[k]), b[k].hi.min(hi[k])));
        b.iter().all(|x| x.lo <= x.hi).then_some(b)
    };
    // Each side of the cell, cut to what it still reads there: None where one of them is empty.
    let open = |ctx: &Ctx, b: [I; 3], of: &Side| -> Option<Side> {
        let cut = |t: &Arc<Tape>, b: [I; 3]| {
            let mut ch = vec![BOTH; t.len()];
            let none = |v: I| if of.strict { v.lo > 0.0 } else { v.none_inside() };
            (!none(eval_interval(t, ctx, b, Some(&mut ch)))).then(|| t.narrowed(&ch))
        };
        let covered = cut(&of.covered, b)?;
        let grown = match &of.grown {
            Some(t) => Some(cut(t, b.map(|x| I::new((x.lo - of.gap).next_down(), (x.hi + of.gap).next_up())))?),
            None => None,
        };
        Some(Side { grown, covered, ..*of })
    };
    // Each run of stretches that touch is one to begin with.
    let mut runs: Vec<(f64, f64)> = Vec::new();
    for &(s, _) in &a.met {
        match runs.last_mut() {
            Some(l) if s.0 <= l.1 => l.1 = l.1.max(s.1),
            _ => runs.push(s),
        }
    }
    let mut todo: Vec<Cell> =
        a.sides.iter().flat_map(|of| runs.iter().map(move |&s| (s, of))).filter_map(|(s, of)| Some(Cell { s, b: within(s, [I::ENTIRE; 3])?, of: of.clone() })).collect();
    let mut read = 0;
    while let Some(Cell { s, b, of }) = todo.pop() {
        read += 1;
        if read > CELLS || reached() {
            return false;
        }
        let Some(of) = open(&a.ready.over(s), b, &of) else { continue };
        let mid = ink_core::eval::span_mid(s);
        let halves = s.0 < mid && mid < s.1;
        // Clear at the middle moment, it is time that blurs it: halve that, and space otherwise.
        if halves && open(&a.ready.at(mid), b, &of).is_none() {
            todo.extend([(mid, s.1), (s.0, mid)].into_iter().filter_map(|s| Some(Cell { s, b: within(s, b)?, of: of.clone() })));
            continue;
        }
        let k = (0..3).max_by(|&i, &j| (b[i].hi - b[i].lo).total_cmp(&(b[j].hi - b[j].lo))).expect("three axes");
        let m = b[k].mid();
        if !(b[k].lo < m && m < b[k].hi) {
            return false;
        }
        let (mut p, mut q) = (b, b);
        (p[k].hi, q[k].lo) = (m, m);
        todo.extend([Cell { s, b: p, of: of.clone() }, Cell { s, b: q, of }]);
    }
    true
}
