//! A rolling window over a three-step pipeline whose middle step must run in order.
//!
//! Planning a layer is `first` (slice it: the long step, any order), `then` (order its features
//! from where the layer below ended: quick, strictly in layer order) and a last job (route its
//! travels: any order). Fixed batches of layers waited at each batch's end for its slowest
//! layers with most cores idle (8 of 16 busy on average, planning the X2D gauntlet); here a new
//! layer begins the moment an earlier one is finished with.

use std::collections::HashMap;
use std::sync::Mutex;

struct Flow<A> {
    /// `first(i)` has begun for every `i < begun`.
    begun: usize,
    /// `then(i, _)` has run for every `i < handed`.
    handed: usize,
    /// Last jobs finished.
    done: usize,
    /// Results of `first` not yet handed to `then`.
    ready: HashMap<usize, A>,
    /// One thread at a time hands results on.
    handing: bool,
}

struct Pipeline<A, B, F, T> {
    count: usize,
    window: usize,
    first: F,
    then: Mutex<T>,
    flow: Mutex<Flow<A>>,
    out: Vec<Mutex<Option<B>>>,
}

/// For every `i in 0..count`: run `first(i)` across the pool, hand its result to `then` (one
/// call at a time, in index order), and run the job `then` returns across the pool. Returns the
/// jobs' results in index order. At most `window` indices are ever between the start of `first`
/// and the end of their job, which bounds what `first`'s results keep alive.
pub(super) fn in_order_window<A, B, J>(
    count: usize,
    window: usize,
    first: impl Fn(usize) -> A + Sync,
    then: impl FnMut(usize, A) -> J + Send,
) -> Vec<B>
where
    A: Send,
    B: Send,
    J: FnOnce() -> B + Send,
{
    let pipeline = Pipeline {
        count,
        window: window.max(1),
        first,
        then: Mutex::new(then),
        flow: Mutex::new(Flow {
            begun: 0,
            handed: 0,
            done: 0,
            ready: HashMap::new(),
            handing: false,
        }),
        out: (0..count).map(|_| Mutex::new(None)).collect(),
    };
    rayon::scope(|scope| pump(scope, &pipeline));
    pipeline
        .out
        .into_iter()
        .map(|slot| slot.into_inner().unwrap().expect("every index was planned"))
        .collect()
}

/// Move the pipeline on after any change: begin what the window has room for, and hand on the
/// next result in order if it is ready and no other thread is handing. Every change is followed
/// by a call, and each decision is made under the lock, so nothing ready is left waiting.
fn pump<'s, A, B, J, F, T>(scope: &rayon::Scope<'s>, pipeline: &'s Pipeline<A, B, F, T>)
where
    A: Send,
    B: Send,
    J: FnOnce() -> B + Send + 's,
    F: Fn(usize) -> A + Sync,
    T: FnMut(usize, A) -> J + Send,
{
    loop {
        let mut flow = pipeline.flow.lock().unwrap();
        let begin = flow.begun
            ..pipeline
                .count
                .min(flow.done + pipeline.window)
                .max(flow.begun);
        flow.begun = begin.end;
        let next = flow.handed;
        let ready = if flow.handing {
            None
        } else {
            flow.ready.remove(&next)
        };
        flow.handing |= ready.is_some();
        drop(flow);
        for i in begin {
            scope.spawn(move |scope| {
                let result = (pipeline.first)(i);
                pipeline.flow.lock().unwrap().ready.insert(i, result);
                pump(scope, pipeline);
            });
        }
        let Some(result) = ready else {
            return;
        };
        let job = (pipeline.then.lock().unwrap())(next, result);
        let mut flow = pipeline.flow.lock().unwrap();
        flow.handed += 1;
        flow.handing = false;
        drop(flow);
        // Spawned last, so this thread takes it first: what it frees is freed soonest.
        scope.spawn(move |scope| {
            *pipeline.out[next].lock().unwrap() = Some(job());
            pipeline.flow.lock().unwrap().done += 1;
            pump(scope, pipeline);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// Uneven work (every seventh index is slow, as a few layers of a batch are): results come
    /// back in order, `then` sees every index once and in order with the state it carries, and
    /// no more than the window is ever in flight.
    #[test]
    fn hands_on_in_order_and_never_exceeds_the_window() {
        for (count, window) in [(0, 4), (1, 4), (5, 1), (200, 6), (64, 64), (97, 1000)] {
            let (live, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let mut seen = Vec::new();
            let mut sum_before = 0usize;
            let out: Vec<(usize, usize, usize)> = in_order_window(
                count,
                window,
                |i| {
                    most.fetch_max(live.fetch_add(1, SeqCst) + 1, SeqCst);
                    let spin = if i % 7 == 0 { 40_000 } else { 400 };
                    (0..spin).fold(i as u64, |h, k| {
                        std::hint::black_box(h.wrapping_mul(31).wrapping_add(k))
                    });
                    i * 3
                },
                |i, tripled| {
                    seen.push(i);
                    let before = sum_before;
                    sum_before += i;
                    let live = &live;
                    move || {
                        live.fetch_sub(1, SeqCst);
                        (i, tripled, before)
                    }
                },
            );
            assert_eq!(seen, (0..count).collect::<Vec<_>>());
            let want: Vec<_> = (0..count)
                .map(|i| (i, i * 3, (0..i).sum::<usize>()))
                .collect();
            assert_eq!(out, want);
            assert!(most.into_inner() <= window, "window {window} exceeded");
            assert_eq!(live.into_inner(), 0);
        }
    }

    #[test]
    fn a_panic_in_any_step_comes_out() {
        for step in 0..3 {
            let caught = std::panic::catch_unwind(|| {
                in_order_window(
                    20,
                    4,
                    |i| assert!(step != 0 || i != 9, "first"),
                    |i, ()| {
                        assert!(step != 1 || i != 9, "then");
                        move || assert!(step != 2 || i != 9, "job")
                    },
                )
            });
            assert!(caught.is_err(), "step {step}");
        }
    }
}
