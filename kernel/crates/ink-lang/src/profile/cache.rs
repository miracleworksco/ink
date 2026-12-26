//! Solved polygons, memoized per load and shared across the process, and the hints that let a cold load solve ahead.

use super::*;
use std::sync::atomic::Ordering::Relaxed;

pub(super) type Flat = Result<(T, (P, P)), String>;
pub(super) type Draft = Result<walls::Drafted, String>;

#[derive(Default)]
pub(crate) struct Solved {
    pub(super) flat: Memo<Flat>,
    pub(super) drafted: Memo<Draft>,
    /// Each key as its loads first asked it, drafted or not: the next cold load's
    /// `prefetch`.
    pub(super) asked: std::sync::Mutex<Vec<(bool, Vec<u64>)>>,
    /// Each vendored font's glyph as its loads first asked it (`font::glyph_ahead`).
    pub(crate) glyphs: std::sync::Mutex<Vec<crate::font::GlyphAsk>>,
    /// Where the loads' hints are kept (`expecting`), until they are read (`read_ahead`).
    hints: std::sync::Mutex<Option<u128>>,
    read: std::sync::OnceLock<std::sync::Arc<std::sync::OnceLock<Hints>>>,
    /// A load started from what another process kept (`warm::stored`), so `asked` is not all of it.
    pub(crate) partial: std::sync::atomic::AtomicBool,
}

impl Solved {
    pub(crate) fn expecting(hints: u128) -> Solved {
        Solved { hints: std::sync::Mutex::new(Some(hints)), ..Solved::default() }
    }

    /// What this file's last load asked is made ahead on other threads, for a load that starts at its first form.
    pub(crate) fn read_ahead(&self) {
        if let Some(key) = lock(&self.hints).take() {
            _ = self.read.set(prefetch(key));
        }
    }

    /// Its solves and asks added to `to`'s: a load that starts from another's (`warm`)
    /// has the solves and asks that load had made by then.
    pub(crate) fn copy_into(&self, to: &Solved) {
        lock(&to.flat).extend(lock(&self.flat).iter().map(|(k, v)| (k.clone(), v.clone())));
        lock(&to.drafted).extend(lock(&self.drafted).iter().map(|(k, v)| (k.clone(), v.clone())));
        lock(&to.asked).extend(lock(&self.asked).iter().cloned());
        lock(&to.glyphs).extend(lock(&self.glyphs).iter().cloned());
        to.partial.fetch_or(self.partial.load(Relaxed), Relaxed);
    }
}

pub(super) type Memo<V> = std::sync::Mutex<HashMap<Vec<u64>, std::sync::Arc<V>>>;
pub(super) type Which<V> = (fn(&Solved) -> &Memo<V>, fn(&Shared) -> &Cells<V>, bool);
pub(super) const FLAT: Which<Flat> = (|s| &s.flat, |s| &s.flat, false);
pub(super) const DRAFTED: Which<Draft> = (|s| &s.drafted, |s| &s.drafted, true);
pub(super) type Cells<V> = std::sync::Mutex<HashMap<Vec<u64>, std::sync::Arc<std::sync::OnceLock<std::sync::Arc<V>>>>>;

/// Every load's solves, for the process: each is a function of its key alone, so a file edited
/// and loaded again solves only the polygons the edit changed. Emptied past `SHARED_MOST`.
/// A cell is solved once, by whichever thread asks first (a load, or `prefetch`); the others wait.
#[derive(Default)]
pub(super) struct Shared {
    pub(super) flat: Cells<Flat>,
    pub(super) drafted: Cells<Draft>,
}

pub(super) static SHARED: std::sync::LazyLock<Shared> = std::sync::LazyLock::new(Shared::default);
pub(super) const SHARED_MOST: usize = 1 << 16;

pub(super) fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) fn cell<V>(cells: &Cells<V>, key: &[u64]) -> std::sync::Arc<std::sync::OnceLock<std::sync::Arc<V>>> {
    let mut all = lock(cells);
    if let Some(c) = all.get(key) {
        return c.clone();
    }
    if all.len() >= SHARED_MOST {
        all.clear();
    }
    all.entry(key.to_vec()).or_default().clone()
}

impl Solved {
    pub(super) fn of<V>(own: Option<&Solved>, (memo, cells, drafted): Which<V>, key: Vec<u64>, make: impl FnOnce() -> V) -> std::sync::Arc<V> {
        let Some(own) = own else { return std::sync::Arc::new(make()) };
        if let Some(v) = lock(memo(own)).get(&key) {
            return v.clone();
        }
        lock(&own.asked).push((drafted, key.clone()));
        let v = cell(cells(&SHARED), &key).get_or_init(|| std::sync::Arc::new(make())).clone();
        lock(memo(own)).entry(key).or_insert(v).clone()
    }
}

pub(crate) fn polygon_box_cached(input: &[[f64; 3]]) -> Result<(P, P), String> {
    let key = flat_key(input);
    let slot = cell(&SHARED.flat, &key);
    let v = slot.get_or_init(|| std::sync::Arc::new(polygon_with_box(input)));
    v.as_ref().as_ref().map(|&(_, b)| b).map_err(String::clone)
}

pub(super) fn flat_key(input: &[[f64; 3]]) -> Vec<u64> {
    input.iter().flatten().map(|v| v.to_bits()).collect()
}

pub(super) fn drafted_key(pts: &[[f64; 4]], slopes: &[f64], z0: f64, z1: f64) -> Vec<u64> {
    pts.iter().flatten().chain(slopes).chain(&[z0, z1]).map(|v| v.to_bits()).collect()
}

/// Kept on disk once solved (`stored`): a drafted polygon is the slowest solve a load
/// waits on, and a function of its key and the code alone.
pub(super) fn drafted(pts: &[[f64; 4]], slopes: &[f64], z0: f64, z1: f64) -> Draft {
    super::stored::kept(&drafted_key(pts, slopes, z0, z1), || Walls::new(pts, slopes)?.drafted(z0, z1))
}

/// What a file's last load solved and read first: its next load, in a new process,
/// parses its sources, solves its polygons, reads its families' indexes and outlines its
/// glyphs on other threads as it starts, and finds them done (or waits for them) where it
/// asks. Only inputs are kept: each is made by the code that makes it in a load, of what
/// it is made from (a source by its bytes, read again), so nothing a load makes changes.
#[derive(Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Hints {
    pub(super) dirs: Vec<std::path::PathBuf>,
    pub(super) asked: Vec<(bool, Vec<u64>)>,
    #[serde(default)]
    pub(super) sources: Vec<std::path::PathBuf>,
    #[serde(default)]
    pub(super) glyphs: Vec<crate::font::GlyphAsk>,
}

/// A thing a load will ask, made ahead (`prefetch`).
#[derive(Clone, Copy)]
enum Job<'a> {
    Source(&'a std::path::Path),
    Dir(&'a std::path::Path),
    Solve(&'a (bool, Vec<u64>)),
    Glyph(&'a crate::font::GlyphAsk),
}

pub(super) const HINTS: &str = "load-hints";

fn prefetch(key: u128) -> std::sync::Arc<std::sync::OnceLock<Hints>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    const MAX_PREFETCH: usize = 4;
    static ACTIVE: AtomicUsize = AtomicUsize::new(0);
    struct ActiveGuard;
    impl Drop for ActiveGuard {
        fn drop(&mut self) {
            ACTIVE.fetch_sub(1, Ordering::AcqRel);
        }
    }

    let read = std::sync::Arc::new(std::sync::OnceLock::new());
    if !ink_kernel::cache::enabled() {
        return read;
    }
    if ACTIVE.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MAX_PREFETCH).then_some(n + 1)).is_err() {
        return read;
    }
    let out = read.clone();
    let spawn = std::thread::Builder::new().name("ink-prefetch".into()).spawn(move || {
        let _guard = ActiveGuard;
        let h = read.get_or_init(|| ink_kernel::cache::load(HINTS, key).unwrap_or_default());
        // Sources first (a load parses each as it starts it), then the slowest: family indexes,
        // drafted polygons, flat polygons, then glyphs, each in the order the load asks them,
        // taken in turn by threads enough for all but the load's.
        let mut once = std::collections::HashSet::new();
        let asked = h.asked.iter().filter(|a| a.0).chain(h.asked.iter().filter(|a| !a.0)).filter(|a| once.insert(*a));
        let (sources, dirs) = (h.sources.iter().map(|f| Job::Source(f)), h.dirs.iter().map(|d| Job::Dir(d)));
        let jobs: Vec<Job> = sources.chain(dirs).chain(asked.map(Job::Solve)).chain(h.glyphs.iter().map(Job::Glyph)).collect();
        let next = AtomicUsize::new(0);
        let work = || {
            while let Some(&job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                _ = std::panic::catch_unwind(|| solve_ahead(job));
            }
        };
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1)).clamp(1, jobs.len().clamp(1, 4));
        let threads = std::env::var("INK_PROJECT_PREFETCH").ok().and_then(|v| v.parse::<usize>().ok()).map_or(threads, |limit| threads.min(limit));
        std::thread::scope(|s| {
            for _ in 1..threads {
                if std::thread::Builder::new().name("ink-prefetch".into()).spawn_scoped(s, work).is_err() {
                    break;
                }
            }
            work();
        });
    });
    if spawn.is_err() {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
    out
}

fn solve_ahead(job: Job) {
    let f = |b: &u64| f64::from_bits(*b);
    match job {
        Job::Source(path) => crate::load::parse_ahead(path),
        Job::Dir(dir) => _ = crate::family::read_index(dir),
        Job::Glyph(g) => crate::font::glyph_ahead(g),
        Job::Solve((false, key)) if key.len() % 3 == 0 => {
            let input: Vec<[f64; 3]> = key.chunks(3).map(|c| [f(&c[0]), f(&c[1]), f(&c[2])]).collect();
            _ = cell(&SHARED.flat, key).get_or_init(|| std::sync::Arc::new(polygon_with_box(&input)));
        }
        Job::Solve((true, key)) if key.len() % 5 == 2 => {
            let n = key.len() / 5;
            let pts: Vec<[f64; 4]> = key[..4 * n].chunks(4).map(|c| [f(&c[0]), f(&c[1]), f(&c[2]), f(&c[3])]).collect();
            let slopes: Vec<f64> = key[4 * n..5 * n].iter().map(f).collect();
            let (z0, z1) = (f(&key[5 * n]), f(&key[5 * n + 1]));
            _ = cell(&SHARED.drafted, key).get_or_init(|| std::sync::Arc::new(drafted(&pts, &slopes, z0, z1)));
        }
        _ => {}
    }
}

/// Kept for the next load where it differs from what this one read.
pub(crate) fn remember(key: u128, solved: &Solved, files_read: &[(std::path::PathBuf, Option<u128>)], hint_path: impl Fn(&std::path::Path) -> std::path::PathBuf) {
    if solved.partial.load(Relaxed) {
        return;
    }
    let read = solved.read.get_or_init(Default::default);
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    for (f, _) in files_read.iter().filter(|(f, k)| k.is_some() && f.file_name().is_some_and(|n| n == crate::family::INDEX)) {
        if let Some(d) = f.parent().map(&hint_path).filter(|d| !dirs.contains(d)) {
            dirs.push(d);
        }
    }
    let mut seen = std::collections::HashSet::new();
    let sources: Vec<std::path::PathBuf> =
        files_read.iter().filter(|(f, k)| k.is_some() && f.extension().is_some_and(|x| x == "ink") && seen.insert(f.as_path())).map(|(f, _)| hint_path(f)).collect();
    let mut glyphs = lock(&solved.glyphs).clone();
    let mut seen = std::collections::HashSet::new();
    glyphs.retain(|g| seen.insert(g.id()));
    let now = Hints { dirs, asked: lock(&solved.asked).clone(), sources, glyphs };
    // Against what is kept, read here where the load ended before its prefetch read it (a load
    // from a warm copy takes milliseconds): else every such load would write the same again.
    if *read.get_or_init(|| ink_kernel::cache::load(HINTS, key).unwrap_or_default()) != now {
        ink_kernel::cache::store(HINTS, key, &now);
    }
}
