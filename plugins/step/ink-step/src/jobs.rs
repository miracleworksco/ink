//! A pool of jobs that make more jobs: each job's follow-ups are taken up as soon as it is done,
//! ahead of jobs not yet begun, so work that waits on other work never waits on a barrier.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard};

fn lock<Q>(m: &Mutex<Q>) -> MutexGuard<'_, Q> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs `jobs`, and every job `run` returns from one, on up to `workers` threads (the calling
/// thread among them; a thread the system will not start leaves its share to the others) until
/// none is left. A job's follow-ups go to the front of the queue, in the order given. A job that
/// panics frees its thread for the others, and the panic is raised here once all have stopped.
pub(crate) fn run_jobs<J: Send>(workers: usize, jobs: Vec<J>, run: impl Fn(J) -> Vec<J> + Sync) {
    struct Queue<J> {
        jobs: VecDeque<J>,
        busy: usize,
    }
    // A job done (or unwinding) frees its worker and wakes the others either way.
    struct Done<'a, J>(&'a Mutex<Queue<J>>, &'a Condvar);
    impl<J> Drop for Done<'_, J> {
        fn drop(&mut self) {
            lock(self.0).busy -= 1;
            self.1.notify_all();
        }
    }
    if jobs.is_empty() {
        return;
    }
    let queue = Mutex::new(Queue { jobs: jobs.into(), busy: 0 });
    let wake = Condvar::new();
    let work = || loop {
        let job = {
            let mut q = lock(&queue);
            loop {
                if let Some(j) = q.jobs.pop_front() {
                    q.busy += 1;
                    break Some(j);
                }
                if q.busy == 0 {
                    break None;
                }
                q = wake.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        let Some(job) = job else { return };
        let _done = Done(&queue, &wake);
        let follow = run(job);
        let mut q = lock(&queue);
        for j in follow.into_iter().rev() {
            q.jobs.push_front(j);
        }
    };
    std::thread::scope(|s| {
        let work = &work;
        for _ in 1..workers.max(1) {
            if std::thread::Builder::new().spawn_scoped(s, work).is_err() {
                break;
            }
        }
        work();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn every_job_and_follow_up_runs_once() {
        // Job n makes jobs n-1 and n-2 (a Fibonacci tree): every one runs, on any thread count.
        for workers in [1, 2, 7] {
            let ran = AtomicUsize::new(0);
            run_jobs(workers, vec![12u32, 5], |n| {
                ran.fetch_add(1, Ordering::Relaxed);
                if n >= 2 { vec![n - 1, n - 2] } else { Vec::new() }
            });
            let fib_nodes = |n: u32| -> usize {
                let mut c = vec![1usize, 1];
                for k in 2..=n as usize {
                    c.push(c[k - 1] + c[k - 2] + 1);
                }
                c[n as usize]
            };
            assert_eq!(ran.load(Ordering::Relaxed), fib_nodes(12) + fib_nodes(5), "{workers} workers");
        }
    }

    #[test]
    fn follow_ups_go_ahead_of_jobs_not_begun() {
        // One worker: job 0's follow-ups run before job 1 starts.
        let order = Mutex::new(Vec::new());
        run_jobs(1, vec![0u32, 1], |n| {
            lock(&order).push(n);
            if n == 0 { vec![10, 11] } else { Vec::new() }
        });
        assert_eq!(*lock(&order), vec![0, 10, 11, 1]);
    }

    #[test]
    fn a_panicking_job_stops_no_other_and_is_raised() {
        let ran = AtomicUsize::new(0);
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_jobs(4, (0..32u32).collect(), |n| {
                if n == 3 {
                    panic!("job 3");
                }
                ran.fetch_add(1, Ordering::Relaxed);
                Vec::new()
            })
        }));
        assert!(res.is_err(), "the panic is raised");
        assert_eq!(ran.load(Ordering::Relaxed), 31, "the other jobs all ran");
    }
}
