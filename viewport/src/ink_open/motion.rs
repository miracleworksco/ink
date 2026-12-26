use super::bodies::reads_t_any;
use super::cache::{self, Keyed};
use super::program::Program;
use super::{IDENTITY, OpenCtx, V, corner};
use crate::motion::Table;
use crate::scene::Instance;
use ink::eval::{Ctx, eval_point, eval_points_many, eval_times_many};
use ink::tape::Tape;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

const ASKED: f64 = 0.381_966_011_250_105_2;

pub(super) type Xfs = Vec<[f64; 12]>;

#[derive(Default)]
pub(super) struct Unsolved {
    pub(super) times: Vec<f64>,
    first: Option<String>,
    /// The first moment a number read is refused, and why.
    refused: Option<(f64, String)>,
    /// The values the open gives the params (`Options::params`), at every moment as at the first.
    params: Vec<(String, ink::lang::Given)>,
}

impl Unsolved {
    pub(super) fn given(params: &[(String, ink::lang::Given)]) -> Unsolved {
        Unsolved { params: params.to_vec(), ..Unsolved::default() }
    }

    /// The numbers at `t` for who reads `roots`; the start's where a solve fails.
    pub(super) fn ctx(&mut self, doc: &ink::lang::Doc, roots: &[ink::graph::NodeId], t: f64, ctx0: &Ctx) -> Ctx {
        let posed = doc.pose(&self.params, t).and_then(|pose| pose.solved().map_err(|e| e.message));
        let read = posed.map(|pose| pose.each(doc, &[roots.to_vec()]));
        if let Ok((_, why)) = &read
            && let Some(e) = &why[0]
        {
            self.refused.get_or_insert_with(|| (t, e.message.clone()));
        }
        read.map(|(ctx, _)| ctx).unwrap_or_else(|e| {
            self.times.push(t);
            self.first.get_or_insert_with(|| e.to_string());
            ctx0.clone()
        })
    }

    pub(super) fn note(&self, what: &str) -> Option<String> {
        if let Some((t, why)) = self.refused.as_ref().filter(|_| self.first.is_none()) {
            return Some(format!("{what}: a value one reads is not available at t = {t}: {why}. What is drawn of it then is not its shape or place"));
        }
        let (n, first) = (self.times.len(), self.first.as_deref()?);
        let at = self.times.iter().fold(f64::INFINITY, |a, &t| a.min(t));
        Some(format!("{what}: the kernel's solve failed at {n} moment{} (the first at t = {at}: {first}); drawn there as at the motion's start", if n == 1 { "" } else { "s" }))
    }
}

pub(super) fn solved_on_t(
    doc: &mut ink::lang::Doc,
    root: ink::graph::NodeId,
    moments: &mut Option<Vec<(f64, Ctx)>>,
    ctx0: &Ctx,
    window_ends: &[f64],
    unsolved: &mut Unsolved,
) -> ink::graph::NodeId {
    use ink::graph::{BinOp, Var};
    let mut owned: Vec<usize> = doc.solves_read(&[root]).into_iter().filter(|&i| doc.solves[i].on_t).flat_map(|i| doc.solves[i].owns.clone()).collect();
    owned.sort_unstable();
    owned.dedup();
    if owned.is_empty() || window_ends[1] <= window_ends[0] {
        return root;
    }
    let at = moments.get_or_insert_with(|| {
        let mut times: Vec<_> = window_ends
            .windows(2)
            .flat_map(|ends| {
                let (a, b) = (ends[0], ends[1]);
                let mid = a.midpoint(b);
                [a, a.midpoint(mid), mid, mid.midpoint(b)]
            })
            .chain(window_ends.last().copied())
            .collect();
        times.dedup();
        times.into_iter().map(|t| (t, if t == ctx0.t { ctx0.clone() } else { unsolved.ctx(doc, &[root], t, ctx0) })).collect()
    });
    let g = &mut doc.g;
    let t = g.var(Var::T);
    fn lines(g: &mut ink::graph::Graph, t: ink::graph::NodeId, at: &[(f64, f64)], i: usize, j: usize) -> ink::graph::NodeId {
        if j == i + 1 {
            let ((a, va), (b, vb)) = (at[i], at[j]);
            let (start, end) = (g.constant(va), g.constant(vb));
            if start == end {
                return start;
            }
            let (ta, span) = (g.constant(a), g.constant(b - a));
            let (zero, one) = (g.constant(0.0), g.constant(1.0));
            let dt = g.bin(BinOp::Sub, t, ta);
            let u = g.bin(BinOp::Div, dt, span);
            let u = g.bin(BinOp::Max, u, zero);
            let u = g.bin(BinOp::Min, u, one);
            let from_start = g.bin(BinOp::Sub, one, u);
            let left = g.bin(BinOp::Mul, from_start, start);
            let right = g.bin(BinOp::Mul, u, end);
            let blend = g.bin(BinOp::Add, left, right);
            let (lo, hi) = (g.constant(va.min(vb)), g.constant(va.max(vb)));
            let blend = g.bin(BinOp::Max, blend, lo);
            return g.bin(BinOp::Min, blend, hi);
        }
        let m = (i + j) / 2;
        let (lo, hi) = (lines(g, t, at, i, m), lines(g, t, at, m, j));
        let tm = g.constant(at[m].0);
        let cond = g.bin(BinOp::Sub, t, tm);
        g.select(cond, lo, hi)
    }
    let map: Vec<(Var, ink::graph::NodeId)> = owned
        .into_iter()
        .map(|k| {
            let line: Vec<(f64, f64)> = at.iter().map(|(t, c)| (*t, c.params.get(k).copied().unwrap_or(f64::NAN))).collect();
            (Var::Param(k as u32), lines(g, t, &line, 0, line.len() - 1))
        })
        .collect();
    g.subst(root, &map)
}

/// A param swept as the timeline (`Options::sweep`): each root reads `Sweep::value(t)` in the
/// param's place and the moment held in t's, both at once (`Graph::subst`).
pub(super) struct Swept(Vec<(ink::graph::Var, ink::graph::NodeId)>);

impl Swept {
    /// The param swept, by index: a sweep of no param, or beyond its limits, is refused.
    pub(super) fn within(doc: &ink::lang::Doc, s: &super::Sweep) -> Result<usize, String> {
        let name = &s.name;
        let k = doc.param_index(name).ok_or_else(|| format!("sweep: '{name}' is no number param of this file"))?;
        if !(s.lo.is_finite() && s.hi.is_finite() && s.lo < s.hi && s.t.is_finite()) {
            return Err(format!("sweep: '{name}' sweeps from {} to {} at t = {}: finite, lo < hi", s.lo, s.hi, s.t));
        }
        if let Some(&(lo, hi)) = doc.param_limits.get(&k)
            && !(lo <= s.lo && s.hi <= hi)
        {
            return Err(format!("sweep: '{name}' is (limits {lo} {hi}): it sweeps within them, not {} to {}", s.lo, s.hi));
        }
        Ok(k)
    }

    pub(super) fn prepare(
        doc: &mut ink::lang::Doc,
        s: &super::Sweep,
        target: Option<&str>,
        items: &[ink::lang::Item],
        params: &[(String, ink::lang::Given)],
        wires_follow: bool,
    ) -> Result<(Swept, Ctx), String> {
        use ink::graph::{BinOp, Var};
        use ink::lang::Live;
        let name = &s.name;
        let k = Self::within(doc, s)?;
        // (What is drawn along its live arcs does not keep a param to its value at load, as its still shape does.)
        let mut live = if wires_follow { doc.live_with_wires(target) } else { target.and_then(|name| doc.live_in(name)).unwrap_or_else(|| doc.live()) };
        match live.swap_remove(k) {
            (Live::Sweep, _) => {}
            (Live::Rebuild, why) => return Err(format!("sweep: '{name}' is read at load ({}): a reload with its value draws it", why.unwrap_or_default())),
            (class, _) => return Err(format!("sweep: '{name}' changes no shape, paint or placement drawn (it is {})", class.name())),
        }
        let paints = |it: &ink::lang::Item| ink::lang::look::Look::of(&it.attrs).channels().into_iter().flatten();
        let placements = |it: &ink::lang::Item| it.instance.iter().flat_map(|(_, x)| x.r.iter().flatten().chain(&x.t).copied()).collect::<Vec<_>>();
        let roots: Vec<_> = items.iter().flat_map(|it| std::iter::once(it.shape).chain(paints(it)).chain(placements(it))).collect();
        // An instance path or a field has no named drawing for live_in. Check the selected roots.
        if target.is_none() && !doc.params_read(&roots).contains(&k) {
            return Err(format!("sweep: '{name}' changes no shape, paint or placement drawn"));
        }
        if doc.solves_read(&roots).iter().any(|&i| doc.solves[i].on_t) {
            return Err(format!("sweep: a solve on t reads what is drawn, so t cannot be '{name}': a reload with its value draws it"));
        }
        let ctx = doc.pose(params, s.t).and_then(|pose| pose.reading(doc, &roots).map_err(|e| e.message)).map_err(|e| format!("sweep: {e}"))?;
        // Prove the original expressions at held file time, before t becomes the playhead.
        // The kernel checks directions globally, but ranged magnitudes only for supplied
        // fields. Include the whole document, as ctx does at a point (e.g. density off-screen).
        let scope = ctx.with_band(k as u32, (s.lo, s.hi));
        doc.check_conditions(&scope, None, &[], false, None).map_err(|e| format!("sweep: {}", e.message))?;
        let fields: Vec<_> = (0..doc.g.nodes.len() as u32).collect();
        doc.check_conditions(&scope, None, &[], false, Some(&fields)).map_err(|e| format!("sweep: {}", e.message))?;
        let g = &mut doc.g;
        let (t, one, lo, hi) = (g.var(Var::T), g.constant(1.0), g.constant(s.lo), g.constant(s.hi));
        let rest = g.bin(BinOp::Sub, one, t);
        let (from, to) = (g.bin(BinOp::Mul, lo, rest), g.bin(BinOp::Mul, hi, t));
        let value = g.bin(BinOp::Add, from, to);
        let held = g.constant(s.t);
        Ok((Swept(vec![(Var::Param(k as u32), value), (Var::T, held)]), ctx))
    }

    pub(super) fn root(&self, doc: &mut ink::lang::Doc, n: ink::graph::NodeId) -> ink::graph::NodeId {
        doc.g.subst(n, &self.0)
    }

    /// Each item's shape and placement, swept.
    pub(super) fn items(&self, doc: &mut ink::lang::Doc, items: &mut [ink::lang::Item]) {
        for it in items {
            it.shape = self.root(doc, it.shape);
            if let Some((_, x)) = &mut it.instance {
                for n in x.r.iter_mut().flatten().chain(&mut x.t) {
                    *n = self.root(doc, *n);
                }
            }
        }
    }
}

pub(super) fn with_span(ctx: &Ctx, a: f64, b: f64) -> Ctx {
    let mut c = ctx.clone();
    c.t = a.midpoint(b);
    c.t_span = if a == b { None } else { Some((a, b)) };
    c
}

pub(super) fn initial_times(t0: f64, t1: f64, n: usize) -> Vec<f64> {
    (0..=n)
        .map(|k| match k {
            0 => t0,
            k if k == n => t1,
            _ => t0 + (t1 - t0) * k as f64 / n as f64,
        })
        .collect()
}

#[allow(clippy::type_complexity)]
#[cfg(test)]
pub(super) fn table_moments(
    times: Vec<f64>,
    within: f64,
    seconds: f64,
    began: Instant,
    at: &dyn Fn(f64) -> (Xfs, bool),
    off: &dyn Fn(&[[f64; 12]], &[[f64; 12]], f64, &[[f64; 12]]) -> f64,
) -> (Vec<f64>, Vec<Arc<Xfs>>, (f64, usize)) {
    let (times, xfs, err, _) = table_moments_tracked(times, within, &|_| seconds > 0.0 && began.elapsed().as_secs_f64() > seconds, at, off);
    (times, xfs, err)
}

#[allow(clippy::type_complexity)]
fn table_moments_tracked(
    mut times: Vec<f64>,
    within: f64,
    out_of_time: &dyn Fn(usize) -> bool,
    at: &dyn Fn(f64) -> (Xfs, bool),
    off: &dyn Fn(&[[f64; 12]], &[[f64; 12]], f64, &[[f64; 12]]) -> f64,
) -> (Vec<f64>, Vec<Arc<Xfs>>, (f64, usize), bool) {
    #[derive(Clone, Copy, PartialEq)]
    enum Span {
        Ask,
        Within(f64),
        Unsolved,
    }
    let n = times.len() - 1;
    // Even very close switch keys deserve a probe. Apply the minimum
    // spacing to refinement, not to the first measurement of a seed span.
    let min_span = (times[n] - times[0]) * 1e-6;
    let mut first = true;
    let initial: Vec<(Xfs, bool)> = times.iter().map(|&t| at(t)).collect();
    let mut xfs: Vec<Arc<Xfs>> = initial.iter().map(|(x, _)| Arc::new(x.clone())).collect();
    let mut measured: Vec<Span> = (0..n).map(|k| if initial[k].1 && initial[k + 1].1 { Span::Ask } else { Span::Unsolved }).collect();
    loop {
        let (mut nt, mut nx, mut nm) = (vec![times[0]], vec![xfs[0].clone()], Vec::new());
        let (mut halved, mut unchecked) = (0, 0usize);
        for k in 0..times.len() - 1 {
            let (a, b) = (times[k], times[k + 1]);
            if measured[k] == Span::Ask && (first || b - a > min_span) {
                let m = a + (b - a) * ASKED;
                if a < m && m < b {
                    if out_of_time(times.len()) {
                        unchecked += 1;
                    } else {
                        let (x, solved) = at(m);
                        match solved.then(|| off(&xfs[k], &xfs[k + 1], ASKED, &x)) {
                            None => measured[k] = Span::Unsolved,
                            Some(e) if e > within => {
                                nt.push(m);
                                nx.push(Arc::new(x));
                                nm.push(Span::Ask);
                                halved += 1;
                            }
                            Some(e) => measured[k] = Span::Within(e),
                        }
                    }
                }
            }
            nt.push(b);
            nx.push(xfs[k + 1].clone());
            nm.push(measured[k]);
        }
        first = false;
        (times, xfs, measured) = (nt, nx, nm);
        if halved == 0 || unchecked > 0 {
            let left = measured.iter().enumerate().filter(|&(k, m)| times[k + 1] > times[k] && !matches!(m, Span::Within(_))).count();
            let worst = measured.iter().fold(0f64, |w, m| if let Span::Within(e) = m { w.max(*e) } else { w });
            return (times, xfs, (worst, left), unchecked > 0);
        }
    }
}

/// Parallel, SIMD-batched version of `table_moments` when `on-t` solving is absent:
/// evaluates all `Span::Ask` midpoints in a round in 64-lane `eval_times_many` batches across rayon
/// threads, producing bit-identical moments and sampled errors.
#[allow(clippy::type_complexity)]
pub(super) fn table_moments_par(
    mut times: Vec<f64>,
    within: f64,
    out_of_time: &(dyn Fn(usize) -> bool + Sync),
    at_batch: &(dyn Fn(&[f64]) -> Vec<Xfs> + Sync),
    off: &(dyn Fn(&[[f64; 12]], &[[f64; 12]], f64, &[[f64; 12]]) -> f64 + Sync),
) -> (Vec<f64>, Vec<Arc<Xfs>>, (f64, usize), bool) {
    #[derive(Clone, Copy, PartialEq)]
    enum Span {
        Ask,
        Within(f64),
    }
    let n = times.len() - 1;
    // Even very close switch keys deserve a probe. Apply the minimum
    // spacing to refinement, not to the first measurement of a seed span.
    let min_span = (times[n] - times[0]) * 1e-6;
    let mut first = true;
    let mut xfs: Vec<Arc<Xfs>> = at_batch(&times).into_iter().map(Arc::new).collect();
    // Match the kernel's 4096-point work units, counting eight corners per moving group.
    // Small rounds stay on the caller so a busy pool can't consume the motion budget.
    let corners_per_batch = ink::eval::L * 8 * xfs[0].len().max(1);
    let min_batches = 4096usize.div_ceil(corners_per_batch);
    let mut measured: Vec<Span> = vec![Span::Ask; n];
    let timed_out = AtomicBool::new(false);
    let summarize = |times: &[f64], measured: &[Span]| {
        let left = measured.iter().enumerate().filter(|&(k, m)| times[k + 1] > times[k] && !matches!(m, Span::Within(_))).count();
        let worst = measured.iter().fold(0f64, |w, m| if let Span::Within(e) = m { w.max(*e) } else { w });
        (worst, left)
    };
    loop {
        let len = times.len() - 1;
        let mut asks: Vec<(usize, f64)> = Vec::new();
        for k in 0..len {
            let (a, b) = (times[k], times[k + 1]);
            if measured[k] != Span::Ask || (!first && b - a <= min_span) {
                continue;
            }
            let m = a + (b - a) * ASKED;
            if a < m && m < b {
                asks.push((k, m));
            }
        }
        if asks.is_empty() {
            let err = summarize(&times, &measured);
            return (times, xfs, err, false);
        }
        let chunk_res: Vec<Vec<(usize, f64, Option<(Arc<Xfs>, Span)>)>> = asks
            .par_chunks(ink::eval::L)
            .with_min_len(min_batches)
            .map(|chunk| {
                if timed_out.load(Ordering::Relaxed) || out_of_time(len) {
                    timed_out.store(true, Ordering::Relaxed);
                    return chunk.iter().map(|&(k, m)| (k, m, None)).collect();
                }
                let ts: Vec<f64> = chunk.iter().map(|&(_, m)| m).collect();
                let xs = at_batch(&ts);
                chunk
                    .iter()
                    .zip(xs)
                    .map(|(&(k, m), x)| {
                        let e = off(&xfs[k], &xfs[k + 1], ASKED, &x);
                        let span = if e > within { Span::Ask } else { Span::Within(e) };
                        (k, m, Some((Arc::new(x), span)))
                    })
                    .collect()
            })
            .collect();
        let mut results: Vec<Option<(f64, Option<(Arc<Xfs>, Span)>)>> = vec![None; len];
        for batch in chunk_res {
            for (k, m, r) in batch {
                results[k] = Some((m, r));
            }
        }
        let (mut nt, mut nx, mut nm) = (Vec::with_capacity(times.len() * 2), Vec::with_capacity(xfs.len() * 2), Vec::with_capacity(len * 2));
        nt.push(times[0]);
        nx.push(xfs[0].clone());
        let (mut halved, mut unchecked) = (0usize, 0usize);
        for (k, r) in results.into_iter().enumerate() {
            match r {
                Some((_, None)) => {
                    unchecked += 1;
                    nm.push(measured[k]);
                }
                Some((m, Some((mx, Span::Ask)))) => {
                    nt.push(m);
                    nx.push(mx);
                    nm.push(Span::Ask);
                    nm.push(Span::Ask);
                    halved += 1;
                }
                Some((_, Some((_, s)))) => nm.push(s),
                None => nm.push(measured[k]),
            }
            nt.push(times[k + 1]);
            nx.push(xfs[k + 1].clone());
        }
        first = false;
        (times, xfs, measured) = (nt, nx, nm);
        if halved == 0 || unchecked > 0 {
            let err = summarize(&times, &measured);
            return (times, xfs, err, unchecked > 0);
        }
    }
}

pub(super) struct MotionPrep {
    group_tuples: Vec<[usize; 12]>,
    /// The nodes `merged` gives.
    read: Vec<ink::graph::NodeId>,
    group_members: Vec<Vec<usize>>,
    group_bounds: Vec<(V, V)>,
    const_vals: Vec<f64>,
    dyn_slot: Vec<Option<usize>>,
    n_dyn: usize,
    merged: Tape,
}

pub(super) struct MotionInputs {
    moving: usize,
    pub(super) has_on_t_solve: bool,
    pub(super) motion_key: Option<cache::Key>,
    pub(super) kept_motion: Option<Arc<cache::Motion>>,
    pub(super) prep: Option<MotionPrep>,
}

/// Each placement's scalars, read once (`place`): all the motion needs of the document but
/// its bodies' bounds (`motion_inputs`), which a progressive open may settle later.
pub(super) struct Placing {
    slots: HashMap<ink::graph::NodeId, usize>,
    nodes: Vec<ink::graph::NodeId>,
    varying: Vec<bool>,
    moving: Vec<(usize, [usize; 12])>,
    const_vals: Vec<f64>,
    node_keys: Vec<cache::Key>,
    keyed: bool,
    has_on_t_solve: bool,
}

/// Where each placed instance starts, and what its motion is read from.
pub(super) fn place(doc: &ink::lang::Doc, placed: &[(u32, Option<ink::lang::Xf>)], cx: &OpenCtx) -> (Vec<Instance>, Placing) {
    let (ctx0, cache) = (&cx.ctx0, cx.cache);
    // Index each placement scalar once, in the same row order for the initial
    // transforms and the motion tracks. Only placed instances can move.
    let mut slots = HashMap::new();
    let mut nodes = Vec::new();
    let has_t_solves = doc.solves.iter().any(|s| s.on_t);
    let mut varying = Vec::new();
    let mut moving = Vec::new();
    let mut tuples = Vec::with_capacity(placed.len());
    for (i, &(_, x)) in placed.iter().enumerate() {
        let tuple = x.map(|x| {
            std::array::from_fn(|k| {
                let n = if k % 4 < 3 { x.r[k / 4][k % 4] } else { x.t[k / 4] };
                *slots.entry(n).or_insert_with(|| {
                    nodes.push(n);
                    varying.push(if has_t_solves { reads_t_any(doc, &[n]) } else { doc.g.depends_on_t(n) });
                    nodes.len() - 1
                })
            })
        });
        if let Some(t) = tuple
            && t.iter().any(|&j| varying[j])
        {
            moving.push((i, t));
        }
        tuples.push(tuple);
    }
    // A scalar's tape gives both its initial value and its part of the motion key.
    // Keep just the answers so a cache hit never needs all the tapes in memory together.
    let g = &doc.g;
    let keyed = cache.is_some() && !moving.is_empty();
    let (const_vals, node_keys): (Vec<_>, Vec<_>) = if keyed {
        nodes
            .par_iter()
            .map(|&n| {
                let tape = Tape::new(g, n);
                (eval_point(&tape, ctx0, [0.; 3]), Keyed::new("placement").program(&Program::from_tape(&tape, ctx0)).done())
            })
            .unzip()
    } else {
        (nodes.iter().map(|&n| eval_point(&Tape::new(g, n), ctx0, [0.; 3])).collect(), Vec::new())
    };
    let instances = placed
        .iter()
        .zip(tuples)
        .map(|(&(body, _), tuple)| {
            let xf = tuple.map_or(IDENTITY, |t| t.map(|i| const_vals[i]));
            Instance { body, xf: xf.map(|v| v as f32) }
        })
        .collect();
    let has_on_t_solve = has_t_solves && doc.solves_read(&nodes).iter().any(|&i| doc.solves[i].on_t);
    (instances, Placing { slots, nodes, varying, moving, const_vals, node_keys, keyed, has_on_t_solve })
}

/// The motion's inputs, once every body has the bounds it is drawn with (its key and group boxes read them).
pub(super) fn motion_inputs(
    doc: &ink::lang::Doc,
    p: Placing,
    placed: &[(u32, Option<ink::lang::Xf>)],
    reach: &dyn Fn(usize) -> (V, V),
    files: &[(std::path::PathBuf, Option<u128>)],
    cx: &OpenCtx,
) -> MotionInputs {
    let (o, ctx0, t0, t1, cache, generation) = (cx.o, &cx.ctx0, cx.t0, cx.t1, cx.cache, cx.generation);
    let Placing { slots, nodes, varying, moving, const_vals, node_keys, keyed, has_on_t_solve } = p;
    let g = &doc.g;
    let motion_key = keyed.then(|| {
        // Earlier tables can miss crossings where min and max shared a false bound.
        let mut h = Keyed::new("motion-events-v2");
        h.f64(t0).f64(t1).f64(o.within).f64(o.motion_seconds).f64(o.windows_per_s).u64(o.most_windows as u64).u64(placed.len() as u64);
        if has_on_t_solve {
            h.u64(cache::build()).f64s(&ctx0.params);
            // (Not `Doc::sources`: a solve may weigh a part by what another size of the file read, which is not among them.)
            let files: std::collections::BTreeSet<_> = files.iter().collect();
            h.u64(files.len() as u64);
            for (path, key) in files {
                h.bytes(path.as_os_str().as_encoded_bytes()).u64(key.is_some() as u64);
                key.iter().for_each(|k| _ = h.u64(*k as u64).u64((k >> 64) as u64));
            }
        }
        for (_, x) in placed {
            h.u64(x.is_some() as u64);
            for n in x.iter().flat_map(|x| x.r.iter().flatten().chain(&x.t)) {
                h.bytes(&node_keys[slots[n]]);
            }
        }
        for &(i, _) in &moving {
            let (lo, hi) = reach(i);
            h.u64(i as u64).f64s(&lo).f64s(&hi);
        }
        h.done()
    });
    let kept_motion = motion_key
        .and_then(|k| cache?.motion(&k, generation?))
        .filter(|m| m.table.check_count(placed.len()).is_ok() && m.table.group_xf.len() == m.table.n_frames() * m.table.groups.len());
    let prep = (!moving.is_empty() && kept_motion.is_none()).then(|| {
        let mut group_idx: HashMap<[usize; 12], usize> = HashMap::new();
        let mut group_tuples: Vec<[usize; 12]> = Vec::new();
        let mut group_members: Vec<Vec<usize>> = Vec::new();
        let mut group_bounds: Vec<(V, V)> = Vec::new();
        for &(i, tuple) in &moving {
            let (lo, hi) = reach(i);
            if let Some(&g) = group_idx.get(&tuple) {
                group_members[g].push(i);
                for j in 0..3 {
                    group_bounds[g].0[j] = group_bounds[g].0[j].min(lo[j]);
                    group_bounds[g].1[j] = group_bounds[g].1[j].max(hi[j]);
                }
            } else {
                group_idx.insert(tuple, group_tuples.len());
                group_tuples.push(tuple);
                group_members.push(vec![i]);
                group_bounds.push((lo, hi));
            }
        }
        // Only the moving groups need a track. Compile their varying entries together
        // so shared kinematics are visited once, just as they are evaluated once per moment.
        let mut dyn_slot = vec![None; nodes.len()];
        let mut dyn_ids = Vec::new();
        for &i in group_tuples.iter().flatten() {
            if dyn_slot[i].is_none() && (has_on_t_solve || varying[i]) {
                dyn_slot[i] = Some(dyn_ids.len());
                dyn_ids.push(nodes[i]);
            }
        }
        let merged = Tape::from_roots(g, &dyn_ids);
        MotionPrep { group_tuples, group_members, group_bounds, const_vals, dyn_slot, n_dyn: dyn_ids.len(), merged, read: dyn_ids }
    });
    MotionInputs { moving: moving.len(), has_on_t_solve, motion_key, kept_motion, prep }
}

fn eval_group_row(group_tuples: &[[usize; 12]], dyn_slot: &[Option<usize>], const_vals: &[f64], row: &[f64]) -> Xfs {
    group_tuples.iter().map(|p| p.map(|i| dyn_slot[i].map_or(const_vals[i], |k| row[k]))).collect()
}

#[derive(Clone)]
pub(super) struct BuiltMotion {
    pub(super) motion: Option<Table>,
    pub(super) motion_off: (f64, usize),
    pub(super) motion_kept: bool,
    pub(super) motion_s: f64,
    /// Not followed as finely as asked: there was no more time.
    pub(super) cut: bool,
}

/// As many as are worth more than the time a motion has when nothing goes on beside it.
const MANY_MOMENTS: usize = 50_000;

/// The fits a motion is worked out beside. What time it is given counts from their end: it may have waited for them.
#[derive(Default)]
pub(super) struct Beside {
    ended: std::sync::OnceLock<Instant>,
    given_up: AtomicBool,
}

impl Beside {
    /// The fits are over, or the motion is waited for now.
    pub(super) fn end(&self) {
        _ = self.ended.set(Instant::now());
    }

    /// Nobody waits for the motion any more, when this goes.
    pub(super) fn leave(&self) -> impl Drop + '_ {
        struct Leaving<'a>(&'a AtomicBool);
        impl Drop for Leaving<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        Leaving(&self.given_up)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_motion(
    inputs: MotionInputs,
    doc: Option<&ink::lang::Doc>,
    instances: &[Instance],
    preview_motion: bool,
    beside: Option<&Beside>,
    notes: &mut Vec<String>,
    cx: &OpenCtx,
) -> BuiltMotion {
    let (o, ctx0, cache, generation) = (cx.o, &cx.ctx0, cx.cache, cx.generation);
    let began = Instant::now();
    let mut motion_off = (0f64, 0usize);
    let mut cut = false;
    let MotionInputs { moving, has_on_t_solve, motion_key, kept_motion, prep } = inputs;
    let motion_kept = kept_motion.is_some();
    let computed = prep.map(|prep| {
        let MotionPrep { group_tuples, group_members, group_bounds, const_vals, dyn_slot, n_dyn, merged, read } = prep;
        thread_local! {
            static DYN_OUT: std::cell::RefCell<Vec<f64>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        let group_corners: Vec<[V; 8]> = group_bounds.into_iter().map(|(lo, hi)| std::array::from_fn(|k| corner(lo, hi, k))).collect();
        let apply = |x: &[f64; 12], p: &V| -> V { std::array::from_fn(|j| x[j * 4] * p[0] + x[j * 4 + 1] * p[1] + x[j * 4 + 2] * p[2] + x[j * 4 + 3]) };
        let off = |a: &[[f64; 12]], b: &[[f64; 12]], s: f64, truth: &[[f64; 12]]| -> f64 {
            let mut worst = 0f64;
            for (g, cs) in group_corners.iter().enumerate() {
                let x = crate::blend::blend(&a[g].map(|v| v as f32 as f64), &b[g].map(|v| v as f32 as f64), s).0;
                for c in cs {
                    let (p, q) = (apply(&x, c), apply(&truth[g], c));
                    worst = worst.max((0..3).map(|j| (p[j] - q[j]).powi(2)).sum::<f64>().sqrt());
                }
            }
            worst
        };
        let m_within = if preview_motion { o.within.max(2.0) } else { o.within };
        let m_seconds = if preview_motion { o.motion_seconds.min(0.25) } else { o.motion_seconds };
        // (Beside the fits it is given as long as they take, but for one of very many moments: a spindle's over minutes.)
        let out_of_time = |moments: usize| {
            let since = beside.filter(|_| moments < MANY_MOMENTS).map_or(Some(&began), |b| b.ended.get());
            cx.stopped() || beside.is_some_and(|b| b.given_up.load(Ordering::Relaxed)) || (m_seconds > 0. && since.is_some_and(|t| t.elapsed().as_secs_f64() > m_seconds))
        };
        let events_stopped = AtomicBool::new(false);
        let (knots, unchecked) = ink::motion::playback_events(&merged, &ctx0.params, (cx.t0, cx.t1), || {
            let stop = out_of_time(0);
            if stop {
                events_stopped.store(true, Ordering::Relaxed);
            }
            stop
        });
        let mut seeds = initial_times(cx.t0, cx.t1, 4);
        let len = cx.t1 - cx.t0;
        seeds.extend(ink::gltf::event_keys((cx.t0, cx.t1), len / ink::gltf::motion_intervals(len) as f64, &knots));
        seeds.sort_unstable_by(f64::total_cmp);
        seeds.dedup();
        let (times, group_xfs, failed_note, timed_out);
        if !has_on_t_solve {
            let at_batch = |ts: &[f64]| -> Vec<Xfs> {
                DYN_OUT.with(|cell| {
                    let mut dyn_v = cell.borrow_mut();
                    eval_times_many(&merged, ctx0, [0.; 3], ts, &mut dyn_v);
                    (0..ts.len()).map(|mi| eval_group_row(&group_tuples, &dyn_slot, &const_vals, &dyn_v[mi * n_dyn..(mi + 1) * n_dyn])).collect()
                })
            };
            (times, group_xfs, motion_off, timed_out) = table_moments_par(seeds, m_within, &out_of_time, &at_batch, &off);
            failed_note = None;
        } else {
            let doc = doc.unwrap();
            let failed = std::cell::RefCell::new(Unsolved::given(&cx.o.params));
            let at = |t: f64| -> (Xfs, bool) {
                let before = failed.borrow().times.len();
                let ctx = failed.borrow_mut().ctx(doc, &read, t, ctx0);
                let solved = failed.borrow().times.len() == before;
                let row = DYN_OUT.with(|cell| {
                    let mut dyn_v = cell.borrow_mut();
                    eval_points_many(&merged, &ctx, &[[0.; 3]], &mut dyn_v);
                    eval_group_row(&group_tuples, &dyn_slot, &const_vals, &dyn_v)
                });
                (row, solved)
            };
            (times, group_xfs, motion_off, timed_out) = table_moments_tracked(seeds, m_within, &out_of_time, &at, &off);
            failed_note = failed.into_inner().note("the motion table");
        }
        motion_off.1 += unchecked;
        let base_xf: Vec<[f32; 12]> = instances.iter().map(|i| i.xf).collect();
        // (Each placement tuple's track, column by column: never a dense moments x instances table.)
        let tracks: Vec<(Vec<usize>, Vec<[f32; 12]>)> =
            group_members.into_iter().enumerate().map(|(g, members)| (members, group_xfs.iter().map(|gx| gx[g].map(|v| v as f32)).collect())).collect();
        drop(group_xfs);
        let table = Table::from_tracks(times, base_xf, tracks);
        cut = timed_out || events_stopped.load(Ordering::Relaxed);
        match failed_note {
            Some(note) => notes.push(note),
            None if !preview_motion && !cut && !cx.stopped() => {
                if let (Some(c), Some(g), Some(k)) = (cache, generation, motion_key) {
                    c.keep_motion(k, g, Arc::new(cache::Motion { table: table.clone(), off: motion_off }));
                }
            }
            None => {}
        }
        table
    });
    let motion = match kept_motion {
        Some(m) => {
            motion_off = m.off;
            Some(m.table.clone())
        }
        None => computed,
    };
    let motion_s = began.elapsed().as_secs_f64();
    cx.phase.note(|| {
        format!(
            "motion detail: moving={} kept={} moments={} sampled_off=({:.4},{}) in {:.3} s",
            moving,
            motion_kept,
            motion.as_ref().map_or(0, |m| m.times.len()),
            motion_off.0,
            motion_off.1,
            motion_s
        )
    });
    cx.phase.mark("motion");
    BuiltMotion { motion, motion_off, motion_kept, motion_s, cut }
}

pub(super) fn expand_motion_bounds(motion: &Table, reach: &dyn Fn(usize) -> (V, V), scene_lo: &mut V, scene_hi: &mut V) {
    // Each rigid group's members' boxes, in its leader's frame, boxed again: one swept box per
    // group and moment rather than one per moving instance. (A frame a belt's path is made of is no body.)
    let (ng, n) = (motion.groups.len(), motion.n_instances());
    let group_corners: Vec<[V; 8]> = motion
        .groups
        .iter()
        .map(|g| {
            let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for (&i, rel) in g.members.iter().zip(&g.rel).filter(|(i, _)| **i < n) {
                let b = reach(i);
                let rel = rel.map(|v| v as f64);
                for c in 0..8 {
                    let p = corner(b.0, b.1, c);
                    for j in 0..3 {
                        let q = rel[j * 4] * p[0] + rel[j * 4 + 1] * p[1] + rel[j * 4 + 2] * p[2] + rel[j * 4 + 3];
                        if q.is_finite() {
                            (lo[j], hi[j]) = (lo[j].min(q), hi[j].max(q));
                        }
                    }
                }
            }
            std::array::from_fn(|c| corner(lo, hi, c))
        })
        .collect();
    // The pieces of a belt, where each moment has them: between two, one is where another was.
    let pieces: Vec<(usize, [V; 8])> = motion
        .trains
        .trains
        .iter()
        .flat_map(|t| &t.members)
        .map(|&(i, _)| {
            let b = reach(i);
            (i, std::array::from_fn(|c| corner(b.0, b.1, c)))
        })
        .collect();
    let nf = motion.n_frames();
    let (mlo, mhi) = (0..if ng == 0 { 0 } else { nf })
        .into_par_iter()
        .fold(
            || ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]),
            |(mut lo, mut hi), k| {
                let k1 = (k + 1).min(nf - 1);
                let at = if pieces.is_empty() { Vec::new() } else { motion.frame_xf(k) };
                for (i, corners) in &pieces {
                    for p in corners {
                        for j in 0..3 {
                            let q = (0..3).map(|c| at[*i][j * 4 + c] as f64 * p[c]).sum::<f64>() + at[*i][j * 4 + 3] as f64;
                            (lo[j], hi[j]) = (lo[j].min(q), hi[j].max(q));
                        }
                    }
                }
                for (g, corners) in group_corners.iter().enumerate().filter(|(_, c)| c[0][0].is_finite()) {
                    let (xa, xb) = (motion.group_xf[k * ng + g].map(|v| v as f64), motion.group_xf[k1 * ng + g].map(|v| v as f64));
                    crate::blend::expand_sweep(&xa, &xb, corners, &mut lo, &mut hi);
                }
                (lo, hi)
            },
        )
        .reduce(|| ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(a0, a1), (b0, b1)| (std::array::from_fn(|j| a0[j].min(b0[j])), std::array::from_fn(|j| a1[j].max(b1[j]))));
    for j in 0..3 {
        if mlo[j].is_finite() {
            scene_lo[j] = scene_lo[j].min(mlo[j]);
        }
        if mhi[j].is_finite() {
            scene_hi[j] = scene_hi[j].max(mhi[j]);
        }
    }
}
