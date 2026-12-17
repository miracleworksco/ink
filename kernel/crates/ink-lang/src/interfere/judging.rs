use super::*;
use crate::motion::Found;
use crate::view::receive_before_stop;
use ink_kernel::stop::reached;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub type Row<'a> = dyn Fn(&Pair) -> Option<serde_json::Value> + Sync + 'a;

pub(super) fn report(p: Pair, row: &Row) -> Pair {
    let mut done = serde_json::json!({"done": p.items, "status": p.status().as_str(), "ms": p.ms});
    if let Some(r) = row(&p) {
        done["row"] = r;
    }
    claims::progress(done);
    p
}

const AHEAD: usize = 64;

pub(super) type Judged = (usize, std::thread::Result<Option<crate::Reach>>, bool);

pub(super) enum Judgement {
    Region(crate::Reach),
    Search(crate::view::ReachSearch),
}

pub(super) struct Judging {
    tx: std::sync::mpsc::Sender<Judged>,
    rx: std::sync::mpsc::Receiver<Judged>,
    res: Option<f64>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    sent: usize,
    pending: HashMap<usize, PendingJudgement>,
}

struct PendingJudgement {
    key: (u32, crate::view::Scope),
    answer: Option<(Option<crate::Reach>, bool)>,
}

impl Judging {
    pub(super) fn new(res: Option<f64>) -> Judging {
        let (tx, rx) = std::sync::mpsc::channel();
        Judging { tx, rx, res, stop: Default::default(), sent: 0, pending: HashMap::new() }
    }

    pub(super) fn before(&mut self, plan: &Plan, v: &mut ModelView, moving: &[usize], p: usize) -> bool {
        while self.sent < moving.len().min(p + 1 + AHEAD) && !reached() {
            let q = self.sent;
            if let Some((key, judgement)) = plan.judge_ahead(v, moving[q], self.res) {
                let answer = match judgement {
                    Judgement::Region(r) => Some((Some(r), false)),
                    Judgement::Search(search) => {
                        judge(q, move || search.run(), &self.tx, &self.stop);
                        None
                    }
                };
                self.pending.insert(q, PendingJudgement { key, answer });
            }
            self.sent += 1;
        }
        if !self.pending.contains_key(&p) {
            return false;
        }
        while self.pending[&p].answer.is_none() {
            let Some((q, r, computed)) = receive_before_stop(&self.rx) else { return false };
            let r = r.unwrap_or_else(|p| std::panic::resume_unwind(p));
            self.pending.get_mut(&q).expect("judgement begun").answer = Some((r, computed));
        }
        let PendingJudgement { key, answer } = self.pending.remove(&p).expect("judgement begun");
        let (r, computed) = answer.expect("its judgement is back");
        if let Some(r) = r {
            v.found_ahead(key, r);
        }
        computed
    }
}

impl Drop for Judging {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

pub(super) fn judge(q: usize, search: impl FnOnce() -> crate::Reach + Send + 'static, tx: &std::sync::mpsc::Sender<Judged>, stop: &Arc<std::sync::atomic::AtomicBool>) {
    let (tx, stop) = (tx.clone(), stop.clone());
    ink_kernel::runners::spawn(move || {
        let before = ink_kernel::cache::here().0;
        let begun = || !stop.load(std::sync::atomic::Ordering::Relaxed) && !reached();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| begun().then(search)));
        _ = tx.send((q, r, ink_kernel::cache::here().0 > before));
    });
}

pub(super) type Sent = (usize, std::thread::Result<Found>, Duration, bool);

pub(super) fn beside(k: usize, search: impl FnOnce() -> Found + Send + 'static, tx: &std::sync::mpsc::Sender<Sent>) {
    let tx = tx.clone();
    ink_kernel::runners::spawn(move || {
        let start = Instant::now();
        let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(search));
        _ = tx.send((k, found, start.elapsed(), !ink_kernel::cache::here().1));
    });
}
