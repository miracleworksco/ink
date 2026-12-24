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
        let reads = Self::inputs_of(&self.doc, &mut self.inputs, f).to_vec();
        for &t in moments.iter().take_while(|_| !ink_kernel::stop::reached()) {
            let ctx = Ctx { t, ..self.ctx.clone() };
            let key = (f, Scope::of(&ctx, &reads), t.to_bits());
            let w = self.finding.get_or_insert_with(Finding::new);
            if w.at.contains_key(&key) {
                continue;
            }
            let (i, field, at) = (w.jobs.len(), field.clone(), ctx.clone());
            w.at.insert(key, i);
            w.jobs.push(Job { f, ctx, opts: *opts, reach: None, proof: None });
            if let Some(r) = self.known_reach(f, &at) {
                self.prove_job(i, r, ahead(|| ()).1);
                continue;
            }
            self.finding.as_ref().expect("proofs being found").send(i, move || {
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
            Sent::Reach(reach, n) => self.prove_job(i, reach, n),
            Sent::Proof(tape, proof, n) => w.jobs[i].proof = Some((tape, proof, n)),
        }
        true
    }

    /// Starts job `i`'s proof over its region, now found.
    fn prove_job(&mut self, i: usize, reach: Reach, n: Counts) {
        let w = self.finding.as_mut().expect("proofs being found");
        let (f, ctx, opts) = (w.jobs[i].f, w.jobs[i].ctx.clone(), w.jobs[i].opts);
        w.jobs[i].reach = Some((reach, n));
        let c = self.clip_to(f, reach);
        let tape = Arc::new(Tape::new(&self.doc.g, c));
        self.finding.as_ref().expect("proofs being found").send(i, move || {
            let (p, n) = ahead(|| prove_in(&tape, None, &ctx, reach, &opts));
            Sent::Proof(tape, p, n)
        });
    }

    pub(crate) fn forget_ahead(&mut self) {
        self.finding = None;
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
