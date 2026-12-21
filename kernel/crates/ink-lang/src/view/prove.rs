use super::{ModelView, Scope};
use crate::Reach;
use ink_core::eval::Ctx;
use ink_core::tape::Tape;
use ink_kernel::cache::{Counts, ahead};
use ink_kernel::query::{Ended, Verdict, max_extent};
use ink_kernel::ranged::{self, Proof, ProofOptions};
use ink_kernel::stop::reached;
use std::collections::HashMap;
use std::sync::Arc;

fn prove_in(tape: &Arc<Tape>, except: Option<&ink_kernel::query::Except>, ctx: &Ctx, reach: Reach, opts: &ProofOptions) -> Proof {
    let Reach { lo, hi, stopped, .. } = reach;
    if stopped {
        return Proof {
            verdict: Verdict::Unknown { cells: 0, volume: 0.0, ended: Ended::Stopped, cell: None, attained: None, hunt: None },
            res: opts.res.unwrap_or_else(|| max_extent(lo, hi)),
            tol: opts.tol,
            exact: false,
            loose: Vec::new(),
            deepest: None,
        };
    }
    ranged::prove_except(tape, except, ctx, lo, hi, opts)
}

impl ModelView {
    pub fn accuracy(&self) -> f64 {
        (2.0 * self.finest()).min(0.05)
    }

    pub fn proof_options(&self, res: Option<f64>, tol: f64) -> ProofOptions {
        let finest = if tol > 0.0 { 0.5 * tol } else { self.finest() };
        ProofOptions { res, finest, depth: ink_kernel::scope::PARAM_SPLITS, tol, boxes: self.search_boxes }
    }

    pub fn finest(&self) -> f64 {
        self.doc.finest()
    }

    pub fn prove(&mut self, f: u32, res: Option<f64>, tol: f64) -> (Proof, bool) {
        let opts = self.proof_options(res, tol);
        self.prove_with(f, &opts)
    }

    pub fn prove_except(&mut self, f: u32, except: Option<(u32, u32)>, res: Option<f64>, tol: f64) -> (Proof, bool, Arc<Tape>) {
        let opts = self.proof_options(res, tol);
        if !self.plane && !self.prefetched.is_empty() {
            let scope = match except {
                Some((a, b)) => self.scope(&[f, a, b]),
                None => self.scope(&[f]),
            };
            if let Some((_, reach, tape, proof)) = self.prefetched.get(&(f, except, scope)).filter(|e| e.0 == opts).cloned() {
                let reach_node = except.map_or(f, |(a, b)| crate::claims::subset_reach(a, b));
                let rkey = (reach_node, self.scope(&[reach_node]));
                let tkey = (f, self.scope(&[f]));
                if !reach.stopped && !reached() {
                    self.answers.reaches.insert(rkey, reach);
                    self.answers.tapes.insert(tkey, tape.clone());
                }
                return (proof, reach.whole, tape);
            }
        }
        let Some(except) = except else {
            let (p, whole) = self.prove_with(f, &opts);
            return (p, whole, self.clipped(f));
        };
        let (a, b) = except;
        let r = self.reach(crate::claims::subset_reach(a, b));
        let clip = self.clip_to(f, r);
        let tape = Arc::new(Tape::new(&self.doc.g, clip));
        let e = ink_kernel::query::Except { a: self.clipped(a), b: Arc::new(Tape::new(&self.doc.g, b)) };
        (prove_in(&tape, Some(&e), &self.ctx, r, &opts), r.whole, tape)
    }

    pub fn prove_with(&mut self, f: u32, opts: &ProofOptions) -> (Proof, bool) {
        if !self.plane && !self.prefetched.is_empty() {
            let scope = self.scope(&[f]);
            if let Some((_, reach, tape, proof)) = self.prefetched.get(&(f, None, scope.clone())).filter(|e| e.0 == *opts).cloned() {
                if !reach.stopped && !reached() {
                    self.answers.reaches.insert((f, scope.clone()), reach);
                    self.answers.tapes.insert((f, scope), tape);
                }
                return (proof, reach.whole);
            }
        }
        if (self.finding.is_some() || !self.ahead_at.is_empty()) && !self.plane {
            let key = (f, self.scope(&[f]));
            let at = (f, key.1.clone(), self.ctx.t.to_bits());
            if !self.ahead_at.is_empty() && !self.finding.as_ref().is_some_and(|w| w.at.contains_key(&at)) {
                let moments = std::mem::take(&mut self.ahead_at);
                self.prove_ahead(f, opts, &moments);
                self.ahead_at = moments;
            }
            if let Some(i) = self.finding.as_mut().and_then(|w| w.at.remove(&at)) {
                while self.finding.as_ref().is_some_and(|w| w.jobs[i].proof.is_none()) {
                    if !self.receive() {
                        self.forget_ahead();
                    }
                }
                if let Some(w) = &mut self.finding {
                    let j = &mut w.jobs[i];
                    let ((reach, a), (tape, proof, b)) = (j.reach.expect("its reach"), j.proof.take().expect("its proof"));
                    if j.opts == *opts {
                        let stopped = reach.stopped || proof.stopped();
                        if reached() || !stopped {
                            a.accept();
                            b.accept();
                            if !stopped && !reached() {
                                self.answers.reaches.insert(key.clone(), reach);
                                self.answers.tapes.insert(key, tape);
                            }
                            return (proof, reach.whole);
                        }
                    }
                }
            }
        }
        let reach = self.reach(f);
        let tape = self.clipped_to(f, reach);
        (prove_in(&tape, None, &self.ctx, reach, opts), reach.whole)
    }

    pub(crate) fn prove_ahead(&mut self, f: u32, opts: &ProofOptions, moments: &[f64]) {
        let (field, window) = (Arc::new(Tape::new(&self.doc.g, f)), self.doc.domain());
        let reads = Self::inputs_of(&self.doc, &mut self.inputs, f);
        for &t in moments.iter().take_while(|_| !ink_kernel::stop::reached()) {
            let ctx = Ctx { t, ..self.ctx.clone() };
            let key = (f, Scope::of(&ctx, reads), t.to_bits());
            let w = self.finding.get_or_insert_with(Finding::new);
            if w.at.contains_key(&key) {
                continue;
            }
            let (i, field, at) = (w.jobs.len(), field.clone(), ctx.clone());
            w.at.insert(key, i);
            w.jobs.push(Job { f, ctx, opts: *opts, reach: None, proof: None });
            w.send(i, move || {
                let (r, n) = ahead(|| crate::reach_of(&field, window, &at));
                Sent::Reach(r, n)
            });
        }
    }

    pub(super) fn receive(&mut self) -> bool {
        let w = self.finding.as_mut().expect("proofs being found");
        let Some((i, sent)) = receive_before_stop(&w.rx) else { return false };
        match sent.unwrap_or_else(|p| std::panic::resume_unwind(p)) {
            Sent::Stopped if !ink_kernel::stop::reached() => return false,
            Sent::Stopped => {}
            Sent::Reach(..) if ink_kernel::stop::reached() => {}
            Sent::Reach(reach, n) => {
                let (f, ctx, opts) = (w.jobs[i].f, w.jobs[i].ctx.clone(), w.jobs[i].opts);
                w.jobs[i].reach = Some((reach, n));
                let c = self.clip_to(f, reach);
                let tape = Arc::new(Tape::new(&self.doc.g, c));
                let w = self.finding.as_mut().expect("proofs being found");
                w.send(i, move || {
                    let (p, n) = ahead(|| prove_in(&tape, None, &ctx, reach, &opts));
                    Sent::Proof(tape, p, n)
                });
            }
            Sent::Proof(tape, proof, n) => w.jobs[i].proof = Some((tape, proof, n)),
        }
        true
    }

    pub(crate) fn prove_batch_ahead(&mut self, items: Vec<(u32, Option<(u32, u32)>, Ctx, ProofOptions, Option<Reach>)>) {
        use rayon::prelude::*;
        if self.plane || reached() || items.is_empty() {
            return;
        }
        let mut seen = std::collections::HashSet::new();
        let mut prepared = Vec::with_capacity(items.len());
        let mut reach_keys: HashMap<(u32, Scope), usize> = HashMap::new();
        let mut reach_jobs: Vec<(u32, Scope, Ctx, Option<Reach>)> = Vec::new();
        for (f, except, ctx, opts, known_reach) in items {
            let scope = match except {
                Some((a, b)) => self.scope_at(&ctx, &[f, a, b]),
                None => self.scope_at(&ctx, &[f]),
            };
            let key = (f, except, scope);
            if self.prefetched.contains_key(&key) || !seen.insert(key.clone()) {
                continue;
            }
            let ridx = match known_reach {
                Some(r) => Err(r),
                None => {
                    let rnode = except.map_or(f, |(a, b)| crate::claims::subset_reach(a, b));
                    let rscope = self.scope_at(&ctx, &[rnode]);
                    let idx = *reach_keys.entry((rnode, rscope.clone())).or_insert_with(|| {
                        let cached = (ctx == self.ctx).then(|| self.answers.reaches.get(&(rnode, rscope.clone())).copied()).flatten();
                        let idx = reach_jobs.len();
                        reach_jobs.push((rnode, rscope, ctx.clone(), cached));
                        idx
                    });
                    Ok(idx)
                }
            };
            prepared.push((key, f, except, ctx, opts, ridx));
        }
        if prepared.is_empty() {
            return;
        }
        let (g, window) = (&self.doc.g, self.doc.domain());
        let reaches: Vec<Reach> = reach_jobs
            .par_iter()
            .map(|(node, _, ctx, cached)| {
                if let Some(r) = cached {
                    return *r;
                }
                if reached() {
                    return Reach { lo: window.0, hi: window.1, whole: false, stopped: true };
                }
                let tape = Arc::new(Tape::new(g, *node));
                crate::reach_of(&tape, window, ctx)
            })
            .collect();
        let jobs: Vec<_> = prepared
            .into_iter()
            .map(|(key, f, except, ctx, opts, ridx)| {
                let reach = match ridx {
                    Ok(i) => reaches[i],
                    Err(r) => r,
                };
                let clip = (!reach.stopped && !reached()).then(|| {
                    let cf = self.clip_to(f, reach);
                    let ca = except.map(|(a, _)| self.clip_to(a, reach));
                    (cf, ca)
                });
                (key, except, ctx, opts, reach, clip)
            })
            .collect();
        let g = &self.doc.g;
        let found: Vec<_> = jobs
            .into_par_iter()
            .filter_map(|(key, except, ctx, opts, reach, clip)| {
                if reached() {
                    return None;
                }
                let (clip_f, clip_a) = clip?;
                let tape = Arc::new(Tape::new(g, clip_f));
                let ex = except.zip(clip_a).map(|((_, b), ca)| ink_kernel::query::Except { a: Arc::new(Tape::new(g, ca)), b: Arc::new(Tape::new(g, b)) });
                let proof = prove_in(&tape, ex.as_ref(), &ctx, reach, &opts);
                let stopped = reach.stopped || proof.stopped();
                (!stopped || reached()).then_some((key, (opts, reach, tape, proof)))
            })
            .collect();
        self.prefetched.extend(found);
    }

    pub(crate) fn insert_reach(&mut self, f: u32, r: Reach) {
        if !self.plane && !r.stopped && !reached() {
            let key = (f, self.scope(&[f]));
            self.answers.reaches.entry(key).or_insert(r);
        }
    }

    pub(crate) fn prefetched_proof(&mut self, f: u32, except: Option<(u32, u32)>, ctx: &Ctx) -> Option<Proof> {
        let scope = match except {
            Some((a, b)) => self.scope_at(ctx, &[f, a, b]),
            None => self.scope_at(ctx, &[f]),
        };
        self.prefetched.get(&(f, except, scope)).map(|e| e.3.clone())
    }

    pub(crate) fn forget_ahead(&mut self) {
        self.finding = None;
        self.prefetched.clear();
    }
}

pub(crate) fn receive_before_stop<T>(rx: &std::sync::mpsc::Receiver<T>) -> Option<T> {
    use std::sync::mpsc::RecvTimeoutError;
    loop {
        let stopped = ink_kernel::stop::reached();
        match rx.recv_timeout(std::time::Duration::from_millis(if stopped { 0 } else { 5 })) {
            Ok(value) => return Some(value),
            Err(RecvTimeoutError::Timeout) if stopped => return None,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => panic!("a search sends what it found"),
        }
    }
}

pub(super) struct Finding {
    tx: std::sync::mpsc::Sender<(usize, std::thread::Result<Sent>)>,
    rx: std::sync::mpsc::Receiver<(usize, std::thread::Result<Sent>)>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    pub(super) at: HashMap<(u32, Scope, u64), usize>,
    jobs: Vec<Job>,
}

struct Job {
    f: u32,
    ctx: Ctx,
    opts: ProofOptions,
    reach: Option<(Reach, Counts)>,
    proof: Option<(Arc<Tape>, Proof, Counts)>,
}

pub(super) enum Sent {
    Reach(Reach, Counts),
    Proof(Arc<Tape>, Proof, Counts),
    Stopped,
}

impl Finding {
    pub(super) fn new() -> Finding {
        let (tx, rx) = std::sync::mpsc::channel();
        Finding { tx, rx, stop: Default::default(), at: HashMap::new(), jobs: Vec::new() }
    }

    pub(super) fn send(&self, i: usize, run: impl FnOnce() -> Sent + Send + 'static) {
        let (tx, stop) = (self.tx.clone(), self.stop.clone());
        ink_kernel::runners::spawn(move || {
            if !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let sent = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| if ink_kernel::stop::reached() { Sent::Stopped } else { run() }));
                _ = tx.send((i, sent));
            }
        });
    }
}

impl Drop for Finding {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
