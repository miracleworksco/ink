//! Many claims of one view asked side by side.

use super::{Answers, ModelView};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// How long the first are asked alone: most designs have few, and are done before a copy would be made.
const ALONE: Duration = Duration::from_millis(250);

/// The most copies of the view made: each holds the whole model.
const COPIES: usize = 7;

/// The most nodes the copies' graphs hold together, some 130 bytes each with what is kept by them: 2 GB. A printer of 4,400
/// close pairs has 2 million, and as many copies as there are workers; the same one with its wires laid 60, and none.
const NODES: usize = 15_000_000;

impl ModelView {
    /// Makes, on any thread, another view of a copy of the model: at the same moment, motion and scope, with the regions
    /// this one has found.
    pub(crate) fn copied(&self) -> impl FnOnce() -> ModelView + Send + use<> {
        let (doc, ctx, known, covers) = (self.doc.clone(), self.ctx.clone(), self.known.clone(), self.covers.clone());
        let (unsolved, refused, overrides) = (self.unsolved.clone(), self.refused.clone(), self.overrides.clone());
        let (path, cover_tag, motion, by_file) = (self.path.clone(), self.cover_tag.clone(), self.motion, self.by_file);
        let (loaded_t, pinned, t_param, search_boxes, most_boxes, plane) = (self.loaded_t, self.pinned, self.t_param, self.search_boxes, self.most_boxes, self.plane);
        let (reaches, boxes, tapes) = (self.answers.reaches.clone(), self.answers.boxes.clone(), self.answers.tapes.clone());
        move || ModelView {
            answers: Answers { reaches, boxes, tapes, ..Default::default() },
            known,
            covers,
            unsolved,
            refused,
            overrides,
            path,
            cover_tag,
            motion,
            by_file,
            loaded_t,
            pinned,
            t_param,
            search_boxes,
            most_boxes,
            plane,
            ..ModelView::new(doc, ctx)
        }
    }

    /// `ask` of each of `asks`, in their order. What it takes long over is asked side by side, each worker of a copy of this
    /// view, so `ask` says nothing that rests on which others were asked before it. Over a motion one after another: a
    /// question there takes a share of the time left, which is one for the whole process (`ink_kernel::stop::within`).
    pub fn side_by_side<A: Sync, T: Send>(&mut self, asks: &[A], ask: impl Fn(&mut ModelView, &A) -> T + Sync) -> Vec<T> {
        let began = Instant::now();
        let mut told: Vec<T> = Vec::with_capacity(asks.len());
        while told.len() < asks.len() && (self.motion.is_some() || began.elapsed() < ALONE) {
            told.push(ask(self, &asks[told.len()]));
        }
        told.extend(self.on_copies(&asks[told.len()..], ask));
        told
    }

    /// How many views may be asked beside each other, this one with them.
    pub fn abreast(&self) -> usize {
        rayon::current_num_threads().min(1 + COPIES.min(NODES / self.doc.g.nodes.len().max(1)))
    }

    /// [`Self::side_by_side`] from the first, over a motion too: what time is left is all of theirs together.
    pub fn on_copies<A: Sync, T: Send>(&mut self, left: &[A], ask: impl Fn(&mut ModelView, &A) -> T + Sync) -> Vec<T> {
        let workers = left.len().min(self.abreast());
        if workers < 2 {
            return left.iter().map(|a| ask(self, a)).collect();
        }
        let (next, found) = (AtomicUsize::new(0), Mutex::new(Vec::with_capacity(left.len())));
        let work = |v: &mut ModelView| {
            while let Some((k, a)) = Some(next.fetch_add(1, Relaxed)).and_then(|k| Some((k, left.get(k)?))) {
                let told = ask(v, a);
                found.lock().unwrap_or_else(|e| e.into_inner()).push((k, told));
            }
        };
        let all = || {
            std::thread::scope(|scope| {
                for _ in 1..workers {
                    // Those already done need no more copies.
                    if next.load(Relaxed) >= left.len() {
                        break;
                    }
                    let copy = self.copied();
                    let work = &work;
                    scope.spawn(move || work(&mut copy()));
                }
                work(self);
            })
        };
        ink_kernel::stop::beside(all);
        let mut found = found.into_inner().unwrap_or_else(|e| e.into_inner());
        found.sort_unstable_by_key(|f| f.0);
        found.into_iter().map(|f| f.1).collect()
    }
}
