//! One background run at a time: a new one stops the last, and only the newest is told.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use tokio::sync::mpsc as tmpsc;

const STOP_WAIT: Duration = Duration::from_secs(3);

pub type Running<T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send>>;
pub type Job<Q, T> = Arc<dyn Fn(Q) -> Running<T> + Send + Sync>;

pub struct Finished<Q, T> {
    pub asked: Q,
    pub result: Result<T, String>,
}

enum Order<Q> {
    Run(u64, Q),
    Stop,
}

struct Worker<Q> {
    orders: tmpsc::UnboundedSender<Order<Q>>,
    exited: mpsc::Receiver<()>,
    thread: std::thread::JoinHandle<()>,
}

pub struct Runs<Q, T> {
    name: &'static str,
    job: Option<Job<Q, T>>,
    run: u64,
    worker: Option<Worker<Q>>,
    tx: mpsc::Sender<(u64, Finished<Q, T>)>,
    rx: mpsc::Receiver<(u64, Finished<Q, T>)>,
    #[cfg(test)]
    finished: u64,
}

impl<Q: Clone + Send + 'static, T: Send + 'static> Runs<Q, T> {
    pub fn with_job(name: &'static str, job: Option<Job<Q, T>>) -> Runs<Q, T> {
        let (tx, rx) = mpsc::channel();
        Runs {
            name,
            job,
            run: 0,
            worker: None,
            tx,
            rx,
            #[cfg(test)]
            finished: 0,
        }
    }

    pub fn enabled(&self) -> bool {
        self.job.is_some()
    }

    #[cfg(test)]
    pub(crate) fn finished(&self) -> u64 {
        self.finished
    }

    pub fn start(&mut self, asked: Q) -> bool {
        let Some(job) = self.job.clone() else { return false };
        self.run += 1;
        if self.worker.is_none() {
            match spawn_worker(self.name, job, self.tx.clone()) {
                Ok(w) => self.worker = Some(w),
                Err(e) => {
                    let _ = self.tx.send((self.run, Finished { asked, result: Err(format!("its thread would not start: {e}")) }));
                    return true;
                }
            }
        }
        if let Some(w) = &self.worker {
            let _ = w.orders.send(Order::Run(self.run, asked));
        }
        true
    }

    pub fn stop(&mut self) {
        if let Some(w) = &self.worker {
            let _ = w.orders.send(Order::Stop);
        }
        self.run += 1;
    }

    pub fn poll(&mut self) -> Option<Finished<Q, T>> {
        let mut newest = None;
        while let Ok((run, done)) = self.rx.try_recv() {
            if run == self.run {
                newest = Some(done);
            }
        }
        #[cfg(test)]
        {
            self.finished += u64::from(newest.is_some());
        }
        newest
    }

    #[cfg(test)]
    pub(crate) fn wait_sent(&self, most: Duration) -> bool {
        match self.rx.recv_timeout(most) {
            Ok(sent) => self.tx.send(sent).is_ok(),
            Err(_) => false,
        }
    }
}

fn spawn_worker<Q: Clone + Send + 'static, T: Send + 'static>(name: &str, job: Job<Q, T>, tx: mpsc::Sender<(u64, Finished<Q, T>)>) -> std::io::Result<Worker<Q>> {
    let (orders, mut inbox) = tmpsc::unbounded_channel::<Order<Q>>();
    let (said_exit, exited) = mpsc::channel();
    let thread = std::thread::Builder::new().name(name.into()).spawn(move || {
        match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(async {
                let mut next = inbox.recv().await;
                while let Some(order) = next.take() {
                    let Order::Run(run, asked) = order else {
                        next = inbox.recv().await;
                        continue;
                    };
                    let running = job(asked.clone());
                    tokio::select! {
                        r = running => {
                            let _ = tx.send((run, Finished { asked, result: r.map_err(|e| format!("{e:#}")) }));
                            next = inbox.recv().await;
                        }
                        order = inbox.recv() => next = order,
                    }
                }
            }),
            Err(e) => {
                while let Some(order) = inbox.blocking_recv() {
                    if let Order::Run(run, asked) = order {
                        let _ = tx.send((run, Finished { asked, result: Err(format!("its runtime would not start: {e}")) }));
                    }
                }
            }
        }
        let _ = said_exit.send(());
    })?;
    Ok(Worker { orders, exited, thread })
}

impl<Q, T> Drop for Runs<Q, T> {
    fn drop(&mut self) {
        let Some(Worker { orders, exited, thread }) = self.worker.take() else { return };
        drop(orders);
        if exited.recv_timeout(STOP_WAIT).is_ok() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
pub(crate) fn wait<Q: Clone + Send + 'static, T: Send + 'static>(r: &mut Runs<Q, T>) -> Option<Finished<Q, T>> {
    let t = std::time::Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        if let Some(f) = r.poll() {
            return Some(f);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[derive(Debug, PartialEq)]
    enum Did {
        Started(String),
        Stopped(String),
    }

    fn gated() -> (Job<String, String>, mpsc::Receiver<Did>) {
        let (tx, rx) = mpsc::channel();
        let job: Job<String, String> = Arc::new(move |name: String| -> Running<String> {
            let tx = tx.clone();
            Box::pin(async move {
                struct Unfinished(mpsc::Sender<Did>, String, bool);
                impl Drop for Unfinished {
                    fn drop(&mut self) {
                        if !self.2 {
                            let _ = self.0.send(Did::Stopped(self.1.clone()));
                        }
                    }
                }
                let _ = tx.send(Did::Started(name.clone()));
                let mut guard = Unfinished(tx, name.clone(), false);
                if name.contains("slow") {
                    std::future::pending::<()>().await;
                }
                guard.2 = true;
                Ok(format!("answer {name}"))
            })
        });
        (job, rx)
    }

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn a_new_run_stops_the_last_and_only_the_newest_is_shown() {
        let (job, did) = gated();
        let mut c = Runs::with_job("test", Some(job));
        assert!(c.start("slow.ink".into()));
        assert_eq!(did.recv_timeout(WAIT).unwrap(), Did::Started("slow.ink".into()), "under way");
        assert!(c.start("b.ink".into()));
        assert_eq!(did.recv_timeout(WAIT).unwrap(), Did::Stopped("slow.ink".into()));
        assert_eq!(did.recv_timeout(WAIT).unwrap(), Did::Started("b.ink".into()));
        let done = wait(&mut c).expect("the newest run finishes");
        assert_eq!((done.asked.as_str(), done.result.unwrap().as_str()), ("b.ink", "answer b.ink"));
        assert!(c.poll().is_none(), "nothing else comes");
        assert_eq!(c.finished(), 1);
    }

    #[test]
    fn a_run_finished_before_a_newer_start_is_dropped() {
        let (job, did) = gated();
        let mut c = Runs::with_job("test", Some(job));
        c.start("a.ink".into());
        assert!(c.wait_sent(WAIT), "a's answer is sent");
        c.start("b.ink".into());
        assert_eq!(wait(&mut c).unwrap().asked, "b.ink", "a's answer, already sent, is stale");
        c.start("slow-c.ink".into());
        assert_eq!(did.recv_timeout(WAIT).unwrap(), Did::Started("a.ink".into()));
        assert_eq!(did.recv_timeout(WAIT).unwrap(), Did::Started("b.ink".into()));
        assert_eq!(did.recv_timeout(WAIT).unwrap(), Did::Started("slow-c.ink".into()));
        c.stop();
        assert_eq!(did.recv_timeout(WAIT).unwrap(), Did::Stopped("slow-c.ink".into()));
        assert!(c.poll().is_none(), "a stopped run says nothing");
    }

    #[test]
    fn dropped_the_worker_stops_its_run_and_ends() {
        let (job, did) = gated();
        let mut c = Runs::with_job("test", Some(job));
        c.start("slow.ink".into());
        assert_eq!(did.recv_timeout(WAIT).unwrap(), Did::Started("slow.ink".into()));
        let t = Instant::now();
        drop(c);
        assert_eq!(did.try_recv().unwrap(), Did::Stopped("slow.ink".into()), "stopped before drop returned");
        assert!(t.elapsed() < STOP_WAIT, "joined at once: {:?}", t.elapsed());
    }
}
