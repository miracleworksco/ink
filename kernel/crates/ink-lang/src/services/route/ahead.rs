//! Loose wires settled ahead of the load that will ask for them. A load lays its wires one job after another, each among
//! those before it, but most jobs lie near none of the ones still to settle. So from the first job of a loom that nobody
//! has settled, passes that guess (`As::Guess`) go over that loom beside the load, on a copy of the model as far as it is
//! read, as many times as there is more to find: each names the jobs whose wires, and all that is near them, are where
//! they will be, and those settle at once, on threads of their own.
//!
//! No answer turns on this. A job is what it is asked, whole (`Asked`), and is known by the key of that; the load works
//! out each key itself, in order, from what is settled, and takes what was settled for that key or settles it. What a
//! pass got wrong has a key that is never asked for.
use super::*;
use ink_route::Bunch;
use loose::{Refusal, Trouble};
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

type Settled = Result<loose::Settled, Refusal>;

fn stopped(settled: &Settled) -> bool {
    matches!(settled, Err(no) if matches!(no.trouble, Trouble::Stopped))
}

static HELD: AtomicUsize = AtomicUsize::new(0);

/// While one of these lasts no wires settle ahead: a load settles its own, one job after another, and leaves the rest of
/// the machine to what is waited for first.
pub struct HoldAhead(());

impl HoldAhead {
    #[allow(clippy::new_without_default)]
    pub fn new() -> HoldAhead {
        HELD.fetch_add(1, Ordering::Relaxed);
        HoldAhead(())
    }
}

impl Drop for HoldAhead {
    fn drop(&mut self) {
        HELD.fetch_sub(1, Ordering::Relaxed);
    }
}

/// How long a load settles its own wires before passes begin: a model of a few quick jobs is not worth one.
const LATE: Duration = Duration::from_secs(1);

/// All that settling a job reads.
pub(super) struct Asked {
    pub(super) bunch: Bunch,
    pub(super) fields: Vec<Arc<Tape>>,
    pub(super) ctx: Ctx,
}

/// The jobs of one load, by their keys, and the threads that see to them.
#[derive(Default)]
pub(crate) struct Ahead {
    jobs: Mutex<Jobs>,
    /// A job is done, or the load is.
    done: Condvar,
    /// The load is over: whatever runs for it stops.
    over: Arc<AtomicBool>,
}

#[derive(Default)]
struct Jobs {
    of: HashMap<u128, Job>,
    /// While the load lays a loom: whether that is over, for the pass over it.
    loom: Option<Arc<AtomicBool>>,
    waiting: VecDeque<u128>,
    /// Threads that settle jobs, and how many jobs are done.
    hands: usize,
    done: usize,
    passing: bool,
    threads: Vec<JoinHandle<()>>,
}

enum Job {
    Waiting(Asked),
    Settling,
    Done(Settled),
}

impl Asked {
    pub(super) fn settle(self, stop: &(dyn Fn() -> bool + Sync)) -> Settled {
        self.bunch.settle(self.fields, &self.ctx, stop)
    }
}

/// A job's rest or its refusal, kept for this key, or found now: a wire that finds no rest is told so at once the next
/// time. One that was stopped is neither.
pub(super) fn kept_rest<E>(key: Option<u128>, find: impl FnOnce() -> Result<Settled, E>) -> Result<Settled, E> {
    let found = kept_route(ink_route::code(), key, || match find() {
        Ok(settled) if stopped(&settled) => Err(Ok(settled)),
        Ok(settled) => Ok(settled),
        Err(no) => Err(Err(no)),
    });
    found.or_else(|no| no)
}

/// A job somebody has begun. Where they come to no end (a stop, a panic), it is anybody's again.
struct Begun<'a>(&'a Ahead, u128);

impl Begun<'_> {
    fn settled(&self, as_it_is: Settled) -> Settled {
        if !stopped(&as_it_is) {
            let mut jobs = self.0.jobs();
            jobs.of.insert(self.1, Job::Done(as_it_is.clone()));
            jobs.done += 1;
        }
        as_it_is
    }
}

impl Drop for Begun<'_> {
    fn drop(&mut self) {
        let mut jobs = self.0.jobs();
        if let Some(Job::Settling) = jobs.of.get(&self.1) {
            jobs.of.remove(&self.1);
        }
        self.0.done.notify_all();
    }
}

impl Ahead {
    fn jobs(&self) -> MutexGuard<'_, Jobs> {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }

    /// What this job comes to, for the load itself: as it was settled ahead, or is now, until `stop`.
    pub(super) fn take(&self, key: u128, asked: impl FnOnce() -> Asked, stop: &(dyn Fn() -> bool + Sync)) -> Settled {
        let mut jobs = self.jobs();
        while let Some(job @ (Job::Done(_) | Job::Settling)) = jobs.of.get(&key) {
            if let Job::Done(settled) = job {
                return settled.clone();
            }
            if stop() {
                return Err(Trouble::Stopped.into());
            }
            drop(jobs);
            wait_a_bit();
            jobs = self.jobs();
        }
        jobs.of.insert(key, Job::Settling);
        drop(jobs);
        Begun(self, key).settled(asked().settle(stop))
    }

    /// What this job came to, for a pass; where nobody has settled it, somebody will.
    pub(super) fn offer(self: &Arc<Self>, key: u128, asked: impl FnOnce() -> Asked) -> Option<Settled> {
        match self.jobs().of.get(&key) {
            Some(Job::Done(settled)) => return Some(settled.clone()),
            Some(_) => return None,
            None => {}
        }
        // (Not while the jobs are held: rayon's threads make this, and one that loads a model may be asking for a job.)
        let asked = asked();
        let mut jobs = self.jobs();
        if self.over() || jobs.of.contains_key(&key) {
            return None;
        }
        jobs.of.insert(key, Job::Waiting(asked));
        jobs.waiting.push_back(key);
        // (A few at once are as fast as many: what is left is the waiting of one job on another. And each uses what is free.)
        if jobs.hands < rayon::current_num_threads().div_ceil(4) {
            jobs.hands += self.spawn(&mut jobs, std::thread::Builder::new().name("settle".into()), |ahead| ahead.work()) as usize;
        }
        None
    }

    fn spawn(self: &Arc<Self>, jobs: &mut Jobs, thread: std::thread::Builder, work: impl FnOnce(&Arc<Self>) + Send + 'static) -> bool {
        let ahead = self.clone();
        let thread = thread.spawn(move || work(&ahead));
        let begun = thread.is_ok();
        jobs.threads.extend(thread);
        begun
    }

    /// Waits till nothing holds this back and `ready`; nothing once the load is over.
    fn free(&self, ready: impl Fn(&Jobs) -> bool) -> Option<MutexGuard<'_, Jobs>> {
        let mut jobs = self.jobs();
        while HELD.load(Ordering::Relaxed) > 0 || !ready(&jobs) {
            if self.over() {
                return None;
            }
            jobs = self.done.wait_timeout(jobs, Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0;
        }
        (!self.over()).then_some(jobs)
    }

    fn work(&self) {
        while let Some(mut jobs) = self.free(|_| true) {
            let Some(key) = jobs.waiting.pop_front() else {
                jobs.hands -= 1;
                return;
            };
            // (The load may have come to it first.)
            if !matches!(jobs.of.get(&key), Some(Job::Waiting(_))) {
                continue;
            }
            let Some(Job::Waiting(asked)) = jobs.of.insert(key, Job::Settling) else { unreachable!("it waits") };
            drop(jobs);
            // (What panics here does so again where the load comes to it, and is told there.)
            _ = catch_unwind(AssertUnwindSafe(|| {
                Begun(self, key).settled(kept_rest(Some(key), || Ok::<_, std::convert::Infallible>(asked.settle(&|| self.over()))).unwrap_or_else(|no| match no {}))
            }));
        }
    }

    /// Passes over the loom that `doc` lays, from a copy of it as it stands, once it has settled its own for a while, until
    /// that is laid or they have nothing more to find.
    pub(super) fn pass(self: &Arc<Self>, doc: &Doc, e: &Sexp, loom: &Arc<holds::Loom>, ties: &[loose::Tie]) {
        let mut jobs = self.jobs();
        let Some(laid) = jobs.loom.clone() else { return };
        if rayon::current_num_threads() == 1 || std::mem::replace(&mut jobs.passing, true) {
            return;
        }
        drop(jobs);
        let mut doc = copy(doc, loom);
        let Some(origin) = &mut doc.source else { return };
        (origin.read_as, origin.cancel) = (As::Guess, Some(laid.clone()));
        let (began, e, loom, ties) = (Instant::now(), e.clone(), loom.clone(), ties.to_vec());
        let passes = move |ahead: &Arc<Self>| {
            let mut seen = usize::MAX;
            let laid = || laid.load(Ordering::Relaxed);
            while let Some(jobs) = ahead.free(|jobs| laid() || jobs.done != seen && began.elapsed() > LATE).filter(|_| !laid()) {
                seen = jobs.done;
                drop(jobs);
                let guessed = doc.guessed();
                let made = doc.route_settled(&e, &loom, &ties);
                if made.is_ok() && doc.guessed() == guessed {
                    return;
                }
            }
        };
        let mut jobs = self.jobs();
        // (As deep a stack as the viewer loads on: a model's words nest.)
        self.spawn(&mut jobs, std::thread::Builder::new().name("settle ahead".into()).stack_size(256 << 20), passes);
    }
}

/// What passes over this loom go on: with the wires that lie already, which a copy leaves out. A job's parts are in order by where
/// those begin, so without them no key is one the load asks for.
fn copy(doc: &Doc, loom: &Arc<holds::Loom>) -> Doc {
    let mut copy = doc.clone();
    copy.route_wires = doc.route_wires.clone();
    copy.drawing = Some(Default::default());
    copy.route_rooms = Some(Box::new(Rooms { loom: loom.clone(), answers: FxMap::default(), bytes: 0 }));
    copy
}

/// While the load lays a loom: passes go over that, and end with it.
pub(super) struct Beside(Arc<Ahead>, Arc<AtomicBool>);

impl Beside {
    pub(super) fn new(ahead: &Arc<Ahead>) -> Beside {
        let laid = Arc::<AtomicBool>::default();
        let mut jobs = ahead.jobs();
        (jobs.loom, jobs.passing) = (Some(laid.clone()), false);
        Beside(ahead.clone(), laid)
    }
}

impl Drop for Beside {
    fn drop(&mut self) {
        self.1.store(true, Ordering::Relaxed);
        let mut jobs = self.0.jobs();
        jobs.loom = None;
        for key in std::mem::take(&mut jobs.waiting) {
            if let Some(Job::Waiting(_)) = jobs.of.get(&key) {
                jobs.of.remove(&key);
            }
        }
        self.0.done.notify_all();
    }
}

/// Till another thread may have come further. (One of rayon's does its share meanwhile: nobody else may be free to.)
fn wait_a_bit() {
    if rayon::yield_now() != Some(rayon::Yield::Executed) {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A load that has its wires settled ahead of it, while it lasts.
pub(crate) struct Led(Arc<Ahead>);

impl Led {
    pub(crate) fn new(origin: &mut Origin) -> Led {
        Led(origin.ahead.insert(Default::default()).clone())
    }
}

/// The load is over: whatever ran for it has stopped, and what it had settled is let go.
impl Drop for Led {
    fn drop(&mut self) {
        self.0.over.store(true, Ordering::Relaxed);
        self.0.done.notify_all();
        let threads = std::mem::take(&mut self.0.jobs().threads);
        for thread in threads {
            while !thread.is_finished() {
                wait_a_bit();
            }
        }
        *self.0.jobs() = Jobs::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{CORE, Scratch};

    #[test]
    fn a_pass_rechecks_the_room_when_a_part_becomes_a_wire() {
        let mut doc = Doc::empty(&CORE);
        let n = doc.g.var(Var::X);
        let loom = Arc::new(holds::Loom {
            wires: vec![],
            holds: vec![],
            solids: vec![],
            places: Default::default(),
            nodes: vec![n],
            asked: Default::default(),
            ctx: Ctx::new(0., vec![]),
            down: [0., 0., -1.],
            each: true,
            out: vec![],
        });
        doc.route_rooms = Some(Box::new(Rooms { loom: loom.clone(), answers: FxMap::default(), bytes: 0 }));
        let room = [[I::new(2., 3.); 3]];
        let near = |doc: &mut Doc| doc.route_near(&loom.nodes, &room, &loom.ctx);
        assert_eq!(near(&mut doc), [false]);
        assert_eq!(doc.route_rooms.as_ref().unwrap().answers.len(), 1);
        assert_eq!(doc.route_near(&loom.nodes, &[[I::new(-3., -2.); 3]], &loom.ctx), [true]);
        assert_eq!(near(&mut doc), [false]);
        let path = Piece { a: [2.; 3], b: [3.; 3], arc: None };
        doc.route_wires.insert(n, (Arc::from([path]), 1.));
        assert_eq!(near(&mut doc), [true]);
        // One that lies when a pass begins is a wire to it too, by its path and not its field.
        assert_eq!(copy(&doc, &loom).route_near(&loom.nodes, &[[I::new(-3., -2.); 3]], &loom.ctx), [false]);
    }

    /// A pass begins what no guess is near, and nothing else: not what lies on wires that are guesses, moved and drawn
    /// again from their numbers though they are. What it begins is what the load asks for.
    #[test]
    fn a_pass_settles_what_is_near_no_guess() {
        let dir = Scratch::new("settled-ahead");
        let wires = "(import \"std\")\n(fn end (x y z e) (cable-port (vec x y z) (vec e 0 0) 4 (vec 0 1 0)))\n(def bench (box-bounds -10 90 -300 300 -4 0))\n\
            (fn laid (y z on) (settle-wires (vec (loose-wire (end 0 y z 1) (end 80 y z -1) (fep-wire 24) (spare SPARE))) on))\n\
            (def first (laid 0 6 bench))\n(def skin (move (cable-shape (settled-again first)) 0 100 0))\n\
            (def over (laid 100 9 (min bench skin)))\n(def far (laid -200 6 bench))\n\
            (body wires (shape (min (cable-shape over) (cable-shape far))))\n";
        let again = "(fn settled-again (c) (vec (cable-paths c) (map (lambda (p) (routed-wire p 0.9)) (cable-paths c))))\n";
        let wires = wires.replacen('\n', &format!("\n{again}"), 1).replace("SPARE", &(3. + crate::tests::loose::new_mm()).to_string());
        let file = dir.join("wires.ink");
        std::fs::write(&file, wires).unwrap();
        let guess = Doc::load_guess(&CORE, &file, &[], &[], None, None, None, false).unwrap();
        assert_eq!(guess.guessed(), 3);
        let ahead = Arc::<Ahead>::default();
        let origin = Origin { ahead: Some(ahead.clone()), ..guess.source.clone().unwrap() };
        let pass = || Doc::load_origin(&CORE, origin.clone(), &[], None, false).map_err(|(e, _)| e).unwrap().guessed();
        let done = || {
            let mut jobs = ahead.jobs();
            while jobs.hands > 0 {
                jobs = ahead.done.wait_timeout(jobs, std::time::Duration::from_millis(5)).unwrap().0;
            }
            jobs.done
        };
        // Held, it only names them.
        let hold = HoldAhead::new();
        assert_eq!(pass(), 3);
        let named = |jobs: &Jobs| (jobs.waiting.len(), jobs.done);
        assert_eq!(named(&ahead.jobs()), (2, 0));
        drop(hold);
        assert_eq!([done(), pass(), done(), pass(), done()], [2, 1, 3, 0, 3]);
        let before = FOUND.get();
        Doc::load_drawing(&CORE, &file, &[]).unwrap();
        assert_eq!(FOUND.get(), before);
    }

    /// A load that is over leaves nothing running, however long that had to go, and nothing begins for it.
    #[test]
    fn a_load_that_is_over_leaves_nothing_running() {
        let port = |x: f64, way: f64| Port { point: [x, 0., 0.], exit: [way, 0., 0.], lead: 4., row: [0., 1., 0.] };
        let kind = loose::Kind { radius: 0.63, bend: 3.8, ei: 238., weight: 3.97 };
        let wire = loose::Loose { a: port(-4., 1.), b: port(900., -1.), kind, length: loose::Cut::To(1100.), stops: vec![], enters: vec![] };
        let bunch = Bunch { wires: vec![wire], ends: vec![[true; 2]], unsaid: vec![], eased: vec![], ties: vec![], down: [0., 0., -1.], gap: 0. };
        let asked = || Asked { bunch: bunch.clone(), fields: vec![], ctx: Ctx::new(0., vec![]) };
        let ahead = Arc::<Ahead>::default();
        let led = Led(ahead.clone());
        ahead.offer(1, asked);
        while !matches!(ahead.jobs().of.get(&1), Some(Job::Settling)) {
            std::thread::yield_now();
        }
        drop(led);
        ahead.offer(2, asked);
        let jobs = ahead.jobs();
        assert_eq!((Arc::strong_count(&ahead), jobs.of.len(), jobs.done), (1, 0, 0));
        assert!(stopped(&asked().settle(&|| true)));
    }
}
