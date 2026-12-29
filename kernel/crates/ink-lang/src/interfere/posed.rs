//! A moving pair proven clear in the frame of its first part, over cells of that part's space and of time.
//!
//! A cell reads each part's own formula, which has no t in it: the second part's at where the cell lies in its frame. How
//! that frame stands to the first is worked out once for each stretch of time: where it stands at the middle moment, and how
//! fast it moves over the whole. So a long formula of t is read once a stretch and not once a cell, and what the two
//! motions share cancels: at a pin's axis in its hole the two frames move alike, and nothing is swept but the turn.

use super::looks::Piece;
use ink_core::V3;
use ink_core::eval::{Ctx, Inputs, Series, TERMS, eval_interval, eval_interval_every, eval_interval_grad, eval_interval_scope_every, eval_series, span_mid};
use ink_core::interval::{I, add_o, add_up, hull, mag, mul_o, mul_up, norm, sub_o};
use ink_core::tape::{BOTH, Tape};
use ink_kernel::stop::reached;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Steps of their formulas one pair's cells may read at most, and before any pair is asked for longer: most need a thousandth
/// of it.
const STEPS: usize = 1 << 28;
/// All of its cells, over all the threads they are asked on.
const STEPS_ALL: usize = 1 << 32;
/// Cells it is divided into, asked beside each other.
const BESIDE: usize = 128;
const STEPS_BRIEF: usize = 1 << 24;
/// One that gets nowhere, two parts that touch, is given up long before: the share of all it is asked that it must have shown
/// each time it has read so many more steps, since the time before last.
const STRIDE: usize = 1 << 24;
const GAIN: f64 = 1.0 / 64.0;

/// What the cells show of a pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub(super) enum Clear {
    /// Nothing.
    No,
    /// Nothing yet: what it may read briefly is spent.
    Spent,
    /// No point both parts hold lies deeper than the accuracy in what they share.
    ToAccuracy,
    /// They share no point.
    Outright,
}

/// A rigid part as it is asked: its own field, the box all of it is in, and where the entries of its placement stand in
/// `Posed::places`.
#[derive(Clone)]
pub(super) struct Part {
    pub field: u32,
    pub shape: Arc<Tape>,
    pub own: (V3, V3),
    /// How far from a true turn's its points may stand, that as a share of their distance, and whether it is the same however turned about its z axis.
    pub off: f64,
    pub slack: f64,
    pub round: bool,
    /// Its field reads t, and is asked over all of it at once: where that touches says nothing of one moment.
    pub within: bool,
}

/// See [`Posed::rests`].
pub(super) struct Rest {
    pub r: [[f64; 3]; 3],
    pub t: V3,
    pub off: f64,
}

/// How far a pin may be seen to move in its hole and still rest, for the accuracy asked.
pub(super) const STILL: f64 = 0.1;

/// Two rigid parts, neither of which reads t of its own.
pub(super) struct Posed {
    pub parts: [Part; 2],
    /// The placements' entries, each part's turn by rows and then its move, and which instruction is each.
    pub places: Arc<Tape>,
    pub at: Vec<usize>,
}

/// The motion over the shortest stretch of it asked, and over the longest that is brief: most parts move microns in it.
const SHORTEST: f64 = (1 << 24) as f64;
const BRIEF: f64 = (1 << 16) as f64;
/// And over the shortest a pin is followed for in its hole.
const PINNED: f64 = (1 << 12) as f64;

type M = [[I; 3]; 3];

/// What a stretch of time says of a point x of the first part, seen from the second: d after the middle moment it is at the
/// sum of `(r x + t) d^k` over the terms, the last of them as it is at any moment of the stretch.
#[derive(Clone)]
struct Stand {
    terms: [(M, [I; 3]); TERMS + 1],
    /// Half the stretch.
    w: f64,
}

fn dot(a: [I; 3], b: [I; 3]) -> I {
    (0..3).fold(I::point(0.0), |s, k| add_o(s, mul_o(a[k], b[k])))
}

impl Stand {
    /// Where the second part's frame has a point at the middle moment, and what each power of the time from it adds.
    fn seen(&self, x: [I; 3], i: usize) -> [I; TERMS + 1] {
        self.terms.map(|(r, t)| add_o(dot(r[i], x), t[i]))
    }

    /// How far from there it is, and how fast it moves, at any moment of the stretch.
    fn moves(&self, p: &[I; TERMS + 1]) -> (I, I) {
        let d = I::new(-self.w, self.w);
        let powers: [I; TERMS + 1] = std::array::from_fn(|k| match k {
            0 => I::point(1.0),
            k => {
                let w = (1..k).fold(self.w, |p, _| mul_up(p, self.w));
                if k % 2 == 0 { I::new(0.0, w) } else { I::new(-w, w) }
            }
        });
        let by = (1..=TERMS).fold(I::point(0.0), |s, k| add_o(s, mul_o(p[k], powers[k])));
        let rate = (2..=TERMS).fold(p[1], |s, k| add_o(s, mul_o(mul_o(I::point(k as f64), p[k]), if k == 2 { d } else { powers[k - 1] })));
        (by, rate)
    }
}

/// A stretch of time, how the parts stand over it, and its halves, once it is halved.
#[derive(Clone)]
struct Stretch {
    s: (f64, f64),
    stand: Option<Stand>,
    halves: Option<[usize; 2]>,
}

/// A piece of the first part's space over a stretch, and what of each part's formula is read there.
struct Cell {
    s: usize,
    b: [I; 3],
    of: [Arc<Tape>; 2],
    /// Its share of all that is asked.
    part: f64,
}

/// How far cells are gone through: briefly, or till they are shown or nobody waits for them any more.
#[derive(Clone, Copy)]
pub(super) struct Until<'a> {
    pub brief: bool,
    pub settled: &'a (dyn Fn() -> bool + Sync),
}

impl Until<'_> {
    pub(super) const SHOWN: Until<'static> = Until { brief: false, settled: &|| false };

    pub(super) fn reached(&self) -> bool {
        reached() || (self.settled)()
    }
}

struct Ask<'a> {
    until: Until<'a>,
    ctx: &'a Ctx,
    still: Ctx,
    within: bool,
    tol: f64,
    all: f64,
    read: AtomicUsize,
}

impl Posed {
    /// Steps of its formulas a cell reads at most.
    pub(super) fn steps(&self) -> usize {
        self.parts.iter().map(|p| p.shape.len()).sum::<usize>() + self.places.len()
    }

    /// How near true turns the two placements are, as a share of a point's distance.
    fn slack(&self) -> f64 {
        self.parts.iter().map(|p| p.slack).fold(0.0, add_up)
    }

    /// None where the placements jump over `s`, or may as far as such a stretch shows.
    fn stand(&self, ctx: &Ctx, s: (f64, f64), brief: bool) -> Option<Stand> {
        let m = span_mid(s);
        let w = add_up(s.1, -m).max(add_up(m, -s.0));
        self.by_terms(ctx, m, w).or_else(|| self.by_rates(ctx, s, m, w, brief))
    }

    /// How the second part stands in the first's frame, the entries of its turn undone and then of the move between them, and
    /// where the first's frame has its origin, the sign changed.
    fn followed(&self, ctx: &Ctx, m: f64, w: f64) -> Option<([Series; 12], [Series; 3])> {
        let e = eval_series(&self.places, ctx, (m, w), &self.at)?;
        let (of, at) = (|p: usize, i: usize, j: usize| &e[12 * p + 3 * i + j], |p: usize, i: usize| &e[12 * p + 9 + i]);
        let sum = |s: [Option<Series>; 3]| s[0]?.plus(&s[1]?, w)?.plus(&s[2]?, w);
        let gap: [Series; 3] = [at(0, 0).less(at(1, 0), w)?, at(0, 1).less(at(1, 1), w)?, at(0, 2).less(at(1, 2), w)?];
        // The second part's turn undone, of the first's turn and of the move between them.
        let mut entries = [Series::constant(I::point(0.0)); 12];
        for i in 0..3 {
            for k in 0..3 {
                entries[3 * i + k] = sum(std::array::from_fn(|j| of(1, j, i).by(of(0, j, k), w)))?;
            }
            entries[9 + i] = sum(std::array::from_fn(|j| of(1, j, i).by(&gap[j], w)))?;
        }
        let origin = |i: usize| sum(std::array::from_fn(|j| of(0, j, i).by(&gap[j], w)));
        Some((entries, [origin(0)?, origin(1)?, origin(2)?]))
    }

    fn by_terms(&self, ctx: &Ctx, m: f64, w: f64) -> Option<Stand> {
        let (entries, origin) = self.followed(ctx, m, w)?;
        if self.parts[1].round
            && let Some(s) = self.by_axis(&entries, &origin, w)
        {
            return Some(s);
        }
        let term = |k: usize| {
            let e = |n: usize| if k < TERMS { entries[n].at[k] } else { entries[n].over[k] };
            (std::array::from_fn(|i| std::array::from_fn(|j| e(3 * i + j))), std::array::from_fn(|i| e(9 + i)))
        };
        Some(Stand { terms: std::array::from_fn(term), w })
    }

    /// A round second part stands as its axis does, however it is turned about it: at the turn it has at the middle moment,
    /// moved as its origin moves in the first part's frame (`-origin`). None where the axis turns too.
    fn by_axis(&self, entries: &[Series; 12], origin: &[Series; 3], w: f64) -> Option<Stand> {
        let turns = norm(std::array::from_fn(|k| mag(sub_o(entries[6 + k].over[0], entries[6 + k].at[0]))));
        let own = &self.parts[0].own;
        let far = add_up(norm(std::array::from_fn(|k| own.0[k].abs().max(own.1[k].abs()))), norm(std::array::from_fn(|k| mag(origin[k].over[0]))));
        // The turn that takes the axis from where it is to where it was moves a point by no more than the axis moves for its
        // distance.
        let off = mul_up(add_up(turns, mul_up(4.0, self.slack())), far);
        if !(off < 1e-9) {
            return None;
        }
        let r: M = std::array::from_fn(|i| std::array::from_fn(|k| entries[3 * i + k].at[0]));
        let term = |k: usize| {
            let o: [I; 3] = std::array::from_fn(|i| if k < TERMS { origin[i].at[k] } else { origin[i].over[k] });
            let t: [I; 3] = std::array::from_fn(|i| dot(r[i], o));
            if k == 0 { (r, t.map(|t| add_o(t, I::new(-off, off)))) } else { ([[I::point(0.0); 3]; 3], t) }
        };
        Some(Stand { terms: std::array::from_fn(term), w })
    }

    /// A round second part whose axis stays where it is in the first, a pin in its hole, over all of `run`: one stand for the
    /// whole of it. None as soon as it is seen to move by more than `still`.
    fn pinned(&self, ctx: &Ctx, run: (f64, f64), still: f64) -> Option<Stand> {
        if !self.parts[1].round {
            return None;
        }
        let shortest = (run.1 - run.0) / PINNED;
        let mut todo = vec![run];
        let mut found: Option<(M, [I; 3])> = None;
        let mut turns: V3 = [0.0; 3];
        while let Some(s) = todo.pop() {
            let m = span_mid(s);
            let w = add_up(s.1, -m).max(add_up(m, -s.0));
            let near = self.followed(ctx, m, w).map(|(e, o)| (e, o.map(|o| o.reach(w)))).filter(|(_, o)| o.iter().all(|o| o.hi - o.lo <= still));
            let Some((entries, at)) = near else {
                if s.1 - s.0 <= shortest || !(s.0 < m && m < s.1) {
                    return None;
                }
                todo.extend([(m, s.1), (s.0, m)]);
                continue;
            };
            let (r, all) = found.get_or_insert_with(|| (std::array::from_fn(|i| std::array::from_fn(|k| entries[3 * i + k].at[0])), at));
            *all = std::array::from_fn(|k| hull(all[k], at[k]));
            for k in 0..3 {
                turns[k] = turns[k].max(mag(sub_o(entries[6 + k].over[0], r[2][k])));
            }
            if all.iter().any(|x| x.hi - x.lo > 2.0 * still) || norm(turns) > 1e-9 {
                return None;
            }
        }
        let (r, o) = found?;
        let own = &self.parts[0].own;
        let far = add_up(norm(std::array::from_fn(|k| own.0[k].abs().max(own.1[k].abs()))), norm(o.map(mag)));
        let off = mul_up(add_up(norm(turns), mul_up(4.0, self.slack())), far);
        let t: [I; 3] = std::array::from_fn(|i| add_o(dot(r[i], o), I::new(-off, off)));
        let none = ([[I::point(0.0); 3]; 3], [I::point(0.0); 3]);
        Some(Stand { terms: std::array::from_fn(|k| if k == 0 { (r, t) } else { none }), w: 0.5 * (run.1 - run.0) })
    }

    /// Where a placement turns a corner, as a link does that comes off a wheel, one term: how fast it moves on either side.
    /// Where its formula jumps and it may not, as a loop's begins again where it ends, all it is over a brief stretch.
    fn by_rates(&self, ctx: &Ctx, s: (f64, f64), m: f64, w: f64, brief: bool) -> Option<Stand> {
        let o = [I::point(0.0); 3];
        let mid = eval_interval_every(&self.places, &Ctx { t: m, t_span: None, ..ctx.clone() }, o);
        let over = eval_interval_scope_every(&self.places, &Ctx { t: m, t_span: Some(s), ..ctx.clone() }, &Inputs { t: true, params: Vec::new() }, o, true);
        // The second part's turn undone, of what `turn` and `gap` say of the first's turn and of the move between them.
        type Of<'a> = &'a dyn Fn(usize) -> I;
        let relative = |back: Of, turn: Of, gap: Of| -> (M, [I; 3]) {
            let row = |i: usize| -> [I; 3] { std::array::from_fn(|j| back(12 + 3 * j + i)) };
            (
                std::array::from_fn(|i| std::array::from_fn(|k| dot(row(i), std::array::from_fn(|j| turn(3 * j + k))))),
                std::array::from_fn(|i| dot(row(i), std::array::from_fn(|j| sub_o(gap(9 + j), gap(21 + j))))),
            )
        };
        let (at, all, rate) = (|k: usize| mid[self.at[k]], |k: usize| over.v[self.at[k]], |k: usize| over.rate(self.at[k], 1, 0));
        let still = relative(&at, &at, &at);
        let ((ra, ta), (rb, tb)) = (relative(&rate, &all, &all), relative(&all, &rate, &rate));
        let moved = (std::array::from_fn(|i| std::array::from_fn(|k| add_o(ra[i][k], rb[i][k]))), std::array::from_fn(|i| add_o(ta[i], tb[i])));
        let none = ([[I::point(0.0); 3]; 3], [I::point(0.0); 3]);
        let finite = |(r, t): &(M, [I; 3])| r.iter().flatten().chain(t).all(|x| x.is_finite());
        if finite(&still) && finite(&moved) {
            return Some(Stand { terms: std::array::from_fn(|k| [still, moved, none][k.min(2)]), w });
        }
        let whole = relative(&all, &all, &all);
        (brief && finite(&whole)).then(|| Stand { terms: std::array::from_fn(|k| [whole, none][k.min(1)]), w })
    }

    /// The same two parts, cells to be of the other's space: one that is a hair deep in the other all along its way is so in
    /// one place of its own.
    pub(super) fn swapped(&self) -> Posed {
        let ([a, b], n) = (&self.parts, self.at.len() / 2);
        let at = self.at[n..].iter().chain(&self.at[..n]).copied().collect();
        Posed { parts: [b.clone(), a.clone()], places: self.places.clone(), at }
    }

    /// All an answer of [`Posed::clear`] rests on, as one number.
    pub(super) fn key(&self, ctx: &Ctx, met: &[Piece], tol: f64, motion: (f64, f64)) -> Option<u128> {
        let [a, b] = &self.parts;
        let asked = crate::cache::region_key(crate::code(), "posed", &[&a.shape, &b.shape, &self.places], ctx, a.own, |fp| {
            self.at.iter().for_each(|&k| _ = fp.word(k as u64));
            for p in &self.parts {
                p.own.0.iter().chain(&p.own.1).chain([&p.off, &p.slack]).for_each(|x| _ = fp.f64(*x));
                fp.word(p.round as u64 + 2 * p.within as u64);
            }
            super::looks::stretches(fp, met);
            fp.f64(tol);
            if self.parts.iter().any(|p| p.within) {
                fp.f64(motion.0).f64(motion.1);
            }
        });
        asked.0
    }

    /// Where the second part stays in the first, a round pin in its hole: its frame has a point x of the first's at `r x + t`,
    /// to `off`, at every moment.
    pub(super) fn rests(&self, ctx: &Ctx, met: &[Piece], tol: f64) -> Option<Rest> {
        let s = self.pinned(ctx, (met.first()?.0.0, met.last()?.0.1), STILL * tol)?;
        let (r, t) = &s.terms[0];
        let half = |x: &I| 0.5 * (x.hi - x.lo).next_up();
        let own = &self.parts[0].own;
        let far = norm(std::array::from_fn(|k| own.0[k].abs().max(own.1[k].abs())));
        let turned = r.iter().flatten().map(half).fold(0.0, add_up);
        let moved = t.iter().map(half).fold(0.0, add_up);
        let off = add_up(add_up(mul_up(turned, far), moved), 2.0 * (self.parts[0].off + self.parts[1].off));
        Some(Rest { r: r.map(|row| row.map(|x| x.mid())), t: t.map(|x| x.mid()), off })
    }

    /// Whether no moment of `met` has a point both parts hold, shown over cells of space and time, and, told `brief`ly, what
    /// share of those were.
    pub(super) fn clear(&self, ctx: &Ctx, met: &[Piece], tol: f64, until: Until, motion: (f64, f64)) -> (Clear, f64) {
        use rayon::prelude::*;
        let [a, b] = &self.parts;
        // Each run of stretches that touch is one to begin with.
        let mut runs: Vec<(f64, f64)> = Vec::new();
        for &(s, _) in met {
            match runs.last_mut() {
                Some(l) if s.0 <= l.1 => l.1 = l.1.max(s.1),
                _ => runs.push(s),
            }
        }
        let within = a.within || b.within;
        let ask = Ask {
            until,
            ctx,
            // (What the places are read over may be a drive in the place of t: a shape that reads it is asked over all the motion.)
            still: Ctx { t: span_mid(motion), t_span: within.then_some(motion), ..ctx.clone() },
            within,
            tol,
            all: runs.last().map_or(0.0, |l| l.1 - runs[0].0),
            read: AtomicUsize::new(0),
        };
        let rest = if let [run] = runs[..] { self.pinned(ctx, run, STILL * tol) } else { None };
        let times: Vec<Stretch> = match rest {
            Some(stand) => vec![Stretch { s: runs[0], stand: Some(stand), halves: None }],
            None => runs.into_iter().map(|s| self.stretch(&ask, s)).collect(),
        };
        let start: [I; 3] = std::array::from_fn(|k| I::new(a.own.0[k], a.own.1[k]));
        let todo: VecDeque<Cell> = (0..times.len()).map(|s| Cell { s, b: start, of: [a.shape.clone(), b.shape.clone()], part: 1.0 }).collect();
        if until.brief {
            let all = todo.len() as f64;
            let (clear, _, left) = self.over(&ask, times, todo, STEPS_BRIEF, 1);
            return (clear, 1.0 - left.iter().map(|c| c.part).sum::<f64>() / all.max(1.0));
        }
        // The largest first until they are many, and then those beside each other, each as if it were all that is asked.
        let (shown, times, todo) = self.over(&ask, times, todo, STEPS, BESIDE);
        if todo.is_empty() || shown == Clear::No {
            return (shown, 1.0);
        }
        let mut shares: Vec<VecDeque<Cell>> = (0..BESIDE).map(|_| VecDeque::new()).collect();
        todo.into_iter().enumerate().for_each(|(n, c)| shares[n % BESIDE].push_back(c));
        let shown = shares
            .into_par_iter()
            .map(|mut todo| {
                // The stretches its own cells lie over, and no others.
                let mut own: Vec<usize> = todo.iter().map(|c| c.s).collect();
                own.sort_unstable();
                own.dedup();
                todo.iter_mut().for_each(|c| c.s = own.partition_point(|&s| s < c.s));
                let times = own.into_iter().map(|s| Stretch { halves: None, ..times[s].clone() }).collect();
                self.over(&ask, times, todo, STEPS, 1).0
            })
            .try_fold(|| shown, |a, b| (b != Clear::No).then(|| a.min(b)))
            .try_reduce(|| shown, |a, b| Some(a.min(b)))
            .unwrap_or(Clear::No);
        (shown, 1.0)
    }

    fn stretch(&self, ask: &Ask, s: (f64, f64)) -> Stretch {
        Stretch { s, stand: self.stand(ask.ctx, s, s.1 - s.0 <= ask.all / BRIEF), halves: None }
    }

    /// What the cells `todo` show. With `spread` over 1 they are taken as they come, and what is left of them given back once
    /// they are so many.
    fn over(&self, ask: &Ask, mut times: Vec<Stretch>, mut todo: VecDeque<Cell>, most: usize, spread: usize) -> (Clear, Vec<Stretch>, VecDeque<Cell>) {
        let &Ask { ref still, within, tol, until, .. } = ask;
        let [a, b] = &self.parts;
        let whole: f64 = todo.iter().map(|c| c.part).sum();
        // How much was shown at each stride.
        let mut strides: Vec<f64> = Vec::new();
        let shortest = ask.all / SHORTEST;
        let off = 2.0 * (a.off + b.off);
        let off = I::new(-off, off);
        let (mut steps, mut live) = (0, Vec::new());
        let mut shown = Clear::Outright;
        let none = |v: I| v.none_inside();
        while todo.len() < spread || spread == 1 {
            let Some(Cell { s, b: x, of: [ta, tb], part }) = (if spread == 1 { todo.pop_back() } else { todo.pop_front() }) else { break };
            if steps / STRIDE > strides.len() {
                let shown = 1.0 - (part + todo.iter().map(|c| c.part).sum::<f64>()) / whole;
                let before = strides.len().checked_sub(2).map_or(0.0, |k| strides[k]);
                strides.push(shown);
                if ask.read.fetch_add(STRIDE, Relaxed) > STEPS_ALL || strides.len() > 1 && shown - before < GAIN {
                    return (Clear::No, times, todo);
                }
            }
            steps += ta.len() + tb.len() + 64;
            if steps > most || until.reached() {
                return (if most == STEPS_BRIEF && !until.reached() { Clear::Spent } else { Clear::No }, times, todo);
            }
            let mut split: Option<(f64, usize)> = None;
            let mut kept = [ta.clone(), tb.clone()];
            if let Some(st) = &times[s].stand {
                let (c, h): ([I; 3], [I; 3]) = (x.map(|x| I::point(x.mid())), x.map(|x| sub_o(x, I::point(x.mid()))));
                let r = &st.terms[0].0;
                let mid: [I; 3] = std::array::from_fn(|i| add_o(add_o(dot(r[i], c), st.terms[0].1[i]), off));
                let moves: [(I, I); 3] = std::array::from_fn(|i| st.moves(&st.seen(x, i)));
                let rate = moves.map(|m| m.1);
                let q: [I; 3] = std::array::from_fn(|i| add_o(add_o(mid[i], dot(r[i], h)), moves[i].0));
                if (0..3).any(|k| q[k].hi < b.own.0[k] || q[k].lo > b.own.1[k]) {
                    continue;
                }
                let mut read = [I::ENTIRE; 2];
                let mut held = false;
                for (n, (t, at)) in [(&ta, x), (&tb, q)].into_iter().enumerate() {
                    let mut ch = vec![BOTH; t.len()];
                    read[n] = eval_interval(t, still, at, Some(&mut ch));
                    if none(read[n]) {
                        held = true;
                        break;
                    }
                    // (Cutting a formula down costs several readings of it: one that would keep most of itself is read as it is.)
                    kept[n] = t.narrowed_if_shrunk(&mut ch, &mut live, |kept| 4 * kept <= 3 * t.len()).0;
                }
                if held {
                    continue;
                }
                // Each part at the cell's middle, at the middle moment, and how far from that it is over the cell by each
                // side of it and by time: one that stays above 0 lets the cell go. Else the one the middle is farthest
                // out of says what blurs it most.
                let half: [f64; 3] = std::array::from_fn(|k| mag(h[k]));
                let mut best = f64::NEG_INFINITY;
                let (mut inside, mut beside) = (true, [None, None]);
                let blurred = |n: usize, g: &[I; 3]| -> ([f64; 4], f64) {
                    let by: [f64; 4] = match n {
                        0 => std::array::from_fn(|k| if k < 3 { mul_up(mag(g[k]), half[k]) } else { 0.0 }),
                        _ => std::array::from_fn(|k| match k {
                            3 => mul_up(mag(dot(*g, rate)), st.w),
                            k => mul_up(mag(dot(*g, [r[0][k], r[1][k], r[2][k]])), half[k]),
                        }),
                    };
                    (by, by.iter().fold(0.0, |s, &x| add_up(s, x)))
                };
                for (n, at, middle) in [(0, x, c), (1, q, mid)] {
                    let v = eval_interval(&kept[n], still, middle, None);
                    inside &= v.hi < -tol;
                    let g = eval_interval_grad(&kept[n], still, at).d;
                    let (by, all) = blurred(n, &g);
                    if v.lo >= all {
                        held = true;
                        break;
                    }
                    beside[n] = (!within && all < 4.0 * tol && v.mid().abs() < tol).then_some((at, middle, all));
                    if v.mid() > best {
                        best = v.mid();
                        split = (0..4).map(|k| (by[k], k)).filter(|b| b.0 > 0.0 && b.0.is_finite()).max_by(|p, q| p.0.total_cmp(&q.0)).filter(|_| all.is_finite());
                    }
                }
                if held {
                    continue;
                }
                // Or every point of it has one beside it, no farther than the accuracy, that a part does not hold: the way
                // out of that part is the same for them all.
                let away = |(n, (at, middle, all)): (usize, ([I; 3], [I; 3], f64))| -> bool {
                    // The way at its middle, where two faces meet the cell. A sliver a hair thick between two has its own: a small
                    // cell is moved along each axis too.
                    let up: V3 = eval_interval_grad(&kept[n], still, middle).d.map(|g| g.mid());
                    let along = (0..if all < 0.25 * tol { 6 } else { 0 }).map(|k| std::array::from_fn(|i| if i == k / 2 { 1.0 - 2.0 * (k % 2) as f64 } else { 0.0 }));
                    std::iter::once(up).chain(along).any(|way: V3| {
                        let far = norm(way);
                        if !(far > 0.0 && far.is_finite()) {
                            return false;
                        }
                        let by = way.map(|u| I::point(0.999 * tol * (u / far)));
                        let moved = |x: [I; 3]| -> [I; 3] { std::array::from_fn(|k| add_o(x[k], by[k])) };
                        let (t, at, middle) = (&self.parts[n].shape, moved(at), moved(middle));
                        steps += 3 * t.len();
                        let g = eval_interval_grad(t, still, at).d;
                        eval_interval(t, still, at, None).none_inside() || eval_interval(t, still, middle, None).lo >= blurred(n, &g).1
                    })
                };
                if beside.into_iter().enumerate().filter_map(|(n, b)| Some((n, b?))).any(away) {
                    shown = Clear::ToAccuracy;
                    continue;
                }
                if inside {
                    return (Clear::No, times, todo);
                }
                split = split.or_else(|| {
                    let moved = mul_up(st.w, rate.iter().fold(0.0, |m: f64, &r| m.max(mag(r))));
                    (0..4).map(|k| (if k < 3 { half[k] } else { moved }, k)).max_by(|p, q| p.0.total_cmp(&q.0))
                });
            }
            // Space where it is that, else time: a stretch with no bounds, or none of what blurs it known.
            let k = split.map_or(3, |s| s.1);
            if k < 3 {
                let m = x[k].mid();
                if !(x[k].lo < m && m < x[k].hi) {
                    return (Clear::No, times, todo);
                }
                let (mut p, mut q) = (x, x);
                (p[k].hi, q[k].lo) = (m, m);
                todo.extend([p, q].map(|b| Cell { s, b, of: kept.clone(), part: 0.5 * part }));
                continue;
            }
            let halves = match times[s].halves {
                Some(h) => h,
                None => {
                    let (from, to) = times[s].s;
                    let m = span_mid((from, to));
                    if !(from < m && m < to && to - from > shortest) {
                        return (Clear::No, times, todo);
                    }
                    times.extend([self.stretch(ask, (from, m)), self.stretch(ask, (m, to))]);
                    steps += 8 * self.places.len();
                    let h = [times.len() - 2, times.len() - 1];
                    times[s].halves = Some(h);
                    h
                }
            };
            todo.extend(halves.map(|s| Cell { s, b: x, of: kept.clone(), part: 0.5 * part }));
        }
        (shown, times, todo)
    }
}
