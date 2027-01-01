//! Bounded, deterministic concurrency for live quoting.
//!
//! A live plan is a fan-out of independent, latency-bound calls (vendor APIs, `ink slice` /
//! `ink mesh` exports). Three pieces keep that fast without letting it run wild:
//! - [`ordered_map_by`]: run a closure over items, queued per key (a vendor), with at most a few
//!   workers per key, and return results in input order, so output never depends on which response
//!   lands first. A key's queue only ever waits on its own vendor, so a saturated vendor never
//!   delays another; threads stay bounded by keys x workers, whatever the BOM size.
//! - [`Semaphore`]: a counting gate (std only) shared by everything that should not exceed a cap.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

/// Most HTTP requests in flight to one host (one vendor API) at once; also the most workers one
/// vendor's queue gets, so its workers never outnumber the requests it may have in flight.
pub const PER_HOST_HTTP_CAP: usize = 4;
/// Most CAD exports (`ink slice` / `ink mesh` subprocesses, each a full model evaluation) at once.
pub const EXPORT_CAP: usize = 4;

/// Result of [`spawn_scoped`]: either a running scoped thread or a value computed inline when the
/// OS refused to create another thread.
pub enum ScopedTask<'s, T> {
    Thread(std::thread::ScopedJoinHandle<'s, T>),
    Inline(T),
}

impl<T> ScopedTask<'_, T> {
    /// Wait for the task to finish, re-raising any worker panic on the caller.
    pub fn join(self) -> T {
        match self {
            Self::Thread(h) => h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)),
            Self::Inline(v) => v,
        }
    }
}

/// Spawn `f` on `scope`, falling back to running it inline if the OS refuses to create a thread.
pub fn spawn_scoped<'s, 'e, T: Send + 's>(scope: &'s std::thread::Scope<'s, 'e>, f: impl FnOnce() -> T + Send + 's) -> ScopedTask<'s, T> {
    let task = Arc::new(Mutex::new(Some(f)));
    let worker = Arc::clone(&task);
    match std::thread::Builder::new().spawn_scoped(scope, move || {
        let f = worker.lock().unwrap_or_else(PoisonError::into_inner).take().expect("scoped task runs once");
        f()
    }) {
        Ok(h) => ScopedTask::Thread(h),
        Err(_) => {
            let f = task.lock().unwrap_or_else(PoisonError::into_inner).take().expect("unspawned task runs inline");
            ScopedTask::Inline(f())
        }
    }
}

/// `f(index, item)` for every item on up to `workers` scoped threads, results in input order.
pub fn ordered_map<T: Sync, R: Send>(items: &[T], workers: usize, f: impl Fn(usize, &T) -> R + Sync) -> Vec<R> {
    ordered_map_by(items, |_| (), workers, f)
}

/// `f(index, item)` for every item, results in input order. Items are queued by `key(item)` and each
/// key's queue is worked by at most `per_key` scoped threads, so a queue blocked on one vendor never
/// holds a worker another queue needs. One worker in all runs inline. If a worker thread cannot be
/// spawned, the calling thread works that queue itself, so every item always runs. A panic in `f`
/// propagates to the caller.
pub fn ordered_map_by<T: Sync, R: Send, K: Ord>(items: &[T], key: impl Fn(&T) -> K, per_key: usize, f: impl Fn(usize, &T) -> R + Sync) -> Vec<R> {
    let mut queues: BTreeMap<K, Vec<usize>> = BTreeMap::new();
    for (i, item) in items.iter().enumerate() {
        queues.entry(key(item)).or_default().push(i);
    }
    let per_key = per_key.max(1);
    if items.len() <= 1 || (per_key == 1 && queues.len() <= 1) {
        return items.iter().enumerate().map(|(i, t)| f(i, t)).collect();
    }
    let queues: Vec<(Vec<usize>, AtomicUsize)> = queues.into_values().map(|q| (q, AtomicUsize::new(0))).collect();
    let work = |(queue, next): &(Vec<usize>, AtomicUsize)| {
        let mut out = Vec::new();
        while let Some(&i) = queue.get(next.fetch_add(1, Ordering::Relaxed)) {
            out.push((i, f(i, &items[i])));
        }
        out
    };
    let done: Vec<(usize, R)> = std::thread::scope(|s| {
        let mut handles = Vec::new();
        let mut unstaffed = Vec::new();
        for q in &queues {
            let spawned = (0..per_key.min(q.0.len())).filter_map(|_| std::thread::Builder::new().spawn_scoped(s, || work(q)).ok()).fold(0, |n, h| {
                handles.push(h);
                n + 1
            });
            if spawned == 0 {
                unstaffed.push(q);
            }
        }
        let mut out: Vec<(usize, R)> = unstaffed.into_iter().flat_map(work).collect();
        for h in handles {
            out.extend(h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)));
        }
        out
    });
    let mut slots: Vec<Option<R>> = std::iter::repeat_with(|| None).take(items.len()).collect();
    for (i, r) in done {
        slots[i] = Some(r);
    }
    slots.into_iter().map(|r| r.expect("every index ran exactly once")).collect()
}

/// A counting semaphore: at most `permits` holders of [`Semaphore::acquire`] at once.
#[derive(Debug)]
pub struct Semaphore {
    free: Mutex<usize>,
    freed: Condvar,
}

impl Semaphore {
    pub fn new(permits: usize) -> Self {
        Self { free: Mutex::new(permits.max(1)), freed: Condvar::new() }
    }

    /// Block until a permit is free; it is returned when the guard drops.
    pub fn acquire(&self) -> Permit<'_> {
        let mut free = self.free.lock().unwrap_or_else(PoisonError::into_inner);
        while *free == 0 {
            free = self.freed.wait(free).unwrap_or_else(PoisonError::into_inner);
        }
        *free -= 1;
        Permit(self)
    }

    /// A permit is only useful while the operation it serves has time left.
    pub fn acquire_until(&self, deadline: std::time::Instant) -> Option<Permit<'_>> {
        let mut free = self.free.lock().unwrap_or_else(PoisonError::into_inner);
        while *free == 0 {
            let wait = deadline.checked_duration_since(std::time::Instant::now())?;
            let (guard, result) = self.freed.wait_timeout(free, wait).unwrap_or_else(PoisonError::into_inner);
            if result.timed_out() {
                return None;
            }
            free = guard;
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        *free -= 1;
        Some(Permit(self))
    }
}

/// A held [`Semaphore`] permit.
pub struct Permit<'s>(&'s Semaphore);

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.0.freed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn ordered_map_keeps_input_order_when_late_items_finish_first() {
        let items: Vec<u64> = (0..12).collect();
        // Earlier items sleep longer, so completion order is the reverse of input order.
        let out = ordered_map(&items, 6, |i, &x| {
            std::thread::sleep(Duration::from_millis(5 * (12 - x)));
            (i, x * 10)
        });
        assert_eq!(out, (0..12).map(|x| (x as usize, x * 10)).collect::<Vec<_>>());
        assert_eq!(ordered_map(&[] as &[u8], 4, |_, x| *x), Vec::<u8>::new());
        assert_eq!(ordered_map(&[7u8], 4, |_, x| *x + 1), vec![8]);
    }

    #[test]
    fn a_blocked_key_never_holds_back_another_and_workers_stay_per_key() {
        // 500 items for a stuck vendor ahead of 1 for another. The stuck vendor's items block until
        // the other item runs, and that one waits until all 4 stuck workers are blocked: it can only
        // run if a blocked key leaves it a worker. Peak stuck concurrency is exactly the per-key 4.
        let mut items = vec!["stuck"; 500];
        items.push("free");
        let state = Mutex::new((0usize, 0usize, false)); // (stuck live, stuck peak, released)
        let changed = Condvar::new();
        let wait = |until: &dyn Fn(&(usize, usize, bool)) -> bool| {
            let g = state.lock().unwrap();
            let (g, _) = changed.wait_timeout_while(g, Duration::from_secs(20), |s| !until(s)).unwrap();
            until(&g)
        };
        let out = ordered_map_by(
            &items,
            |k| *k,
            4,
            |i, &k| {
                if k == "free" {
                    assert!(wait(&|s| s.0 >= 4), "the stuck key never had 4 workers blocked");
                    state.lock().unwrap().2 = true;
                } else {
                    {
                        let mut s = state.lock().unwrap();
                        s.0 += 1;
                        s.1 = s.1.max(s.0);
                    }
                    changed.notify_all();
                    assert!(wait(&|s| s.2), "the free key's item never ran while this key was blocked");
                    state.lock().unwrap().0 -= 1;
                }
                changed.notify_all();
                i
            },
        );
        assert_eq!(out, (0..501).collect::<Vec<_>>());
        assert_eq!(state.lock().unwrap().1, 4);
    }

    #[test]
    fn semaphore_never_admits_more_than_its_permits() {
        let gate = Semaphore::new(3);
        let live = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        ordered_map(&[(); 24], 12, |_, _| {
            let _p = gate.acquire();
            let now = live.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(3));
            live.fetch_sub(1, Ordering::SeqCst);
        });
        assert_eq!(peak.load(Ordering::SeqCst), 3);
    }
}
