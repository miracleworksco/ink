use crate::query::{self, Verdict};
use crate::scope::{self, At};
use crate::search;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_interval_cases, eval_interval_scope, eval_point, span_mid};
use ink_core::graph::Fingerprint;
use ink_core::interval::I;
use ink_core::tape::Tape;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProofOptions {
    pub res: Option<f64>,
    pub finest: f64,
    pub depth: u32,
    pub tol: f64,
    pub boxes: usize,
}

impl ProofOptions {
    pub fn fingerprint(&self, fp: &mut Fingerprint) {
        let ProofOptions { res, finest, depth, tol, boxes } = *self;
        fp.f64(res.unwrap_or(-1.0)).word(res.is_some() as u64).f64(finest).word(depth as u64).f64(tol).word(boxes as u64);
    }

    pub fn floor(&self) -> f64 {
        if self.tol > 0.0 { (0.5 * self.tol).max(self.finest) } else { self.finest }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Status {
    Proven,
    Disproven,
    Unknown,
}

pub use crate::query::Proof;

impl Proof {
    pub fn status(&self) -> Status {
        match self.verdict {
            Verdict::Proven => Status::Proven,
            Verdict::Disproven { .. } => Status::Disproven,
            Verdict::Unknown { .. } => Status::Unknown,
        }
    }

    pub fn stopped(&self) -> bool {
        matches!(self.verdict, Verdict::Unknown { ended: query::Ended::Stopped, .. })
    }

    pub fn disproven(&self) -> bool {
        matches!(self.verdict, Verdict::Disproven { .. })
    }

    pub fn exact(&self) -> bool {
        matches!(self.verdict, Verdict::Proven) && self.exact
    }
}

pub fn prove(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, opts: &ProofOptions) -> Proof {
    prove_except(tape, None, ctx, lo, hi, opts)
}

pub fn prove_except(tape: &Arc<Tape>, except: Option<&query::Except>, ctx: &Ctx, lo: V3, hi: V3, opts: &ProofOptions) -> Proof {
    let tapes = asked(tape, except);
    let (key, projected) = crate::cache::ask_region(crate::code(), "prove", &tapes, ctx, (lo, hi), |fp| opts.fingerprint(fp));
    let search = || match over_stretches(tape, except, ctx, (lo, hi), false, opts) {
        Swept::Clear(p) => p,
        _ => prove_now(tape, except, &projected, lo, hi, opts, None).expect("a search with no probe answers"),
    };
    let p = crate::cache::answer_if(key, search, |p| !p.stopped());
    Proof { verdict: query::at_moment(p.verdict, ctx, &[tape]), ..p }
}

/// The answer `prove` gives (with `opts.boxes`), when a search of at most `probe` boxes reaches it: `None` where
/// the probe's budget, not the search's own course, would end it. A budget only ever ends a search sooner, so a
/// probe that ends on its own has run the rounds `opts.boxes` runs, to the same answer. That answer is read from
/// and kept in `prove`'s own cache (a kept `Proof` reads back as `Some`); that there is none is kept by the probe.
pub fn prove_unlimited_within(tape: &Arc<Tape>, except: Option<&query::Except>, ctx: &Ctx, lo: V3, hi: V3, opts: &ProofOptions, probe: usize) -> Option<Proof> {
    let (none, _) = crate::cache::ask_region(crate::code(), "prove unlimited within", &asked(tape, except), ctx, (lo, hi), |fp| {
        opts.fingerprint(fp);
        fp.word(probe as u64);
    });
    let (key, projected) = crate::cache::ask_region(crate::code(), "prove", &asked(tape, except), ctx, (lo, hi), |fp| opts.fingerprint(fp));
    let p = crate::cache::answer_if(
        key,
        || {
            if crate::cache::stored_answer::<()>(none).is_some() {
                return None;
            }
            let p = prove_now(tape, except, &projected, lo, hi, opts, Some(probe));
            if p.is_none() && !crate::stop::reached() {
                crate::cache::answer(none, || ());
            }
            p
        },
        |p: &Option<Proof>| p.as_ref().is_some_and(|p| !p.stopped()),
    );
    p.map(|p| Proof { verdict: query::at_moment(p.verdict, ctx, &[tape]), ..p })
}

fn asked<'a>(tape: &'a Tape, except: Option<&'a query::Except>) -> Vec<&'a Tape> {
    std::iter::once(tape).chain(except.into_iter().flat_map(|e| [&*e.a, &*e.b])).collect()
}

/// What stretches of its motion say of a shape long in time (`prove_by_stretches`).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Swept {
    Clear(Proof),
    /// It may be deeper than the accuracy inside at this moment, by the drive's own value. That is where to ask, and no answer:
    /// it is of the shape as it was given here, which may be another's in a frame of its own.
    Meets(f64),
    Open,
}

/// Whether a shape long in time is shown to be nowhere inside over `window` and the motion. `beyond`: over all of space,
/// `window` being where to look first, for one whose box is not known, and takes longer to find than this to ask. Where
/// something is left out of it (`except`), 0 is inside it too, as it is on that one's face.
pub fn over_stretches(tape: &Arc<Tape>, except: Option<&query::Except>, ctx: &Ctx, window: (V3, V3), beyond: bool, opts: &ProofOptions) -> Swept {
    let (strict, Some(of)) = (except.is_some(), sliced(tape, except, ctx)) else { return Swept::Open };
    let (key, projected) = crate::cache::ask_region(crate::code(), "over stretches", &[tape], ctx, window, |fp| {
        opts.fingerprint(fp);
        fp.word(strict as u64 + 2 * beyond as u64);
    });
    // (Of an earlier call's search the time limit may be lifted again before this is read: it was cut short all the same.)
    let limit = crate::stop::Limit::current();
    crate::cache::answer_if(key, || prove_by_stretches(tape, strict, of, &projected, window, beyond, opts), |p| matches!(p, Swept::Clear(_)) || !limit.reached())
}

pub fn prove_key(tape: &Tape, except: Option<&query::Except>, ctx: &Ctx, lo: V3, hi: V3, opts: &ProofOptions) -> Option<u128> {
    crate::cache::ask_region(crate::code(), "prove", &asked(tape, except), ctx, (lo, hi), |fp| opts.fingerprint(fp)).0
}

/// None where a `probe` is given and is spent first.
fn prove_now(tape: &Arc<Tape>, except: Option<&query::Except>, ctx: &Ctx, lo: V3, hi: V3, opts: &ProofOptions, probe: Option<usize>) -> Option<Proof> {
    let tape = &query::focus(tape, ctx, lo, hi);
    let e = except.map(|e| query::Except { a: query::focus(&e.a, ctx, lo, hi), b: query::focus(&e.b, ctx, lo, hi) });
    // Slices take as long as they take: a probe leaves what is asked in them to the whole search.
    if let Some(of) = sliced(tape, e.as_ref(), ctx) {
        if probe.is_some() {
            return None;
        }
        if let Some(p) = prove_by_slices(tape, e.as_ref(), of, ctx, lo, hi, opts) {
            return Some(p);
        }
    }
    query::prove_budgeted(tape, e.as_ref(), ctx, lo, hi, opts, probe)
}

/// Steps in t past which a shape is mostly its own motion: a routed cable that follows a part is ten thousand.
const LONG_IN_TIME: usize = 2000;

/// What a shape asked in slices (`prove_by_slices`) is sliced along: the one param ranged, or t (None). `None` where it is
/// asked whole.
fn sliced(tape: &Tape, except: Option<&query::Except>, ctx: &Ctx) -> Option<Option<(u32, (f64, f64))>> {
    use ink_core::tape::Op;
    // (An allowance ranged beside it is held in every slice over all its band.)
    let param = match ctx.p_spans.iter().filter(|p| !p.derived).collect::<Vec<_>>()[..] {
        [] => None,
        [p] if ctx.t_span.is_none() => Some((p.k, p.span)),
        _ => return None,
    };
    let steps = |t: &Tape| (0..t.ssa.len()).filter(|&i| t.axes_read(i) == 0 && !matches!(t.ssa[i].op, Op::Const(_) | Op::Frame)).count();
    (asked(tape, except).iter().map(|t| steps(t)).max()? > LONG_IN_TIME).then_some(param)
}

/// Slices of a motion asked beside each other at most.
const SLICES: usize = 256;

/// Proof over a motion a slice of it at a time, for a shape whose formulas of t are long: each slice works them out
/// once (`Tape::held_in`, all they take over it), and is then a search of space alone, where the search of space and
/// time together asks them all again in every box. The motion is t, or the one param ranged. `None` where that proves nothing:
/// only a proof is taken from it, as what a slice holds is more than the shape at any moment.
///
/// A slice left open is asked again at its middle moment. Shown there, time alone blurs it, and it is halved, as is one over
/// which a formula has no bounds yet. Not shown there, no shorter one will be. Two parts that sit flush where a contact ends
/// share points at 0 all along, and are clear there to the accuracy and no better, over the shortest slice as over the
/// longest: a slice clear to the accuracy is taken as that, but halved too where its middle is clear outright.
fn prove_by_slices(tape: &Arc<Tape>, except: Option<&query::Except>, param: Option<(u32, (f64, f64))>, ctx: &Ctx, lo: V3, hi: V3, opts: &ProofOptions) -> Option<Proof> {
    use rayon::prelude::*;
    let (a, b) = param.map(|p| p.1).or(ctx.t_span).unwrap_or((ctx.t, ctx.t));
    let limit = crate::stop::Limit::current();
    let boxes = opts.boxes.min(1 << 14);
    let over = |(a, b): (f64, f64)| match param {
        Some((k, _)) => ctx.with_param(k, (a, b)),
        None if a < b => Ctx { t: span_mid((a, b)), t_span: Some((a, b)), ..ctx.clone() },
        None => Ctx { t: a, t_span: None, ..ctx.clone() },
    };
    // None where a formula it reads has no bounds over so long a slice.
    let ask = |s: (f64, f64)| -> Option<Proof> {
        let over = over(s);
        let held = |t: &Tape| {
            let h = Arc::new(t.held_in(&over));
            h.stands(&over).then_some(h)
        };
        let e = match except {
            Some(e) => Some(query::Except { a: held(&e.a)?, b: held(&e.b)? }),
            None => None,
        };
        let still = Ctx::new(over.t, over.params.clone());
        let mut p = query::prove_budgeted(&held(tape)?, e.as_ref(), &still, lo, hi, &ProofOptions { boxes, ..*opts }, None)?;
        // (What is clear to the accuracy alone is so over this slice, and is looked at there.)
        p.loose.iter_mut().for_each(|l| *l = query::Loose { cell: l.cell, ..query::Loose::over(&over) });
        Some(p)
    };
    // A flush contact can fill the list in the first slice. Rank the leftover cells across all
    // slices by sampled depth at their middle. This only decides what to show after a proof.
    let seen = |l: &query::Loose| {
        let points = query::box_samples(std::array::from_fn(|k| I::new(l.cell[0][k], l.cell[1][k])), 4);
        let mut v = Vec::new();
        ink_core::eval::eval_points(tape, &crate::scope::middle(&l.scope(ctx), l.t.is_some()), &points, &mut v);
        v.into_iter().fold(f64::INFINITY, f64::min)
    };
    let proven = |p: &Proof| matches!(p.verdict, Verdict::Proven);
    struct Slice {
        s: (f64, f64),
        /// The one it is half of was asked and left open.
        open: bool,
    }
    enum Told {
        Shown(Proof),
        /// Nothing over so long a slice, `asked` where it had bounds to ask by.
        Halve {
            asked: bool,
        },
        Lost,
    }
    let lost = std::sync::atomic::AtomicBool::new(false);
    let slice = |x: &Slice| {
        use std::sync::atomic::Ordering::Relaxed;
        if lost.load(Relaxed) {
            return Told::Lost;
        }
        let Some(p) = ask(x.s) else { return Told::Halve { asked: false } };
        if p.exact() || x.s.0 == x.s.1 && proven(&p) {
            return Told::Shown(p);
        }
        let m = span_mid(x.s);
        match ask((m, m)).filter(proven) {
            None => {
                lost.store(true, Relaxed);
                Told::Lost
            }
            Some(middle) if proven(&p) && !middle.exact => Told::Shown(p),
            Some(_) => Told::Halve { asked: true },
        }
    };
    let parts = if a < b { 16 } else { 1 };
    let end = |k: usize| if k == parts { b } else { a + (b - a) * k as f64 / parts as f64 };
    let mut open: Vec<Slice> = (0..parts).map(|k| Slice { s: (end(k), end(k + 1)), open: false }).collect();
    let mut all = Proof { verdict: Verdict::Proven, res: f64::INFINITY, tol: opts.tol, exact: true, loose: Vec::new(), deepest: None };
    for _ in 0..STRETCH_HALVINGS {
        let told: Vec<Told> = open.par_iter().map(slice).collect();
        // All of them open at two widths, narrower ones would be too.
        let stuck = open.iter().zip(&told).all(|(x, t)| x.open && matches!(t, Told::Halve { asked: true }));
        let mut left = Vec::new();
        for (x, t) in open.into_iter().zip(told) {
            match t {
                Told::Shown(p) => {
                    (all.res, all.exact) = (all.res.min(p.res), all.exact && p.exact);
                    all.loose.extend(p.loose);
                }
                Told::Lost => return None,
                Told::Halve { asked } => {
                    let m = span_mid(x.s);
                    left.extend([(x.s.0, m), (m, x.s.1)].map(|s| Slice { s, open: asked }));
                }
            }
        }
        if left.is_empty() {
            if all.loose.len() > query::LOOSE {
                let read = |l: query::Loose| (!limit.reached()).then(|| (seen(&l), l));
                let mut by = all.loose.into_par_iter().map(read).collect::<Option<Vec<_>>>()?;
                by.sort_by(|a, b| a.0.total_cmp(&b.0));
                all.loose = by.into_iter().take(query::LOOSE).map(|x| x.1).collect();
            }
            return Some(all);
        }
        if limit.reached() || parts == 1 || stuck || left.len() > SLICES {
            return None;
        }
        open = left;
    }
    None
}

/// Steps such a proof may read, over all its threads: a box of a search reads its shape some eight times, and one told to be
/// brief is as brief here.
const STRETCH_STEPS: usize = 1 << 35;
/// How often a sixteenth of the motion is halved at most: what goes far in an instant is followed into it.
const STRETCH_HALVINGS: u32 = 40;
/// Cells of one stretch asked together, on one thread.
const STRETCH_CELLS: usize = 512;
/// Take the most recently split stretches first. A whole level of the search can hold gigabytes of
/// narrowed tapes where two leads stay close. This bounds the batch, not the work the proof may do.
const STRETCH_BATCH: usize = 64;
/// Cells looked at past the one that leaves a stretch open, for how deep a point is inside.
const STRETCH_LOST: usize = 1024;

/// Where slices leave some open: proof over cells of space and time, the formulas of t worked out once a stretch of it
/// (`Tape::held_along`) and not once a cell. A cell over which the held shape is nowhere inside is done. One that is so at the
/// middle moment is blurred by time, and is asked again in both halves of its stretch; any other is halved across.
/// So a wire that travels far and keeps a millimetre off is asked over stretches as short as it needs where it is near, and
/// over long ones elsewhere. Open once a middle moment has a point inside, or a cell is as small as `opts` asks: like slices,
/// it only ever says yes, and outright. Of those moments it tells the one with the deepest point it came to, the first of
/// two as deep, where that is deeper than the accuracy. `strict` where a point at 0 is one inside.
fn prove_by_stretches(tape: &Arc<Tape>, strict: bool, param: Option<(u32, (f64, f64))>, ctx: &Ctx, (lo, hi): (V3, V3), beyond: bool, opts: &ProofOptions) -> Swept {
    use ink_core::graph::Var;
    use ink_core::interval::hull;
    use ink_core::tape::BOTH;
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    let Some((a, b)) = param.map(|p| p.1).or(ctx.t_span).filter(|s| s.0 < s.1) else { return Swept::Open };
    if !lo.iter().chain(&hi).all(|x| x.is_finite()) {
        return Swept::Open;
    }
    let limit = crate::stop::Limit::current();
    let read = AtomicUsize::new(0);
    let most = STRETCH_STEPS.min(opts.boxes.saturating_mul(8 * tape.len()));
    let finest = opts.floor();
    let over = |s: (f64, f64)| match param {
        Some((k, _)) => ctx.with_param(k, s),
        None if s.0 < s.1 => Ctx { t: span_mid(s), t_span: Some(s), ..ctx.clone() },
        None => Ctx { t: s.0, t_span: None, ..ctx.clone() },
    };
    let held = |tape: &Tape, s: (f64, f64)| -> Option<(Arc<Tape>, Ctx)> {
        let (over, m) = (over(s), span_mid(s));
        read.fetch_add(4 * tape.len(), Relaxed);
        let h = match s.0 < s.1 {
            true => tape.held_along(&over, param.map_or(Var::T, |p| Var::Param(p.0)), (m, (s.1 - m).max(m - s.0).next_up())),
            false => tape.held_in(&over),
        };
        h.stands(&over).then(|| (Arc::new(h), Ctx::new(over.t, over.params)))
    };
    let none = |v: I| if strict { v.lo > 0.0 } else { v.none_inside() };
    let spent = || read.load(Relaxed) > most || limit.reached();
    // The two halves of a cell across its longest side, and how long that is. None where it has none.
    let across = |c: [I; 3]| -> Option<(f64, [[I; 3]; 2])> {
        let k = (0..3).max_by(|&i, &j| (c[i].hi - c[i].lo).total_cmp(&(c[j].hi - c[j].lo)))?;
        let x = c[k].mid();
        let (mut p, mut q) = (c, c);
        (p[k].hi, q[k].lo) = (x, x);
        (c.iter().all(|x| x.is_finite()) && c[k].lo < x && x < c[k].hi).then_some((c[k].hi - c[k].lo, [p, q]))
    };
    /// Cells still to be shown over a stretch, and what of the shape is read about them there.
    struct Open {
        s: (f64, f64),
        tape: Arc<Tape>,
        cells: Vec<[I; 3]>,
        halved: u32,
    }
    // Those cells over both halves of their stretch.
    let halves = |o: &Open, tape: &Arc<Tape>, cells: &[[I; 3]]| -> Option<[Open; 2]> {
        let m = span_mid(o.s);
        (o.halved < STRETCH_HALVINGS && o.s.0 < m && m < o.s.1)
            .then(|| [(o.s.0, m), (m, o.s.1)].map(|s| Open { s, tape: tape.clone(), cells: cells.to_vec(), halved: o.halved + 1 }))
    };
    // What of `o` is not shown yet. None where it will not be, and how deep a point is inside at its middle moment.
    let ask = |o: &Open, inside: &mut f64| -> Option<Vec<Open>> {
        if spent() {
            return None;
        }
        let m = span_mid(o.s);
        let (middle, now) = held(&o.tape, (m, m))?;
        // (Over a long stretch a number it is drawn by may have no bounds: a shorter one is asked.)
        let Some((whole, at)) = held(&o.tape, o.s) else { return halves(o, &o.tape, &o.cells).map(Vec::from) };
        let mut blurred: Vec<[I; 3]> = Vec::new();
        let mut steps = 0;
        // What is left of the cells lies here and there: those beside each other are asked together first, for what of the
        // formulas is read about them all, and each alone reads no more than that. (The first are all of space.)
        let mut some: Vec<(&[[I; 3]], Arc<Tape>, Arc<Tape>)> = match o.halved {
            0 => o.cells.chunks(1).map(|c| (c, whole.clone(), middle.clone())).collect(),
            _ => vec![(&o.cells, whole, middle)],
        };
        let mut todo: Vec<([I; 3], Arc<Tape>, Arc<Tape>, f64)> = Vec::new();
        let centre = |c: [I; 3], middle: &Tape| eval_interval(middle, &now, c.map(|x| I::point(x.mid())), None).hi;
        // How deep in a point of a cell may be: no deeper than its middle by more than that is far from its corners.
        let deepest = |c: [I; 3], middle: &Tape| centre(c, middle) - 0.5 * ink_core::interval::norm(c.map(|x| x.hi - x.lo));
        // Once it will not be shown, a few more cells, the one that may be deepest first: it comes on what they share by its very
        // edge, and may be deep in it beside.
        let mut lost: Option<usize> = None;
        loop {
            if let Some(more) = &mut lost {
                if *more == 0 || *inside < -8.0 * opts.tol {
                    return None;
                }
                *more -= 1;
            }
            let next = match lost {
                None => todo.pop(),
                Some(_) => (0..todo.len()).min_by(|&i, &j| todo[i].3.total_cmp(&todo[j].3)).map(|i| todo.swap_remove(i)),
            };
            let (c, near, whole, middle) = match next {
                Some((c, whole, middle, _)) => (c, None, whole, middle),
                None => {
                    let Some((near, whole, middle)) = some.pop() else { break };
                    let c = near.iter().copied().reduce(|a, b| std::array::from_fn(|k| hull(a[k], b[k])))?;
                    (c, Some(near).filter(|n| n.len() > 1), whole, middle)
                }
            };
            steps += whole.len() + middle.len();
            if steps > 1 << 20 {
                read.fetch_add(std::mem::take(&mut steps), Relaxed);
                if spent() {
                    return None;
                }
            }
            let (mut ch, mut chm) = (vec![BOTH; whole.len()], vec![BOTH; middle.len()]);
            if none(eval_interval(&whole, &at, c, Some(&mut ch))) {
                continue;
            }
            let clear = none(eval_interval(&middle, &now, c, Some(&mut chm)));
            if let Some(near) = near {
                let (whole, middle) = (whole.narrowed_much(&ch), middle.narrowed_much(&chm));
                let (a, b) = near.split_at(near.len() / 2);
                some.extend([(a, whole.clone(), middle.clone()), (b, whole, middle)]);
                continue;
            }
            let half = across(c);
            if clear {
                // (Still so after a few halves of its stretch, it is the cell's own width that says too little there.)
                match half.filter(|_| o.halved >= 2) {
                    Some((_, halves)) => blurred.extend(halves),
                    None => blurred.push(c),
                }
                continue;
            }
            // (Past the window there is nothing to halve.)
            let half = half.filter(|h| h.0 > finest);
            let there = centre(c, &middle);
            *inside = inside.min(there);
            if lost.is_none() && (there < 0.0 || half.is_none()) {
                lost = Some(STRETCH_LOST);
                todo.iter_mut().for_each(|t| t.3 = deepest(t.0, &t.2));
            }
            if let Some((_, halves)) = half {
                let (whole, middle) = (whole.narrowed_much(&ch), middle.narrowed_much(&chm));
                todo.extend(halves.map(|c| (c, whole.clone(), middle.clone(), lost.map_or(0.0, |_| deepest(c, &middle)))));
            }
        }
        read.fetch_add(steps, Relaxed);
        if lost.is_some() {
            return None;
        }
        let mut left = Vec::new();
        for cells in blurred.chunks(STRETCH_CELLS) {
            let all: [I; 3] = cells.iter().copied().reduce(|a, b| std::array::from_fn(|k| hull(a[k], b[k])))?;
            let mut ch = vec![BOTH; o.tape.len()];
            read.fetch_add(o.tape.len(), Relaxed);
            eval_interval(&o.tape, &over(o.s), all, Some(&mut ch));
            left.extend(halves(o, &o.tape.narrowed(&ch), cells)?);
        }
        Some(left)
    };
    let mut cells = vec![std::array::from_fn(|k| I::new(lo[k], hi[k]))];
    if beyond {
        for k in 0..3 {
            for past in [I::new(f64::NEG_INFINITY, lo[k]), I::new(hi[k], f64::INFINITY)] {
                let mut side = [I::ENTIRE; 3];
                side[k] = past;
                cells.push(side);
            }
        }
    }
    let end = |k: usize| if k == 16 { b } else { a + (b - a) * k as f64 / 16.0 };
    let mut open: Vec<Open> = (0..16).map(|k| Open { s: (end(k), end(k + 1)), tape: tape.clone(), cells: cells.clone(), halved: 0 }).collect();
    while !open.is_empty() {
        let ask = |o: &Open| {
            let mut inside = 0.0;
            let left = ask(o, &mut inside);
            (left, inside)
        };
        let start = open.len().saturating_sub(STRETCH_BATCH);
        let batch = &open[start..];
        // Finish the whole batch so the reported moment does not depend on the order the threads finish.
        let left: Vec<(Option<Vec<Open>>, f64)> = if crate::runners::here() { crate::runners::each(batch, ask) } else { batch.par_iter().map(ask).collect() };
        if left.iter().any(|l| l.0.is_none()) {
            let deepest = batch.iter().zip(&left).map(|(o, l)| (l.1, span_mid(o.s))).min_by(|p, q| p.0.total_cmp(&q.0).then(p.1.total_cmp(&q.1)));
            return deepest.filter(|d| d.0 < -opts.tol).map_or(Swept::Open, |d| Swept::Meets(d.1));
        }
        open.truncate(start);
        open.extend(left.into_iter().filter_map(|l| l.0).flatten());
    }
    if limit.reached() {
        return Swept::Open;
    }
    Swept::Clear(Proof { verdict: Verdict::Proven, res: query::max_extent(lo, hi) / 32.0, tol: opts.tol, exact: true, loose: Vec::new(), deepest: None })
}

ink_core::saved! {
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
    Lt,
    Le,
    Gt,
    Ge,
}
}

impl Cmp {
    pub fn holds(self, v: f64, bound: f64) -> bool {
        match self {
            Cmp::Lt => v < bound,
            Cmp::Le => v <= bound,
            Cmp::Gt => v > bound,
            Cmp::Ge => v >= bound,
        }
    }

    pub fn holds_on(self, iv: I, bound: f64) -> bool {
        match self {
            Cmp::Lt => iv.hi < bound,
            Cmp::Le => iv.hi <= bound,
            Cmp::Gt => iv.lo > bound,
            Cmp::Ge => iv.lo >= bound,
        }
    }

    pub fn fails_on(self, iv: I, bound: f64) -> bool {
        match self {
            Cmp::Lt => iv.lo >= bound,
            Cmp::Le => iv.lo > bound,
            Cmp::Gt => iv.hi <= bound,
            Cmp::Ge => iv.hi < bound,
        }
    }
}

/// Holds where the value moved `tol` toward holding compares so; enclosures move outward, so both answers are sound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Comparison {
    pub cmp: Cmp,
    pub bound: f64,
    pub tol: f64,
}

impl Comparison {
    pub fn exact(cmp: Cmp, bound: f64) -> Comparison {
        Comparison { cmp, bound, tol: 0.0 }
    }

    fn eased(self, iv: I) -> I {
        if self.tol == 0.0 {
            return iv;
        }
        let by = match self.cmp {
            Cmp::Lt | Cmp::Le => -self.tol,
            Cmp::Gt | Cmp::Ge => self.tol,
        };
        ink_core::interval::add_o(iv, I::point(by))
    }

    pub fn holds_on(self, iv: I) -> bool {
        self.cmp.holds_on(self.eased(iv), self.bound)
    }

    pub fn fails_on(self, iv: I) -> bool {
        self.cmp.fails_on(self.eased(iv), self.bound)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ValueSpan {
    pub status: Status,
    pub range: (f64, f64),
    pub witness: Option<(At, f64)>,
    pub witness_bounds: Option<I>,
    pub pieces: usize,
    pub ended: Option<query::Ended>,
    pub hunt: Option<search::Hunt>,
    pub halvings: u32,
    /// Where its floats miss the bound and its numbers as written meet it, and the value those floats give: the
    /// claim sits on its limit there, no violation and no proof. Set by who reads the numbers as written.
    pub on_limit: Option<(At, f64)>,
}

/// A proof over a scope, as it is kept: what `value_span` reports of one, and no more. Only a proof is
/// kept: a failure is found again at its witness, and an answer the time limit cut short is no answer.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct KeptSpan {
    range: (f64, f64),
    pieces: usize,
    halvings: u32,
}

impl ValueSpan {
    /// A proof over the whole scope: no witness, nothing left undecided.
    pub fn proven(range: (f64, f64), pieces: usize, halvings: u32) -> ValueSpan {
        ValueSpan { status: Status::Proven, range, witness: None, witness_bounds: None, pieces, ended: None, hunt: None, halvings, on_limit: None }
    }

    fn unknown(iv: I, pieces: usize, splits: u32, ended: query::Ended) -> Self {
        Self { status: Status::Unknown, range: (iv.lo, iv.hi), witness: None, witness_bounds: None, pieces, ended: Some(ended), hunt: None, halvings: splits, on_limit: None }
    }
}

/// Whether the comparison holds of the tape's value at `at` over every moment and ranged param of the
/// scope. A proof is kept by what it was asked of: the tape (the value as it is written, its drives and
/// constants), the scope it reads (t's span, each ranged param's span and band, each fixed param's
/// number), the comparison with its bound and tolerance, the search's options, and the program. A change
/// to any is another question, searched again; so is an answer that was no proof. Search the same
/// scope we key on, so an unrelated derivation cannot change the subdivision.
pub fn value_span(tape: &Tape, ctx: &Ctx, at: V3, c: Comparison, opts: &ProofOptions) -> ValueSpan {
    assert!(!ctx.p_spans.is_empty() || ctx.t_span.is_some(), "a scope beyond space");
    let (key, scope) = crate::cache::ask_region(crate::code(), "value span", &[tape], ctx, (at, at), |fp| {
        fp.word(c.cmp as u64).f64(c.bound).f64(c.tol);
        opts.fingerprint(fp);
    });
    let mut searched = None;
    let kept = crate::cache::answer_if(
        key,
        || {
            let r = value_span_now(tape, &scope, at, c, opts);
            let kept = (r.status == Status::Proven).then_some(KeptSpan { range: r.range, pieces: r.pieces, halvings: r.halvings });
            searched = Some(r);
            kept
        },
        Option::is_some,
    );
    let mut answer = match (searched, kept) {
        (Some(r), _) => r,
        (None, Some(k)) => ValueSpan::proven(k.range, k.pieces, k.halvings),
        (None, None) => value_span_now(tape, &scope, at, c, opts),
    };
    if let Some((a, _)) = &mut answer.witness {
        // A witness names every ranged input, including those the tape never read.
        let unused = ctx.p_spans.iter().filter(|s| !s.derived && scope.p_spans.get(s.k).is_none());
        a.params.extend(unused.map(|s| (s.k, span_mid(s.span))));
        a.params.sort_unstable_by_key(|p| p.0);
    }
    answer
}

fn tape_has_cases(tape: &Tape) -> bool {
    use ink_core::graph::UnOp;
    use ink_core::tape::Op;
    let mut stack: Vec<&Tape> = vec![tape];
    while let Some(t) = stack.pop() {
        if t.ssa.iter().any(|i| matches!(i.op, Op::Select | Op::Un(UnOp::Floor))) {
            return true;
        }
        stack.extend(t.forms.iter().map(|f| f.as_ref()));
    }
    false
}

#[derive(Clone, Copy)]
enum Axis1D {
    T,
    Param { k: u32, band: (f64, f64) },
}

/// Fast lock-free parallel 1D subdivision when only one scalar axis (`t` or one non-derived
/// ranged param with no derivations) is spanned. Uses the exact same `span_mid` binary splits,
/// `eval_interval_scope` / `eval_interval_cases`, and midpoint witness check as `Search<ValueOver>`,
/// avoiding per-cell `Ctx` clones, tape scans, redundant smears, and `Mutex` contention.
/// On fallback, return the number of pieces already charged to the search.
fn value_span_1d(tape: &Tape, ctx: &Ctx, at: V3, c: Comparison, splits: u32, has_cases: bool, axis: Axis1D, boxes: usize) -> Result<ValueSpan, usize> {
    use rayon::prelude::*;

    let (t0, t1) = match axis {
        Axis1D::T => ctx.t_span,
        Axis1D::Param { k, .. } => ctx.p_spans.get(k),
    }
    .ok_or(0usize)?;
    let origin = at.map(I::point);

    let can_split = |lo: f64, hi: f64| -> Option<f64> {
        let mid = span_mid((lo, hi));
        let ok = match axis {
            Axis1D::T => lo < mid && mid < hi,
            Axis1D::Param { band, .. } => scope::can_halve((lo, hi), band, splits),
        };
        ok.then_some(mid)
    };

    let mid = can_split(t0, t1).ok_or(0usize)?;

    // Quick root check: most simple requirements settle in 1 evaluation.
    let iv0 = eval_interval_scope(tape, ctx, origin, None);
    let b0 = if c.holds_on(iv0) || (!has_cases && iv0.is_finite()) { iv0 } else { eval_interval_cases(tape, ctx, origin) };
    if c.holds_on(b0) {
        return Ok(ValueSpan::proven((b0.lo, b0.hi), 1, splits));
    }
    let mut c_mid = ctx.param_mids();
    match axis {
        Axis1D::T => {
            c_mid.t = mid;
            c_mid.t_span = None;
        }
        Axis1D::Param { k, .. } => c_mid.set_param_span_in_place(k, (mid, mid)),
    }
    let failure = |a, v, b, pieces| ValueSpan {
        status: Status::Disproven,
        range: (iv0.lo, iv0.hi),
        witness: Some((a, v)),
        witness_bounds: Some(b),
        pieces,
        ended: None,
        hunt: None,
        halvings: splits,
        on_limit: None,
    };
    let there0 = eval_interval(tape, &c_mid, origin, None);
    if c.fails_on(there0) {
        let v = eval_point(tape, &c_mid, at).max(there0.lo).min(there0.hi);
        return Ok(failure(At::of(&c_mid), v, there0, 1));
    }
    if boxes == 1 {
        return Ok(ValueSpan::unknown(iv0, 1, splits, query::Ended::Limit));
    }
    // The partition sets both the enclosure and which witness comes first.
    // Workers share a fixed batch of binary splits, independent of the pool.
    let mut chunks = vec![(t0, mid), (mid, t1)];
    while chunks.len() < search::BATCH && chunks.len() <= (boxes - 1) / 2 {
        let mut next = Vec::with_capacity(chunks.len() * 2);
        let mut split_any = false;
        for (lo, hi) in chunks {
            if let Some(m) = can_split(lo, hi) {
                next.push((lo, m));
                next.push((m, hi));
                split_any = true;
            } else {
                next.push((lo, hi));
            }
        }
        chunks = next;
        if !split_any {
            break;
        }
    }

    enum Chunk {
        Checked(Option<I>, Vec<(f64, f64)>),
        Found(At, f64, I),
        Fallback,
    }
    let run = |&(lo, hi): &(f64, f64), share: usize| {
        let mut local = ctx.clone();
        let mut stack = vec![(lo, hi)];
        let mut hull: Option<I> = None;
        let mut count = 0;
        while count < share
            && !crate::stop::reached()
            && let Some((lo, hi)) = stack.pop()
        {
            count += 1;
            let mid = span_mid((lo, hi));
            match axis {
                Axis1D::T => {
                    local.t = mid;
                    local.t_span = Some((lo, hi));
                }
                Axis1D::Param { k, .. } => local.set_param_span_in_place(k, (lo, hi)),
            }
            let iv = eval_interval_scope(tape, &local, origin, None);
            let bound = if c.holds_on(iv) || (!has_cases && iv.is_finite()) { iv } else { eval_interval_cases(tape, &local, origin) };
            if c.holds_on(bound) {
                hull = Some(hull.map_or(bound, |prev| ink_core::interval::hull(prev, bound)));
                continue;
            }
            match axis {
                Axis1D::T => local.t_span = None,
                Axis1D::Param { k, .. } => local.set_param_span_in_place(k, (mid, mid)),
            }
            let there = eval_interval(tape, &local, origin, None);
            if c.fails_on(there) {
                let centre = local.param_mids();
                let v = eval_point(tape, &centre, at).max(there.lo).min(there.hi);
                return (count, Chunk::Found(At::of(&centre), v, there));
            }
            if !iv.is_finite() || can_split(lo, hi).is_none() {
                return (count, Chunk::Fallback);
            }
            stack.extend([(mid, hi), (lo, mid)]);
        }
        (count, Chunk::Checked(hull, stack))
    };

    // Charge complete batches. Refine locally between batches to amortise
    // scheduling, but check the initial partition for poles before doing so.
    let mut pieces = 1;
    let mut hull: Option<I> = None;
    let mut witness: Option<(At, f64, I)> = None;
    chunks.reverse();
    while !chunks.is_empty() && pieces < boxes && !crate::stop::reached() {
        let n = chunks.len().min(search::BATCH).min(boxes - pieces);
        let share = if pieces == 1 && !iv0.is_finite() { 1 } else { ((boxes - pieces) / n).min(search::BATCH) };
        let start = chunks.len() - n;
        let batch = &chunks[start..];
        let test = |piece: &(f64, f64)| run(piece, share);
        let results: Vec<_> = if n <= 8 {
            batch.iter().map(test).collect()
        } else if crate::runners::here() {
            crate::runners::each(batch, test)
        } else {
            batch.par_iter().with_min_len(4).map(test).collect()
        };
        chunks.truncate(start);
        let mut fallback = false;
        for (count, result) in results {
            pieces += count;
            match result {
                Chunk::Checked(h, rest) => {
                    if let Some(iv) = h {
                        hull = Some(hull.map_or(iv, |prev| ink_core::interval::hull(prev, iv)));
                    }
                    chunks.extend(rest);
                }
                Chunk::Found(a, v, b) => {
                    // In time, discard later work and keep looking earlier.
                    // A tolerance has no preferred direction. Show the
                    // clearest certified miss in the completed batch.
                    if matches!(axis, Axis1D::T) {
                        chunks.clear();
                    } else if let Some((_, _, prev)) = &witness
                        && match c.cmp {
                            Cmp::Lt | Cmp::Le => prev.lo > b.lo,
                            Cmp::Gt | Cmp::Ge => prev.hi < b.hi,
                        }
                    {
                        continue;
                    }
                    witness = Some((a, v, b));
                }
                Chunk::Fallback => fallback = true,
            }
        }
        if witness.is_some() && matches!(axis, Axis1D::Param { .. }) {
            break;
        }
        if fallback && witness.is_none() {
            if pieces < boxes {
                return Err(pieces);
            }
            return Ok(ValueSpan::unknown(iv0, pieces, splits, query::Ended::Limit));
        }
    }
    if let Some((a, v, b)) = witness {
        return Ok(failure(a, v, b, pieces));
    }
    if crate::stop::reached() {
        return Ok(ValueSpan::unknown(iv0, pieces, splits, query::Ended::Stopped));
    }
    if !chunks.is_empty() {
        return Ok(ValueSpan::unknown(iv0, pieces, splits, query::Ended::Limit));
    }
    let iv = hull.expect("a proof settled at least one piece");
    Ok(ValueSpan::proven((iv.lo, iv.hi), pieces, splits))
}

fn value_span_now(tape: &Tape, ctx: &Ctx, at: V3, c: Comparison, opts: &ProofOptions) -> ValueSpan {
    let splits = 4 * opts.depth;
    if opts.boxes == 0 {
        return ValueSpan::unknown(eval_interval_scope(tape, ctx, at.map(I::point), None), 0, splits, query::Ended::Limit);
    }
    let spans_t = scope::spans_t(tape, ctx);
    let read_params = scope::read_params(tape, ctx);
    let has_cases = tape_has_cases(tape);
    let fast_axis = if spans_t && read_params.is_empty() {
        Some(Axis1D::T)
    } else if !spans_t && read_params.len() == 1 && !ctx.p_spans.has_derivations() {
        ctx.p_spans.iter().find(|s| s.k == read_params[0] && !s.derived).map(|s| Axis1D::Param { k: s.k, band: s.band })
    } else {
        None
    };
    let spent = match fast_axis.map(|axis| value_span_1d(tape, ctx, at, c, splits, has_cases, axis, opts.boxes)) {
        Some(Ok(ans)) => return ans,
        Some(Err(pieces)) => pieces,
        None => 0,
    };
    let (root, clock) = clock_only(ctx);
    let q = ValueOver { tape, at, c, splits, spans_t, read_params, has_cases, clock, proven: Mutex::new(None) };
    let p = search::Precision { finest: 0.0, splits: q.splits, maps: false, closing: false };
    let mut s = search::Search::new(&q, vec![search::Node { b: at.map(I::point), ctx: Arc::new(root), state: () }], p);
    // A scalar search halves one input at a time. Count the pairs it can
    // still test. Near a pole the forecast looks unbounded even when the
    // next few halvings reach machine precision.
    let finish = |s: &mut search::Search<_, _>| loop {
        let pairs = (opts.boxes - spent - s.tested()) / 2;
        let round = match pairs {
            0 => s.round(&q, s.tested()),
            1..search::BATCH => s.round_by(usize::MAX, pairs, |nodes| nodes.iter().map(|n| search::Question::test(&q, n)).collect()),
            _ => s.round(&q, usize::MAX),
        };
        if let Some(outcome) = round {
            break outcome;
        }
    };
    let mut outcome = finish(&mut s);
    if matches!(&outcome, search::Outcome::Unknown(u) if !u.stopped()) {
        s.hunt();
        outcome = finish(&mut s);
    }
    // Only a complete proof covers the scope with settled pieces. A witness
    // or an unfinished search still needs the enclosure of the whole scope.
    let iv = if matches!(outcome, search::Outcome::Proven) {
        q.proven.into_inner().unwrap().expect("a proof settled at least one piece")
    } else {
        eval_interval_scope(tape, ctx, at.map(I::point), None)
    };
    let (range, pieces) = ((iv.lo, iv.hi), spent + s.tested());
    let (status, witness, ended, hunt) = match outcome {
        search::Outcome::Proven => (Status::Proven, None, None, None),
        search::Outcome::Found(w) => (Status::Disproven, Some(w), None, None),
        search::Outcome::Unknown(u) => (Status::Unknown, None, Some(u.ended), u.hunt),
    };
    let witness_bounds = witness.as_ref().map(|w| w.2);
    let witness = witness.map(|(at, v, _)| (at, v));
    ValueSpan { status, range, witness, witness_bounds, pieces, ended, hunt, halvings: q.splits, on_limit: None }
}

/// The best-first search can have many distinct intervals open at once. When
/// only one input varies, queue just that input as parameter zero. Evaluate
/// in the original numbering, including all fixed inputs and witness keys.
fn clock_only(ctx: &Ctx) -> (Ctx, Option<(&Ctx, u32)>) {
    let mut spans = ctx.p_spans.iter();
    if let Some(s) = spans.next()
        && spans.next().is_none()
        && !ctx.p_spans.has_derivations()
        && ctx.params.len() > 1
    {
        let mut p_spans = ink_core::eval::ParamSpans::new([(0, s.band)]);
        p_spans.set_span(0, s.span);
        let root = Ctx { params: vec![ctx.params[s.k as usize]], p_spans, t: ctx.t, t_span: ctx.t_span };
        return (root, Some((ctx, s.k)));
    }
    (ctx.clone(), None)
}

struct ValueOver<'a> {
    clock: Option<(&'a Ctx, u32)>,
    tape: &'a Tape,
    at: V3,
    c: Comparison,
    splits: u32,
    spans_t: bool,
    read_params: Vec<u32>,
    has_cases: bool,
    proven: Mutex<Option<I>>,
}

impl search::Question for ValueOver<'_> {
    type State = ();
    type Witness = (At, f64, I);

    fn test(&self, n: &search::Node<()>) -> search::Test<(), (At, f64, I)> {
        let (mut piece, origin) = (&*n.ctx, n.b);
        let mut full;
        if let Some((base, k)) = self.clock {
            full = base.clone();
            full.t = piece.t;
            full.t_span = piece.t_span;

            full.params[k as usize] = piece.params[0];
            full.p_spans.set_span(k, piece.p_spans.get(0).unwrap());
            piece = &full;
        }
        let iv = eval_interval_scope(self.tape, piece, origin, None);
        let bound = if self.c.holds_on(iv) || (!self.has_cases && iv.is_finite()) { iv } else { eval_interval_cases(self.tape, piece, origin) };
        if self.c.holds_on(bound) {
            let mut proven = self.proven.lock().unwrap();
            *proven = Some(proven.map_or(bound, |prev| ink_core::interval::hull(prev, bound)));
            return search::Test::Settled;
        }
        let spans_t = self.spans_t && piece.t_span.is_some_and(|s| s.0 < s.1);
        let centre = scope::middle(piece, spans_t);
        let there = eval_interval(self.tape, &centre, origin, None);
        if self.c.fails_on(there) {
            let v = eval_point(self.tape, &centre, self.at).max(there.lo).min(there.hi);
            return search::Test::Found((At::of(&centre), v, there));
        }
        let halvable_params = scope::halvable(&self.read_params, piece, self.splits);
        let t_halvable = piece.t_span.filter(|s| spans_t && s.0 < span_mid(*s) && span_mid(*s) < s.1);
        let axes = usize::from(t_halvable.is_some()) + halvable_params.len();
        let (t, params): (_, Vec<_>) = if axes <= 1 {
            (if t_halvable.is_some() { 1.0 } else { 0.0 }, halvable_params.into_iter().map(|k| (k, 1.0)).collect())
        } else {
            let t = match t_halvable {
                Some(s) => {
                    let v = eval_interval_scope(self.tape, &Ctx { t: span_mid(s), t_span: None, ..piece.clone() }, origin, None);
                    ((iv.hi - iv.lo) - (v.hi - v.lo)).max(f64::MIN_POSITIVE)
                }
                None => 0.0,
            };
            let params = halvable_params
                .into_iter()
                .map(|k| {
                    let m = span_mid(piece.p_spans.get(k).expect("a ranged param"));
                    let v = eval_interval_scope(self.tape, &piece.with_param(k, (m, m)), origin, None);
                    (k, ((iv.hi - iv.lo) - (v.hi - v.lo)).max(f64::MIN_POSITIVE))
                })
                .collect();
            (t, params)
        };
        // Follow an unbounded piece to the pole before subdividing finite
        // neighbours. At machine precision the proof can stop and the
        // witness hunt still visits the other pieces.
        let bound = if iv.is_finite() { 0.0 } else { f64::NEG_INFINITY };
        let params = if self.clock.is_some() { params.into_iter().map(|(_, weight)| (0, weight)).collect() } else { params };
        search::Test::Open { bound, smear: search::Smear { t, params, ..Default::default() }, state: () }
    }

    fn seek(&self, _: &search::Node<()>) -> Option<(At, f64, I)> {
        None
    }
}

#[test]
fn value_bounds_and_budget_do_not_depend_on_the_worker_count() {
    use ink_core::graph::{Graph, Var};
    let mut g = Graph::new();
    let (t, p, one) = (g.var(Var::T), g.var(Var::Param(0)), g.constant(1.0));
    let left = g.sub(one, t);
    let arc = g.mul(t, left);
    let sum = g.add(t, p);
    let [arc, ramp, sum] = [arc, p, sum].map(|f| Tape::new(&g, f));
    let ctx = Ctx { t_span: Some((0., 1.)), p_spans: ink_core::eval::ParamSpans::new([(0, (0., 1.))]), ..Ctx::new(0.5, vec![0.5]) };
    // Only the pieces near the peak need more work. The ramp violates its
    // limit at the far end, beyond the first batch of midpoints.
    let batch = 1 + search::BATCH;
    let run = |workers| {
        rayon::ThreadPoolBuilder::new().num_threads(workers).build().unwrap().install(|| {
            let ask = |tape, bound, boxes| {
                let opts = ProofOptions { res: None, finest: 0., depth: scope::PARAM_SPLITS, tol: 0., boxes };
                value_span_now(tape, &ctx, [0.; 3], Comparison::exact(Cmp::Lt, bound), &opts)
            };
            [ask(&arc, 0.25000001, 1024), ask(&ramp, 1.0 - 1e-7, batch), ask(&ramp, 1.0 - 1e-7, 1024), ask(&sum, 1.49, 5), ask(&ramp, 2., 0)]
        })
    };
    let answers = run(1);
    assert_eq!(answers, run(16));
    let [proof, limited, failure, mixed, empty] = answers;
    assert!(proof.status == Status::Proven && proof.pieces > batch && proof.range.0 <= 0. && (0.25..0.25000001).contains(&proof.range.1), "{proof:?}");
    for (r, end, pieces) in [(limited, 1., batch), (mixed, 2., 5), (empty, 1., 0)] {
        assert_eq!((r.status, r.ended, r.pieces), (Status::Unknown, Some(query::Ended::Limit), pieces));
        assert!(r.range.0 <= 0. && r.range.1 >= end && r.witness.is_none(), "{r:?}");
    }
    assert_eq!(failure.status, Status::Disproven);
    assert!(failure.witness.unwrap().1 >= 1.0 - 1e-7);
}

#[test]
fn unrelated_derivations_keep_the_same_search_and_witness() {
    use ink_core::graph::{Graph, Var};
    let mut g = Graph::new();
    let p = g.var(Var::Param(1));
    let tape = Tape::new(&g, p);
    let ctx = Ctx::new(0., vec![]).with_band(0, (1., 3.)).with_band(1, (0., 1.));
    let mut extra = ctx.clone();
    extra.params.push(0.);
    extra.p_spans = extra.p_spans.with_derived(&[(2, (-1., 1.))]);
    let opts = ProofOptions { res: None, finest: 0., depth: scope::PARAM_SPLITS, tol: 0., boxes: 1 + search::BATCH };
    let ask = |ctx| value_span(&tape, ctx, [0.; 3], Comparison::exact(Cmp::Lt, 0.9), &opts);
    let r = ask(&ctx);
    assert_eq!(r, ask(&extra));
    assert_eq!(r.pieces, opts.boxes); // The whole batch was tested, even past the witness.
    let (at, value) = r.witness.unwrap();
    assert_eq!(at.params, [(0, 2.), (1, value)]);
}

#[test]
fn queued_intervals_keep_one_value_and_witnesses_keep_the_original_parameter() {
    use ink_core::graph::{Graph, Var};
    let k = 8192;
    let mut ctx = Ctx::new(0., vec![0.; k as usize + 1]);
    ctx.params[0] = 4.;
    ctx.params[k as usize] = 0.5;
    ctx.p_spans = ink_core::eval::ParamSpans::new([(k, (-2., 2.))]);
    ctx.p_spans.set_span(k, (0., 1.));
    let (root, clock) = clock_only(&ctx);
    assert_eq!(root.params, [0.5]);
    assert_eq!(root.p_spans.iter().next().unwrap().band, (-2., 2.));
    let mut g = Graph::new();
    let (a, b) = (g.var(Var::Param(0)), g.var(Var::Param(k)));
    let sum = g.add(a, b);
    let tape = Tape::new(&g, sum);
    let q = ValueOver {
        tape: &tape,
        at: [0.; 3],
        c: Comparison::exact(Cmp::Le, 4.6),
        splits: 8,
        spans_t: false,
        read_params: vec![k],
        has_cases: false,
        clock,
        proven: Mutex::new(None),
    };
    let node = search::Node { b: [I::point(0.); 3], ctx: Arc::new(root), state: () };
    let mut s = search::Search::new(&q, vec![node], search::Precision::holds(0.));
    let search::Outcome::Found((at, value, _)) = s.finish(&q, 32) else { panic!("the upper half fails") };
    assert_eq!(at.params, [(k, 0.75)]);
    assert_eq!(value, 4.75);

    // The first split is now in time. Reading the original span again
    // would keep testing its midpoint and miss the upper half's witness.
    let mut moving = ctx.clone();
    moving.t_span = Some((0., 2.));
    moving.t = 1.;
    let (root, clock) = clock_only(&moving);
    let t = g.var(Var::T);
    let total = g.add(sum, t);
    let tape = Tape::new(&g, total);
    let q = ValueOver { tape: &tape, spans_t: true, clock, c: Comparison::exact(Cmp::Le, 5.9), ..q };
    let node = search::Node { b: [I::point(0.); 3], ctx: Arc::new(root), state: () };
    let mut s = search::Search::new(&q, vec![node], search::Precision::holds(0.));
    let search::Outcome::Found((at, value, _)) = s.finish(&q, 32) else { panic!("the later half fails") };
    assert_eq!(at.t, 1.5);
    assert_eq!(at.params, [(k, 0.5)]);
    assert_eq!(value, 6.);
}

/// A ball carried past a wall by a long formula of t, near it for a moment only.
#[cfg(test)]
fn passing(gap: f64) -> (Arc<Tape>, Ctx) {
    use ink_core::graph::{BinOp, Graph, Var};
    let mut g = Graph::new();
    let (x, y, t) = (g.var(Var::X), g.var(Var::Y), g.var(Var::T));
    let (one, low) = (g.constant(1.0), g.constant(-1.0));
    // Where it is: a run of ramps, each held at its ends outside its own share of the motion, as a followed wire is written.
    let mut at = g.constant(0.0);
    for k in 0..600 {
        let (rate, off) = (g.constant(600.0), g.constant(-(k as f64)));
        let u = g.mul(t, rate);
        let u = g.add(u, off);
        let u = g.max(u, low);
        let u = g.min(u, one);
        let by = g.constant(0.1);
        let u = g.mul(u, by);
        at = g.add(at, u);
    }
    let dx = g.sub(x, at);
    let y2 = g.mul(y, y);
    let x2 = g.mul(dx, dx);
    let rr = g.add(x2, y2);
    let r = g.un(ink_core::graph::UnOp::Sqrt, rr);
    let two = g.constant(2.0);
    let ball = g.sub(r, two);
    // A post beside its way.
    let (px, py) = (g.constant(7.3), g.constant(3.0 + gap));
    let (ax, ay) = (g.sub(x, px), g.sub(y, py));
    let (ax2, ay2) = (g.mul(ax, ax), g.mul(ay, ay));
    let post = g.add(ax2, ay2);
    let post = g.un(ink_core::graph::UnOp::Sqrt, post);
    let post = g.sub(post, one);
    let both = g.bin(BinOp::Max, ball, post);
    let (z, half) = (g.var(Var::Z), g.constant(0.5));
    let high = g.un(ink_core::graph::UnOp::Abs, z);
    let high = g.sub(high, half);
    let both = g.max(both, high);
    (Arc::new(Tape::new(&g, both)), Ctx { t: 0.5, t_span: Some((0.0, 1.0)), ..Ctx::new(0.5, vec![]) })
}

#[test]
fn a_part_near_another_for_a_moment_is_shown_clear_over_stretches_of_its_motion_and_one_that_meets_it_never_is() {
    let opts = ProofOptions { res: None, finest: 1e-6, depth: 0, tol: 1e-3, boxes: 1 << 16 };
    let shown = |gap: f64, top: f64, beyond: bool| {
        let (tape, ctx) = passing(gap);
        assert_eq!(sliced(&tape, None, &ctx), Some(None), "long in time");
        let p = prove_by_stretches(&tape, false, None, &ctx, ([-80.0, -10.0, -1.0], [80.0, top, 1.0]), beyond, &opts);
        assert!(!matches!(&p, Swept::Clear(p) if !p.exact()));
        matches!(p, Swept::Clear(_))
    };
    assert!(shown(0.05, 10.0, false) && shown(0.05, 10.0, true));
    // It meets the post for a few thousandths of the motion, by far less than it travels in any slice.
    for gap in [-1e-4, -0.05] {
        assert!(!shown(gap, 10.0, false) && !shown(gap, 10.0, true), "{gap}");
    }
    // Where they meet is past where it was told to look: only so far is it clear.
    assert!(shown(-0.05, 1.0, false) && !shown(-0.05, 1.0, true));
}

/// Where a point is deep inside, the moment of it is told, the same one each time: there the shape itself is as deep in. Of one
/// that comes no deeper than the accuracy, or only touches, or is clear, none is.
#[test]
fn stretches_tell_a_moment_only_of_a_point_deeper_than_the_accuracy() {
    let opts = ProofOptions { res: None, finest: 1e-6, depth: 0, tol: 1e-3, boxes: 1 << 16 };
    let asked = |gap: f64| {
        let (tape, ctx) = passing(gap);
        (prove_by_stretches(&tape, false, None, &ctx, ([-80.0, -10.0, -1.0], [80.0, 10.0, 1.0]), true, &opts), tape)
    };
    for gap in [-0.05, -0.5] {
        let (Swept::Meets(t), tape) = asked(gap) else { panic!("{gap}: they meet") };
        let (tape, ctx) = (&tape, Ctx::new(t, vec![]));
        let across = (0..=200).flat_map(|i| (0..=150).map(move |k| [5.0 + 0.02 * i as f64, 0.02 * k as f64, 0.0]));
        let deepest = across.map(|p| ink_core::eval::eval_point(tape, &ctx, p)).fold(f64::INFINITY, f64::min);
        assert!(deepest < -opts.tol, "{gap}: {deepest} at {t}");
        for _ in 0..4 {
            assert!(matches!(asked(gap).0, Swept::Meets(again) if again == t));
        }
    }
    for gap in [-5e-4, 0.0, 5e-4, 0.05] {
        assert!(!matches!(asked(gap).0, Swept::Meets(_)), "{gap}");
    }
}

/// On the face of what a contact leaves out a field is 0, and that is no way clear of it.
#[test]
fn a_field_that_comes_to_nothing_is_not_shown_clear_where_a_point_at_0_is_one_inside() {
    use ink_core::graph::{Graph, Var};
    let mut g = Graph::new();
    let (x, t, one) = (g.var(Var::X), g.var(Var::T), g.constant(1.0));
    let mut at = g.constant(0.0);
    for k in 0..800 {
        let (rate, off) = (g.constant(800.0), g.constant(-(k as f64)));
        let u = g.mul(t, rate);
        let u = g.add(u, off);
        let u = g.min(u, one);
        at = g.add(at, u);
    }
    let away = g.sub(x, at);
    let away = g.un(ink_core::graph::UnOp::Abs, away);
    let least = g.constant(1e-3);
    let off = g.add(away, least);
    let ctx = Ctx { t: 0.5, t_span: Some((0.0, 1.0)), ..Ctx::new(0.5, vec![]) };
    let opts = ProofOptions { res: None, finest: 1e-6, depth: 0, tol: 1e-3, boxes: 1 << 16 };
    // Ask both ways on the same field. Even a saved proof must distinguish the two rules at the boundary.
    let shown = |f, strict: bool| {
        let tape = Arc::new(Tape::new(&g, f));
        let except = strict.then(|| query::Except { a: tape.clone(), b: tape.clone() });
        matches!(over_stretches(&tape, except.as_ref(), &ctx, ([-1e3; 3], [1e3; 3]), true, &opts), Swept::Clear(_))
    };
    assert!(shown(away, false) && !shown(away, true));
    assert!(shown(off, false) && shown(off, true));
}

/// A corner filled for a moment as a wall comes to it, beside a long formula that stands: only the corner's own shape reads t,
/// and it is not taken as it is at the middle of a stretch.
#[test]
fn a_corner_that_alone_moves_is_not_shown_clear_by_the_middle_of_its_motion() {
    use ink_core::graph::{Graph, UnOp, Var};
    let mut g = Graph::new();
    let (x, y, t) = (g.var(Var::X), g.var(Var::Y), g.var(Var::T));
    let mut long = g.constant(-1e6);
    for k in 0..1500 {
        let u = g.within(-1e-6, 1e-6, 0.0, k);
        long = g.add(long, u);
    }
    let [when, rate, r, guard, least, inside, outside] = [0.37, 4000.0, 1.0, -1.0, 0.5, -0.25, 0.25].map(|v| g.constant(v));
    let off = g.sub(t, when);
    let off = g.mul(off, rate);
    let off = g.un(UnOp::Abs, off);
    let wall = g.add(x, off);
    let reach = g.corner_reach(wall, y, r, guard);
    let filled = g.sub(least, reach);
    let part = g.select(filled, inside, outside);
    let f = g.max(long, part);
    let tape = Arc::new(Tape::new(&g, f));
    let at = |t: f64| eval_point(&tape, &Ctx::new(t, vec![]), [-1.0, -1.0, 0.0]);
    assert!(at(0.37) < 0.0 && at(0.5) > 0.0);
    let ctx = Ctx { t: 0.5, t_span: Some((0.0, 1.0)), ..Ctx::new(0.5, vec![]) };
    let opts = ProofOptions { res: None, finest: 1e-6, depth: 0, tol: 1e-3, boxes: 1 << 16 };
    let (lo, hi) = ([-2.0, -2.0, -1.0], [2.0, 2.0, 1.0]);
    let of = sliced(&tape, None, &ctx).expect("long");
    assert!(!matches!(prove_by_stretches(&tape, false, of, &ctx, (lo, hi), false, &opts), Swept::Clear(_)));
    assert!(prove_by_slices(&tape, None, of, &ctx, lo, hi, &opts).is_none());
}

/// A wire flush in a sleeve, that both a contact excuses as far as the sleeve's mouth, and past it swings with a long formula of
/// t. At the mouth the two and the contact's end meet at 0 all along: clear to the accuracy, over any slice, and no better.
/// A sleeve that goes on past the contact is met as soon as the wire swings, and is never shown clear.
#[test]
fn a_wire_flush_where_its_contact_ends_is_clear_to_the_accuracy_and_one_met_past_it_is_not() {
    use ink_core::graph::{Graph, UnOp, Var};
    let opts = ProofOptions { res: None, finest: 5e-4, depth: 0, tol: 1e-3, boxes: 1 << 18 };
    let asked = |past: f64, room: f64| {
        let mut g = Graph::new();
        let (x, y, z, t) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z), g.var(Var::T));
        let [zero, one, low, two, wide, wall, half, past] = [0.0, 1.0, -1.0, 2.0, 2.0 + room, 3.0, 0.5, past].map(|v| g.constant(v));
        // How far it leans: up and down by a run of ramps, as a followed wire is written.
        let mut lean = zero;
        for k in 0..600 {
            let (rate, off, by) = (g.constant(600.0), g.constant(-(k as f64)), g.constant(if k % 200 < 100 { 5e-3 } else { -5e-3 }));
            let u = g.mul(t, rate);
            let u = g.add(u, off);
            let u = g.max(u, low);
            let u = g.min(u, one);
            let u = g.mul(u, by);
            lean = g.add(lean, u);
        }
        let out = g.max(x, zero);
        let axis = g.mul(lean, out);
        let across = g.sub(y, axis);
        let across = g.un(UnOp::Abs, across);
        let wire = g.sub(across, two);
        let r = g.un(UnOp::Abs, y);
        let (bore, skin, mouth) = (g.sub(wide, r), g.sub(r, wall), g.sub(x, past));
        let sleeve = g.max(bore, skin);
        let sleeve = g.max(sleeve, mouth);
        let deep = g.un(UnOp::Abs, z);
        let deep = g.sub(deep, half);
        let both = g.max(sleeve, wire);
        let both = g.max(both, deep);
        let not = g.un(UnOp::Neg, x);
        let field = g.max(both, not);
        let of = |n| Arc::new(Tape::new(&g, n));
        let (field, except) = (of(field), query::Except { a: of(both), b: of(x) });
        let ctx = Ctx { t: 0.5, t_span: Some((0.0, 1.0)), ..Ctx::new(0.5, vec![]) };
        let along = sliced(&field, Some(&except), &ctx).expect("long in time");
        prove_by_slices(&field, Some(&except), along, &ctx, [-1.0, -4.0, -1.0], [1.0, 4.0, 1.0], &opts)
    };
    let flush = asked(0.0, 0.0).expect("clear to the accuracy");
    assert!(matches!(flush.verdict, Verdict::Proven) && !flush.exact && !flush.loose.is_empty());
    assert!(flush.loose.iter().all(|l| l.t.is_some_and(|(a, b)| b - a < 0.1)), "each is of its own slice");
    assert!(asked(0.0, 0.1).expect("clear outright").exact());
    for past in [0.05, 0.2] {
        assert!(asked(past, 0.0).is_none(), "{past}");
    }
}
