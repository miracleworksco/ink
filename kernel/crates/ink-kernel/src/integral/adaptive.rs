mod eval;

pub(super) use eval::{Integrals, Tested};

use super::bounds::has_sign_join;
use super::extrude::ExtrudePlan;
use super::{ACCURACY, BOXES, Measured, N_MOMENTS, Until, about, cells};
use crate::search::{self, Node, Precision, Smear, Test};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval_every};
use ink_core::graph::{BinOp, UnOp};
use ink_core::interval::{I, add_o};
use ink_core::tape::{OWN_TAPE_AT_MOST, Op, Tape};
use rayon::prelude::*;
use std::collections::HashSet;
use std::sync::Arc;

pub(super) fn integrate_kept(
    shape: &Arc<Tape>,
    gs: &[Option<&Tape>],
    moments: bool,
    ctx: &Ctx,
    lo: V3,
    hi: V3,
    until: Until,
    key: Option<u128>,
    mass_key: impl FnOnce() -> Option<u128>,
) -> Measured {
    let resumed = match (until, key) {
        (Until::Moments(a), Some(k)) => match kept(k).or_else(|| {
            // Both searches halve the same boxes up to the mass stopping rule.
            // Publish that round's estimate under its own key before continuing.
            // A disk hit alone has no frontier to resume from.
            let mass = mass_key()?;
            let mut next = None;
            crate::cache::answer(Some(mass), || {
                let (mass, search) = integrate_within(shape, gs, moments, ctx, lo, hi, Until::Accuracy(a), BOXES, None, true);
                // An empty region or an interrupted search has no frontier.
                // Return what it found directly. Only a disk hit needs a
                // fresh search, and the cache rejects interrupted work.
                next = Some(search.unwrap_or_else(|| Kept::Done(mass.clone())));
                mass
            });
            next
        }) {
            Some(Kept::Done(m)) => return m,
            Some(Kept::Paused(p)) => Some(p),
            None => None,
        },
        _ => None,
    };
    let keeps = key.is_some() && matches!(until, Until::Accuracy(_));
    let (m, k) = integrate_within(shape, gs, moments, ctx, lo, hi, until, BOXES, resumed, keeps);
    if let (Some(key), Some(k)) = (key, k) {
        keep(key, k);
    }
    m
}

pub(super) enum Kept {
    Paused(Paused),
    Done(Measured),
}

pub(super) struct Paused {
    s: search::Search<Held, ()>,
    open: Vec<f64>,
    settled: Vec<f64>,
    open_bytes: usize,
    marks: Vec<(usize, f64, f64)>,
    moment_marks: Vec<(usize, f64, f64)>,
    mark: usize,
    /// The last round's batch and how much it narrowed the volume's bounds by, and the share of their width the
    /// boxes it halved left in their halves.
    last: Option<(usize, f64)>,
    kept_share: Option<f64>,
    extrude: Option<Arc<ExtrudePlan>>,
    scale: Vec<f64>,
}

#[derive(Clone)]
struct Held {
    tape: Arc<Tape>,
    share: Arc<[f64]>,
    has_est: bool,
    slab: u8,
}

pub(super) const TAPE_BUDGET: usize = 128 << 20;
const SOFT_TAPE_RATIO: f64 = 0.78;
const MARK: usize = 1 << 13;
const PROOF: usize = BOXES >> 2;

static KEPT: std::sync::Mutex<Vec<(u128, Kept)>> = std::sync::Mutex::new(Vec::new());
const KEEP: usize = 4;
const KEEP_DONE: usize = 64;

pub(super) fn keep(key: u128, k: Kept) {
    let mut dropped = Vec::new();
    {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        let paused = |k: &Kept| matches!(k, Kept::Paused(_));
        let mut i = 0;
        while i < kept.len() {
            if kept[i].0 == key {
                dropped.push(kept.remove(i));
            } else {
                i += 1;
            }
        }
        let alike = paused(&k);
        if kept.iter().filter(|(_, x)| paused(x) == alike).count() >= if alike { KEEP } else { KEEP_DONE } {
            let oldest = kept.iter().position(|(_, x)| paused(x) == alike).expect("one alike");
            dropped.push(kept.remove(oldest));
        }
        kept.push((key, k));
    }
    drop(dropped);
}

pub(super) fn kept(key: u128) -> Option<Kept> {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let i = kept.iter().position(|(q, _)| *q == key)?;
    Some(kept.remove(i).1)
}

#[inline]
fn add_scaled(to: &mut [f64], s: &[f64], sign: f64) {
    to.iter_mut().zip(s).for_each(|(t, x)| *t += sign * x);
}

#[inline]
fn add_final(to: &mut [f64], s: &[f64], n: usize, tight_moments: bool) {
    if tight_moments {
        for k in 0..n {
            to[k] += s[k];
            let v = add_o(I::new(to[n + k], to[2 * n + k]), I::new(s[n + k], s[2 * n + k]));
            (to[n + k], to[2 * n + k]) = (v.lo, v.hi);
        }
    } else {
        add_scaled(to, s, 1.0);
    }
}

#[inline]
fn place_tested(
    t: Tested,
    slab: u8,
    n: usize,
    tight_moments: bool,
    ordered: &[usize],
    scale: &[f64],
    open: &mut [f64],
    settled: &mut [f64],
    open_bytes: &mut usize,
) -> Test<Held, ()> {
    if t.settled {
        add_final(settled, &t.share, n, tight_moments);
        return Test::Settled;
    }
    add_scaled(open, &t.share, 1.0);
    *open_bytes = open_bytes.saturating_add(t.tape.bytes());
    let bound = -ordered.iter().filter(|&&k| scale[k] > 0.0).map(|&k| (t.share[2 * n + k] - t.share[n + k]) / scale[k]).sum::<f64>();
    Test::Open { bound, smear: Smear { space: t.smear, ..Default::default() }, state: Held { tape: t.tape, share: t.share.into(), has_est: t.has_est, slab } }
}

/// Evaluate time-only expressions once per measurement. A moving wire can have thousands of
/// these expressions, otherwise evaluated again for every box. Keep the original tape if
/// rounding straddles a jump. At a whole tooth pitch, for instance, a belt can be on either
/// side of its wrap. An interval would also include all the positions in between.
pub(super) fn at_moment(shape: &Arc<Tape>, ctx: &Ctx) -> Arc<Tape> {
    if ctx.t_span.is_some() || !ctx.p_spans.is_empty() {
        return shape.clone();
    }
    let mut values = None;
    let straddles_jump = shape.jumps.iter().map(|&j| j as usize).filter(|&j| shape.axes_read(j) == 0).any(|j| {
        let at = values.get_or_insert_with(|| eval_interval_every(shape, ctx, [I::point(0.0); 3]));
        let ins = shape.ssa[j];
        let (a, b) = (at[ins.a as usize], at[ins.b as usize]);
        match ins.op {
            Op::Un(UnOp::Floor) => at[j].lo < at[j].hi,
            Op::Bin(BinOp::Atan2) => a.lo < 0.0 && a.hi >= 0.0 && b.lo < 0.0,
            _ => a.lo < 0.0 && a.hi >= 0.0,
        }
    });
    if straddles_jump { shape.clone() } else { Arc::new(shape.held_in(ctx)) }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn integrate_within(
    shape: &Arc<Tape>,
    gs: &[Option<&Tape>],
    moments: bool,
    ctx: &Ctx,
    lo: V3,
    hi: V3,
    until: Until,
    boxes: usize,
    resumed: Option<Paused>,
    keeps: bool,
) -> (Measured, Option<Kept>) {
    if let Some((reduced, src, dup_slots)) = super::dedup_none_gs(gs, moments) {
        let (m, k) = integrate_within(shape, &reduced, moments, ctx, lo, hi, until, boxes, resumed, keeps);
        let m = super::expand_dedup_measured(m, src, &dup_slots);
        let k = k.map(|k| match k {
            Kept::Done(dm) => Kept::Done(super::expand_dedup_measured(dm, src, &dup_slots)),
            p => p,
        });
        return (m, k);
    }
    let keeps = keeps && moments && !gs.is_empty() && matches!(until, Until::Accuracy(_));
    let n = gs.len() + if moments && !gs.is_empty() { 9 } else { 0 };
    let tight_moments = moments && matches!(gs.first(), Some(None)) && matches!(until, Until::Accuracy(a) | Until::Moments(a) if a < ACCURACY) && has_sign_join(shape);
    let all_none = gs.iter().all(Option::is_none);
    let skip_est = all_none && !moments && !matches!(until, Until::Res(_));
    let extrude: Option<Arc<ExtrudePlan>> = match &resumed {
        Some(p) => p.extrude.clone(),
        None if !moments || shape.len() >= 256 => ExtrudePlan::detect(shape, gs, ctx, lo, hi, until).map(Arc::new),
        None => None,
    };
    // Detect extruded layers before replacing time expressions with rounded intervals.
    let shape = &at_moment(shape, ctx);
    let orig_about = extrude.as_ref().map_or_else(|| about(lo, hi), |p| p.orig_about);
    let q = Integrals { shape, gs, moments, tight_moments, skip_est, about: orig_about, ctx, n };
    let b: [I; 3] = std::array::from_fn(|k| I::new(lo[k], hi[k]));
    let done = |sums: Vec<f64>, lo: Vec<f64>, hi: Vec<f64>, res: f64, boxes: usize, why: Option<String>, moved: Vec<f64>| Measured {
        about: orig_about,
        moved,
        sampled: None,
        sums,
        lo,
        hi,
        res,
        boxes,
        settled: why.is_none(),
        why,
    };
    let fast_region = !moments && matches!(until, Until::Accuracy(a) if a >= 0.01);
    let side = crate::query::max_extent(lo, hi);
    let test_slab = |tape: &Arc<Tape>, bx: [I; 3], keep_ratio: f64, slab: u8, light_region: bool| -> Option<Tested> {
        let mut t = q.test_with(tape, bx, keep_ratio, fast_region, light_region)?;
        if slab != u8::MAX
            && let Some(plan) = &extrude
            && let Some(sc) = plan.slabs[slab as usize].scale
        {
            t.share = sc.scale_share(moments, n, &t.share);
        }
        Some(t)
    };
    let firsts: Vec<usize> = (0..gs.len()).map(|i| q.first_slot(i)).collect();
    let ordered: Vec<usize> =
        firsts.iter().copied().chain(if moments && gs.len() == 1 && gs[0].is_none() { Some(0) } else { None }).chain(if moments && !gs.is_empty() { 4..7 } else { 0..0 }).collect();
    let bounds = |s: &[f64], k: usize, terms: f64| {
        let ends = (s[n + k], s[2 * n + k]);
        if tight_moments {
            ends
        } else {
            let slack = terms * f64::EPSILON * (ends.0.abs() + ends.1.abs());
            (ends.0 - slack, ends.1 + slack)
        }
    };
    let ctx_arc = Arc::new(ctx.clone());
    let finest = match until {
        Until::Res(r) => r,
        Until::Accuracy(_) | Until::Moments(_) => 0.0,
    };
    let Paused { mut s, mut open, mut settled, mut open_bytes, mut marks, mut moment_marks, mut mark, mut last, mut kept_share, extrude: _, scale } = match resumed {
        Some(p) => p,
        None => {
            if n == 0 {
                return (done(vec![], vec![], vec![], side, 1, None, vec![]), None);
            }
            let init_roots: Vec<(u8, [I; 3], Tested)> = match &extrude {
                Some(plan) => plan
                    .slabs
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, sl)| {
                        let sb: [I; 3] = std::array::from_fn(|k| I::new(sl.lo[k], sl.hi[k]));
                        test_slab(q.shape, sb, SOFT_TAPE_RATIO, idx as u8, false).map(|t| (idx as u8, sb, t))
                    })
                    .collect(),
                None => match q.test_with(q.shape, b, SOFT_TAPE_RATIO, fast_region, false) {
                    Some(t) => vec![(u8::MAX, b, t)],
                    None => Vec::new(),
                },
            };
            if init_roots.is_empty() {
                return (done(vec![0.0; n], vec![0.0; n], vec![0.0; n], side, 1, None, vec![0.0; n]), None);
            }
            let mut scale = vec![0.0; n];
            for (_, _, t) in &init_roots {
                for k in 0..n {
                    scale[k] += t.share[n + k].abs().max(t.share[2 * n + k].abs());
                }
            }
            let (mut settled, mut open, mut open_bytes) = (vec![0.0; 3 * n], vec![0.0; 3 * n], 0usize);
            let mut starts = Vec::with_capacity(init_roots.len());
            for (slab, sb, t) in init_roots {
                let first = place_tested(t, slab, n, tight_moments, &ordered, &scale, &mut open, &mut settled, &mut open_bytes);
                starts.push((Node { b: sb, ctx: ctx_arc.clone(), state: Held { tape: shape.clone(), share: Arc::from(vec![]), has_est: true, slab } }, first));
            }
            let s = search::Search::start(starts, Precision { finest, splits: 0, maps: true, closing: false });
            Paused { s, open, settled, open_bytes, marks: Vec::new(), moment_marks: Vec::new(), mark: MARK, last: None, kept_share: None, extrude: extrude.clone(), scale }
        }
    };
    let reached = |open: &[f64], settled: &[f64], a: f64| -> (f64, f64) {
        let at = |k: usize| (open[k] + settled[k], open[n + k] + settled[n + k], open[2 * n + k] + settled[2 * n + k]);
        let share = |k: usize, scale: f64| {
            let (est, l, h) = at(k);
            (est - l).max(h - est) / (a * scale)
        };
        let moment = match moments && !gs.is_empty() {
            true => moment_share(a, at),
            false => firsts[1.min(firsts.len())..].iter().filter(|&&k| scale[k] > 0.0).map(|&k| share(k, scale[k])).fold(0.0, f64::max),
        };
        let first = if skip_est {
            let (est, l, h) = at(0);
            if l == h {
                0.0
            } else if l.signum() == h.signum() {
                let least = l.abs().min(h.abs());
                if least > 0.0 { (est - l).max(h - est) / (a * least * (1.0 - 1e-9)) } else { f64::INFINITY }
            } else {
                f64::INFINITY
            }
        } else {
            share(0, at(0).0.abs())
        };
        (first, moment)
    };
    let mut why = None;
    let mut reached_it = false;
    let mut needs_moments = false;
    let excess = |open: &[f64], settled: &[f64]| match until {
        Until::Accuracy(a) | Until::Moments(a) => over_room(open[n] + settled[n], open[2 * n] + settled[2 * n], a),
        Until::Res(_) => None,
    };
    loop {
        let (first, others) = match until {
            Until::Accuracy(a) | Until::Moments(a) => reached(&open, &settled, a),
            Until::Res(_) => (f64::INFINITY, 0.0),
        };
        let moment = if matches!(until, Until::Accuracy(_)) && moments { 0.0 } else { others };
        if first <= 1.0 && moment <= 1.0 {
            reached_it = true;
            needs_moments = others > 1.0;
            break;
        }
        if let Until::Accuracy(a) | Until::Moments(a) = until
            && s.tested() >= mark
        {
            mark *= 2;
            let (est, l, h) = (open[0] + settled[0], open[n] + settled[n], open[2 * n] + settled[2 * n]);
            marks.push((s.tested(), (est - l).max(h - est), est));
            moment_marks.push((s.tested(), others * a, 1.0));
            if first > 1.0 && out_of_reach(&marks, a) {
                let mut total = settled.clone();
                s.left().for_each(|nd| add_final(&mut total, &nd.state.share, n, tight_moments));
                let (l, h): (Vec<f64>, Vec<f64>) = (0..n).map(|k| bounds(&total, k, s.tested() as f64 + 1.0)).unzip();
                drop(s);
                let m = cells::estimate(shape, gs, moments, ctx, lo, hi, a, (l, h));
                let k = (keeps && !crate::stop::reached()).then(|| Kept::Done(m.clone()));
                return (m, k);
            }
            if first <= 1.0 && out_of_reach(&moment_marks, a) {
                break;
            }
        }
        if s.tested() >= boxes {
            if first > 1.0 {
                why = Some(format!("after {boxes} boxes"));
            }
            break;
        }
        let mut most = (s.tested() / 16).clamp(search::BATCH, 1 << 16);
        // Near its end a round of tested / 16 boxes, each halved into up to eight, takes the search up to a quarter
        // past where it is done. Where the last round says the next could narrow the volume's bounds to the room
        // its accuracy leaves, it halves only the widest boxes that are expected to: their width times the share
        // halving takes off it, with a quarter to spare. A round that falls short is followed by another. The
        // volume's alone decides it, so a search for the moments goes as the volume's search did (and goes on from
        // it, paused) until the volume is had.
        let over = (first > 1.0).then(|| excess(&open, &settled)).flatten();
        if let (Some(over), Some((before, cut)), Some(share)) = (over, last, kept_share)
            && over > 0.0
            && share < 1.0
            && cut * most as f64 >= 0.5 * over * before as f64
        {
            let mut widths: Vec<f64> = s.left().map(|nd| nd.state.share[2 * n] - nd.state.share[n]).collect();
            let top = most.min(widths.len());
            if top > 0 && top < widths.len() {
                widths.select_nth_unstable_by(top - 1, |x, y| y.total_cmp(x));
            }
            widths.truncate(top);
            widths.sort_unstable_by(|x, y| y.total_cmp(x));
            let mut taken = 0.0;
            if let Some(k) = widths.iter().position(|w| {
                taken += w * (1.0 - share);
                taken >= 1.25 * over
            }) {
                most = most.min((k + 1).max(search::BATCH));
            }
        }
        let keep_ratio = if open_bytes < TAPE_BUDGET { SOFT_TAPE_RATIO } else { OWN_TAPE_AT_MOST };
        let light_region = (fast_region && s.tested() >= 512) || (moments && matches!(until, Until::Accuracy(a) | Until::Moments(a) if a >= 0.01) && s.tested() >= 4096);
        let (mut halved, mut halves) = (0.0, 0.0);
        let outcome = s.round_by(usize::MAX >> 4, most, |nodes| {
            let mut seen = HashSet::new();
            for nd in nodes {
                if seen.insert(Arc::as_ptr(&nd.state.share) as *const f64 as usize) {
                    add_scaled(&mut open, &nd.state.share, -1.0);
                    open_bytes = open_bytes.saturating_sub(nd.state.tape.bytes());
                    halved += nd.state.share[2 * n] - nd.state.share[n];
                }
            }
            let tested: Vec<(u8, Option<Tested>)> = nodes.par_iter().map(|nd| (nd.state.slab, test_slab(&nd.state.tape, nd.b, keep_ratio, nd.state.slab, light_region))).collect();
            halves = tested.iter().filter_map(|(_, t)| t.as_ref()).map(|t| t.share[2 * n] - t.share[n]).sum::<f64>();
            tested
                .into_iter()
                .map(|(slab, t)| t.map_or(Test::Settled, |t| place_tested(t, slab, n, tight_moments, &ordered, &scale, &mut open, &mut settled, &mut open_bytes)))
                .collect()
        });
        if halved > 0.0 && halves.is_finite() {
            kept_share = Some(halves / halved);
        }
        last = over.zip(excess(&open, &settled)).map(|(before, after)| (most, before - after));
        if let Some(o) = outcome {
            if let search::Outcome::Unknown(u) = o
                && u.stopped()
            {
                why = Some("the call's time limit passed".into());
            }
            break;
        }
    }
    let mut total = settled.clone();
    let mut terms = 1.0;
    let left: Vec<&Node<Held>> = s.left().collect();
    let per_axis = |b: [I; 3], step: f64| b.map(|x| (2.0 * (x.hi - x.lo) / step).ceil().max(2.0));
    let ks: Vec<[usize; 3]> = match until {
        Until::Accuracy(_) | Until::Moments(_) => {
            let k_for = |slab: u8, base: usize| -> [usize; 3] {
                if base == 1 {
                    [1; 3]
                } else if slab != u8::MAX
                    && let Some(plan) = &extrude
                    && plan.slabs[slab as usize].scale.is_some()
                {
                    std::array::from_fn(|a| if a == plan.axis { 1 } else { base })
                } else {
                    [base; 3]
                }
            };
            if moments || !all_none {
                left.iter().map(|nd| k_for(nd.state.slab, 4)).collect()
            } else {
                let total_w: f64 = left.iter().map(|nd| nd.state.share[2 * n] - nd.state.share[n]).sum();
                let hi_cut = 0.005 * total_w;
                let mid_cut = 0.0005 * total_w;
                left.iter()
                    .map(|nd| {
                        let w = nd.state.share[2 * n] - nd.state.share[n];
                        let base = if w > hi_cut {
                            4
                        } else if w > mid_cut {
                            2
                        } else {
                            1
                        };
                        k_for(nd.state.slab, base)
                    })
                    .collect()
            }
        }
        Until::Res(r) => {
            let budget = 64.0 * left.len().max(1) as f64;
            let total = |step: f64| left.iter().map(|nd| per_axis(nd.b, step)).filter(|k| *k != [2.0; 3]).map(|k| k[0] * k[1] * k[2]).sum::<f64>();
            let mut step = r;
            while !(total(step) <= budget) {
                step *= 1.25;
            }
            left.iter().map(|nd| per_axis(nd.b, step).map(|k| k as usize)).collect()
        }
    };
    let finer: Vec<(Option<Vec<f64>>, Option<Vec<f64>>)> = left
        .par_iter()
        .zip(&ks)
        .map(|(nd, &k)| {
            let tight = skip_est
                && (0..n).all(|j| {
                    let (l, h) = (nd.state.share[n + j], nd.state.share[2 * n + j]);
                    h - l <= 1e-12 * l.abs().max(h.abs())
                });
            if tight {
                (None, None)
            } else {
                let (base, fine) = q.surface_and_finer(&nd.state.tape, nd.b, !nd.state.has_est, k);
                if nd.state.slab != u8::MAX
                    && let Some(plan) = &extrude
                    && let Some(sc) = plan.slabs[nd.state.slab as usize].scale
                {
                    (base.map(|e| sc.scale_est(moments, &e)), fine.map(|e| sc.scale_est(moments, &e)))
                } else {
                    (base, fine)
                }
            }
        })
        .collect();
    let mut moved = vec![0.0; n];
    for (nd, (base, f)) in left.iter().zip(finer) {
        add_final(&mut total, &nd.state.share, n, tight_moments);
        terms += 1.0;
        if let Some(b_est) = base {
            for k in 0..n {
                let est = b_est[k].clamp(nd.state.share[n + k], nd.state.share[2 * n + k]);
                total[k] += est - nd.state.share[k];
                if let Some(e) = &f {
                    let change = e[k].clamp(nd.state.share[n + k], nd.state.share[2 * n + k]) - est;
                    total[k] += change;
                    moved[k] += 2.0 * change.abs();
                }
            }
        } else if let Some(e) = f {
            for k in 0..n {
                let est = e[k].clamp(nd.state.share[n + k], nd.state.share[2 * n + k]);
                let change = est - nd.state.share[k];
                total[k] += change;
                if nd.state.has_est {
                    moved[k] += 2.0 * change.abs();
                }
            }
        }
    }
    let (lo, hi): (Vec<f64>, Vec<f64>) = (0..n).map(|k| bounds(&total, k, terms + s.tested() as f64)).unzip();
    let mut sums: Vec<f64> = (0..n).map(|k| total[k].clamp(lo[k], hi[k])).collect();
    // The search ended at its accuracy by its own estimate; the last, finer one is held to it too: within the
    // accuracy of every value the bounds leave, where there is such a value.
    if let (true, Until::Accuracy(a) | Until::Moments(a)) = (reached_it, until) {
        let clamp_with = |sums: &mut [f64], k: usize| {
            let room = a * lo[k].abs().min(hi[k].abs());
            if hi[k] - room <= lo[k] + room {
                sums[k] = sums[k].clamp(hi[k] - room, lo[k] + room);
            }
        };
        for &k in &firsts {
            clamp_with(&mut sums, k);
        }
        // Finer sampling can move a moment too close to one end of its bounds. If that
        // loses the accuracy the search reached, keep its estimate as a whole. Moving
        // one square without its mixed products can give a thin part negative inertia.
        if moments && !needs_moments {
            let fits = |m: &[f64]| (m[0] - lo[0]).max(hi[0] - m[0]) <= a * m[0].abs() && moment_share(a, |k| (m[k], lo[k], hi[k])) <= 1.0;
            if !fits(&sums) {
                let mut found: [f64; N_MOMENTS] = std::array::from_fn(|k| (open[k] + settled[k]).clamp(lo[k], hi[k]));
                clamp_with(&mut found, 0);
                if fits(&found) {
                    sums[..N_MOMENTS].copy_from_slice(&found);
                }
            }
        }
    }
    let res = s.res().min(side);
    let boxes = s.tested() + 1;
    let error = (sums[0] - lo[0]).max(hi[0] - sums[0]);
    // A mass search can be kept for a later request for moments. Check the
    // final bounds here too, including when the search ran out of boxes.
    if let Until::Moments(a) | Until::Accuracy(a) = until
        && moments
        && !needs_moments
    {
        needs_moments = moment_share(a, |k| (sums[k], lo[k], hi[k])) > 1.0;
    }
    let why = match until {
        Until::Accuracy(a) | Until::Moments(a) if error > a * sums[0].abs() => {
            Some(format!("it may be {:.2}% from its estimate, {}", 100.0 * error / sums[0].abs(), why.as_deref().unwrap_or("its bounds no tighter")))
        }
        Until::Moments(a) if needs_moments && why.is_none() => Some(format!("the bounds on the moments did not reach the requested {}% accuracy", 100.0 * a)),
        _ => why,
    };
    let m = done(sums, lo, hi, res, boxes, why, moved);
    let k = (keeps && !crate::stop::reached()).then(|| {
        if needs_moments { Kept::Paused(Paused { s, open, settled, open_bytes, marks, moment_marks, mark, last, kept_share, extrude, scale }) } else { Kept::Done(m.clone()) }
    });
    (m, k)
}

/// The largest share of the allowed error. First and mixed moments can vanish
/// by symmetry, so use the geometric mean of the corresponding even moments.
fn moment_share(a: f64, at: impl Fn(usize) -> (f64, f64, f64)) -> f64 {
    let share = |k, scale| {
        let (est, l, h) = at(k);
        (est - l).max(h - est) / (a * scale)
    };
    let size = |k| at(k).0.abs();
    (4..7)
        .map(|k| share(k, size(k)))
        .chain((1..4).map(|k| share(k, size(0).sqrt() * size(k + 3).sqrt())))
        .chain([(7, 4, 5), (8, 5, 6), (9, 6, 4)].map(|(k, i, j)| share(k, size(i).sqrt() * size(j).sqrt())))
        .fold(0.0, f64::max)
}

/// How much wider the bounds `[l, h]` are than leaves room for an estimate within `a` of every value they hold: at
/// least as much as they must narrow by before the search's own estimate is within `a` of each. None where they hold
/// 0, where no share of the value is room.
fn over_room(l: f64, h: f64, a: f64) -> Option<f64> {
    let least = l.abs().min(h.abs());
    (l.signum() == h.signum() && least > 0.0).then_some((h - l) - 2.0 * a * least)
}

pub(super) fn out_of_reach(marks: &[(usize, f64, f64)], a: f64) -> bool {
    let rate = |(t0, e0, _): (usize, f64, f64), (t1, e1, _): (usize, f64, f64)| (e0 / e1).ln() / (t1 as f64 / t0 as f64).ln();
    let needed = |m0, m1: (usize, f64, f64)| {
        let r = rate(m0, m1);
        if r > 0.0 { m1.0 as f64 * (m1.1 / (a * m1.2.abs())).powf(1.0 / r) } else { f64::INFINITY }
    };
    let [.., m0, m1, m2] = *marks else { return false };
    let over = |m0, m1| needed(m0, m1) > PROOF as f64;
    over(m0, m1) && over(m1, m2) && (!(rate(m1, m2) > rate(m0, m1)) || matches!(*marks, [.., m, _, _, _] if over(m, m0)))
}
