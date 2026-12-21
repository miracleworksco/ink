use super::judging::{Judgement, Judging, Sent, beside, report};
use super::*;
use crate::claims::ClaimOptions;
use crate::motion::{self, Asked, Found, Search};
use crate::view::receive_before_stop;
use ink_core::tape::Tape;
use ink_kernel::query::{self, Verdict};
use ink_kernel::ranged::{self, Proof, ProofOptions};
use ink_kernel::stop::reached;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
enum ParamScope {
    Point(f64),
    Span(f64, f64),
}

fn param_scope(ctx: &Ctx, k: u32, include_derived_band: bool) -> Option<ParamScope> {
    let finite_span = |(lo, hi): (f64, f64)| (lo.is_finite() && hi.is_finite() && lo <= hi).then_some((lo, hi));
    match ctx.p_spans.iter().find(|s| s.k == k) {
        Some(s) => {
            let (s_lo, s_hi) = finite_span(s.span)?;
            let (lo, hi) = if include_derived_band && s.derived {
                let (b_lo, b_hi) = finite_span(s.band)?;
                (s_lo.min(b_lo), s_hi.max(b_hi))
            } else {
                (s_lo, s_hi)
            };
            Some(ParamScope::Span(lo, hi))
        }
        None => {
            let x = ctx.params.get(k as usize).copied()?;
            x.is_finite().then_some(ParamScope::Point(x))
        }
    }
}

fn params_within(doc: &crate::Doc, roots: &[u32], cur: &Ctx, planned: &Ctx) -> bool {
    let mut ks: Vec<usize> = doc.params_read(roots);
    for s in doc.solves_under(&ks) {
        ks.extend(&doc.solves[s].reads);
        ks.extend(&doc.solves[s].owns);
    }
    ks.sort_unstable();
    ks.dedup();
    ks.into_iter().all(|k| match (param_scope(planned, k as u32, false), param_scope(cur, k as u32, true)) {
        (Some(ParamScope::Point(p)), Some(ParamScope::Point(c))) => p == c,
        (Some(ParamScope::Span(p_lo, p_hi)), Some(ParamScope::Span(c_lo, c_hi))) => p_lo <= c_lo && c_lo <= c_hi && c_hi <= p_hi,
        _ => false,
    })
}

impl Plan {
    pub fn estimates(&self, v: &mut ModelView) -> serde_json::Map<String, serde_json::Value> {
        let mut out = serde_json::Map::new();
        for (k, &pair) in self.candidates.iter().enumerate().take_while(|_| !reached()).filter(|(k, _)| self.unsolved[*k].is_none()) {
            let (fa, fb) = placed_fields(v, &self.items, pair);
            out.insert(self.facts[k].items.join(" ~ "), crate::cost::proof(v, &[fa, fb]).json());
        }
        out
    }

    pub(super) fn proven_box(&self, v: &mut ModelView, k: usize, res: Option<f64>) -> Option<motion::ProvenBox> {
        let planned_span = self.planned_motion?;
        let planned_ctx = self.planned_ctx.as_ref()?;
        let cur_span = v.motion?;
        if !(planned_span.0 <= cur_span.0 && cur_span.0 <= cur_span.1 && cur_span.1 <= planned_span.1) {
            return None;
        }
        if v.ctx.t_span.is_some() || planned_ctx.t_span.is_some() {
            return None;
        }
        if !self.boxed[k] || self.facts[k].inexact.any() {
            return None;
        }
        let (a, b) = placed_fields(v, &self.items, self.candidates[k]);
        let roots: Vec<u32> = [a, b].into_iter().chain(self.zones[k]).collect();
        if v.doc.solves_read(&roots).iter().any(|&s| v.doc.solves[s].on_t) {
            return None;
        }
        if !params_within(&v.doc, &[a, b], &v.ctx, planned_ctx) {
            return None;
        }
        let region = self.regions[k];
        if !(0..3).all(|d| region.0[d].is_finite() && region.1[d].is_finite() && region.0[d] < region.1[d]) {
            return None;
        }
        let at = crate::validity::scope(v);
        if crate::validity::outside_region(&v.doc, &at, region, None, self.tols[k], res).is_some() {
            return None;
        }
        let field = v.doc.g.max(a, b);
        Some(motion::ProvenBox { field, span: planned_span, region })
    }

    pub(super) fn judge_ahead(&self, v: &mut ModelView, k: usize, res: Option<f64>) -> Option<((u32, crate::view::Scope), Judgement)> {
        v.motion?;
        let (a, b) = placed_fields(v, &self.items, self.candidates[k]);
        let roots: Vec<u32> = [a, b].into_iter().chain(self.zones[k]).collect();
        if v.doc.solves_read(&roots).iter().any(|&s| v.doc.solves[s].on_t) {
            return None;
        }
        let f = v.doc.g.max(a, b);
        let at = crate::validity::scope(v);
        let key = v.reach_ahead(&at, f)?;
        if let Some(pb) = self.proven_box(v, k, res) {
            return Some((key, Judgement::Region(crate::Reach { lo: pb.region.0, hi: pb.region.1, whole: true, stopped: false })));
        }
        Some((key, Judgement::Search(v.reach_search(&at, f))))
    }

    pub(super) fn world_question(&self, v: &mut ModelView, k: usize) -> Question {
        let f = placed_intersection(v, &self.items, self.candidates[k]);
        let region = self.regions[k];
        let (node, except) = clipped_overlap(v, f, self.zones[k], region);
        Question { node, except, region, tol: self.tols[k], framed: false, turn: None }
    }

    pub fn run(self, v: &mut ModelView, res: Option<f64>, row: &Row) -> Result<Vec<Pair>, InkError> {
        let ranged_first = !ink_kernel::stop::remaining().is_some_and(|s| s < 10.0);
        self.run_inner(v, res, row, false, ranged_first, |_| {})
    }

    pub fn run_ranged(self, v: &mut ModelView, res: Option<f64>, row: &Row) -> Result<Vec<Pair>, InkError> {
        self.run_inner(v, res, row, true, false, |_| {})
    }

    #[cfg(test)]
    pub(super) fn run_with(self, v: &mut ModelView, res: Option<f64>, row: &Row, ranged_only: bool, upgrading: impl FnMut(&[Option<Pair>])) -> Result<Vec<Pair>, InkError> {
        self.run_inner(v, res, row, ranged_only, false, upgrading)
    }

    fn run_inner(
        self,
        v: &mut ModelView,
        res: Option<f64>,
        row: &Row,
        ranged_only: bool,
        ranged_first: bool,
        mut upgrading: impl FnMut(&[Option<Pair>]),
    ) -> Result<Vec<Pair>, InkError> {
        if !ranged_only {
            claims::progress(serde_json::json!({"total": self.candidates.len(), "of": "pairs", "kept": true}));
            if ink_kernel::progress::reporting() {
                claims::progress(serde_json::json!({"estimates": self.estimates(v)}));
            }
        }
        let n = self.candidates.len();
        let mut rows: Vec<Option<Pair>> = (0..n).map(|_| None).collect();
        let mut again = Vec::new();
        for (k, pair) in prove_pairs(v, &self.questions, &self.asks, &self.facts, res, row) {
            match pair {
                Some(p) => rows[k] = Some(p),
                None => again.push(k),
            }
        }
        again.retain(|&k| !self.riding[k]);
        again.sort_unstable();
        let questions: Vec<Question> = again.iter().take_while(|_| !reached()).map(|&k| self.world_question(v, k)).collect();
        let asks: Vec<(usize, usize, Option<Framed>)> = again.iter().take(questions.len()).enumerate().map(|(q, &k)| (k, q, None)).collect();
        for (k, pair) in prove_pairs(v, &questions, &asks, &self.facts, res, row) {
            rows[k] = pair;
        }
        let opts = ClaimOptions { res, beside: !ranged_only, ranged_only, ranged_first, ..Default::default() };
        let cap = 2 * rayon::current_num_threads();
        self.run_banded_still(v, res, opts, cap, row, &mut rows)?;
        struct Waiting {
            then: Box<dyn FnOnce(&mut ModelView, Found) -> Result<Asked<Answer>, InkError>>,
            key: Option<u128>,
            spent: Duration,
            computed: bool,
        }
        let (tx, rx) = std::sync::mpsc::channel::<Sent>();
        let mut waiting: HashMap<usize, Waiting> = HashMap::new();
        let mut flying: HashMap<u128, Vec<(usize, Search)>> = HashMap::new();
        let moving: Vec<usize> = (0..n).filter(|&k| self.unsolved[k].is_none() && rows[k].is_none()).collect();
        let mut order = InOrder { moving: &moving, ready: (0..n).map(|_| None).collect(), next: 0, hold: ranged_first };
        let mut queue = moving.iter().copied().enumerate();
        let mut judging = Judging::new(res);
        let mut deferred: std::collections::VecDeque<(usize, motion::Upgrade, Check, Duration, bool)> = Default::default();
        let misses = || ink_kernel::cache::here().0;
        loop {
            order.flush(&mut rows, row);
            if reached() {
                break;
            }
            let next = if waiting.len() < cap && !reached() { queue.next() } else { None };
            let (k, asked, spent, computed) = match next {
                Some((p, k)) => {
                    let start = Instant::now();
                    let ahead = judging.before(&self, v, &moving, p);
                    if reached() {
                        continue;
                    }
                    let before = misses();
                    if !ranged_only {
                        claims::progress(serde_json::json!({"running": self.facts[k].items}));
                    }
                    let (a, b) = placed_fields(v, &self.items, self.candidates[k]);
                    let proven = self.proven_box(v, k, res);
                    let asked = over_motion(v, (a, b), self.zones[k], proven, ClaimOptions { accuracy: Some(self.tols[k]), ..opts })?;
                    (k, asked, start.elapsed(), ahead || misses() > before)
                }
                None if waiting.len() < cap && !deferred.is_empty() && !reached() => {
                    let (k, up, check, spent, computed) = deferred.pop_front().expect("an upgrade");
                    let start = Instant::now();
                    match (up.start)(v)? {
                        motion::Later::Now(None) => continue,
                        motion::Later::Now(Some(check)) => {
                            let ms = (spent + start.elapsed()).as_secs_f64() * 1e3;
                            order.answer(k, self.facts[k].pair(Answer::Moving { check }, Some(ms), Some(false)), &mut rows, row);
                            continue;
                        }
                        motion::Later::Wait(search, then) => {
                            upgrading(&rows);
                            let then: Box<dyn FnOnce(&mut ModelView, Found) -> Result<Asked<Answer>, InkError>> =
                                Box::new(move |v, found| Ok(Asked::Done(Answer::Moving { check: then(v, found)?.unwrap_or(check) })));
                            (k, Asked::Wait(search, then), spent + start.elapsed(), computed)
                        }
                    }
                }
                None if waiting.is_empty() => break,
                None => {
                    let Some((k, found, took, computed)) = receive_before_stop(&rx) else { break };
                    let found = found.unwrap_or_else(|p| std::panic::resume_unwind(p));
                    let w = waiting.remove(&k).expect("a pair waits on its search");
                    for (h, search) in w.key.and_then(|key| flying.remove(&key)).unwrap_or_default() {
                        if !reached() {
                            beside(h, move || search.run(), &tx);
                        }
                    }
                    let (start, before) = (Instant::now(), misses());
                    let asked = (w.then)(v, found)?;
                    (k, asked, w.spent + took + start.elapsed(), w.computed || computed || misses() > before)
                }
            };
            match asked {
                Asked::Done(answer) => {
                    for up in std::mem::take(&mut v.upgrades) {
                        if let Answer::Moving { check } = &answer {
                            deferred.push_back((k, up, check.clone(), spent, computed));
                        }
                    }
                    order.answer(k, self.facts[k].pair(answer, Some(spent.as_secs_f64() * 1e3), Some(!computed)), &mut rows, row);
                }
                Asked::Wait(search, then) => {
                    let key = search.key();
                    waiting.insert(k, Waiting { then, key, spent, computed });
                    match key.map(|key| flying.entry(key)) {
                        Some(std::collections::hash_map::Entry::Occupied(mut held)) => held.get_mut().push((k, search)),
                        held => {
                            if let Some(std::collections::hash_map::Entry::Vacant(e)) = held {
                                e.insert(Vec::new());
                            }
                            beside(k, move || search.run(), &tx);
                        }
                    }
                }
            }
        }
        order.flush(&mut rows, row);
        drop(judging);
        Ok(rows
            .into_iter()
            .enumerate()
            .map(|(k, p)| match &self.unsolved[k] {
                Some(why) => report(self.facts[k].pair(Answer::Unsolved(why.clone()), None, None), row),
                None => p.unwrap_or_else(|| {
                    debug_assert!(reached(), "every pair is checked unless the time limit passed");
                    report(self.facts[k].pair(Answer::NotBegun, None, None), row)
                }),
            })
            .collect())
    }

    fn run_banded_still(&self, v: &mut ModelView, res: Option<f64>, opts: ClaimOptions, cap: usize, row: &Row, rows: &mut [Option<Pair>]) -> Result<(), InkError> {
        use rayon::prelude::*;
        if self.banded_still.is_empty() || reached() {
            return Ok(());
        }
        struct Prepared {
            k: usize,
            carried: bool,
            tol: f64,
            query: claims::BandedQuery,
            ranged: Vec<(u32, (f64, f64))>,
        }
        let mut prepared: Vec<Prepared> = Vec::new();
        let mut serial: Vec<usize> = Vec::new();
        // Stage 1: cheap graph-only pass to collect param_way and static reach targets so
        // tape compilation and reach searches run in parallel across all cores.
        let mut way_asks: Vec<(u32, Vec<u32>)> = Vec::new();
        let mut reach_targets: Vec<u32> = Vec::new();
        for bp in self.banded_still.iter().take_while(|_| !reached()) {
            let k = bp.k;
            if self.facts[k].inexact.any() {
                continue;
            }
            match bp.carried {
                Some((la, lb, lz)) => {
                    let prev = v.motion.take();
                    if let Some((way, roots)) = claims::banded_pair_prefetch(v, (la, lb), lz) {
                        way_asks.push(way);
                        reach_targets.extend(roots);
                    }
                    v.motion = prev;
                }
                None => {
                    let fields = placed_fields(v, &self.items, self.candidates[k]);
                    if let Some((way, roots)) = claims::banded_pair_prefetch(v, fields, self.zones[k]) {
                        way_asks.push(way);
                        reach_targets.extend(roots);
                    }
                }
            }
        }
        if !reach_targets.is_empty() && !reached() {
            v.reach_all(&reach_targets);
        }
        if !way_asks.is_empty() && !reached() {
            v.param_ways_batch(&way_asks);
        }
        for bp in self.banded_still.iter().take_while(|_| !reached()) {
            let k = bp.k;
            let tol = self.tols[k];
            let (fields, zone, carried) = match bp.carried {
                Some((la, lb, lz)) => ((la, lb), lz, true),
                None => (placed_fields(v, &self.items, self.candidates[k]), self.zones[k], false),
            };
            if self.facts[k].inexact.any() {
                if !carried {
                    serial.push(k);
                }
                continue;
            }
            if carried {
                let wfields = placed_fields(v, &self.items, self.candidates[k]);
                let wclaim = claims::pair_claim(&mut v.doc.g, wfields, self.zones[k]);
                let wroots = v.doc.claim_roots(&wclaim);
                let (wscope, wspan, _) = claims::judged_scope(v, &wroots, v.motion);
                if claims::validate(v, &wclaim, &wroots, tol, res, wscope, wspan).is_some() {
                    continue;
                }
                let prev = v.motion.take();
                let q = claims::prepare_banded_pair(v, fields, zone, tol, res);
                v.motion = prev;
                if let Some(query) = q {
                    prepared.push(Prepared { k, carried: true, tol, query, ranged: Vec::new() });
                }
            } else {
                match claims::prepare_banded_pair(v, fields, zone, tol, res) {
                    Some(query) => {
                        let wclaim = claims::pair_claim(&mut v.doc.g, fields, zone);
                        let wroots = v.doc.claim_roots(&wclaim);
                        let ranged = v.ranged_reads(&wroots);
                        prepared.push(Prepared { k, carried: false, tol, query, ranged });
                    }
                    None => serial.push(k),
                }
            }
        }
        if !prepared.is_empty() && !reached() {
            let view_targets: Vec<u32> = prepared.iter().filter(|p| p.query.uses_view_ctx).map(|p| p.query.reach_target).collect();
            if !view_targets.is_empty() {
                v.reach_all(&view_targets);
            }
            struct Ready {
                idx: usize,
                node: u32,
                except: Option<(u32, u32)>,
                reach: Option<crate::Reach>,
                reach_target: u32,
                opts: ProofOptions,
            }
            let mut ready: Vec<Ready> = Vec::with_capacity(prepared.len());
            for (idx, p) in prepared.iter().enumerate() {
                if reached() {
                    break;
                }
                let proof_opts = v.proof_options(res, p.tol);
                if p.query.uses_view_ctx {
                    let r = v.reach(p.query.reach_target);
                    if r.stopped || !r.whole {
                        if !p.carried {
                            serial.push(p.k);
                        }
                        continue;
                    }
                    let node = v.clip_to(p.query.node, r);
                    let except = p.query.except.map(|(a, b)| (v.clip_to(a, r), b));
                    ready.push(Ready { idx, node, except, reach: Some(r), reach_target: p.query.reach_target, opts: proof_opts });
                } else {
                    ready.push(Ready { idx, node: p.query.node, except: p.query.except, reach: None, reach_target: p.query.reach_target, opts: proof_opts });
                }
            }
            let g = &v.doc.g;
            let window = v.doc.domain();
            // Compile tapes (and resolve/focus `over_band` reaches) in parallel, then run proofs
            // in LPT order (longest tape first) with key deduplication so repeated parts prove once.
            struct Compiled {
                ready_idx: usize,
                tape: Arc<Tape>,
                except: Option<ink_kernel::query::Except>,
                reach: crate::Reach,
                key: Option<u128>,
            }
            let compiled: Vec<Option<Compiled>> = ready
                .par_iter()
                .enumerate()
                .map(|(ri, r)| {
                    if reached() {
                        return None;
                    }
                    let ctx = &prepared[r.idx].query.ctx;
                    let (rc, tape, except) = match r.reach {
                        Some(rc) => {
                            let tape = Arc::new(Tape::new(g, r.node));
                            let except = r.except.map(|(a, b)| ink_kernel::query::Except { a: Arc::new(Tape::new(g, a)), b: Arc::new(Tape::new(g, b)) });
                            (rc, tape, except)
                        }
                        None => {
                            let reach_tape = Arc::new(Tape::new(g, r.reach_target));
                            let rc = crate::reach_of(&reach_tape, window, ctx);
                            if rc.stopped || !rc.whole || reached() {
                                return None;
                            }
                            let tape = Arc::new(Tape::new(g, r.node));
                            let except = r.except.map(|(a, b)| ink_kernel::query::Except { a: Arc::new(Tape::new(g, a)), b: Arc::new(Tape::new(g, b)) });
                            (rc, tape, except)
                        }
                    };
                    let key = ranged::prove_key(&tape, except.as_ref(), ctx, rc.lo, rc.hi, &r.opts);
                    Some(Compiled { ready_idx: ri, tape, except, reach: rc, key })
                })
                .collect();
            let compiled: Vec<Compiled> = compiled.into_iter().flatten().collect();
            let mut key_groups: HashMap<u128, usize> = HashMap::new();
            let mut unique: Vec<Vec<usize>> = Vec::new();
            for (ci, c) in compiled.iter().enumerate() {
                match c.key {
                    Some(key) => {
                        if let Some(&gidx) = key_groups.get(&key) {
                            unique[gidx].push(ci);
                        } else {
                            key_groups.insert(key, unique.len());
                            unique.push(vec![ci]);
                        }
                    }
                    None => unique.push(vec![ci]),
                }
            }
            unique.sort_unstable_by(|a, b| compiled[b[0]].tape.len().cmp(&compiled[a[0]].tape.len()));
            let results: Vec<(usize, Option<(Proof, claims::Held, f64, bool)>)> = unique
                .par_iter()
                .flat_map_iter(|group| {
                    if reached() {
                        return Vec::new();
                    }
                    let c = &compiled[group[0]];
                    let r = &ready[c.ready_idx];
                    let p = &prepared[r.idx];
                    let t0 = Instant::now();
                    let proof = ranged::prove_except(&c.tape, c.except.as_ref(), &p.query.ctx, c.reach.lo, c.reach.hi, &r.opts);
                    let elapsed_ms = t0.elapsed().as_secs_f64() * 1e3;
                    if proof.stopped() || !matches!(proof.verdict, Verdict::Proven) {
                        return group.iter().map(|&ci| (ready[compiled[ci].ready_idx].idx, None)).collect::<Vec<_>>();
                    }
                    let points = if proof.exact { Vec::new() } else { claims::Held::scoped(&proof, &c.tape, &p.query.ctx) };
                    let held = claims::Held::confirmed_at(proof.exact, points, &c.tape, &p.query.ctx);
                    group
                        .iter()
                        .enumerate()
                        .map(|(gi, &ci)| {
                            let ms = if gi == 0 { elapsed_ms } else { 0.0 };
                            let cached = gi > 0;
                            (ready[compiled[ci].ready_idx].idx, Some((proof.clone(), held.clone(), ms, cached)))
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            let quantity = Some(crate::units::Quantity::Length);
            let mut by_prep: Vec<Option<(Proof, claims::Held, f64, bool)>> = (0..prepared.len()).map(|_| None).collect();
            for (pidx, res_opt) in results {
                by_prep[pidx] = res_opt;
            }
            for (pidx, p) in prepared.into_iter().enumerate() {
                if reached() {
                    break;
                }
                match by_prep[pidx].take() {
                    Some((proof, raw_held, ms, cached)) => {
                        let held = Some(match raw_held {
                            claims::Held::ToAccuracy { near: Some((d, _)) } if p.carried => claims::Held::ToAccuracy { near: Some((d, None)) },
                            h => h,
                        });
                        let base = Check { held, ..claims::emptied(proof, true) };
                        let base = Check { accuracy: base.accuracy.map(|_| p.tol), ranged: Vec::new(), ..base };
                        let check = claims::answer(base, p.tol, self.facts[p.k].inexact.clone(), quantity, p.ranged);
                        let answer = Answer::Still { check, volume: None };
                        rows[p.k] = Some(report(self.facts[p.k].pair(answer, Some(ms), Some(cached)), row));
                    }
                    None if !p.carried => serial.push(p.k),
                    None => {}
                }
            }
        }
        // Fallback for non-carried pairs that need full `claims::check` (Disproven/penetrates,
        // Unknown/try_ball, solves, planar, inexact, or invalid).
        let banded_cap = (2 * cap).max(1);
        for batch in serial.chunks(banded_cap).take_while(|_| !reached()) {
            if batch.len() > 1 && v.motion.is_none() && v.ctx.t_span.is_none() {
                let specs: Vec<_> = batch
                    .iter()
                    .map(|&k| (placed_fields(v, &self.items, self.candidates[k]), self.zones[k], self.tols[k], self.facts[k].whole.then_some(self.regions[k])))
                    .collect();
                claims::prove_banded_ahead(v, &specs, res);
            }
            let result = batch.iter().take_while(|_| !reached()).try_for_each(|&k| {
                let start = Instant::now();
                let fields = placed_fields(v, &self.items, self.candidates[k]);
                let claim = claims::pair_claim(&mut v.doc.g, fields, self.zones[k]);
                let check = claims::check(v, claim, None, ClaimOptions { accuracy: Some(self.tols[k]), ..opts })?;
                let answer = Answer::Still { check, volume: None };
                rows[k] = Some(report(self.facts[k].pair(answer, Some(start.elapsed().as_secs_f64() * 1e3), None), row));
                Ok::<_, InkError>(())
            });
            v.forget_ahead();
            result?;
        }
        Ok(())
    }
}

/// Moving pairs' answers, reported in plan order however their searches finish (`ranged_first`): each
/// once every pair before it has been. Past a stop none is: the pairs after it are not begun, as they
/// would be had each been asked in turn.
struct InOrder<'a> {
    moving: &'a [usize],
    ready: Vec<Option<Pair>>,
    next: usize,
    hold: bool,
}

impl InOrder<'_> {
    fn answer(&mut self, k: usize, pair: Pair, rows: &mut [Option<Pair>], row: &Row) {
        match self.hold && rows[k].is_none() {
            true => self.ready[k] = Some(pair),
            false => {
                self.ready[k] = None;
                rows[k] = Some(report(pair, row));
            }
        }
    }

    fn flush(&mut self, rows: &mut [Option<Pair>], row: &Row) {
        while !reached()
            && let Some(&k) = self.moving.get(self.next)
            && let Some(pair) = self.ready[k].take()
        {
            rows[k] = Some(report(pair, row));
            self.next += 1;
        }
    }
}

fn prove_pairs(v: &mut ModelView, questions: &[Question], asks: &[(usize, usize, Option<Framed>)], facts: &[Facts], res: Option<f64>, row: &Row) -> Vec<(usize, Option<Pair>)> {
    use rayon::prelude::*;
    if reached() {
        return Vec::new();
    }
    let ctx = v.ctx.clone();
    let mut of: Vec<Vec<usize>> = vec![Vec::new(); questions.len()];
    for (n, &(_, q, _)) in asks.iter().enumerate() {
        of[q].push(n);
    }
    let reads: Vec<Vec<(u32, (f64, f64))>> = questions.iter().map(|q| v.ranged_reads(&[q.turn.as_ref().map_or(q.node, |t| t.world)])).collect();
    let nodes: Vec<_> = questions.iter().map(|q| motion::at_moment(v, q.node)).collect();
    let quantity = Some(crate::units::Quantity::Length);
    let g = &v.doc.g;
    let why: Vec<Option<String>> =
        asks.iter().map(|(_, q, fr)| crate::validity::outside_region(&v.doc, &ctx, questions[*q].region, fr.as_ref().map(|fr| &fr.at), questions[*q].tol, res)).collect();
    let proving: Vec<ProofOptions> = questions.iter().map(|q| v.proof_options(res, q.tol)).collect();
    // Compile tapes in parallel and schedule longest-tape-first (LPT) so slow pairs
    // start immediately instead of trailing on a single core.
    let tapes: Vec<Arc<Tape>> = nodes.par_iter().map(|&node| Arc::new(Tape::new(g, node))).collect();
    let mut order: Vec<usize> = (0..questions.len()).collect();
    order.sort_unstable_by(|&a, &b| tapes[b].len().cmp(&tapes[a].len()).then(a.cmp(&b)));
    order
        .par_iter()
        .flat_map_iter(|&n| {
            let (q, of, read) = (&questions[n], &of[n], &reads[n]);
            if reached() {
                return Vec::new();
            }
            let (lo, hi) = q.region;
            let (tol, world) = (q.tol, &proving[n]);
            let shared = ProofOptions { tol: Framed::asked(tol), ..*world };
            let asked = Instant::now();
            let tape = &tapes[n];
            let outside = |k: usize, why: &String| {
                let unknown = Check { accuracy: None, ..claims::checked(claims::Status::Unknown, claims::Evidence::Outside(why.clone())) };
                Answer::Still { check: claims::answer(unknown, tol, facts[k].inexact.clone(), quantity, read.clone()), volume: None }
            };
            if let Some(w) = of.iter().map(|&a| why[a].as_ref()).collect::<Option<Vec<_>>>() {
                return of
                    .iter()
                    .zip(w)
                    .map(|(&a, w)| {
                        let k = asks[a].0;
                        (k, Some(report(facts[k].pair(outside(k, w), None, None), row)))
                    })
                    .collect::<Vec<_>>();
            }
            let except = q.except.map(|(a, z)| ink_kernel::query::Except { a: Arc::new(Tape::new(g, a)), b: Arc::new(Tape::new(g, z)) });
            let mut p = ranged::prove_except(tape, except.as_ref(), &ctx, lo, hi, if q.framed { &shared } else { world });
            // A shared-frame witness still passes through framed() below.
            // If its enlarged cube fails, retry in the original world frame.
            if except.is_none() {
                claims::try_ball(&mut p, tape, &ctx, q.region);
            }
            let proof_ms = asked.elapsed();
            let measured = std::cell::OnceCell::new();
            let volume = || *measured.get_or_init(|| p.disproven().then(|| overlap_volume(tape, &ctx, q.region)).flatten());
            let candidates = std::cell::OnceCell::new();
            let check = |c: Proof, k: usize, fr: Option<&Framed>| {
                let held = Some(match fr {
                    Some(fr) if p.exact && fr.error > 0.0 => claims::Held::ToAccuracy { near: None },
                    _ => {
                        let points: Vec<(V3, ink_kernel::scope::At)> = match p.exact {
                            true => Vec::new(),
                            false => candidates
                                .get_or_init(|| claims::Held::scoped(&p, tape, &ctx))
                                .iter()
                                .map(|(c, at)| (q.turn.as_ref().map_or_else(|| fr.map_or(*c, |fr| fr.world(*c).0), |t| t.point(g, &ctx, &at.params, *c).1), at.clone()))
                                .collect(),
                        };
                        let world = match (fr.is_some() || q.turn.is_some(), facts[k].world) {
                            (true, Some(w)) if !points.is_empty() => Arc::new(Tape::new(g, w)),
                            _ => tape.clone(),
                        };
                        claims::Held::confirmed_at(p.exact, points, &world, &ctx)
                    }
                });
                Check { held, ..claims::answer(claims::emptied(c, facts[k].whole), tol, facts[k].inexact.clone(), quantity, read.clone()) }
            };
            let mut first = true;
            of.iter()
                .map(|&a| {
                    let (k, _, frame) = &asks[a];
                    let start = Instant::now();
                    let answer = match frame {
                        _ if let Some(w) = &why[a] => Some(outside(*k, w)),
                        None => {
                            let proof = q.turn.as_ref().map_or_else(|| Some(p.clone()), |f| f.confirmed(g, &ctx, &p));
                            proof.map(|proof| Answer::Still { check: check(proof, *k, None), volume: volume().map(|estimate| Volume { estimate }) })
                        }
                        Some(fr) => framed(&p, fr, tape, &ctx, tol).map(|proof| {
                            let volume = volume().map(|x| Volume { estimate: x * fr.det.mid() });
                            Answer::Still { check: check(proof, *k, Some(fr)), volume }
                        }),
                    };
                    let pair = answer.map(|answer| {
                        let ms = if first { proof_ms } else { start.elapsed() };
                        let cached = (!std::mem::take(&mut first)).then_some(true);
                        report(facts[*k].pair(answer, Some(ms.as_secs_f64() * 1e3), cached), row)
                    });
                    (*k, pair)
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn framed(p: &Proof, fr: &Framed, tape: &Tape, ctx: &Ctx, tol: f64) -> Option<Proof> {
    use ink_core::interval::I;
    let verdict = match &p.verdict {
        Verdict::Proven => Verdict::Proven,
        Verdict::Disproven { witness, t, value, params } => {
            let (w, off) = fr.world(*witness);
            let h = fr.cube(tol, off);
            let mut at = ctx.clone();
            for &(k, x) in params.iter().filter(|(k, _)| ctx.p_spans.get(*k).is_some() && !ctx.p_spans.is_derived(*k)) {
                at = at.with_param(k, (x, x));
            }
            let cube = std::array::from_fn(|d| I::new((witness[d] - h).next_down(), (witness[d] + h).next_up()));
            if !(ink_core::eval::eval_interval(tape, &at, cube, None).all_inside()) {
                return None;
            }
            Verdict::Disproven { witness: w, t: *t, value: *value, params: params.clone() }
        }
        Verdict::Unknown { cells, volume, ended, cell, hunt, .. } => {
            let cell = cell.map(|[lo, hi]| {
                let (a, b) = fr.at.aabb(lo, hi);
                [a, b]
            });
            Verdict::Unknown { cells: *cells, volume: volume * fr.det.mid(), ended: *ended, cell, attained: None, hunt: *hunt }
        }
    };
    Some(Proof { verdict, res: p.res, tol, exact: p.exact, loose: Vec::new(), deepest: p.deepest })
}

pub(super) fn over_motion(v: &mut ModelView, fields: (u32, u32), zone: Option<u32>, proven: Option<motion::ProvenBox>, opts: ClaimOptions) -> Result<Asked<Answer>, InkError> {
    let claim = claims::pair_claim(&mut v.doc.g, fields, zone);
    claims::ask_with_box(v, claim, None, opts, proven)?.then(v, move |_, check| Ok(Asked::Done(Answer::Moving { check })))
}

fn overlap_volume(tape: &Arc<Tape>, ctx: &Ctx, (lo, hi): (V3, V3)) -> Option<f64> {
    let (blo, bhi, _) = query::bounds_quick(tape, ctx, lo, hi)?;
    Some(query::measured(tape, &[None], false, ctx, blo, bhi, query::Until::Accuracy(query::ACCURACY)).sums[0])
}
