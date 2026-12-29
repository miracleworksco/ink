//! When two parts that clash in motion first do, and how deep they get: what it takes to fix it, where the search that
//! found the clash says only one moment of it.
use super::*;
use std::cell::Cell;

/// The claim shown to fail at a moment, and how deep the parts are in each other there.
#[derive(Clone, Debug)]
pub struct Met {
    pub t: f64,
    pub depth: f64,
    pub check: Check,
}

#[derive(Clone, Debug)]
pub struct Clash {
    /// The first moment they are shown to clash at.
    pub first: Met,
    /// They are proven clear from the start of the motion up to this moment. None where they clash from its start, or
    /// where that was not settled: they may meet before `first` too.
    pub clear_to: Option<f64>,
    /// The deepest of the moments looked at: the first, where it is as deep as any to the accuracy.
    pub deepest: Met,
    /// The looks, or the call's own time, ran out on the way: there may be an earlier one, or a deeper.
    pub cut: bool,
}

/// How often the step before the first clash seen is halved, at most: to 1/65,536 of the motion.
const HALVED: usize = 12;
/// Moments looked at first, beside both ends and the middle.
const SPREAD: usize = 8;
/// The golden section: its whole multiples, less their whole part, are never at one step from each other.
const GOLDEN: f64 = 0.618_033_988_749_894_9;
/// How often it is then looked at where a deeper moment may still lie, wherever that is, and how often close about the deepest.
const DEEPER: usize = 12;
const NARROWED: usize = 8;
/// How long before they meet the proof that they are clear stops, of the motion.
const HAIR: f64 = 5e-4;
/// How often a clash found before the first is followed.
const EARLIER: usize = 3;

/// Steps of the claim's formula one look may read, as many boxes of them as that is: some tenth of a second on one thread.
/// Where there is a clash one is found far sooner. Where there is none by a hair (a nut's thread on its screw's) a look may
/// take a thousand times as long, and tells no more of when they meet than that it was not shown.
const BRIEF: usize = 1 << 23;
/// How many times as much the look may read that is at the moment a clash was found.
const FOUND: usize = 16;
/// What a look that settles nothing counts for, against one that does: it reads all it may.
const OPEN_COUNTS: usize = 4;

/// What a look found at a moment.
#[derive(Clone, Debug)]
enum Seen {
    Met(Met),
    Clear,
    /// Neither, within what a look may read.
    Open,
}

/// `claim`, shown to fail at `seen`, over the view's motion: None where no moment can be read. `looks`: how many moments it
/// may look at, less those it did. They and what each reads are counted, not timed, so a busy machine answers as an idle one
/// does. Out of them, or `stopped`, it says what it has.
pub fn clash(v: &mut ModelView, claim: &Claim, seen: f64, opts: ClaimOptions, looks: &Cell<usize>, stopped: impl Fn() -> bool) -> Result<Option<Clash>, InkError> {
    let cut = Cell::new(false);
    let until = || {
        cut.set(cut.get() || looks.get() == 0 || stopped());
        cut.get()
    };
    let Some(span) = v.motion else { return Ok(None) };
    let steps = v.doc.g.reachable(&v.doc.claim_roots(claim)).len();
    let brief = (BRIEF / steps.max(1)).clamp(1 << 7, ink_kernel::query::BOXES / 16);
    let mut looked: Vec<(f64, Seen)> = Vec::new();
    let look = |v: &mut ModelView, looked: &mut Vec<(f64, Seen)>, t: f64, boxes: usize| -> Result<bool, InkError> {
        if let Some(x) = looked.iter().find(|x| x.0 == t) {
            return Ok(x.1.met().is_some());
        }
        let seen = match v.with_most_boxes(boxes, |v| at_one(v, claim, t, opts))? {
            None => Seen::Clear,
            Some(c) => Some(c).filter(|c| c.status == Status::Fails).and_then(|c| met(t, c)).map_or(Seen::Open, Seen::Met),
        };
        looks.set(looks.get().saturating_sub(if matches!(seen, Seen::Open) { OPEN_COUNTS } else { 1 }));
        let is = seen.met().is_some();
        looked.push((t, seen));
        looked.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(is)
    };
    // Longer: this one was found before. (Not as long as it takes: shown again to the last digit it may take minutes.)
    look(v, &mut looked, seen, (FOUND * brief).min(ink_kernel::query::BOXES))?;
    look(v, &mut looked, span.0, brief)?;
    // The end, the middle, and between them at no even step: a part that goes round a whole number of times stands the same
    // way at every one of those. Stopped early they are still spread over all of it.
    let spread = (1..=SPREAD).map(|k| (k as f64 * GOLDEN).fract());
    for share in [1.0, 0.5].into_iter().chain(spread) {
        if !until() {
            look(v, &mut looked, span.0 + share * (span.1 - span.0), brief)?;
        }
    }
    let tol = opts.accuracy.unwrap_or(0.0);
    let mut clear_to = None;
    for _ in 0..EARLIER {
        let Some(k) = looked.iter().position(|x| x.1.met().is_some()) else { return Ok(None) };
        if k == 0 {
            break;
        }
        let (mut lo, mut hi) = (looked[k - 1].0, looked[k].0);
        for _ in 0..HALVED {
            let m = 0.5 * (lo + hi);
            // One as shallow as this, a small step after a clear one, is where they meet: nearer to it, whether it is one
            // at all is as the search goes.
            let shallow = hi - lo < 5e-4 * (span.1 - span.0) && looked.iter().any(|x| x.0 == hi && x.1.met().is_some_and(|met| met.depth <= 2.0 * tol));
            if until() || shallow || !(lo < m && m < hi) {
                break;
            }
            if look(v, &mut looked, m, brief)? { hi = m } else { lo = m }
        }
        // Up to the last moment shown clear, with none before it that was not: past one left open there is no proof. And a
        // hair before they meet, which would take a proof many times as long.
        let shown = looked.iter().take_while(|x| x.0 <= lo && matches!(x.1, Seen::Clear)).last().map_or(span.0, |x| x.0);
        let clear = Some(shown.min(hi - HAIR * (span.1 - span.0))).filter(|&t| span.0 < t).unwrap_or(shown);
        if until() || !(span.0 < clear) {
            break;
        }
        // Clear at the moments looked at is not clear between them.
        v.motion = Some((span.0, clear));
        let before = v.with_most_boxes(brief, |v| claims::check(v, claim.clone(), None, opts));
        v.motion = Some(span);
        let before = before?;
        match before.status {
            Status::Holds => {
                clear_to = Some(clear);
                break;
            }
            Status::Fails if let Some(t) = before.motion.as_ref().and_then(|m| m.motion.t) => {
                if !look(v, &mut looked, t, brief)? {
                    break;
                }
            }
            _ => break,
        }
    }
    let depth = |x: &(f64, Seen)| x.1.met().map_or(f64::NEG_INFINITY, |m| m.depth);
    // The first clash where it is as deep as any to the accuracy: a part that turns about its own axis is as deep all along.
    let deepest = |looked: &[(f64, Seen)]| {
        let most = looked.iter().map(depth).fold(f64::NEG_INFINITY, f64::max);
        let first = looked.iter().position(|x| x.1.met().is_some()).expect("one is looked at");
        if depth(&looked[first]) >= most - tol { first } else { looked.iter().position(|x| depth(x) == most).expect("one is the most") }
    };
    // Between two moments it may be as deep as the fastest change of depth seen takes it there from both. Where that is no
    // deeper than the deepest known, as where the depth never changes, there is no more to look for.
    let into = |x: &(f64, Seen)| depth(x).max(0.0);
    for _ in 0..DEEPER {
        let (steps, most) = (looked.windows(2), depth(&looked[deepest(&looked)]));
        let fastest = steps.clone().map(|w| (into(&w[1]) - into(&w[0])).abs() / (w[1].0 - w[0].0)).fold(0.0, f64::max);
        let may = |w: &[(f64, Seen)]| 0.5 * (into(&w[0]) + into(&w[1]) + fastest * (w[1].0 - w[0].0));
        let Some(w) = steps.max_by(|a, b| may(a).total_cmp(&may(b))).filter(|w| may(w) > most + tol) else { break };
        let (from, to) = (w[0].0, w[1].0);
        let t = 0.5 * (from + to) + 0.5 * (into(&w[1]) - into(&w[0])) / fastest;
        // Where they change at that pace all the way it is one of the two.
        let t = if (t - from).min(to - t) < 0.05 * (to - from) { from + (1.0 - GOLDEN) * (to - from) } else { t };
        if until() || to - from < 1e-4 * (span.1 - span.0) {
            break;
        }
        look(v, &mut looked, t, brief)?;
    }
    for _ in 0..NARROWED {
        let k = deepest(&looked);
        // The wider side of the deepest so far.
        let side = |j: Option<usize>| j.and_then(|j| looked.get(j)).map(|x| (x.0, (x.0 - looked[k].0).abs()));
        let Some((t, wide)) = [side(k.checked_sub(1)), side(Some(k + 1))].into_iter().flatten().max_by(|a, b| a.1.total_cmp(&b.1)) else { break };
        let level = [k.checked_sub(1), Some(k + 1)].into_iter().flatten().filter_map(|j| looked.get(j)).all(|x| depth(x) >= depth(&looked[k]) - tol);
        if until() || level || wide < 1e-4 * (span.1 - span.0) {
            break;
        }
        // Where a parabola through it and both beside it is deepest, or where that is one of them, into the wider side.
        let peak = k.checked_sub(1).zip(looked.get(k + 1)).and_then(|(j, after)| {
            let (a, b, c) = ((looked[j].0, into(&looked[j])), (looked[k].0, into(&looked[k])), (after.0, into(after)));
            let (l, r) = ((b.0 - a.0) * (b.1 - c.1), (b.0 - c.0) * (b.1 - a.1));
            let at = b.0 - 0.5 * ((b.0 - a.0) * l - (b.0 - c.0) * r) / (l - r);
            let near = 0.02 * (c.0 - a.0);
            (at > a.0 + near && at < c.0 - near && (at - b.0).abs() > 1e-3 * (c.0 - a.0)).then_some(at)
        });
        let to = peak.unwrap_or(looked[k].0 + (1.0 - GOLDEN) * (t - looked[k].0));
        look(v, &mut looked, to, brief)?;
    }
    let deepest = looked[deepest(&looked)].1.met().cloned();
    let first = looked.iter().find_map(|x| x.1.met()).cloned();
    Ok(first.zip(deepest).map(|(first, deepest)| Clash { clear_to: clear_to.filter(|&t| t <= first.t), first, deepest, cut: cut.get() || stopped() }))
}

impl Seen {
    fn met(&self) -> Option<&Met> {
        match self {
            Seen::Met(met) => Some(met),
            Seen::Clear | Seen::Open => None,
        }
    }
}

fn met(t: f64, check: Check) -> Option<Met> {
    let Evidence::Empty(p) = &check.evidence else { return None };
    let ink_kernel::query::Verdict::Disproven { value, .. } = &p.verdict else { return None };
    Some(Met { t, depth: -p.deepest.map_or(*value, |d| d.1), check })
}
