//! Whether parts keep a distance: each pair whose boxes come within it, over the view's motion if it has one, asked the
//! claim `(clearance A B GAP)` makes. Not begun by the time limit, or not settled, a pair is unknown.
//!
//! It goes as overlaps do (`looks`): every pair is looked at first, where a point of each closer than the gap at one
//! moment is the proof that they come too close. Then each is covered, and only what is left is searched, one at a time.

use super::*;
use crate::claims::{ClaimOptions, LevelGap, Prepared};
use crate::pairs::candidate_pairs;
use crate::{Claim, motion};
use ink_core::graph::Var;
use ink_core::interval::add_up;
use ink_core::tape::Tape;
use ink_kernel::query::{self, Verdict};
use ink_kernel::stop::reached;
use std::sync::Arc;
use std::time::Instant;

/// What [`keep_apart`] found of the pairs it was asked.
#[derive(Default)]
pub struct Spacing {
    /// Pairs farther apart than the gap by their proven boxes.
    pub apart: usize,
    /// The gap holds by boxes only on the commanded path.
    pub spring_unchecked: usize,
    /// The rest, each with its answer.
    pub near: Vec<Near>,
    /// Pairs apart only by boxes that rest on an estimate: neither proven nor asked.
    pub estimated: usize,
    /// Set where the time limit came before every pair was found.
    pub incomplete: bool,
}

pub struct Near {
    pub items: [usize; 2],
    pub spring_motion: bool,
    /// None where the time limit came first.
    pub check: Option<Check>,
    /// Milliseconds its answer took, beside others or alone.
    pub ms: Option<f64>,
}

/// Where a pair is asked to keep apart.
#[derive(Clone, PartialEq)]
pub enum Ask {
    Nowhere,
    Everywhere,
    /// But about these zones, where the file says the two meet ([`about_zone`]).
    Outside(Vec<u32>),
}

/// How finely a gap is looked at where no accuracy is given, mm.
pub fn gap_accuracy(v: &ModelView) -> f64 {
    v.accuracy()
}

/// Asks of every pair of `items` that `asked` picks whether it keeps `gap` apart. At 0, that nothing deeper than the
/// accuracy is inside both. A gap holds only where it is proven, so what is asked of it by default is not a micron, as an
/// overlap is, but [`gap_accuracy`]: finer proves no more in practice, and took ten times as long.
pub fn keep_apart(v: &mut ModelView, items: &[Item], gap: f64, asked: &dyn Fn(usize, usize) -> Ask, res: Option<f64>, accuracy: Option<f64>) -> Result<Spacing, InkError> {
    v.scope_question()?;
    if let Some(why) = v.doc.unfounded.clone() {
        return Err(InkError::msg(why));
    }
    let accuracy = accuracy.or_else(|| Some(if gap > 0.0 { gap_accuracy(v) } else { super::accuracy(v) }));
    let certified = v.certified();
    let half = 0.5 * gap;
    let grown = |(lo, hi): (V3, V3)| (lo.map(|x| -add_up(-x, half)), hi.map(|x| add_up(x, half)));
    let (mut bounds, mut whole, mut over, mut held) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut exact = Vec::with_capacity(items.len());
    for (item, nominal) in items.iter().zip(motion::item_boxes(v, items)) {
        let reads = v.doc.placed_reads(std::slice::from_ref(item));
        let certain = v.refusal(&reads).is_none() && !v.inexact(&reads, &certified).any();
        let outer = if certain { None } else { claims::features::outer(v, item).and_then(|outer| motion::item_boxes(v, &[outer]).pop().filter(|b| b.1)) };
        exact.push(certain || outer.is_some());
        let (b, w, pieces) = outer.unwrap_or(nominal);
        held.push(lies(&(b, w, pieces.clone())));
        bounds.push(b.map(|(lo, hi, cell)| {
            let (lo, hi) = grown((lo, hi));
            (lo, hi, cell)
        }));
        whole.push(w);
        over.push(pieces.into_iter().map(|(span, b)| (span, grown(b))).collect::<Vec<_>>());
    }
    let incomplete = || Ok(Spacing { incomplete: true, ..Default::default() });
    if reached() {
        return incomplete();
    }
    let Some((near, _, _)) = candidate_pairs(&bounds, &whole, &over, &[]) else { return incomplete() };
    let springs = v.doc.spring_motion_for(items.iter().map(|i| i.label.as_str()));
    let spring = |i: usize, j: usize| springs.as_ref().is_some_and(|s| s.between(&items[i].label, &items[j].label));
    let open = || claims::checked(Status::Unknown, claims::Evidence::NotCovered(crate::ext::SPRING_WARNING.into()));
    let mut out = Spacing::default();
    let near: Vec<(usize, usize)> = near.into_iter().filter(|&(i, j)| asked(i, j) != Ask::Nowhere).collect();
    let close: std::collections::HashSet<(usize, usize)> = near.iter().copied().collect();
    for i in 0..items.len() {
        for j in i + 1..items.len() {
            if asked(i, j) != Ask::Nowhere && !close.contains(&(i, j)) {
                if spring(i, j) {
                    if items.len() == 2 || items[i].instance.is_none() || items[j].instance.is_none() {
                        out.near.push(Near { items: [i, j], spring_motion: true, check: Some(open()), ms: None });
                    } else {
                        out.spring_unchecked += 1;
                    }
                    continue;
                }
                *(if exact[i] && exact[j] { &mut out.apart } else { &mut out.estimated }) += 1;
            }
        }
    }
    v.known = looks::known(v, items, &held);
    let found = settle(v, items, gap, &near, asked, ClaimOptions { res, accuracy, level_gap: LevelGap::Stop, ..Default::default() });
    v.known.clear();
    for mut n in found? {
        n.spring_motion = spring(n.items[0], n.items[1]);
        if n.spring_motion && n.check.as_ref().is_some_and(|c| c.status == Status::Holds) {
            n.check = Some(open());
        }
        out.near.push(n);
    }
    Ok(out)
}

/// Where an item is known to lie over the motion, by its boxes.
fn lies((b, whole, pieces): &motion::ItemBox) -> Arc<crate::view::Pieces> {
    Arc::new(match b {
        Some((lo, hi, _)) if *whole && pieces.is_empty() => vec![((f64::NEG_INFINITY, f64::INFINITY), (*lo, *hi))],
        _ => pieces.clone(),
    })
}

/// `ask` where each of `items` is known to lie over the motion: none it asks of has its size searched for at each moment.
pub fn knowing<T>(v: &mut ModelView, items: &[Item], ask: impl FnOnce(&mut ModelView) -> T) -> T {
    let held: Vec<_> = motion::item_boxes(v, items).iter().map(lies).collect();
    let before = std::mem::take(&mut v.known);
    v.known = looks::known(v, items, &held);
    let found = ask(v);
    v.known = before;
    found
}

/// The pairs `near`, each with its answer.
fn settle(v: &mut ModelView, items: &[Item], gap: f64, near: &[(usize, usize)], asked: &dyn Fn(usize, usize) -> Ask, opts: ClaimOptions) -> Result<Vec<Near>, InkError> {
    use rayon::prelude::*;
    let span = v.motion.unwrap_or((v.ctx.t, v.ctx.t));
    let mut out: Vec<Near> = near.iter().map(|&(i, j)| Near { items: [i, j], spring_motion: false, check: None, ms: None }).collect();
    let moves: Vec<motion::FieldMotion> = items.iter().map(|it| motion::FieldMotion::of_item(v, it)).collect();
    let groups = planning::carriers(v, items, &moves);
    // Before any context is made: each has a place for it.
    let k = v.t_param();
    let mut claimed = Vec::with_capacity(near.len());
    let mut abouts = HashMap::new();
    let mut drafts = Vec::with_capacity(near.len());
    for &(i, j) in near {
        let (a, b) = (v.doc.placed_field(&items[i]), v.doc.placed_field(&items[j]));
        let (claims, meet) = match asked(i, j) {
            Ask::Outside(zones) => {
                let about: Vec<u32> = zones.iter().map(|&z| *abouts.entry(z).or_insert_with(|| about_zone(v, z, gap))).collect();
                let meet = v.doc.reduce(ink_core::graph::BinOp::Min, &about);
                (outside(v, a, b, meet, gap), true)
            }
            _ => (vec![claims::apart_by(a, b, gap)], false),
        };
        let draft = (|| {
            let boxes = [v.known.get(&a)?.clone(), v.known.get(&b)?.clone()];
            let ready = Prepared::of(v, claims.clone(), opts, None).filter(|_| !reached())?;
            // Two parts that ride one carrier are as far apart at every moment as at one.
            let once = !ready.moves(v) || !meet && planning::rides(v, items, &groups, (i, j));
            Some((looks::Draft { ready, boxes, rigid: None }, if once { (span.0, span.0) } else { span }))
        })();
        claimed.push(claims);
        drafts.push(draft);
    }
    let questions: Vec<Option<Question>> = looks::drawn(v, drafts).into_iter().map(|a| Some(Question::of(v, a?, k, opts))).collect();
    let g = &v.doc.g;
    let timed = |ask: &dyn Fn() -> Option<Found>| {
        let start = Instant::now();
        ask().map(|x| (x, start.elapsed().as_secs_f64() * 1e3))
    };
    let looked: Vec<Option<(Found, f64)>> = questions.par_iter().map(|q| timed(&|| q.as_ref()?.look(g))).collect();
    // A pair a look settles is covered no further: the rest are, beside each other.
    let answered: Vec<Option<(Found, f64)>> = looked
        .into_par_iter()
        .zip(&questions)
        .map(|(l, q)| l.or_else(|| timed(&|| q.as_ref().filter(|q| looks::covered_alone(&q.asked) == super::posed::Clear::Outright).map(|_| Found::Apart))))
        .collect();
    let mut left = Vec::new();
    for (k, answer) in answered.into_iter().enumerate() {
        let settled = match (answer, &questions[k]) {
            (Some((found, ms)), Some(q)) => q.answer(v, found, opts)?.map(|c| (c, ms)),
            _ => None,
        };
        match settled {
            Some((c, ms)) => (out[k].check, out[k].ms) = (Some(c), Some(ms)),
            None => left.push(k),
        }
    }
    // Each takes at most its share of the time left, so none is left unasked for the sake of one that is hard. One left
    // open is asked again where the others leave it more than twice the time it had.
    let mut had = vec![0.0; near.len()];
    while !left.is_empty() && !reached() {
        let (mut n, mut open) = (left.len(), Vec::new());
        for k in left {
            let share = ink_kernel::stop::remaining().unwrap_or(f64::INFINITY) / n as f64;
            n -= 1;
            if reached() || !(share > 2.0 * had[k]) {
                continue;
            }
            had[k] = share;
            let start = Instant::now();
            let (check, _) = ink_kernel::stop::within(1.0 / (n + 1) as f64, || {
                let c = every(v, &claimed[k], opts)?;
                if opts.level_gap != LevelGap::Stop || c.stuck().is_none() {
                    return Ok(c);
                }
                let pass = ClaimOptions { level_gap: LevelGap::Pass, ..opts };
                let at_gap = claims::at_the_gap(v, &c, gap, |v, gap| Ok(settle(v, items, gap, &near[k..=k], asked, pass)?.pop().and_then(|n| n.check)))?;
                if at_gap.is_some() { Ok(Check { at_gap, ..c }) } else { every(v, &claimed[k], pass) }
            });
            let check: Check = check?;
            if check.status == Status::Unknown && check.at_gap.is_none() && share.is_finite() {
                open.push(k);
            }
            (out[k].check, out[k].ms) = (Some(check), Some(out[k].ms.unwrap_or(0.0) + start.elapsed().as_secs_f64() * 1e3));
        }
        left = open;
    }
    Ok(out)
}

/// What makes every two points of `a` and `b` closer than `gap` both lie in `meet`: neither part, less that place, comes
/// within the gap of the other.
fn outside(v: &mut ModelView, a: u32, b: u32, meet: u32, gap: f64) -> Vec<Claim> {
    let g = &mut v.doc.g;
    let beyond = g.neg(meet);
    vec![claims::apart_by(g.max(a, beyond), b, gap), claims::apart_by(a, g.max(b, beyond), gap)]
}

/// The claims asked in turn: the first failure, else one left open, else one that stopped at the gap asked, else the last.
fn every(v: &mut ModelView, asked: &[Claim], opts: ClaimOptions) -> Result<Check, InkError> {
    let mut out: Option<Check> = None;
    for claim in asked {
        let c = claims::kept_apart(claims::check(v, claim.clone(), None, opts)?);
        if c.status == Status::Fails {
            return Ok(c);
        }
        let open = |c: &Check| (c.status == Status::Unknown, c.stuck().is_none());
        out = out.filter(|o| open(o) >= open(&c)).or(Some(c));
    }
    let out = out.expect("a claim");
    // How far one of several is shown says nothing of the rest.
    Ok(if asked.len() > 1 { out.without_attained() } else { out })
}

/// What the pairs asked side by side find of one.
enum Found {
    Apart,
    /// Of this claim, at this moment, by this search.
    Close(usize, f64, claims::Evidence),
}

/// A pair as it is asked beside the others.
struct Question {
    asked: looks::Asked,
    /// Each side's two fields with t a param, read at a moment as a number of its own rounding (`motion::certified`).
    at: Vec<[u32; 2]>,
    k: u32,
    /// The cell a look may refine to, and the boxes it may read.
    finest: f64,
    boxes: usize,
    /// The moments asked: one, where that is all of them.
    span: (f64, f64),
}

/// Boxes a look at one of many moments may read for two points closer than the gap.
const LOOK_BOXES: usize = 1 << 12;

impl Question {
    fn of(v: &mut ModelView, asked: looks::Asked, k: u32, opts: ClaimOptions) -> Question {
        let t = v.doc.g.var(Var::Param(k));
        let mut gap = f64::INFINITY;
        let mut at = Vec::new();
        for c in asked.ready.claims() {
            // Without a gap a pair is one field, and its look finds none.
            if let Claim::Clearance(a, b, d) = *c {
                gap = gap.min(d);
                at.push([a, b].map(|f| v.subst(f, &[(Var::T, t)])));
            }
        }
        let tol = asked.ready.tol();
        let finest = opts.res.unwrap_or(f64::INFINITY).min(if tol > 0.0 { 0.5 * tol } else { v.finest() }).min(gap / 16.0);
        let span = (asked.met.first().map_or(0.0, |m| m.0.0), asked.met.last().map_or(0.0, |m| m.0.1));
        let boxes = if span.0 == span.1 { v.search_boxes } else { LOOK_BOXES };
        Question { asked, at, k, finest, boxes, span }
    }

    /// A moment two points of the pair are closer than the gap at, if a look finds one. Where one moment is all of them,
    /// a look is the whole search, and shows them apart too.
    fn look(&self, g: &ink_core::graph::Graph) -> Option<Found> {
        let a = &self.asked;
        let sides: Vec<[Arc<Tape>; 2]> = self.at.iter().map(|s| s.map(|f| Arc::new(Tape::new(g, f)))).collect();
        let mut apart = self.span.0 == self.span.1 && sides.len() == a.sides.len();
        for (t, (lo, hi)) in looks::closest(&a.met, self.span) {
            let mut ctx = a.ready.at(t);
            ctx.p_spans = ctx.p_spans.with_band(self.k, (t, t));
            ctx.params[self.k as usize] = t;
            for (n, [x, y]) in sides.iter().enumerate() {
                if reached() {
                    return None;
                }
                let way = |grown: &Arc<Tape>, covered: &Arc<Tape>, swapped| query::Way { grown: grown.clone(), covered: covered.clone(), lo, hi, swapped };
                let (verdict, pair, res) = query::clearance(&[way(x, y, false), way(y, x, true)], &ctx, a.sides[n].gap, self.finest, self.boxes);
                match verdict {
                    Verdict::Disproven { .. } => return Some(Found::Close(n, t, claims::Evidence::ClearanceSearch { verdict, pair, res })),
                    Verdict::Proven => {}
                    Verdict::Unknown { .. } => apart = false,
                }
            }
        }
        apart.then_some(Found::Apart)
    }

    /// `found` as the pair's answer: None where the claim itself has to say.
    fn answer(&self, v: &mut ModelView, found: Found, opts: ClaimOptions) -> Result<Option<Check>, InkError> {
        let ready = &self.asked.ready;
        let over = v.motion.filter(|_| ready.moves(v));
        let c = match (found, over) {
            (Found::Apart, Some(span)) => motion::proven_in_pieces(span),
            (Found::Apart, None) => Check {
                held: Some(claims::Held::Outright),
                ..claims::checked(Status::Holds, claims::Evidence::Vacuous("no point of either lies within the gap of the other, over a cover of where one might"))
            },
            (Found::Close(n, t, _), over) if ready.at_one_value() => {
                let claim = &ready.claims()[n];
                let c = if over.is_some() { motion::at_one(v, claim, t, opts)? } else { Some(claims::check(v, claim.clone(), None, opts)?) };
                return Ok(c.filter(|c| c.status == Status::Fails));
            }
            (Found::Close(_, t, evidence), over) => {
                let c = claims::checked(Status::Fails, evidence);
                over.map_or(c.clone(), |span| motion::failed_at(span, t, c))
            }
        };
        Ok(Some(claims::kept_apart(ready.finish(v, c))))
    }
}

/// What lies within twice `gap` of `zone`, in which two parts that meet in the zone may come closer than `gap`.
///
/// Where a zone ends with a face, the part beside it is the gap away exactly, which no search settles. A box's field
/// also reads short at an edge or corner, by up to the square root of 3. Twice the gap is past both.
///
/// `zone` is the field its author wrote, a distance or not. One that climbs slower than a distance is read at the
/// steepest slope it is proven to have, so scaling a zone's field moves nothing. And whatever the field, nothing farther
/// than that from the box round the zone is near it.
fn about_zone(v: &mut ModelView, zone: u32, gap: f64) -> u32 {
    let reach = 2.0 * gap;
    let slope = ink_core::distance::slope(&v.doc.g, zone, &v.ctx).min(1.0);
    let far = v.doc.g.constant(reach * slope);
    let mut about = v.doc.g.sub(zone, far);
    // Its box is of one moment: over a motion it bounds only a zone that stands still.
    let stands = v.motion.is_none() || !claims::reads_t(v, &[zone]);
    if stands
        && v.reach(zone).whole
        && let Some((lo, hi, _)) = v.bounds(zone)
    {
        for (k, axis) in [Var::X, Var::Y, Var::Z].into_iter().enumerate() {
            let g = &mut v.doc.g;
            let (x, lo, hi) = (g.var(axis), g.constant(-add_up(-lo[k], reach)), g.constant(add_up(hi[k], reach)));
            for face in [g.sub(lo, x), g.sub(x, hi)] {
                about = g.max(about, face);
            }
        }
    }
    about
}

/// A volume named on the command line that parts keep out of.
pub enum KeepOut {
    Box {
        lo: V3,
        hi: V3,
    },
    /// Round `axis`, from `origin` for `length` along it.
    Cylinder {
        origin: V3,
        axis: V3,
        radius: f64,
        length: f64,
    },
}

/// The volume as an item of the model, where it stands.
pub fn keep_out_item(v: &mut ModelView, label: String, volume: &KeepOut) -> Result<Item, InkError> {
    use ink_core::graph::{BinOp, UnOp};
    let finite = |x: &[f64]| x.iter().all(|x| x.is_finite());
    let g = &mut v.doc.g;
    let xyz = [g.var(Var::X), g.var(Var::Y), g.var(Var::Z)];
    // Exact distances: a Euclidean max keeps slope 1 past an edge, so a gap to it reads as true as to any shape.
    let shape = match *volume {
        KeepOut::Box { lo, hi } => {
            if !(finite(&lo) && finite(&hi) && (0..3).all(|k| lo[k] < hi[k])) {
                return Err(InkError::msg(format!("{label}: a box needs two finite corners, apart on every axis")));
            }
            let mut faces = [0; 3];
            for k in 0..3 {
                let (a, b) = (g.constant(lo[k]), g.constant(hi[k]));
                let (below, above) = (g.sub(a, xyz[k]), g.sub(xyz[k], b));
                faces[k] = g.max(below, above);
            }
            let sides = g.bin(BinOp::Emax, faces[0], faces[1]);
            g.bin(BinOp::Emax, sides, faces[2])
        }
        KeepOut::Cylinder { origin, axis, radius, length } => {
            let Some(w) = ink_core::v3::direction(axis).filter(|_| finite(&origin) && finite(&[radius, length]) && radius > 0.0 && length > 0.0) else {
                return Err(InkError::msg(format!("{label}: a cylinder needs a finite origin, an axis, and a radius and length above 0")));
            };
            // Along the axis from the middle, and the distance off it: no frame across it is needed.
            let mut from = [0; 3];
            let mut along = g.constant(0.0);
            for k in 0..3 {
                let middle = g.constant(origin[k] + 0.5 * length * w[k]);
                from[k] = g.sub(xyz[k], middle);
                let unit = g.constant(w[k]);
                let part = g.bin(BinOp::Mul, from[k], unit);
                along = g.bin(BinOp::Add, along, part);
            }
            let mut off = g.constant(0.0);
            for k in 0..3 {
                let unit = g.constant(w[k]);
                let part = g.bin(BinOp::Mul, along, unit);
                let across = g.sub(from[k], part);
                let square = g.bin(BinOp::Mul, across, across);
                off = g.bin(BinOp::Add, off, square);
            }
            let off = g.un(UnOp::Sqrt, off);
            let (r, h) = (g.constant(radius), g.constant(0.5 * length));
            let height = g.un(UnOp::Abs, along);
            let (round, ends) = (g.sub(off, r), g.sub(height, h));
            g.bin(BinOp::Emax, round, ends)
        }
    };
    Ok(Item { label, shape, attrs: Default::default(), instance: None, links: Vec::new() })
}
