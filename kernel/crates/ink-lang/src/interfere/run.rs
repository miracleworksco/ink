use super::judging::{Judgement, Judging, Sent, beside, report};
use super::*;
use crate::Claim;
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
        self.run_with(v, res, row, false, |_| {})
    }

    pub fn run_ranged(self, v: &mut ModelView, res: Option<f64>, row: &Row) -> Result<Vec<Pair>, InkError> {
        self.run_with(v, res, row, true, |_| {})
    }

    pub(super) fn run_with(self, v: &mut ModelView, res: Option<f64>, row: &Row, ranged_only: bool, mut upgrading: impl FnMut(&[Option<Pair>])) -> Result<Vec<Pair>, InkError> {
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
        let opts = ClaimOptions { res, beside: !ranged_only, ranged_only, ..Default::default() };
        let cap = 2 * rayon::current_num_threads();
        // Warm only the first search. The ordinary checker still validates
        // every claim, matches the exact field, scope and options, and checks
        // any penetration against the entire allowance.
        for batch in self.banded_still.chunks(cap).take_while(|_| !reached()) {
            if batch.len() > 1 && v.motion.is_none() && v.ctx.t_span.is_none() {
                for &k in batch.iter().take_while(|_| !reached()).filter(|&&k| self.zones[k].is_none()) {
                    let fields = placed_fields(v, &self.items, self.candidates[k]);
                    claims::prove_pair_ahead(v, fields, res, self.tols[k]);
                }
            }
            let result = batch.iter().take_while(|_| !reached()).try_for_each(|&k| {
                let start = Instant::now();
                let fields = placed_fields(v, &self.items, self.candidates[k]);
                let claim = pair_claim(v, fields, self.zones[k]);
                let check = claims::check(v, claim, None, ClaimOptions { accuracy: Some(self.tols[k]), ..opts })?;
                let answer = Answer::Still { check, volume: None };
                rows[k] = Some(report(self.facts[k].pair(answer, Some(start.elapsed().as_secs_f64() * 1e3), None), row));
                Ok::<_, InkError>(())
            });
            v.forget_ahead();
            result?;
        }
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
        let mut queue = moving.iter().copied().enumerate();
        let mut judging = Judging::new(res);
        let mut deferred: std::collections::VecDeque<(usize, motion::Upgrade, Check, Duration, bool)> = Default::default();
        let misses = || ink_kernel::cache::here().0;
        loop {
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
                            rows[k] = Some(report(self.facts[k].pair(Answer::Moving { check }, Some(ms), Some(false)), row));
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
                    rows[k] = Some(report(self.facts[k].pair(answer, Some(spent.as_secs_f64() * 1e3), Some(!computed)), row));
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
    questions
        .par_iter()
        .enumerate()
        .zip(&of)
        .zip(&reads)
        .flat_map_iter(|(((n, q), of), read)| {
            if reached() {
                return Vec::new();
            }
            let (lo, hi) = q.region;
            let (tol, world) = (q.tol, &proving[n]);
            let shared = ProofOptions { tol: Framed::asked(tol), ..*world };
            let asked = Instant::now();
            let tape = Arc::new(Tape::new(g, nodes[n]));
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
            let mut p = ranged::prove_except(&tape, except.as_ref(), &ctx, lo, hi, if q.framed { &shared } else { world });
            // A shared-frame witness still passes through framed() below.
            // If its enlarged cube fails, retry in the original world frame.
            if except.is_none() {
                claims::try_ball(&mut p, &tape, &ctx, q.region);
            }
            let proof_ms = asked.elapsed();
            let measured = std::cell::OnceCell::new();
            let volume = || *measured.get_or_init(|| p.disproven().then(|| overlap_volume(&tape, &ctx, q.region)).flatten());
            let candidates = std::cell::OnceCell::new();
            let check = |c: Proof, k: usize, fr: Option<&Framed>| {
                let held = Some(match fr {
                    Some(fr) if p.exact && fr.error > 0.0 => claims::Held::ToAccuracy { near: None },
                    _ => {
                        let points: Vec<(V3, ink_kernel::scope::At)> = match p.exact {
                            true => Vec::new(),
                            false => candidates
                                .get_or_init(|| claims::Held::scoped(&p, &tape, &ctx))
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
                        Some(fr) => framed(&p, fr, &tape, &ctx, tol).map(|proof| {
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

fn pair_claim(v: &mut ModelView, (a, b): (u32, u32), zone: Option<u32>) -> Claim {
    match zone {
        None => Claim::Disjoint(a, b),
        Some(z) => Claim::Subset(v.doc.g.max(a, b), z),
    }
}

pub(super) fn over_motion(v: &mut ModelView, fields: (u32, u32), zone: Option<u32>, proven: Option<motion::ProvenBox>, opts: ClaimOptions) -> Result<Asked<Answer>, InkError> {
    let claim = pair_claim(v, fields, zone);
    claims::ask_with_box(v, claim, None, opts, proven)?.then(v, move |_, check| Ok(Asked::Done(Answer::Moving { check })))
}

fn overlap_volume(tape: &Arc<Tape>, ctx: &Ctx, (lo, hi): (V3, V3)) -> Option<f64> {
    let (blo, bhi, _) = query::bounds_quick(tape, ctx, lo, hi)?;
    Some(query::measured(tape, &[None], false, ctx, blo, bhi, query::Until::Accuracy(query::ACCURACY)).sums[0])
}
