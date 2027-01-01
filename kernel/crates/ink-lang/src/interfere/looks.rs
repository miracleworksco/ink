//! What is found of a moving pair from its two parts' fields and boxes alone, every pair beside the others.
//!
//! First a look: at the moments the boxes come closest, how near the parts are, and whether they clash there. A
//! clash at one moment is one over the motion. A look that finds none shows nothing, and only orders what follows:
//! the pairs far apart first, the near ones last.
//!
//! Then, of a pair seen apart, a proof (`Plan::clear`): where and when its boxes meet, halved in space and time until
//! each piece reads clear. What is left needs its motion read (a frame the pair shares, a
//! period), which is worked out for one pair at a time.

use super::posed::{Clear, Part, Posed, Until};
use super::spun::{Axis, Map};
use super::*;
use crate::Claim;
use crate::claims::Prepared;
use ink_core::eval::{eval_interval, eval_points};
use ink_core::interval::{I, add_up};
use ink_core::symmetry::Order;
use ink_core::tape::{BOTH, Tape};
use ink_kernel::query::{Ended, Verdict};
use ink_kernel::ranged::{self, ProofOptions};
use ink_kernel::stop::reached;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Moments looked at for one pair, besides the motion's two ends.
const LOOKS: usize = 6;
/// Two looks at one pair lie at least this share of the motion apart.
const APART: f64 = 1.0 / 32.0;
/// Boxes a look's proof of a clash may read.
pub(super) const LOOK_BOXES: usize = 1 << 12;
/// Boxes one may read to find that a pair is too close to call at a moment.
const LEVEL_BOXES: usize = 1 << 18;
/// Steps of its formula one pair's cells may read at first: those that need more are asked once each has been.
const STEPS_BRIEF: usize = 1 << 23;
/// Cells of space and time one pair's proof may read.
const CELLS: usize = 1 << 17;
/// Parts seen nearer than this many times the accuracy fit each other (a shaft in its bearing): what a turn blurs
/// is wider than the gap over all but the shortest stretch.
const FIT: f64 = 4.0;
/// Points a side of the first grid over where two boxes meet.
const GRID: usize = 5;

/// What the looks at one pair found: the least its field was seen at (about how far apart its parts are, below 0
/// where they share a point) and where and when that is, the moment they clash at, and one a search left undecided at its
/// finest size.
#[derive(Clone, Copy)]
pub(super) struct Look {
    pub gap: f64,
    pub least: (f64, V3),
    pub clash: Option<f64>,
    pub level: Option<f64>,
}

pub(super) type Piece = ((f64, f64), (V3, V3));

/// What cells of space and time say of a pair, in how long, and whether it was said before: in an earlier run, or of a pair
/// that is the same question.
#[derive(Clone, Copy)]
pub(super) struct Said {
    pub clear: Clear,
    pub took: Duration,
    pub kept: bool,
}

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

/// The least of a field over a box and where it is, by points alone: a grid, then ever closer about the lowest.
pub(super) fn lowest(tape: &Tape, ctx: &Ctx, (lo, hi): (V3, V3)) -> (f64, V3) {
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
    (best, at)
}

/// A pair as the looks and the cover read it.
pub(super) struct Asked {
    pub ready: Prepared,
    pub span: (f64, f64),
    /// What each claim comes to.
    pub sides: Vec<Side>,
    /// Where and when a point of `covered` may break one.
    pub met: Vec<Piece>,
    /// Two rigid parts that may not meet, each in its own frame, and over what stretches of what drives them.
    pub posed: Option<(Posed, Vec<Piece>)>,
    /// The same of the drums they stay within: clear of each other, so are the parts.
    pub drums: Option<Drums>,
}

impl Asked {
    /// The axis one part turns about in the other, or both do, and the two parts' own fields.
    pub fn axis(&self) -> Option<(Axis, [u32; 2])> {
        let (posed, over) = self.posed.as_ref()?;
        let of = |frames: &Posed, parts: [&Part; 2], to: &[Option<Map>; 2], over: &[Piece]| {
            let ctx = self.ready.over((over.first()?.0.0, over.last()?.0.1));
            Some((Axis::of(frames, parts, to, &ctx, over, self.ready.tol())?, parts.map(|p| p.field)))
        };
        let by_joint = self.drums.as_ref().and_then(|d| of(&d.posed, d.of.map(|n| &posed.parts[n]), &d.to, &d.over));
        // A round part is its own drum, whatever turns it.
        by_joint.or_else(|| of(posed, [&posed.parts[0], &posed.parts[1]], &[None, posed.parts[1].round.then_some(Map::SAME)], over))
    }

    /// Whether they meet at no turn about it, `parts` written about it.
    pub fn about(&self, axis: &Axis, parts: &[Arc<Tape>; 2]) -> Clear {
        let within = self.posed.as_ref().is_some_and(|p| p.0.parts.iter().any(|p| p.within));
        axis.clear(parts, &self.ready.over(self.span), self.ready.tol(), within, self.span)
    }
}

pub(super) struct Drums {
    posed: Posed,
    over: Vec<Piece>,
    /// Where each is put in its drum, and which of the parts it is.
    to: [Option<Map>; 2],
    of: [usize; 2],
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
    pub rigid: Option<Pairing>,
}

/// A part whose own shape reads no t, all of it in `own`, and the turn and move it is placed by.
#[derive(Clone, Copy)]
pub(super) struct Rigid {
    pub shape: u32,
    pub own: (V3, V3),
    pub at: crate::Xf,
    /// How far a point of it may stand from where a true turn would have it, for entries that are nearly one.
    pub off: f64,
    /// That, as a share of its distance.
    pub slack: f64,
    /// The same however it is turned about its own z axis.
    pub round: bool,
    /// Its field reads t, and is asked over all of it at once.
    pub within: bool,
    /// The share of a turn it repeats by, where all it does is turn about its own axis: else 1.
    pub repeats: u64,
}

/// Two rigid parts as they are asked, and, where one turns on a joint of its own, as the drums they stay within, which are
/// asked first: most parts that spin do so clear of all but a few.
#[derive(Clone, Copy)]
pub(super) struct Pairing {
    parts: [Rigid; 2],
    drums: Option<[Rigid; 2]>,
    /// Where each is put in its drum, and which of `parts` it is.
    to: [Option<Map>; 2],
    of: [usize; 2],
}

/// What a part stays within however its last joint turns it, and where it is put in that.
#[derive(Clone, Copy)]
struct Drum {
    rigid: Rigid,
    to: Map,
}

/// Each field that is a rigid part placed, as one.
pub(super) struct Rigids {
    placed: HashMap<u32, crate::Placed>,
    seen: HashMap<(u32, crate::Xf), Option<Rigid>>,
    /// The drum each part stays within below so many shared links ([`Rigids::drum`]).
    drums: HashMap<(u32, usize), Option<Drum>>,
    /// Of each run of links from the top, whether what hangs from it hangs the same without it.
    carriers: HashMap<crate::Xf, bool>,
    /// How near a turn each link comes ([`crate::motion::linked_turn`]).
    turns: HashMap<crate::Xf, Option<ink_kernel::rigid::TurnBounds>>,
    /// Each shape's own box, over every allowance it reads.
    own: HashMap<u32, Option<(V3, V3)>>,
    /// How each shape repeats as it turns about its z axis.
    repeats: HashMap<u32, Order>,
    /// The motion, over every allowance a part is placed by.
    over: Ctx,
}

/// The motion of `v` over every value of the allowances `at` read: what is bounded over it holds at each.
fn over_allowed(v: &ModelView, at: impl Iterator<Item = crate::Xf>) -> Ctx {
    let mut read: Vec<u32> = at.flat_map(|x| x.r.into_iter().flatten().chain(x.t)).collect();
    read.sort_unstable();
    read.dedup();
    Ctx { t_span: v.motion, ..claims::over_band(v, &claims::banded_reads(v, &read)) }
}

impl Rigids {
    pub(super) fn of(v: &ModelView, items: &[Item]) -> Rigids {
        let placed: HashMap<u32, crate::Placed> = v.doc.placements().into_iter().collect();
        let by_joint = |l: &crate::Link| l.joint.as_ref().map(|j| [j.anchor, j.motion, j.below]).into_iter().flatten();
        let links = items.iter().flat_map(|it| &it.links).flat_map(|l| by_joint(l).chain([l.at]));
        let over = over_allowed(v, links.chain(placed.values().map(|p| p.at)));
        Rigids { placed, over, seen: HashMap::new(), drums: HashMap::new(), carriers: HashMap::new(), turns: HashMap::new(), own: HashMap::new(), repeats: HashMap::new() }
    }

    /// A rigid part stays inside the ball about its origin through every turn. Where the first
    /// sweep blurred a part far beyond that diameter, bound the origin more closely. The long
    /// formulas that place an articulated chain share most of their steps across its links.
    fn ball(&self, v: &mut ModelView, it: &Item, pieces: &[Piece], companion: bool) -> Option<([u32; 3], f64)> {
        if pieces.len() < 2 {
            return None;
        }
        let p = self.placed.get(&v.doc.placed_field(it))?;
        let (lo, hi) = (*self.own.get(&p.shape)?)?;
        let r = ink_core::interval::norm(std::array::from_fn(|k| lo[k].abs().max(hi[k].abs())));
        if !(r > 0.0 && r.is_finite() && (companion || pieces.iter().any(|(_, b)| (0..3).any(|k| b.1[k] - b.0[k] > 4.0 * r)))) {
            return None;
        }
        let g = &v.doc.g;
        let at = &p.at;
        if g.depends_on_t(p.shape) || !at.t.iter().any(|&n| g.depends_on_t(n)) || at.entries().iter().any(|&n| g.depends_on_spatial(n)) {
            return None;
        }
        ink_kernel::rigid::Isometry::over(g, &at.r, &at.t, &self.over)?;
        Some((at.t, r))
    }

    /// A pair can meet only if its enclosing balls do. With just one ball, it has to
    /// reach the pair's original region of possible overlap. Evaluate the centres once
    /// per stretch of time. Only pairs still in doubt need the two shorter stretches.
    pub(super) fn by_centres(&self, v: &mut ModelView, plan: &Plan, pending: &[usize]) -> Vec<usize> {
        let mut budget = [STEPS_BRIEF; 64];
        let (mut clear, left) = self.sweep(v, plan, pending, &mut budget, false);
        // A part with little blur can still travel with the other. Bound both centres
        // on the remaining pairs, spending only what each strip has left. Unlike a
        // fixed region, the second centre's box can shrink with every subdivision.
        if !left.is_empty() && !reached() {
            clear.extend(self.sweep(v, plan, &left, &mut budget, true).0);
        }
        clear
    }

    fn sweep(&self, v: &mut ModelView, plan: &Plan, pending: &[usize], budget: &mut [usize], both: bool) -> (Vec<usize>, Vec<usize>) {
        use ink_core::eval::{eval_interval_by_rates, span_mid};
        use ink_core::graph::UnOp;
        use ink_core::interval::{add_o, mul_up, sub_o, un};
        use rayon::prelude::*;
        let Some(span) = v.motion else { return Default::default() };
        let mut balls = HashMap::new();
        let mut jobs = Vec::new();
        let mut entries = Vec::new();
        let mut included = std::collections::HashSet::new();
        for &k in pending {
            if reached() {
                return Default::default();
            }
            let (i, j) = plan.candidates[k];
            let [first, second] = [i, j].map(|n| *balls.entry(n).or_insert_with(|| self.ball(v, &plan.items[n], &plan.over[n], both)));
            let Some((a, r)) = first.or(second) else { continue };
            let b = first.and(second);
            if both && b.is_none() {
                continue;
            }
            for (at, _) in [first, second].into_iter().flatten() {
                if included.insert(at) {
                    entries.extend(at);
                }
            }
            let sum = add_up(r, b.map_or(0., |(_, r)| r));
            jobs.push((k, a, b.map(|p| p.0), mul_up(sum, sum)));
        }
        if jobs.is_empty() {
            return Default::default();
        }
        let (tape, nodes) = Tape::with_nodes(&v.doc.g, &entries);
        let slot: HashMap<_, _> = nodes.into_iter().enumerate().map(|(i, n)| (n, i)).collect();
        let slots = |at: [u32; 3]| at.map(|n| slot[&n]);
        let jobs: Vec<_> = jobs.into_iter().map(|(k, a, b, d)| (k, slots(a), b.map(slots), d)).collect();
        let distance = |p: usize, values: &[I]| {
            let (k, a, b, _) = jobs[p];
            let (lo, hi) = plan.regions[k];
            (0..3).fold(I::point(0.), |d, j| {
                let other = b.map_or_else(|| I::new(lo[j], hi[j]), |at| values[at[j]]);
                add_o(d, un(UnOp::Square, sub_o(values[a[j]], other)))
            })
        };

        // Give each strip a fixed budget. On a stop, only pairs still waiting on a
        // piece of the strip have to give up their proofs.
        // Stop after a mantissa of halvings even near zero, where representable
        // midpoints could otherwise keep the waiting list growing for 1,000 levels.
        let depth_limit = if both { f64::MANTISSA_DIGITS } else { 16 };
        let strips = budget.len();
        let cut = |n: usize| if n == strips { span.1 } else { span.0 + (span.1 - span.0) * n as f64 / strips as f64 };
        let limit = ink_kernel::stop::Limit::current();
        let strip = |(n, budget): (usize, &mut usize)| {
            // Charge only the evaluations we make. Most pieces settle without
            // a midpoint check and leave their share for harder neighbours.
            let mut read = |ctx: &Ctx, count: usize| {
                if limit.reached() {
                    return None;
                }
                *budget = budget.checked_sub(tape.len() + count)?;
                Some(eval_interval_by_rates(&tape, ctx, [I::point(0.0); 3]))
            };
            let mut clear = vec![true; jobs.len()];
            let mut todo = vec![((cut(n), cut(n + 1)), 0, (0..jobs.len()).collect::<Vec<_>>())];
            while let Some((s, depth, mut pairs)) = todo.pop() {
                pairs.retain(|&p| clear[p]);
                if pairs.is_empty() {
                    continue;
                }
                let m = span_mid(s);
                let ctx = Ctx { t: m, t_span: Some(s), ..self.over.clone() };
                let Some(values) = read(&ctx, pairs.len()) else {
                    todo.push((s, depth, pairs));
                    break;
                };
                pairs.retain(|&p| {
                    let square = jobs[p].3;
                    let d = distance(p, &values);
                    if d.lo > square {
                        return false;
                    }
                    if d.hi <= square || depth == depth_limit || !(s.0 < m && m < s.1) {
                        clear[p] = false;
                        return false;
                    }
                    true
                });
                // Splitting time cannot resolve uncertainty that remains at an instant,
                // for example from an allowance. Only an interval can prove separation.
                if both && !pairs.is_empty() {
                    let Some(at) = read(&Ctx { t_span: None, ..ctx }, pairs.len()) else {
                        todo.push((s, depth, pairs));
                        break;
                    };
                    pairs.retain(|&p| {
                        clear[p] = distance(p, &at).lo > jobs[p].3;
                        clear[p]
                    });
                }
                if !pairs.is_empty() {
                    todo.extend([((m, s.1), depth + 1, pairs.clone()), ((s.0, m), depth + 1, pairs)]);
                }
            }
            for (_, _, pairs) in todo {
                for p in pairs {
                    clear[p] = false;
                }
            }
            clear
        };
        let all: Vec<_> = budget.par_iter_mut().enumerate().map(strip).collect();
        let (mut clear, mut left) = (Vec::new(), Vec::new());
        for (i, job) in jobs.iter().enumerate() {
            if all.iter().all(|strip| strip[i]) {
                clear.push(job.0);
            } else if !both {
                left.push(job.0);
            }
        }
        (clear, left)
    }

    fn get(&mut self, v: &mut ModelView, f: u32, at: crate::Xf, links: &[crate::Link]) -> Option<Rigid> {
        if let Some(r) = self.seen.get(&(f, at)) {
            return *r;
        }
        let r = self.read(v, f, at, links);
        self.seen.insert((f, at), r);
        r
    }

    fn shape(&self, v: &mut ModelView, f: u32) -> (u32, crate::Xf) {
        self.placed.get(&f).map_or_else(|| (f, v.doc.identity()), |p| (p.shape, p.at))
    }

    /// Where two parts stand in what carries them both, the links from the top they share left out: one hangs from the other
    /// there as it does in the world, however that moves. Two that hang alike from their carriers are then one question.
    fn within_carrier(&mut self, v: &mut ModelView, items: [&Item; 2], at: [crate::Xf; 2]) -> ([crate::Xf; 2], usize) {
        let [a, b] = items.map(|it| &it.links[..]);
        let shared = a.iter().zip(b).take_while(|(a, b)| a.path == b.path && a.at == b.at).count();
        let id = v.doc.identity();
        let fold = |v: &mut ModelView, links: &[crate::Link]| links.iter().fold(id, |x, l| v.doc.compose(&l.at, &x));
        if shared == 0 || fold(v, a) != at[0] || fold(v, b) != at[1] {
            return (at, 0);
        }
        let top = fold(v, &a[..shared]);
        let over = &self.over;
        let keeps = *self
            .carriers
            .entry(top)
            .or_insert_with(|| ink_kernel::rigid::turn_bounds(&v.doc.g, &top.r, over).is_some_and(|b| b.skew == 0.0 && b.det.lo == 1.0 && b.det.hi == 1.0));
        if keeps { ([fold(v, &a[shared..]), fold(v, &b[shared..])], shared) } else { (at, 0) }
    }

    fn read(&mut self, v: &mut ModelView, f: u32, at: crate::Xf, links: &[crate::Link]) -> Option<Rigid> {
        let (shape, world) = self.shape(v, f);
        let entries: Vec<u32> = at.r.iter().flatten().chain(&at.t).copied().collect();
        if entries.iter().any(|&n| v.doc.g.depends_on_spatial(n)) {
            return None;
        }
        // One that moves in itself, a belt that runs round, is asked as it is at all moments at once.
        let within = v.doc.g.depends_on_t(shape);
        let own = match within {
            true => self.boxed(v, f, &world, &self.over)?,
            false => {
                (*self.own.entry(shape).or_insert_with(|| {
                    let bands = claims::banded_reads(v, &[shape]);
                    let found = |v: &mut ModelView| v.whole(shape).then(|| v.bounds(shape)).flatten();
                    let b = if bands.is_empty() { found(v) } else { v.at_point(claims::over_band(v, &bands), found) };
                    b.map(|b| (b.0, b.1))
                }))?
            }
        };
        let order = *self.repeats.entry(shape).or_insert_with(|| {
            let s = ink_core::symmetry::turn_symmetry(&v.doc.g, shape);
            if s.slack == 0.0 && !within { s.order } else { Order::Of(1) }
        });
        let by_links = crate::motion::linked_turn(v, links, &self.over, &mut self.turns);
        let repeats = if let Order::Of(n) = order { n } else { 1 };
        stood(v, Rigid { shape, own, at, off: 0.0, slack: 0.0, round: order == Order::Every, within, repeats }, by_links, &self.over)
    }

    /// What `it` stays within however its last joint turns it: a drum about that joint's axis, that stands as what carries the
    /// joint does. None where the last thing to move it is no turn, or is one of the `shared` links from the top.
    fn drum(&mut self, v: &mut ModelView, it: &Item, f: u32, shared: usize) -> Option<Drum> {
        if let Some(d) = self.drums.get(&(f, shared)) {
            return *d;
        }
        let d = self.drum_now(v, it, f, shared);
        self.drums.insert((f, shared), d);
        d
    }

    fn drum_now(&mut self, v: &mut ModelView, it: &Item, f: u32, shared: usize) -> Option<Drum> {
        use ink_core::interval::{add_o, mul_o, norm};
        let moves = |v: &ModelView, x: &crate::Xf| x.r.iter().flatten().chain(&x.t).any(|&n| v.doc.g.depends_on_t(n));
        let last = it.links.iter().rposition(|l| moves(v, &l.at)).filter(|&k| k >= shared)?;
        let joint = it.links[last].joint.as_ref().filter(|j| j.turn && !moves(v, &j.below))?;
        let moved = v.doc.compose(&joint.below, &joint.motion);
        if v.doc.compose(&moved, &joint.anchor) != it.links[last].at {
            return None;
        }
        let (shape, _) = self.shape(v, f);
        let own = (*self.own.get(&shape)?)?;
        let id = v.doc.identity();
        let above = it.links[shared..last].iter().fold(id, |x, l| v.doc.compose(&l.at, &x));
        let within = it.links[last + 1..].iter().fold(id, |x, l| v.doc.compose(&l.at, &x));
        let within = v.doc.compose(&within, &joint.below);
        // The joint's axis as z.
        let (o, z) = (v.doc.g.constant(1.0), v.doc.g.constant(0.0));
        let to_axis: [[u32; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|k| if (joint.axis + k + 1) % 3 == i { o } else { z }));
        let frame = crate::Xf { r: to_axis, t: [z; 3] };
        let above = v.doc.compose(&joint.anchor, &above);
        let at = v.doc.compose(&frame, &above);
        let anchor = ink_kernel::rigid::turn_bounds(&v.doc.g, &joint.anchor.r, &self.over)?;
        let by_links = crate::motion::linked_turn(v, &it.links[shared..last], &self.over, &mut self.turns).map(|b| ink_kernel::rigid::TurnBounds::composed(&[anchor, b]));
        // The part's box as the turn has it: seen along the axis, and from it.
        let mut e = Vec::with_capacity(12);
        for n in within.r.iter().flatten().chain(&within.t) {
            e.push(ink_core::eval::eval_interval_scope(&Tape::new(&v.doc.g, *n), &self.over, [I::point(0.0); 3], None));
        }
        let place = |p: V3| -> [I; 3] { std::array::from_fn(|i| (0..3).fold(e[9 + i], |s, k| add_o(s, mul_o(e[3 * i + k], I::point(p[k]))))) };
        let (u, w) = ((joint.axis + 1) % 3, (joint.axis + 2) % 3);
        let far = |p: [I; 3]| norm([ink_core::interval::mag(p[u]), ink_core::interval::mag(p[w]), 0.0]);
        let corners = ink_core::v3::box_corners(own.0, own.1).map(place);
        let reach = corners.iter().map(|&p| far(p)).fold(0.0, f64::max);
        let along = corners.iter().map(|p| p[joint.axis]).reduce(ink_core::interval::hull)?;
        if !(reach.is_finite() && along.is_finite()) {
            return None;
        }
        // Most are round enough that a drum through the middles of their boxes' sides holds them, and not only one through
        // the corners.
        let c: V3 = std::array::from_fn(|k| 0.5 * (own.0[k] + own.1[k]));
        let sides = (0..6)
            .map(|n| {
                far(place(std::array::from_fn(|k| {
                    if k != n / 2 {
                        c[k]
                    } else if n % 2 == 0 {
                        own.0[k]
                    } else {
                        own.1[k]
                    }
                })))
            })
            .fold(0.0, f64::max);
        let close = 1.01 * sides + 0.05;
        let holds = |v: &mut ModelView, r: f64| {
            let g = &mut v.doc.g;
            let q = [ink_core::graph::Var::X, ink_core::graph::Var::Y, ink_core::graph::Var::Z].map(|x| g.var(x));
            let seen = |g: &mut ink_core::graph::Graph, i: usize| {
                (0..3).fold(within.t[i], |s, k| {
                    let m = g.mul(within.r[i][k], q[k]);
                    g.add(s, m)
                })
            };
            let (x, y) = (seen(g, u), seen(g, w));
            let (x, y) = (g.un(ink_core::graph::UnOp::Square, x), g.un(ink_core::graph::UnOp::Square, y));
            let far = g.add(x, y);
            let far = g.un(ink_core::graph::UnOp::Sqrt, far);
            let r = g.constant(r);
            let past = g.sub(r, far);
            let f = g.max(shape, past);
            let opts = ProofOptions { res: None, finest: 1e-3, depth: 0, tol: 0.0, boxes: LOOK_BOXES };
            let p = ranged::prove(&Arc::new(Tape::new(g, f)), &v.ctx, own.0, own.1, &opts);
            p.exact && matches!(p.verdict, Verdict::Proven)
        };
        // (Shown at the numbers as written, so by none that has an allowance.)
        let read: Vec<u32> = within.r.iter().flatten().chain(&within.t).copied().chain([shape]).collect();
        let r = if close < reach && claims::banded_reads(v, &read).is_empty() && !v.doc.g.depends_on_t(shape) && holds(v, close) { close } else { reach };
        let g = &mut v.doc.g;
        let [x, y, z] = [ink_core::graph::Var::X, ink_core::graph::Var::Y, ink_core::graph::Var::Z].map(|x| g.var(x));
        let (x, y) = (g.un(ink_core::graph::UnOp::Square, x), g.un(ink_core::graph::UnOp::Square, y));
        let far = g.add(x, y);
        let far = g.un(ink_core::graph::UnOp::Sqrt, far);
        let [r_, lo, hi] = [r, along.lo, along.hi].map(|x| g.constant(x));
        let (far, below, above) = (g.sub(far, r_), g.sub(lo, z), g.sub(z, hi));
        let ends = g.max(below, above);
        let shape = g.max(far, ends);
        let rigid = stood(v, Rigid { shape, own: ([-r, -r, along.lo], [r, r, along.hi]), at, off: 0.0, slack: 0.0, round: true, within: false, repeats: 1 }, by_links, &self.over)?;
        let row = |k: usize| (joint.axis + k + 1) % 3;
        let to = Map { r: std::array::from_fn(|k| std::array::from_fn(|j| e[3 * row(k) + j])), t: std::array::from_fn(|k| e[9 + row(k)]), off: 0.0 };
        Some(Drum { rigid, to })
    }

    /// All a part that moves in itself is ever in, seen from its own frame, by the boxes the plan has of it, where that frame
    /// stands still.
    fn boxed(&self, v: &ModelView, f: u32, at: &crate::Xf, over: &Ctx) -> Option<(V3, V3)> {
        use ink_core::interval::{add_o, mul_o, sub_o};
        let entries: Vec<u32> = at.r.iter().flatten().chain(&at.t).copied().collect();
        if entries.iter().any(|&n| v.doc.g.depends_on_t(n)) {
            return None;
        }
        let (lo, hi) = v.known.get(&f)?.iter().map(|p| p.1).reduce(ink_core::v3::box_union)?;
        let e: Vec<I> = entries.iter().map(|&n| ink_core::eval::eval_interval_scope(&Tape::new(&v.doc.g, n), over, [I::point(0.0); 3], None)).collect();
        let d: [I; 3] = std::array::from_fn(|j| sub_o(I::new(lo[j], hi[j]), e[9 + j]));
        let own: [I; 3] = std::array::from_fn(|i| (0..3).fold(I::point(0.0), |s, j| add_o(s, mul_o(e[3 * j + i], d[j]))));
        own.iter().all(|x| x.is_finite()).then(|| (own.map(|x| x.lo), own.map(|x| x.hi)))
    }

    /// Both parts of a claim that they do not meet, their allowances at `ends`.
    pub(super) fn both(&mut self, v: &mut ModelView, items: [&Item; 2], claim: &Claim, ends: &[(u32, f64)]) -> Option<Pairing> {
        let Claim::Disjoint(a, b) = *claim else { return None };
        let world = [a, b].map(|f| self.shape(v, f).1);
        let (at, shared) = self.within_carrier(v, items, world);
        let fields = [a, b];
        let (mut a, mut b) = (self.get(v, a, at[0], &items[0].links[shared..])?, self.get(v, b, at[1], &items[1].links[shared..])?);
        if !ends.is_empty() {
            let at: Vec<_> = ends.iter().map(|&(k, x)| (ink_core::graph::Var::Param(k), v.doc.g.constant(x))).collect();
            for p in [&mut a, &mut b] {
                // Its turn was shown one at the values written.
                if p.at.r.iter().flatten().chain(&p.at.t).any(|&n| v.doc.g.depends_on(n, |x| at.iter().any(|a| a.0 == x))) {
                    return None;
                }
                p.shape = v.subst(p.shape, &at);
            }
        }
        let drums = [self.drum(v, items[0], fields[0], shared), self.drum(v, items[1], fields[1], shared)];
        let of = if swapped(&a, &b) { [1, 0] } else { [0, 1] };
        let parts = of.map(|n| [a, b][n]);
        if drums.iter().all(Option::is_none) {
            return Some(Pairing { parts, drums: None, to: [None; 2], of });
        }
        let held = [0, 1].map(|n| drums[n].map_or([a, b][n], |d| d.rigid));
        let by = if swapped(&held[0], &held[1]) { [1, 0] } else { [0, 1] };
        Some(Pairing { parts, drums: Some(by.map(|n| held[n])), to: by.map(|n| drums[n].map(|d| d.to)), of: by.map(|n| of[n]) })
    }
}

/// Of two parts, whether the second is searched first: of a round one and another the other, as from there no turn of the round
/// one is seen, and else the one that fills less.
fn swapped(a: &Rigid, b: &Rigid) -> bool {
    let fills = |r: &Rigid| (0..3).map(|k| r.own.1[k] - r.own.0[k]).product::<f64>();
    if a.round != b.round { a.round } else { fills(b) < fills(a) }
}

/// `p` as it stands: a round part's turn about its own axis left out, how far its entries are from a turn's (`by_links`: as
/// near as the links it hangs by show), and what it repeats
/// by where all it does is turn about its axis. None where it is no rigid part that stands there.
fn stood(v: &mut ModelView, mut p: Rigid, by_links: Option<ink_kernel::rigid::TurnBounds>, over: &Ctx) -> Option<Rigid> {
    // By its entries, which show a turn exactly where they are written as one, or by the links it is composed of.
    let own = ink_kernel::rigid::turn_bounds(&v.doc.g, &p.at.r, over);
    let mut turn = own.into_iter().chain(by_links).min_by(|a, b| a.skew.total_cmp(&b.skew))?;
    let g = &v.doc.g;
    let axis: [u32; 3] = std::array::from_fn(|i| p.at.r[i][2]);
    let turns = p.at.r.iter().flatten().any(|&n| g.depends_on_t(n)) && !axis.iter().any(|&n| g.depends_on_t(n));
    if turns
        && p.round
        && let Some(r) = about(&mut v.doc.g, axis, over)
    {
        turn = ink_kernel::rigid::turn_bounds(&v.doc.g, &r, over)?;
        p.at.r = r;
    }
    if !turns || p.at.t.iter().any(|&n| v.doc.g.depends_on_t(n)) {
        p.repeats = 1;
    }
    // (A turn left out, or put in another's place, is so to its own error.)
    p.slack = ink_core::interval::mul_up(4.0, turn.slack()?);
    let far = ink_core::interval::norm(std::array::from_fn(|k| p.own.0[k].abs().max(p.own.1[k].abs())));
    p.off = if p.slack == 0.0 { 0.0 } else { ink_core::interval::mul_up(p.slack, far) };
    (p.off <= 1e-6).then_some(p)
}

/// A turn that stands still, about `axis` as its z: None where that is not nearly one number.
fn about(g: &mut ink_core::graph::Graph, axis: [u32; 3], over: &Ctx) -> Option<[[u32; 3]; 3]> {
    let z: V3 = {
        let read = axis.map(|n| ink_core::eval::eval_interval_scope(&Tape::new(g, n), over, [I::point(0.0); 3], None));
        read.iter().all(|x| x.hi - x.lo < 1e-12).then(|| read.map(|x| x.mid()))?
    };
    let k = (0..3).min_by(|&i, &j| z[i].abs().total_cmp(&z[j].abs())).expect("three axes");
    let unit = |v: V3| ink_core::v3::direction(v);
    let x = unit(std::array::from_fn(|i| if i == k { 1.0 - z[k] * z[i] } else { -z[k] * z[i] }))?;
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    Some(std::array::from_fn(|i| [g.constant(x[i]), g.constant(y[i]), axis[i]]))
}

/// The value every way from t to `entries` goes through, the nearest to them: what drives them.
fn drive_of(g: &ink_core::graph::Graph, entries: &[u32]) -> Option<u32> {
    // In the order they are made: each after what it reads.
    let mut on_t: Vec<u32> = g.reachable(entries).into_iter().filter(|&n| g.depends_on_t(n)).collect();
    on_t.sort_unstable();
    let at: HashMap<u32, usize> = on_t.iter().enumerate().map(|(i, &n)| (n, i)).collect();
    // How many ways go past each: from what one reads to it, and from each entry on.
    let mut past = vec![0i64; on_t.len() + 1];
    let mut way = |from: usize, to: usize| {
        if from + 1 < to {
            past[from + 1] += 1;
            past[to] -= 1;
        }
    };
    for (i, &n) in on_t.iter().enumerate() {
        let (c, k) = g.nodes[n as usize].children();
        c[..k].iter().filter_map(|a| at.get(a)).for_each(|&j| way(j, i));
    }
    entries.iter().filter_map(|n| at.get(n)).for_each(|&j| way(j, on_t.len()));
    let mut open = 0;
    let mut found = None;
    for (i, &n) in on_t.iter().enumerate() {
        open += past[i];
        if open == 0 {
            found = Some(n);
        }
    }
    found.filter(|&n| !matches!(g.nodes[n as usize], ink_core::graph::Node::Var(ink_core::graph::Var::T)))
}

/// Whether all that `entries` read of `drive` is its sine and cosine, and whether they are only sums and products of those.
fn by_angle(g: &ink_core::graph::Graph, entries: &[u32], drive: u32) -> (bool, bool) {
    use ink_core::graph::{BinOp, Node, UnOp};
    let (mut seen, mut todo, mut angle, mut plain) = (std::collections::HashSet::new(), entries.to_vec(), true, true);
    while let Some(n) = todo.pop() {
        if n == drive {
            return (false, false);
        }
        if !g.depends_on_t(n) || !seen.insert(n) {
            continue;
        }
        match g.nodes[n as usize] {
            Node::Un(UnOp::Sin | UnOp::Cos, a) if a == drive => {}
            node => {
                plain &= matches!(node, Node::Un(UnOp::Neg, _) | Node::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul, ..) | Node::Tag(..) | Node::Real(_));
                let (c, k) = node.children();
                angle &= !c[..k].contains(&drive);
                todo.extend(&c[..k]);
            }
        }
    }
    (angle, plain && angle)
}

/// All a drive is over the motion. None where that is not bounded.
fn travel(g: &ink_core::graph::Graph, drive: u32, over: &Ctx) -> Option<(f64, f64)> {
    const PIECES: usize = 1 << 10;
    let (from, to) = over.t_span?;
    let tape = Tape::new(g, drive);
    let at = |i: usize| if i == PIECES { to } else { from + (to - from) * i as f64 / PIECES as f64 };
    let all = (0..PIECES)
        .map(|i| {
            let s = (at(i), at(i + 1));
            ink_core::eval::eval_interval_scope(&tape, &Ctx { t: ink_core::eval::span_mid(s), t_span: Some(s), ..over.clone() }, [I::point(0.0); 3], None)
        })
        .reduce(ink_core::interval::hull)?;
    all.is_finite().then_some((all.lo, all.hi))
}

/// Two rigid parts whose places are of one drive: over all that drive is, `t` standing for it, however slowly or often it is
/// there. Of an angle no more than one turn, or the share of one that a part repeats by as the other stands. None where a
/// part's shape reads t too: when it is where it is matters then.
fn by_drive(g: &mut ink_core::graph::Graph, parts: &[Rigid; 2], over: &Ctx, travels: &mut HashMap<u32, Option<(f64, f64)>>) -> Option<([Rigid; 2], Vec<Piece>)> {
    if parts.iter().any(|p| p.within) {
        return None;
    }
    let entries = |p: &Rigid| -> Vec<u32> { p.at.r.iter().flatten().chain(&p.at.t).copied().collect() };
    let both: Vec<u32> = parts.iter().flat_map(entries).collect();
    let drive = drive_of(g, &both)?;
    let mut all = (*travels.entry(drive).or_insert_with(|| travel(g, drive, over)))?;
    let (angle, plain) = by_angle(g, &both, drive);
    if angle {
        // A turn about one axis whose entries are sums and products of an angle's sine and cosine is by a whole number of it.
        let repeats = match parts.each_ref().map(|p| !entries(p).iter().any(|&n| g.depends_on_t(n))) {
            [true, false] if plain => parts[1].repeats,
            [false, true] if plain => parts[0].repeats,
            _ => 1,
        };
        let turn = (std::f64::consts::TAU / repeats as f64).next_up().next_up();
        if all.1 - all.0 > turn * (1.0 - 1e-9) {
            all = (0.0, turn);
        }
    }
    let by = [(drive, g.var(ink_core::graph::Var::T))].into();
    let parts = parts.map(|p| Rigid { at: crate::Xf { r: p.at.r.map(|row| row.map(|n| g.replace(n, &by))), t: p.at.t.map(|n| g.replace(n, &by)) }, ..p });
    Some((parts, vec![(all, ([f64::NEG_INFINITY; 3], [f64::INFINITY; 3]))]))
}

/// A draft, the motion it is asked over, its claims' fields, and its parts and drums each with all their drive is where they
/// have one.
type Drawing = (Draft, (f64, f64), Vec<(Option<u32>, u32, f64, bool)>, [Option<([Rigid; 2], Option<Vec<Piece>>)>; 2]);

/// Each draft's pair as it is read over `span`, all beside each other.
pub(super) fn drawn(v: &mut ModelView, drafts: Vec<Option<(Draft, (f64, f64))>>) -> Vec<Option<Asked>> {
    use rayon::prelude::*;
    let placed = drafts.iter().flatten().filter_map(|(d, _)| d.rigid.as_ref()).flat_map(|p| p.parts.into_iter().chain(p.drums.into_iter().flatten()));
    let (over, mut travels) = (over_allowed(v, placed.map(|p| p.at)), HashMap::new());
    let fields: Vec<_> = drafts
        .into_iter()
        .map(|d| {
            let (d, span) = d?;
            let sides: Option<Vec<_>> = d.ready.claims().iter().map(|c| side(&mut v.doc.g, c)).collect();
            let mut driven = |parts: Option<[Rigid; 2]>| -> Option<([Rigid; 2], Option<Vec<Piece>>)> {
                parts.map(|p| by_drive(&mut v.doc.g, &p, &over, &mut travels).map_or((p, None), |(p, all)| (p, Some(all))))
            };
            let rigid = [driven(d.rigid.map(|p| p.parts)), driven(d.rigid.and_then(|p| p.drums))];
            Some((d, span, sides?, rigid))
        })
        .collect();
    let g = &v.doc.g;
    let mut shapes: Vec<u32> = fields.iter().flatten().flat_map(|f| f.3.iter().flatten().flat_map(|p| p.0)).map(|r| r.shape).collect();
    shapes.sort_unstable();
    shapes.dedup();
    let shapes: HashMap<u32, Arc<Tape>> = shapes.into_par_iter().map(|f| (f, Arc::new(Tape::new(g, f)))).collect();
    let draw = |(d, span, sides, rigid): Drawing| {
        let tape = |f: u32| Arc::new(Tape::new(g, f));
        let half = 0.5 * sides.iter().map(|s| s.2).fold(0.0, f64::max);
        let grown = |p: &[Piece]| -> Vec<Piece> { p.iter().map(|&(s, (lo, hi))| (s, (lo.map(|x| -add_up(-x, half)), hi.map(|x| add_up(x, half))))).collect() };
        // A point of either part closer than the gap to the other lies in both boxes grown by it.
        let met = match half > 0.0 {
            true => grown(&met(&grown(&d.boxes[0]), &grown(&d.boxes[1]), span)),
            false => met(&d.boxes[0], &d.boxes[1], span),
        };
        let sides = sides.into_iter().map(|(a, b, gap, strict)| Side { grown: a.map(tape), covered: tape(b), gap, strict }).collect();
        let pose = |parts: [Rigid; 2]| {
            let entries: Vec<u32> = parts.iter().flat_map(|p| p.at.r.into_iter().flatten().chain(p.at.t)).collect();
            let (places, nodes) = Tape::with_nodes(g, &entries);
            let at = entries.iter().map(|e| nodes.iter().position(|n| n == e).expect("a root")).collect();
            Posed {
                parts: parts.map(|p| Part { field: p.shape, shape: shapes[&p.shape].clone(), own: p.own, off: p.off, slack: p.slack, round: p.round, within: p.within }),
                places: Arc::new(places),
                at,
            }
        };
        let [posed, drums] = rigid.map(|p| p.map(|(parts, over)| (pose(parts), over.unwrap_or_else(|| met.clone()))));
        let drums = drums.zip(d.rigid).map(|((posed, over), p)| Drums { posed, over, to: p.to, of: p.of });
        Asked { ready: d.ready, span, sides, met, posed, drums }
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
    pub(super) fn askable(&self, v: &mut ModelView, ks: &[usize], rigids: &mut Rigids, res: Option<f64>) -> Vec<Option<Asked>> {
        let Some(span) = v.motion else { return ks.iter().map(|_| None).collect() };
        let drafts = ks
            .iter()
            .map(|&k| {
                let (i, j) = self.candidates[k];
                let (a, b) = placed_fields(v, &self.items, (i, j));
                let boxes = [v.known.get(&a)?.clone(), v.known.get(&b)?.clone()];
                let claim = claims::pair_claim(&mut v.doc.g, (a, b), self.zones[k]);
                // Where it may be broken the plan has a box for: finding one again for each pair is most of what this would take.
                let known = self.proven_box(v, k, res).map(|b| crate::Reach { lo: b.region.0, hi: b.region.1, whole: true, stopped: false });
                let ready = Prepared::of(v, vec![claim.clone()], claims::ClaimOptions { accuracy: Some(self.tols[k]), res, ..Default::default() }, known)?;
                let rigid = rigids.both(v, [&self.items[i], &self.items[j]], &claim, ready.ends());
                Some((Draft { ready, boxes, rigid }, span))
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
            let mut seen: Vec<((f64, V3), f64, (V3, V3))> = closest(&a.met, span).into_iter().take_while(|_| !reached()).map(|(t, r)| (lowest(tape, &at(t), r), t, r)).collect();
            seen.sort_by(|p, q| p.0.0.total_cmp(&q.0.0));
            let &((gap, point), t, _) = seen.first()?;
            let mut look = Look { gap, least: (t, point), clash: None, level: None };
            let opts = ProofOptions { res: None, finest: if tol > 0.0 { 0.5 * tol } else { finest }, depth: 0, tol, boxes: LOOK_BOXES };
            seen.retain(|s| s.0.0 < 0.0);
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

    /// What is shown, and in how long, over the whole motion of each pair looked at and seen apart (`covered`), or, of two
    /// rigid parts, not seen to clash. Those told `settled` meanwhile are gone into no further.
    pub(super) fn clear(&self, asked: &[Option<Asked>], looks: &[Option<Look>], brief: bool, settled: &[AtomicBool]) -> Vec<Said> {
        use rayon::prelude::*;
        let asks: Vec<Option<(&Asked, Option<u128>)>> = asked
            .par_iter()
            .zip(looks)
            .map(|(a, l)| {
                let (a, l) = (a.as_ref()?, l.as_ref()?);
                let left = touches(a, l) && (a.posed.is_none() || l.clash.is_some() || l.level.is_some());
                (!left).then(|| (a, key(a)))
            })
            .collect();
        // Two pairs of parts that stand alike to each other all along are one question: the first of them is asked.
        let mut first: HashMap<u128, usize> = HashMap::new();
        let one: Vec<usize> = asks.iter().enumerate().map(|(n, a)| a.as_ref().and_then(|a| a.1).map_or(n, |k| *first.entry(k).or_insert(n))).collect();
        let mut alike: Vec<Vec<&AtomicBool>> = vec![Vec::new(); asks.len()];
        settled.iter().enumerate().for_each(|(n, s)| alike[one[n]].push(s));
        let told: Vec<Said> = asks
            .par_iter()
            .enumerate()
            .map(|(n, a)| {
                let start = Instant::now();
                let settled = || !alike[n].is_empty() && alike[n].iter().all(|s| s.load(Relaxed));
                let (clear, kept) = a.as_ref().filter(|_| one[n] == n).map_or((Clear::No, false), |&(a, key)| covered(a, key, Until { brief, settled: &settled }));
                Said { clear, took: start.elapsed(), kept }
            })
            .collect();
        one.into_iter().enumerate().map(|(n, k)| if n == k { told[n] } else { Said { took: Duration::ZERO, kept: true, ..told[k] } }).collect()
    }
}

/// Whether a pair was seen so near that its parts are taken to touch.
pub(super) fn touches(a: &Asked, l: &Look) -> bool {
    l.gap <= FIT * a.ready.tol()
}

/// All an answer of [`covered`] rests on, as one number: the parts and how they stand, the numbers they read, and where and
/// when they are read.
pub(super) fn key(a: &Asked) -> Option<u128> {
    if let Some((posed, over)) = &a.posed {
        let (first, last) = (over.first()?, over.last()?);
        let own = posed.key(&a.ready.over((first.0.0, last.0.1)), over, a.ready.tol(), a.span)?;
        let Some(Drums { posed: drums, over, .. }) = &a.drums else { return Some(own) };
        let (first, last) = (over.first()?, over.last()?);
        let mut fp = ink_core::graph::Fingerprint::default();
        fp.key(own).key(drums.key(&a.ready.over((first.0.0, last.0.1)), over, a.ready.tol(), a.span)?);
        return Some(fp.value());
    }
    let (first, last) = (a.met.first()?, a.met.last()?);
    let tapes: Vec<&Tape> = a.sides.iter().flat_map(|s| s.grown.iter().chain([&s.covered])).map(|t| &**t).collect();
    let key = crate::cache::region_key(crate::code(), "covered", &tapes, &a.ready.over((first.0.0, last.0.1)), first.1, |fp| {
        fp.word(a.sides.len() as u64);
        for Side { grown, covered: _, gap, strict } in &a.sides {
            fp.word(grown.is_some() as u64).f64(*gap).word(*strict as u64);
        }
        stretches(fp, &a.met);
    });
    key.0
}

pub(super) fn stretches(fp: &mut ink_core::graph::Fingerprint, met: &[Piece]) {
    fp.word(met.len() as u64);
    for ((from, to), (lo, hi)) in met {
        [from, to].into_iter().chain(lo).chain(hi).for_each(|x| _ = fp.f64(*x));
    }
}

/// Whether every side of a pair is shown to hold, outright, over cells of space and time that cover where and when it
/// may not: in each, no point of `covered`, or none of `grown` within the gap. The answer is kept by its `key`,
/// and it is said whether it was.
pub(super) fn covered(a: &Asked, key: Option<u128>, until: Until) -> (Clear, bool) {
    // Identical pairs can share this call even when the disk store is disabled.
    let key = crate::cache::stored(key);
    let limit = ink_kernel::stop::Limit::current();
    // That a brief ask, or a long one, says nothing is kept by which it was: the next such is not asked again.
    let spent = key.map(|k| ink_core::graph::Fingerprint::default().key(k).word(1 + until.brief as u64).value());
    let asked = std::cell::Cell::new(false);
    let now = || {
        asked.set(true);
        covered_now(a, until)
    };
    let ask = || crate::cache::answer_if(spent, now, |&c| !limit.reached() && c == Clear::Spent);
    let clear = crate::cache::answer_if(key, ask, |&c| !limit.reached() && !until.reached() && c != Clear::Spent);
    (clear, !asked.get())
}

/// [`covered`] where nothing else asks beside it.
pub(super) fn covered_alone(a: &Asked) -> Clear {
    covered(a, key(a), Until::SHOWN).0
}

/// The share of a pair that a brief ask must have shown for a long one to be worth its time.
const HOPE: f64 = 1.0 / 128.0;

pub(super) fn covered_now(a: &Asked, until: Until) -> Clear {
    let ask = |posed: &Posed, over: &[Piece], brief: bool| {
        let (Some(first), Some(last)) = (over.first(), over.last()) else { return (Clear::Outright, 1.0) };
        posed.clear(&a.ready.over((first.0.0, last.0.1)), over, a.ready.tol(), Until { brief, ..until }, a.span)
    };
    if let Some(d) = &a.drums
        && ask(&d.posed, &d.over, true).0 == Clear::Outright
    {
        return Clear::Outright;
    }
    if let Some((p, over)) = &a.posed {
        // In the space of the one, and else of the other: at more length where that has shown more of it.
        let first = ask(p, over, true);
        let other = p.swapped();
        let second = if first.0 == Clear::Spent { ask(&other, over, true) } else { first };
        let (best, shown) = if second.1 > first.1 { (&other, second.1) } else { (p, first.1) };
        let told = match second.0 {
            Clear::Spent if shown < HOPE => Clear::No,
            Clear::Spent if !until.brief => ask(best, over, false).0,
            told => told,
        };
        // A shape that changes with t is read there over all it is in the motion: what that leaves is asked moment by moment.
        if told != Clear::No || !p.parts.iter().any(|p| p.within) {
            return told;
        }
    }
    covered_together(a, until)
}

/// [`covered`], of both parts' fields as one formula of space and time.
fn covered_together(a: &Asked, until: Until) -> Clear {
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
    let (mut read, mut steps) = (0, 0);
    while let Some(Cell { s, b, of }) = todo.pop() {
        read += 1;
        steps += of.covered.len() + of.grown.as_ref().map_or(0, |t| t.len());
        if read > CELLS || until.reached() {
            return Clear::No;
        }
        if until.brief && steps > STEPS_BRIEF {
            return Clear::Spent;
        }
        let Some(of) = open(&a.ready.over(s), b, &of) else { continue };
        let mid = ink_core::eval::span_mid(s);
        let halves = s.0 < mid && mid < s.1;
        // Clear at the middle moment, it is time that blurs it: halve that, and space otherwise.
        if halves && open(&a.ready.at(mid), b, &of).is_none() {
            todo.extend([(mid, s.1), (s.0, mid)].into_iter().filter_map(|s| Some(Cell { s, b: within(s, b)?, of: of.clone() })));
            continue;
        }
        if of.grown.is_none() && eval_interval(&of.covered, &a.ready.at(mid), b.map(|x| I::point(x.mid())), None).hi < -a.ready.tol() {
            return Clear::No;
        }
        let k = (0..3).max_by(|&i, &j| (b[i].hi - b[i].lo).total_cmp(&(b[j].hi - b[j].lo))).expect("three axes");
        let m = b[k].mid();
        if !(b[k].lo < m && m < b[k].hi) {
            return Clear::No;
        }
        let (mut p, mut q) = (b, b);
        (p[k].hi, q[k].lo) = (m, m);
        todo.extend([Cell { s, b: p, of: of.clone() }, Cell { s, b: q, of }]);
    }
    Clear::Outright
}
