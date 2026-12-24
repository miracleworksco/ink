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

/// Whether a box found over these numbers is one over every value a search may give what `roots` read: a solved param
/// goes back to its whole band where another is ranged beside it.
fn boxed_for_good(doc: &crate::Doc, roots: &[u32], ctx: &Ctx) -> bool {
    let mut ks: Vec<usize> = doc.params_read(roots);
    for s in doc.solves_under(&ks) {
        ks.extend(&doc.solves[s].reads);
        ks.extend(&doc.solves[s].owns);
    }
    let finite = |(lo, hi): (f64, f64)| lo.is_finite() && hi.is_finite() && lo <= hi;
    ks.into_iter().all(|k| match ctx.p_spans.iter().find(|s| s.k as usize == k) {
        Some(s) => finite(s.span) && (!s.derived || finite(s.band) && s.span.0 <= s.band.0 && s.band.1 <= s.span.1),
        None => ctx.params.get(k).is_some_and(|x| x.is_finite()),
    })
}

/// What `Plan::run_watched` shows its pairs to: each one's answer (None: not yet), and about how far apart a look saw it.
pub type Watch<'a> = dyn FnMut(&mut ModelView, &mut [Option<Pair>], &[Option<f64>]) + 'a;

/// [`Watch`], and whether the pairs may still be asked after it.
type Shown<'a> = dyn FnMut(&mut ModelView, &mut [Option<Pair>], &[Option<f64>]) -> Result<(), InkError> + 'a;

const BEAT: Duration = Duration::from_millis(500);

/// Questions of pairs that stand still, proven before the next look at the time.
const BATCH: usize = 1 << 11;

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
        let span = v.motion.filter(|_| v.ctx.t_span.is_none())?;
        if !self.boxed[k] || self.facts[k].inexact.any() {
            return None;
        }
        let (a, b) = placed_fields(v, &self.items, self.candidates[k]);
        let roots: Vec<u32> = [a, b].into_iter().chain(self.zones[k]).collect();
        if v.doc.solves_read(&roots).iter().any(|&s| v.doc.solves[s].on_t) {
            return None;
        }
        if !boxed_for_good(&v.doc, &[a, b], &v.ctx) {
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
        Some(motion::ProvenBox { field, span, region })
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
        let region = self.regions[k];
        let ready = self.ready.get(&k).cloned();
        let claim = match &ready {
            Some(r) => r.claims()[0].clone(),
            None => {
                let fields = placed_fields(v, &self.items, self.candidates[k]);
                claims::pair_claim(&mut v.doc.g, fields, self.zones[k])
            }
        };
        let (node, except) = clipped(v, &claim, region);
        let thinnest = ready.as_ref().and_then(|r| r.thinnest()).map(|c| clipped(v, c, region));
        Question { node, except, region, tol: self.tols[k], framed: false, turn: None, ready, thinnest }
    }

    pub fn run(self, v: &mut ModelView, res: Option<f64>, row: &Row) -> Result<Vec<Pair>, InkError> {
        self.run_watched(v, res, row, &mut |_, _, _| {})
    }

    /// `run`, showing `found` the pairs answered so far each time a stage ends, and about every `BEAT` between: the
    /// clashes seen first, long before the last proof.
    pub fn run_watched(self, v: &mut ModelView, res: Option<f64>, row: &Row, found: &mut Watch) -> Result<Vec<Pair>, InkError> {
        v.known = self.known(v);
        let out = self.run_as_planned(v, res, row, false, found);
        v.known.clear();
        out
    }

    pub fn run_ranged(self, v: &mut ModelView, res: Option<f64>, row: &Row) -> Result<Vec<Pair>, InkError> {
        self.run_as_planned(v, res, row, true, &mut |_, _, _| {})
    }

    /// Which parts are apart, what a contact excuses and every question are of the numbers planned under: refused under
    /// others, and as soon as `found` changes them.
    fn run_as_planned(mut self, v: &mut ModelView, res: Option<f64>, row: &Row, ranged_only: bool, found: &mut Watch) -> Result<Vec<Pair>, InkError> {
        // None were planned where the time limit came first.
        let Some(planned) = self.planned.take() else { return Ok(Vec::new()) };
        planned.still(v)?;
        self.run_inner(v, res, row, ranged_only, &mut |v, rows, near| {
            // Its boxes are of those numbers too, and `found` may ask of others.
            let known = std::mem::take(&mut v.known);
            found(v, rows, near);
            v.known = known;
            planned.still(v)
        })
    }

    /// Each pair's row before any is asked, for a stop to name.
    pub fn unasked(&self) -> Vec<Pair> {
        self.facts.iter().map(|f| f.pair(Answer::NotBegun, None, None)).collect()
    }

    /// The boxes the plan found, kept while its pairs are asked (`ModelView::known`).
    fn known(&self, v: &mut ModelView) -> HashMap<u32, Arc<crate::view::Pieces>> {
        if v.motion.is_none() || v.ctx.t_span.is_some() {
            return HashMap::new();
        }
        let known = looks::known(v, &self.items, &self.over);
        known.into_iter().filter(|(f, _)| boxed_for_good(&v.doc, std::slice::from_ref(f), &v.ctx)).collect()
    }

    fn run_inner(mut self, v: &mut ModelView, res: Option<f64>, row: &Row, ranged_only: bool, found: &mut Shown) -> Result<Vec<Pair>, InkError> {
        if !ranged_only {
            claims::progress(serde_json::json!({"total": self.candidates.len(), "of": "pairs", "kept": true}));
            if ink_kernel::progress::reporting() {
                claims::progress(serde_json::json!({"estimates": self.estimates(v)}));
            }
        }
        let n = self.candidates.len();
        let mut rows: Vec<Option<Pair>> = (0..n).map(|_| None).collect();
        let mut again = Vec::new();
        // A batch at a time, so a stop on a machine of thousands of parts keeps those before it.
        let mut shown = Instant::now();
        let (plain, all) = (self.questions.partition_point(|q| q.ready.is_none()), self.questions.len());
        let batches = [0..plain, plain..all].into_iter().flat_map(|r| r.clone().step_by(BATCH).map(move |first| first..r.end.min(first + BATCH)));
        for batch in batches {
            for (k, pair) in prove_pairs(v, &self.questions, &self.asks, batch, &self.facts, res, row) {
                match pair {
                    Some(p) => rows[k] = Some(p),
                    None if self.ready.contains_key(&k) => self.alone.extend((!self.riding[k]).then_some(k)),
                    None => again.push(k),
                }
            }
            if shown.elapsed() > BEAT && !ranged_only {
                found(v, &mut rows, &[])?;
                shown = Instant::now();
            }
        }
        again.retain(|&k| !self.riding[k]);
        again.sort_unstable();
        let questions: Vec<Question> = again.iter().take_while(|_| !reached()).map(|&k| self.world_question(v, k)).collect();
        let asks: Vec<(usize, usize, Option<Framed>)> = again.iter().take(questions.len()).enumerate().map(|(q, &k)| (k, q, None)).collect();
        for (k, pair) in prove_pairs(v, &questions, &asks, 0..questions.len(), &self.facts, res, row) {
            rows[k] = pair;
        }
        for &k in self.alone.iter().take_while(|_| !reached()) {
            let start = Instant::now();
            let fields = placed_fields(v, &self.items, self.candidates[k]);
            let claim = claims::pair_claim(&mut v.doc.g, fields, self.zones[k]);
            let check = claims::check(v, claim, None, ClaimOptions { accuracy: Some(self.tols[k]), res, ..Default::default() })?;
            rows[k] = Some(report(self.facts[k].pair(Answer::Still { check, volume: None }, Some(start.elapsed().as_secs_f64() * 1e3), None), row));
        }
        let opts = ClaimOptions { res, beside: !ranged_only, ranged_only, ..Default::default() };
        let cap = 2 * rayon::current_num_threads();
        struct Waiting {
            then: Box<dyn FnOnce(&mut ModelView, Found) -> Result<Asked<Answer>, InkError>>,
            key: Option<u128>,
            spent: Duration,
            computed: bool,
        }
        let (tx, rx) = std::sync::mpsc::channel::<Sent>();
        let mut waiting: HashMap<usize, Waiting> = HashMap::new();
        let mut flying: HashMap<u128, Vec<(usize, Search)>> = HashMap::new();
        let mut moving: Vec<usize> = (0..n).filter(|&k| self.unsolved[k].is_none() && rows[k].is_none()).collect();
        let (mut near, mut level): (Vec<Option<f64>>, Vec<Option<f64>>) = (vec![None; n], vec![None; n]);
        if !ranged_only {
            // What stands still is settled: a stop during the looks names its clashes, and every pair still to ask.
            found(v, &mut rows, &near)?;
            let asked = self.askable(v, &moving, res);
            let looks = self.looks(v, &asked);
            let mut clash: Vec<(usize, f64)> = Vec::new();
            for (&k, look) in moving.iter().zip(&looks) {
                (near[k], level[k]) = (look.map(|l| l.gap), look.and_then(|l| l.level));
                clash.extend(look.and_then(|l| l.clash).map(|t| (k, t)));
            }
            clash.sort_by(|a, b| near[a.0].partial_cmp(&near[b.0]).expect("looked at"));
            for (k, t) in clash.into_iter().take_while(|_| !reached()) {
                let start = Instant::now();
                claims::progress(serde_json::json!({"running": self.facts[k].items}));
                let (a, b) = placed_fields(v, &self.items, self.candidates[k]);
                let claim = claims::pair_claim(&mut v.doc.g, (a, b), self.zones[k]);
                if let Some(check) = motion::at_one(v, &claim, t, ClaimOptions { accuracy: Some(self.tols[k]), res, ..Default::default() })?
                    && check.status == claims::Status::Fails
                {
                    rows[k] = Some(report(self.facts[k].pair(Answer::Moving { check }, Some(start.elapsed().as_secs_f64() * 1e3), None), row));
                }
            }
            found(v, &mut rows, &near)?;
            let start = Instant::now();
            for ((&k, clear), asked) in moving.iter().zip(self.clear(&asked, &looks)).zip(&asked) {
                if let (true, Some(asked), Some(span), true) = (clear, asked, v.motion, self.proven_box(v, k, res).is_some()) {
                    claims::progress(serde_json::json!({"running": self.facts[k].items}));
                    let check = asked.ready.finish(v, motion::proven_in_pieces(span));
                    rows[k] = Some(report(self.facts[k].pair(Answer::Moving { check }, Some(start.elapsed().as_secs_f64() * 1e3), Some(false)), row));
                }
            }
            moving.retain(|&k| rows[k].is_none());
            // Far pairs first: they take the least proving, so a stop leaves the near ones, which are the ones to name.
            moving.sort_by(|&a, &b| near[b].unwrap_or(f64::NEG_INFINITY).total_cmp(&near[a].unwrap_or(f64::NEG_INFINITY)));
        }
        found(v, &mut rows, &near)?;
        let mut shown = Instant::now();
        let mut queue = moving.iter().copied().enumerate();
        let mut judging = Judging::new(res);
        let mut deferred: Vec<(usize, motion::Upgrade, Duration)> = Vec::new();
        let misses = || ink_kernel::cache::here().0;
        loop {
            if reached() {
                break;
            }
            if shown.elapsed() > BEAT {
                found(v, &mut rows, &near)?;
                shown = Instant::now();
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
                    let asked = over_motion(v, (a, b), self.zones[k], proven, ClaimOptions { accuracy: Some(self.tols[k]), level: level[k], ..opts })?;
                    (k, asked, start.elapsed(), ahead || misses() > before)
                }
                None if waiting.is_empty() => break,
                None => {
                    let Some((k, sent, took, computed)) = receive_before_stop(&rx) else { break };
                    let sent = sent.unwrap_or_else(|p| std::panic::resume_unwind(p));
                    let w = waiting.remove(&k).expect("a pair waits on its search");
                    for (h, search) in w.key.and_then(|key| flying.remove(&key)).unwrap_or_default() {
                        if !reached() {
                            beside(h, move || search.run(), &tx);
                        }
                    }
                    let (start, before) = (Instant::now(), misses());
                    let asked = (w.then)(v, sent)?;
                    (k, asked, w.spent + took + start.elapsed(), w.computed || computed || misses() > before)
                }
            };
            match asked {
                Asked::Done(answer) => {
                    deferred.extend(std::mem::take(&mut v.upgrades).into_iter().map(|up| (k, up, spent)));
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
        // Each takes at most its share of the time left, so none is left unasked for the sake of one that is hard.
        let mut left = deferred.len();
        for (k, up, spent) in deferred {
            found(v, &mut rows, &near)?;
            if reached() {
                break;
            }
            let start = Instant::now();
            let (check, cut) = ink_kernel::stop::within(1.0 / left as f64, || (up.start)(v));
            left -= 1;
            let check = check?;
            if !(cut && check.status == claims::Status::Unknown) {
                rows[k] = Some(report(self.facts[k].pair(Answer::Moving { check }, Some((spent + start.elapsed()).as_secs_f64() * 1e3), Some(false)), row));
            }
        }
        Ok(rows
            .into_iter()
            .enumerate()
            .map(|(k, p)| {
                let p = match &self.unsolved[k] {
                    Some(why) => report(self.facts[k].pair(Answer::Unsolved(why.clone()), None, None), row),
                    None => p.unwrap_or_else(|| {
                        debug_assert!(reached(), "every pair is checked unless the time limit passed");
                        report(self.facts[k].pair(Answer::NotBegun, None, None), row)
                    }),
                };
                Pair { near: near[k], level: level[k].filter(|_| p.status() == claims::Status::Unknown), ..p }
            })
            .collect())
    }
}

fn prove_pairs(
    v: &mut ModelView,
    questions: &[Question],
    asks: &[(usize, usize, Option<Framed>)],
    batch: std::ops::Range<usize>,
    facts: &[Facts],
    res: Option<f64>,
    row: &Row,
) -> Vec<(usize, Option<Pair>)> {
    use rayon::prelude::*;
    if reached() {
        return Vec::new();
    }
    let now = v.ctx.clone();
    let questions = &questions[batch.clone()];
    let asks: Vec<(usize, usize, Option<&Framed>)> = asks.iter().filter(|a| batch.contains(&a.1)).map(|(k, q, fr)| (*k, q - batch.start, fr.as_ref())).collect();
    let mut of: Vec<Vec<usize>> = vec![Vec::new(); questions.len()];
    for (n, &(_, q, _)) in asks.iter().enumerate() {
        of[q].push(n);
    }
    let reads: Vec<Vec<(u32, (f64, f64))>> = questions.iter().map(|q| v.ranged_reads(&[q.turn.as_ref().map_or(q.node, |t| t.world)])).collect();
    let nodes: Vec<_> = questions.iter().map(|q| motion::at_moment(v, q.node)).collect();
    let quantity = Some(crate::units::Quantity::Length);
    let g = &v.doc.g;
    let why: Vec<Option<String>> =
        asks.iter().map(|(_, q, fr)| crate::validity::outside_region(&v.doc, &now, questions[*q].region, fr.as_ref().map(|fr| &fr.at), questions[*q].tol, res)).collect();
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
            let ctx = q.ready.as_ref().map_or_else(|| now.clone(), |r| r.at(now.t));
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
            let but = |except: Option<(u32, u32)>| except.map(|(a, z)| ink_kernel::query::Except { a: Arc::new(Tape::new(g, a)), b: Arc::new(Tape::new(g, z)) });
            let except = but(q.except);
            let mut p = ranged::prove_except(tape, except.as_ref(), &ctx, lo, hi, if q.framed { &shared } else { world });
            let kept = ink_kernel::cache::here().1;
            // A shared-frame witness still passes through framed() below.
            // If its enlarged cube fails, retry in the original world frame.
            if except.is_none() {
                claims::try_ball(&mut p, tape, &ctx, q.region);
            }
            // Found at one value of an allowance, it is an overlap where it is one at every value.
            let mut everywhere = q.ready.as_ref().is_none_or(|r| r.at_every_value(g, &p.verdict));
            if let (false, false, Some((node, except))) = (everywhere, matches!(p.verdict, Verdict::Proven), q.thinnest) {
                let least = ranged::prove_except(&Arc::new(Tape::new(g, node)), but(except).as_ref(), &ctx, lo, hi, world);
                if matches!(least.verdict, Verdict::Disproven { .. }) {
                    (p, everywhere) = (least, true);
                }
            }
            let proof_ms = asked.elapsed();
            let measured = std::cell::OnceCell::new();
            let volume = || *measured.get_or_init(|| q.ready.is_none().then(|| overlap_volume(tape, &at_witness(&p.verdict, &ctx)?, q.region)).flatten());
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
                    // An overlap at some values only, or left open where the allowances add both ways: its claim says what that is.
                    let settled = |a: &Answer| match a {
                        Answer::Still { check, .. } if q.ready.is_some() => match check.status {
                            claims::Status::Holds => true,
                            claims::Status::Fails => everywhere,
                            claims::Status::Unknown => q.thinnest.is_some(),
                        },
                        _ => true,
                    };
                    let pair = answer.filter(settled).map(|answer| {
                        let ms = if first { proof_ms } else { start.elapsed() };
                        let cached = (!std::mem::take(&mut first) || kept).then_some(true);
                        report(facts[*k].pair(answer, Some(ms.as_secs_f64() * 1e3), cached), row)
                    });
                    (*k, pair)
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// `ctx` with every ranged number where the witness has it: over the whole range a clash has no one volume.
fn at_witness(found: &Verdict, ctx: &Ctx) -> Option<Ctx> {
    let Verdict::Disproven { params, .. } = found else { return None };
    let ranged = params.iter().filter(|(k, _)| ctx.p_spans.get(*k).is_some() && !ctx.p_spans.is_derived(*k));
    Some(ranged.fold(ctx.clone(), |at, &(k, x)| at.with_param(k, (x, x))))
}

fn framed(p: &Proof, fr: &Framed, tape: &Tape, ctx: &Ctx, tol: f64) -> Option<Proof> {
    use ink_core::interval::I;
    let verdict = match &p.verdict {
        Verdict::Proven => Verdict::Proven,
        Verdict::Disproven { witness, t, value, params } => {
            let (w, off) = fr.world(*witness);
            let h = fr.cube(tol, off);
            let at = at_witness(&p.verdict, ctx)?;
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
    Some(Proof { verdict, res: p.res, tol, exact: p.exact, loose: Vec::new(), deepest: p.deepest.map(|(at, depth)| (fr.world(at).0, depth)) })
}

pub(super) fn over_motion(v: &mut ModelView, fields: (u32, u32), zone: Option<u32>, proven: Option<motion::ProvenBox>, opts: ClaimOptions) -> Result<Asked<Answer>, InkError> {
    let claim = claims::pair_claim(&mut v.doc.g, fields, zone);
    claims::ask_with_box(v, claim, None, opts, proven)?.then(v, move |_, check| Ok(Asked::Done(Answer::Moving { check })))
}

/// About how much of `a` and `b` is inside both, mm³. None where nothing is found, or either is unbounded.
pub fn shared_volume(v: &mut ModelView, a: u32, b: u32) -> Option<f64> {
    if !(v.whole(a) || v.whole(b)) {
        return None;
    }
    let (p, q) = (v.bounds(a)?, v.bounds(b)?);
    let region = (std::array::from_fn(|k| p.0[k].max(q.0[k])), std::array::from_fn(|k| p.1[k].min(q.1[k])));
    let both = v.doc.g.max(a, b);
    overlap_volume(&Arc::new(Tape::new(&v.doc.g, both)), &v.ctx, region)
}

fn overlap_volume(tape: &Arc<Tape>, ctx: &Ctx, (lo, hi): (V3, V3)) -> Option<f64> {
    let (blo, bhi, _) = query::bounds_quick(tape, ctx, lo, hi)?;
    Some(query::measured(tape, &[None], false, ctx, blo, bhi, query::Until::Accuracy(query::ACCURACY)).sums[0])
}
