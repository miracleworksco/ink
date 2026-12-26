use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::Fingerprint;
use ink_core::tape::{Names, Tape};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The directory diagnosed by `ink doctor`. INK_CACHE_DIR names the cache
/// itself, while platform cache locations are shared by many applications.
pub fn root() -> PathBuf {
    let var = |key: &str| std::env::var_os(key).filter(|s| !s.is_empty()).map(PathBuf::from);
    if let Some(dir) = var("INK_CACHE_DIR") {
        return dir;
    }
    if cfg!(windows)
        && let Some(dir) = var("LOCALAPPDATA")
    {
        return dir.join("ink").join("cache");
    }
    if let Some(dir) = var("XDG_CACHE_HOME") {
        return dir.join("ink");
    }
    if let Some(home) = var("HOME").or_else(|| var("USERPROFILE")) {
        return home.join(".cache").join("ink");
    }
    std::env::temp_dir().join("ink-cache")
}

fn dir(kind: &str) -> Option<PathBuf> {
    enabled().then(|| root().join(kind))
}

pub const SCHEMA: u64 = 3;

pub fn key(code: u128, inputs: u128) -> u128 {
    let mut fp = ink_core::graph::Fingerprint::default();
    fp.word(SCHEMA).key(code).key(inputs);
    fp.value()
}

pub fn program() -> Option<u128> {
    static CODE: std::sync::OnceLock<Option<u128>> = std::sync::OnceLock::new();
    *CODE.get_or_init(|| {
        let path = if cfg!(target_os = "linux") { PathBuf::from("/proc/self/exe") } else { std::env::current_exe().ok()? };
        std::fs::read(path).ok().map(|b| hash(&b))
    })
}

/// Two sums over the words of `bytes`, the first of them word `first`.
fn sums(first: usize, words: &[u8]) -> (u64, u64) {
    use ink_core::graph::mix64;
    let (mut a, mut b) = (0u64, 0u64);
    for (i, w) in words.as_chunks::<8>().0.iter().enumerate() {
        let w = u64::from_le_bytes(*w);
        let i = (first + i) as u64;
        a = a.wrapping_add(mix64(w ^ i.wrapping_mul(0x9e3779b97f4a7c15)));
        b = b.wrapping_add(mix64(w.rotate_left(32) ^ i.wrapping_mul(0xc2b2ae3d27d4eb4f) ^ 0x2545f4914f6cdd1d));
    }
    (a, b)
}

/// Not rayon's: `program` hashes once for all threads, and a rayon worker waiting on it would deadlock.
fn hash(bytes: &[u8]) -> u128 {
    hash_on(bytes, std::thread::available_parallelism().map_or(1, |n| n.get()).min(8))
}

fn hash_on(bytes: &[u8], threads: usize) -> u128 {
    let whole = bytes.len() / 8 * 8;
    let block = (whole / 8).div_ceil(threads).max(1) * 8;
    let (a, b) = match threads {
        1 => sums(0, &bytes[..whole]),
        _ => std::thread::scope(|s| {
            let parts: Vec<_> = bytes[..whole].chunks(block).enumerate().map(|(k, words)| s.spawn(move || sums(k * block / 8, words))).collect();
            parts.into_iter().map(|p| p.join().unwrap()).fold((0u64, 0u64), |x, y| (x.0.wrapping_add(y.0), x.1.wrapping_add(y.1)))
        }),
    };
    let mut tail = [0u8; 8];
    tail[..bytes.len() - whole].copy_from_slice(&bytes[whole..]);
    let mut fp = Fingerprint::default();
    fp.word(bytes.len() as u64).word(u64::from_le_bytes(tail)).word(a).word(b);
    fp.value()
}

/// Over whose it is, too: a file under another's name is none of its.
fn checksum(kind: &str, key: u128, bytes: &[u8]) -> [u8; 16] {
    let mut fp = Fingerprint::default();
    fp.str(kind).key(key).word(bytes.len() as u64);
    let (chunks, rem) = bytes.as_chunks::<8>();
    for &w in chunks {
        fp.word(u64::from_le_bytes(w));
    }
    if !rem.is_empty() {
        let mut tail = [0u8; 8];
        tail[..rem.len()].copy_from_slice(rem);
        fp.word(u64::from_le_bytes(tail));
    }
    fp.value().to_le_bytes()
}

fn encode(kind: &str, key: u128, json: &[u8]) -> Vec<u8> {
    let body = miniz_oxide::deflate::compress_to_vec(json, 3);
    let mut out = Vec::with_capacity(16 + body.len());
    out.extend_from_slice(&checksum(kind, key, &body));
    out.extend_from_slice(&body);
    out
}

fn decode<T: serde::de::DeserializeOwned>(kind: &str, key: u128, bytes: &[u8]) -> Option<T> {
    let (tag, body) = bytes.split_at_checked(16)?;
    if checksum(kind, key, body) != tag {
        return None;
    }
    let json = miniz_oxide::inflate::decompress_to_vec(body).ok()?;
    serde_json::from_slice(&json).ok()
}

pub fn load<T: serde::de::DeserializeOwned>(kind: &str, key: u128) -> Option<T> {
    let path = dir(kind)?.join(format!("{key:032x}.json.z"));
    let bytes = std::fs::read(&path).ok()?;
    if let Ok(f) = std::fs::File::options().append(true).open(&path) {
        _ = f.set_modified(std::time::SystemTime::now());
    }
    decode(kind, key, &bytes)
}

pub fn enabled() -> bool {
    std::env::var_os("INK_NO_CACHE").is_none()
}

pub fn store<T: serde::Serialize>(kind: &str, key: u128, value: &T) {
    store_inner(kind, key, value, true);
}

pub fn store_if_absent<T: serde::Serialize>(kind: &str, key: u128, value: &T) {
    store_inner(kind, key, value, false);
}

fn store_inner<T: serde::Serialize>(kind: &str, key: u128, value: &T, overwrite: bool) {
    if TRIALS.load(Ordering::Relaxed) > 0 || crate::stop::reached() {
        return;
    }
    let Ok(json) = serde_json::to_vec(value) else { return };
    let bytes = encode(kind, key, &json);
    publish(kind, key, bytes.len(), |f| f.write_all(&bytes), overwrite);
}

/// The file kept under `key`, of `len` bytes, as `write` writes it.
fn publish(kind: &str, key: u128, len: usize, write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>, overwrite: bool) {
    let Some(dir) = dir(kind) else { return };
    // Write then publish atomically so concurrent readers never see a partial file.
    static WRITES: AtomicUsize = AtomicUsize::new(0);
    let tmp = dir.join(format!("{key:032x}.{}.{}.tmp", std::process::id(), WRITES.fetch_add(1, Ordering::Relaxed)));
    let dest = dir.join(format!("{key:032x}.json.z"));
    let written = std::fs::create_dir_all(&dir).and_then(|()| write(&mut std::fs::File::create(&tmp)?));
    if written.is_err() {
        _ = std::fs::remove_file(&tmp);
    } else {
        let published = if overwrite {
            std::fs::rename(&tmp, &dest).is_ok()
        } else {
            // hard_link fails with AlreadyExists without replacing an existing entry.
            let ok = std::fs::hard_link(&tmp, &dest).is_ok();
            _ = std::fs::remove_file(&tmp);
            ok
        };
        if !published {
            _ = std::fs::remove_file(&tmp);
        } else if let Some(root) = dir.parent() {
            prune(root, len as u64, budget());
        }
    }
}

const BUDGET: u64 = 8192 * 1024 * 1024;

fn budget() -> u64 {
    std::env::var("INK_CACHE_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|&mb| mb > 0).map_or(BUDGET, |mb| mb << 20)
}

static TRIALS: AtomicUsize = AtomicUsize::new(0);

pub fn trial<R>(f: impl FnOnce() -> R) -> R {
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            TRIALS.fetch_sub(1, Ordering::Relaxed);
        }
    }
    TRIALS.fetch_add(1, Ordering::Relaxed);
    let _end = End;
    f()
}

pub static MISSES: AtomicUsize = AtomicUsize::new(0);

pub static HITS: AtomicUsize = AtomicUsize::new(0);

pub fn served() {
    Counts { hits: 1, misses: 0 }.accept();
}

thread_local! {
    static HERE: std::cell::Cell<(usize, bool)> = const { std::cell::Cell::new((0, false)) };
    static AHEAD: std::cell::Cell<Option<Counts>> = const { std::cell::Cell::new(None) };
}

#[derive(Clone, Copy, Default)]
pub struct Counts {
    hits: usize,
    misses: usize,
}

impl Counts {
    pub fn accept(self) {
        count_here(self.misses);
        if let Some(mut c) = AHEAD.get() {
            c.hits += self.hits;
            c.misses += self.misses;
            AHEAD.set(Some(c));
            return;
        }
        if self.hits > 0 {
            HITS.fetch_add(self.hits, Ordering::Relaxed);
        }
        if self.misses > 0 {
            MISSES.fetch_add(self.misses, Ordering::Relaxed);
        }
    }
}

/// A speculative search can outlive its claim. Its runner has a private
/// one-thread pool, so keep its counts here until the caller takes the answer.
pub fn ahead<R>(run: impl FnOnce() -> R) -> (R, Counts) {
    struct Restore(Option<Counts>);
    impl Drop for Restore {
        fn drop(&mut self) {
            AHEAD.set(self.0);
        }
    }
    let _restore = Restore(AHEAD.replace(Some(Counts::default())));
    (run(), AHEAD.get().unwrap())
}

pub fn here() -> (usize, bool) {
    HERE.get()
}

pub fn count_here(n: usize) {
    if n > 0 {
        HERE.set((HERE.get().0 + n, false));
    }
}

pub fn computed() {
    Counts { hits: 0, misses: 1 }.accept();
}

pub fn ask(code: u128, query: &str, inputs: impl FnOnce(&mut Fingerprint) -> bool) -> Option<u128> {
    dir(ANSWERS)?;
    let mut fp = Fingerprint::default();
    fp.str(query);
    inputs(&mut fp).then(|| key(code, fp.value()))
}

const ANSWERS: &str = "answers";

/// Stored only where reading it back gives it exactly (JSON has no infinities or NaN).
pub fn answer<T: serde::Serialize + serde::de::DeserializeOwned + std::fmt::Debug>(key: Option<u128>, compute: impl FnOnce() -> T) -> T {
    answer_if(key, compute, |_| true)
}

/// [`answer`], kept only where it is `complete`: an answer the time limit cut short is none.
pub fn answer_if<T: serde::Serialize + serde::de::DeserializeOwned + std::fmt::Debug>(key: Option<u128>, compute: impl FnOnce() -> T, complete: impl FnOnce(&T) -> bool) -> T {
    if let Some(v) = key.and_then(|k| load::<T>(ANSWERS, k)) {
        served();
        HERE.set((HERE.get().0, true));
        return v;
    }
    let v = compute();
    computed();
    if let Some(k) = key
        && complete(&v)
        && let Ok(json) = serde_json::to_vec(&v)
        && serde_json::from_slice::<T>(&json).is_ok_and(|back| format!("{back:?}") == format!("{v:?}"))
    {
        store(ANSWERS, k, &v);
    }
    v
}

pub fn memo_region<T: serde::Serialize + serde::de::DeserializeOwned + std::fmt::Debug>(
    code: u128,
    query: &str,
    tapes: &[&Tape],
    ctx: &Ctx,
    (lo, hi): (V3, V3),
    inputs: impl FnOnce(&mut Fingerprint),
    compute: impl FnOnce(&Ctx) -> T,
) -> T {
    let (key, ctx) = ask_region(code, query, tapes, ctx, (lo, hi), inputs);
    answer(key, || compute(&ctx))
}

pub fn ask_region(code: u128, query: &str, tapes: &[&Tape], ctx: &Ctx, region: (V3, V3), inputs: impl FnOnce(&mut Fingerprint)) -> (Option<u128>, Ctx) {
    match dir(ANSWERS) {
        Some(_) => region_key(code, query, tapes, ctx, region, inputs),
        None => (None, ctx.project(tapes)),
    }
}

/// `ask_region`'s key whether or not answers are stored: asks in one process with one key may share
/// one answer.
pub fn region_key(code: u128, query: &str, tapes: &[&Tape], ctx: &Ctx, (lo, hi): (V3, V3), inputs: impl FnOnce(&mut Fingerprint)) -> (Option<u128>, Ctx) {
    let ctx = ctx.project(tapes);
    let mut fp = Fingerprint::default();
    fp.str(query);
    lo.iter().chain(&hi).for_each(|v| _ = fp.f64(*v));
    inputs(&mut fp);
    let key = question(&mut fp, tapes, &ctx).is_some().then(|| key(code, fp.value()));
    (key, ctx)
}

/// The key, where answers are stored.
pub fn stored(key: Option<u128>) -> Option<u128> {
    key.filter(|_| dir(ANSWERS).is_some())
}

/// Each index's answer, computed once for each key (all at once) and once for each index with none.
/// Unique items are scheduled in descending `weight` order (LPT) so large shapes start first; the
/// returned `Vec` keeps the input order.
pub fn once_per_key_weighted<T: Clone + Send + Sync>(keys: &[Option<u128>], weight: impl Fn(usize) -> usize, compute: impl Fn(usize) -> T + Sync) -> Vec<T> {
    use rayon::prelude::*;
    let mut first = std::collections::HashMap::new();
    let mut unique: Vec<usize> = Vec::new();
    let class: Vec<usize> = keys
        .iter()
        .enumerate()
        .map(|(i, k)| match k {
            Some(k) => *first.entry(*k).or_insert_with(|| {
                unique.push(i);
                i
            }),
            None => {
                unique.push(i);
                i
            }
        })
        .collect();
    #[cfg(test)]
    COMPUTED.with(|n| n.set(n.get() + unique.len()));
    let mut order: Vec<(usize, usize)> = unique.into_iter().map(|i| (weight(i), i)).collect();
    if order.iter().any(|&(w, _)| w > 0) {
        order.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    }
    let computed: Vec<(usize, T)> = order.into_par_iter().with_max_len(1).map(|(_, i)| (i, compute(i))).collect();
    let mut done: Vec<Option<T>> = vec![None; keys.len()];
    for (i, val) in computed {
        done[i] = Some(val);
    }
    class.iter().map(|&c| done[c].clone().unwrap()).collect()
}

#[cfg(test)]
thread_local!(pub(crate) static COMPUTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

pub fn stored_answer<T: serde::de::DeserializeOwned>(key: Option<u128>) -> Option<T> {
    load(ANSWERS, stored(key)?)
}

pub fn question(fp: &mut Fingerprint, tapes: &[&Tape], ctx: &Ctx) -> Option<Names> {
    let names = Names::of(tapes, ctx);
    fp.word(tapes.len() as u64);
    tapes.iter().for_each(|t| t.fingerprint(fp, &names));
    ctx.fingerprint(fp, &names).then_some(names)
}

/// Kept bytes in parts, each read by whoever needs it, on its own thread.
pub struct Parts {
    file: std::fs::File,
    /// Each part's place, its length and its hash.
    at: Vec<(u64, usize, u128)>,
}

const PARTS_MOST: usize = 1 << 16;
/// Its share of the cache at most: in a small one (a hosted project's, sent over the network) it would leave no room.
const PARTS_SHARE: u64 = 32;

impl Parts {
    /// Each part's length and hash after how many there are, then the parts.
    pub fn store(kind: &str, key: u128, parts: &[&[u8]]) {
        if TRIALS.load(Ordering::Relaxed) > 0 || crate::stop::reached() || parts.len() > PARTS_MOST {
            return;
        }
        let mut head = Vec::with_capacity(8 + parts.len() * 24);
        let len = 8 + parts.len() * 24 + parts.iter().map(|p| p.len()).sum::<usize>();
        if len as u64 > budget() / PARTS_SHARE {
            return;
        }
        head.extend_from_slice(&(parts.len() as u64).to_le_bytes());
        for p in parts {
            head.extend_from_slice(&(p.len() as u64).to_le_bytes());
            head.extend_from_slice(&hash_on(p, if p.len() < 1 << 22 { 1 } else { 4 }).to_le_bytes());
        }
        publish(kind, key, len, |f| std::iter::once(&&head[..]).chain(parts).try_for_each(|p| f.write_all(p)), true);
    }

    pub fn open(kind: &str, key: u128) -> Option<Parts> {
        let path = dir(kind)?.join(format!("{key:032x}.json.z"));
        let mut file = std::fs::File::open(&path).ok()?;
        let mut n = [0; 8];
        file.read_exact(&mut n).ok()?;
        let n = usize::try_from(u64::from_le_bytes(n)).ok().filter(|&n| n <= PARTS_MOST)?;
        let mut head = vec![0; n * 24];
        file.read_exact(&mut head).ok()?;
        let mut next = 8 + head.len() as u64;
        let mut at = Vec::with_capacity(n);
        for part in head.as_chunks::<24>().0 {
            let (len, hash) = part.split_at(8);
            let (len, hash) = (u64::from_le_bytes(len.try_into().ok()?), u128::from_le_bytes(hash.try_into().ok()?));
            at.push((next, usize::try_from(len).ok()?, hash));
            next = next.checked_add(len)?;
        }
        if file.metadata().ok()?.len() != next {
            return None;
        }
        // The last used are pruned last.
        if let Ok(f) = std::fs::File::options().append(true).open(&path) {
            _ = f.set_modified(std::time::SystemTime::now());
        }
        Some(Parts { file, at })
    }

    /// Part `i` as it was written.
    pub fn read(&self, i: usize) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        self.read_over(i, &mut bytes).map(|()| bytes)
    }

    /// Part `i` in `bytes`, over what they held.
    pub fn read_over(&self, i: usize, bytes: &mut Vec<u8>) -> Option<()> {
        bytes.resize(self.at.get(i)?.1, 0);
        self.read_to(i, bytes).then_some(())
    }

    pub fn read_shared(&self, i: usize) -> Option<std::sync::Arc<[u8]>> {
        let mut bytes: std::sync::Arc<[u8]> = std::iter::repeat_n(0, self.at.get(i)?.1).collect();
        self.read_to(i, std::sync::Arc::get_mut(&mut bytes)?).then_some(bytes)
    }

    fn read_to(&self, i: usize, bytes: &mut [u8]) -> bool {
        let (from, _, hash) = self.at[i];
        // At its place, whatever other threads read.
        #[cfg(unix)]
        if std::os::unix::fs::FileExt::read_exact_at(&self.file, bytes, from).is_err() {
            return false;
        }
        #[cfg(windows)]
        {
            let mut at = 0;
            while at < bytes.len() {
                match std::os::windows::fs::FileExt::seek_read(&self.file, &mut bytes[at..], from + at as u64) {
                    Ok(n) if n > 0 => at += n,
                    _ => return false,
                }
            }
        }
        hash_on(bytes, 1) == hash
    }
}

/// One pass prunes at a time (the lock): overlapping passes each deleting to the budget would empty the cache.
fn prune(root: &std::path::Path, wrote: u64, budget: u64) {
    let Ok(mut f) = std::fs::File::options().create(true).append(true).open(root.join(".ink-written")) else { return };
    let due = |f: &std::fs::File| f.metadata().is_ok_and(|m| m.len() * 4096 > budget / 10);
    if f.write_all(&vec![0; wrote.div_ceil(4096) as usize]).is_err() || !due(&f) {
        return;
    }
    // Windows needs a writable handle to lock and truncate the counter.
    #[cfg(windows)]
    let Ok(f) = std::fs::File::options().read(true).write(true).open(root.join(".ink-written")) else { return };
    if f.try_lock().is_err() || !due(&f) {
        return;
    }
    _ = f.set_len(0);
    let Ok(kinds) = std::fs::read_dir(root) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = kinds
        .flatten()
        .filter(|k| k.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|k| std::fs::read_dir(k.path()).ok())
        .flatten()
        .flatten()
        // An override may point at a shared mount. Leave unrelated files alone.
        .filter_map(|e| {
            let name = e.file_name();
            let rest = name.as_encoded_bytes().split_at_checked(32).filter(|n| n.0.iter().all(u8::is_ascii_hexdigit))?.1;
            let m = e.metadata().ok()?;
            if rest.ends_with(b".tmp") {
                // What a process stopped as it wrote left.
                if m.modified().ok()?.elapsed().is_ok_and(|old| old > std::time::Duration::from_secs(3600)) {
                    _ = std::fs::remove_file(e.path());
                }
                return None;
            }
            if rest != b".json.z" {
                return None;
            }
            #[cfg(unix)]
            let size = std::os::unix::fs::MetadataExt::blocks(&m) * 512;
            #[cfg(not(unix))]
            let size = m.len();
            Some((m.modified().ok()?, size, e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= budget {
        return;
    }
    files.sort_by_key(|f| f.0);
    for (_, len, path) in files {
        if total <= budget * 9 / 10 {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod trial_tests {
    use super::{TRIALS, trial};
    use std::sync::atomic::Ordering;

    #[test]
    fn a_trial_scope_nests_reaches_workers_and_ends_on_unwinding() {
        let on = || TRIALS.load(Ordering::Relaxed) > 0;
        assert!(!on());
        trial(|| {
            assert!(on());
            trial(|| assert!(on()));
            assert!(on(), "an inner scope leaves the outer one a trial");
            assert!(rayon::join(on, on) == (true, true));
        });
        assert!(!on());
        let caught = std::panic::catch_unwind(|| trial(|| panic!("a failed design")));
        assert!(caught.is_err());
        assert!(!on(), "a panic inside a trial leaves writes enabled");
        trial(|| _ = std::panic::catch_unwind(|| trial(|| panic!("inner"))));
        assert!(!on());
    }
}

#[cfg(test)]
mod tests {
    use super::key;
    use std::path::PathBuf;

    struct Fixture(PathBuf, PathBuf);

    impl Fixture {
        fn new(tag: &str) -> Fixture {
            let named = |t: &str| std::env::temp_dir().join(format!("ink-cache-{}-{t}", std::process::id()));
            let root = named(tag.split('/').next().unwrap());
            _ = std::fs::remove_dir_all(&root);
            Fixture(named(tag), root)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.1);
        }
    }

    #[test]
    fn the_cache_is_pruned_once_a_tenth_of_its_budget_is_written() {
        let f = Fixture::new("prune/answers");
        std::fs::create_dir_all(&f.0).unwrap();
        let t0 = std::time::SystemTime::now() - std::time::Duration::from_secs(1000);
        for i in 0..64u64 {
            let p = f.0.join(format!("{i:032x}.json.z"));
            std::fs::write(&p, [1; 4096]).unwrap();
            std::fs::File::options().append(true).open(&p).unwrap().set_modified(t0 + std::time::Duration::from_secs(i)).unwrap();
        }
        let left = || std::fs::read_dir(&f.0).unwrap().count();
        let old = f.1.join("reads");
        std::fs::create_dir_all(&old).unwrap();
        for i in 0..4u64 {
            let p = old.join(format!("{i:032x}.json.z"));
            std::fs::write(&p, [1; 4096]).unwrap();
            std::fs::File::options().append(true).open(&p).unwrap().set_modified(t0 - std::time::Duration::from_secs(10)).unwrap();
        }
        let other = f.1.join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("keep.json.z"), [1; 4096]).unwrap();
        // What a process stopped as it wrote left, and what one is writing.
        let [left_behind, being_written] = [7u32, 8].map(|k| other.join(format!("{k:032x}.{k}.0.tmp")));
        for (p, age) in [(&left_behind, 7200), (&being_written, 10)] {
            std::fs::write(p, [1; 4096]).unwrap();
            let at = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            std::fs::File::options().append(true).open(p).unwrap().set_modified(at).unwrap();
        }
        let budget = 16 * 4096;
        super::prune(&f.1, 1, budget);
        assert_eq!(left(), 64, "a block written is under a tenth of the budget");
        super::prune(&f.1, 1, budget);
        assert_eq!(left(), 14, "the oldest go");
        assert!(other.join("keep.json.z").exists());
        assert!(!left_behind.exists() && being_written.exists());
        assert!(f.0.join(format!("{:032x}.json.z", 63)).exists() && !f.0.join(format!("{:032x}.json.z", 49)).exists());
        assert_eq!(std::fs::read_dir(&old).unwrap().count(), 0, "the other kind's, older, went first");
        super::prune(&f.1, 1, budget);
        assert_eq!(left(), 14, "the count starts again");
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_prunes_leave_the_cache_at_its_budget() {
        let f = Fixture::new("concurrent/answers");
        std::fs::create_dir_all(&f.0).unwrap();
        let t0 = std::time::SystemTime::now() - std::time::Duration::from_secs(1000);
        for i in 0..516u64 {
            let p = f.0.join(format!("{i:032x}.json.z"));
            std::fs::write(&p, vec![1; if i % 129 == 0 { 64 * 4096 } else { 4096 }]).unwrap();
            std::fs::File::options().append(true).open(&p).unwrap().set_modified(t0 + std::time::Duration::from_secs(i)).unwrap();
        }
        let budget = 256 * 4096;
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    start.wait();
                    super::prune(&f.1, budget / 8, budget);
                });
            }
        });
        let on_disk = |e: std::fs::DirEntry| std::os::unix::fs::MetadataExt::blocks(&e.metadata().unwrap()) * 512;
        let total: u64 = std::fs::read_dir(&f.0).unwrap().map(|e| on_disk(e.unwrap())).sum();
        assert!(total <= budget * 9 / 10 && total > budget * 9 / 10 - 64 * 4096, "{} blocks left of a budget of 256", total / 4096);
    }

    #[test]
    fn a_proof_key_holds_all_it_reads() {
        use crate::ranged::ProofOptions;
        use ink_core::eval::{Ctx, ParamSpans};
        use ink_core::graph::{Graph, Var};
        use ink_core::tape::Tape;
        let tape = |k: f64| {
            let mut g = Graph::new();
            let (x, t, p) = (g.var(Var::X), g.var(Var::T), g.var(Var::Param(0)));
            let c = g.constant(k);
            let xt = g.sub(x, t);
            let a = g.mul(xt, c);
            let f = g.sub(a, p);
            Tape::new(&g, f)
        };
        let ctx = Ctx { p_spans: ParamSpans::new([(0, (0.5, 1.5))]), ..Ctx::new(0.25, vec![1.0, 7.0]) };
        let opts = ProofOptions { res: None, finest: 0.01, depth: 8, tol: 0.05, boxes: crate::query::BOXES };
        let k = |t: &Tape, c: &Ctx, lo: f64, o: ProofOptions| super::ask_region(crate::code(), "prove", &[t], c, ([lo; 3], [1.0; 3]), |fp| o.fingerprint(fp)).0;
        let (t0, base) = (tape(2.0), k(&tape(2.0), &ctx, -1.0, opts));
        if base.is_none() {
            return;
        }
        let with = |f: &dyn Fn(&mut Ctx)| {
            let mut c = ctx.clone();
            f(&mut c);
            k(&t0, &c, -1.0, opts)
        };
        let differ = [
            ("the tape", k(&tape(3.0), &ctx, -1.0, opts)),
            ("t", with(&|c| c.t = 0.5)),
            ("the motion's span", with(&|c| c.t_span = Some((0.0, 1.0)))),
            ("a ranged param's span", with(&|c| c.p_spans.set_span(0, (0.5, 1.0)))),
            ("a ranged param's band", with(&|c| c.p_spans = ParamSpans::new([(0, (0.5, 1.6))]))),
            ("a ranged param's value", with(&|c| c.params[0] = 1.25)),
            ("a param ranged", with(&|c| c.p_spans = ParamSpans::NONE)),
            ("the region", k(&t0, &ctx, -2.0, opts)),
            ("res", k(&t0, &ctx, -1.0, ProofOptions { res: Some(0.1), ..opts })),
            ("finest", k(&t0, &ctx, -1.0, ProofOptions { finest: 0.02, ..opts })),
            ("depth", k(&t0, &ctx, -1.0, ProofOptions { depth: 4, ..opts })),
            ("tol", k(&t0, &ctx, -1.0, ProofOptions { tol: 0.02, ..opts })),
        ];
        for (what, key) in differ {
            assert_ne!(key, base, "{what}");
        }
        assert_eq!(with(&|c| c.params[1] = 8.0), base, "a param the tape does not read");
        assert_eq!(with(&|c| c.p_spans = ParamSpans::new([(0, (0.5, 1.5)), (1, (6.0, 8.0))])), base, "a ranged param the tape does not read");
        let (_, given) = super::ask_region(crate::code(), "prove", &[&t0], &ctx, ([-1.0; 3], [1.0; 3]), |_| {});
        assert_eq!((given.params.len(), given.params[0], given.t, &given.p_spans), (1, 1.0, 0.25, &ctx.p_spans));
        let mut g = Graph::new();
        let (y, p, t) = (g.var(Var::Y), g.var(Var::Param(0)), g.var(Var::T));
        let c = g.constant(2.0);
        let x = g.var(Var::X);
        let _unrelated = g.mul(y, c);
        let xt = g.sub(x, t);
        let a = g.mul(c, xt);
        let f = g.sub(a, p);
        assert_eq!(k(&Tape::new(&g, f), &ctx, -1.0, opts), base);
    }

    #[test]
    fn a_key_holds_names_by_their_place_in_the_question() {
        use ink_core::eval::{Ctx, ParamSpans};
        use ink_core::graph::{Graph, Var};
        use ink_core::tape::Tape;
        let part = |before: u32, swap: bool| {
            let mut g = Graph::new();
            for i in 0..before {
                let y = g.var(Var::Y);
                g.tag(&format!("own{i}"), y);
            }
            let (x, p, q) = (g.var(Var::X), g.var(Var::Param(before)), g.var(Var::Param(before + 1)));
            let (p, q) = if swap { (q, p) } else { (p, q) };
            let a = g.sub(x, p);
            let a = g.tag("rim", a);
            let b = g.add(x, q);
            let b = g.tag("hub", b);
            let f = g.max(a, b);
            Tape::new(&g, f)
        };
        let ctx = |before: u32, ranged: Option<u32>| {
            let mut params = vec![9.0; before as usize];
            params.extend([1.0, 2.0]);
            Ctx { p_spans: ParamSpans::new(ranged.map(|k| (k, (0.5, 1.5)))), ..Ctx::new(0.0, params) }
        };
        let k = |t: &Tape, c: &Ctx| super::ask_region(crate::code(), "prove", &[t], c, ([-1.0; 3], [1.0; 3]), |_| {}).0;
        let base = k(&part(0, false), &ctx(0, None));
        if base.is_none() {
            return;
        }
        assert_eq!(k(&part(3, false), &ctx(3, None)), base, "the same part after three tags and params of the model's");
        assert_ne!(k(&part(3, true), &ctx(3, None)), base, "its params read the other way round");
        let ranged = k(&part(0, false), &ctx(0, Some(0)));
        assert_ne!(ranged, base, "a param ranged");
        assert_ne!(k(&part(3, false), &ctx(3, Some(3))), ranged, "a ranged param, which a witness names, numbered otherwise");
        assert_eq!(k(&part(0, false), &ctx(0, Some(0))), ranged);
        let at = |t: f64, span: Option<(f64, f64)>| Ctx { t, t_span: span, ..ctx(0, None) };
        assert_eq!(k(&part(0, false), &at(2.5, Some((0.0, 8.0)))), base, "a moment and a span the part does not read");
    }

    #[test]
    fn a_grid_key_holds_its_samples() {
        use ink_core::eval::Ctx;
        use ink_core::graph::{Graph, Var};
        use ink_core::grid::GridData;
        use ink_core::tape::Tape;
        let key = |d: GridData| {
            let mut g = Graph::new();
            let at = [g.var(Var::X), g.var(Var::Y), g.var(Var::Z)];
            let f = g.grid(std::sync::Arc::new(d), at);
            super::ask_region(crate::code(), "prove", &[&Tape::new(&g, f)], &Ctx::new(0.0, vec![]), ([0.0; 3], [1.0; 3]), |_| {}).0
        };
        let base = key(GridData::new([0.0; 3], 1.0, [2; 3], vec![1.0; 8]));
        if base.is_none() {
            return;
        }
        let mut one = vec![1.0; 8];
        one[7] = -1.0;
        for (what, d) in [
            ("a value", GridData::new([0.0; 3], 1.0, [2; 3], one)),
            ("the origin", GridData::new([0.0, 0.0, 0.5], 1.0, [2; 3], vec![1.0; 8])),
            ("the spacing", GridData::new([0.0; 3], 0.5, [2; 3], vec![1.0; 8])),
            ("the dims", GridData::new([0.0; 3], 1.0, [4, 2, 1], vec![1.0; 8])),
            ("the interpolant", GridData::new([0.0; 3], 1.0, [2; 3], vec![1.0; 8]).cubic_bspline()),
        ] {
            assert_ne!(key(d), base, "{what}");
        }
        assert_eq!(key(GridData::new([0.0; 3], 1.0, [2; 3], vec![1.0; 8])), base);
    }

    #[test]
    fn keys_hold_the_code_and_the_inputs() {
        let code = crate::code();
        assert_ne!(key(code, 1), key(code, 2));
        assert_eq!(code, crate::code());
        assert!(code != 0 && code != ink_core::code());
        assert_ne!(key(code, 1), key(ink_core::code(), 1));
        let program = super::program().expect("the test binary is readable");
        assert_ne!(key(code, 1), key(program, 1));
        let bytes: Vec<u8> = (0..1000u32).map(|i| (i * 7) as u8).collect();
        let h = super::hash(&bytes);
        let mut other = bytes.clone();
        other[500] ^= 1;
        assert_ne!(super::hash(&other), h);
        other = bytes.clone();
        other.swap(0, 8);
        assert_ne!(super::hash(&other), h);
        assert_ne!(super::hash(&bytes[..999]), h);
        assert_eq!(super::hash(&bytes), h);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_code_is_the_same_in_another_program_holding_it() {
        use std::io::Write;
        let said = || format!("code {:032x} program {:032x}", crate::code(), super::program().unwrap());
        if std::env::var_os("INK_CODE_TEST").is_some() {
            println!("{}", said());
            return;
        }
        let f = Fixture::new("code");
        std::fs::create_dir_all(&f.0).unwrap();
        let copy = f.0.join("other");
        std::fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
        std::fs::File::options().append(true).open(&copy).unwrap().write_all(b"another program").unwrap();
        let mut other = std::process::Command::new(&copy);
        other.args(["--exact", "cache::tests::the_code_is_the_same_in_another_program_holding_it", "--nocapture", "--test-threads=1"]).env("INK_CODE_TEST", "1");
        let out = loop {
            match other.output() {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => std::thread::sleep(std::time::Duration::from_millis(10)),
                out => break out.unwrap(),
            }
        };
        let printed = String::from_utf8_lossy(&out.stdout).into_owned();
        let theirs = printed.lines().find_map(|l| l.find("code ").map(|at| l[at..].to_string())).unwrap_or_else(|| panic!("{printed}"));
        let ours = said();
        assert_eq!(ours.split(" program ").next(), theirs.split(" program ").next());
        assert_ne!(ours, theirs, "another program");
    }

    #[test]
    fn the_program_is_hashed_while_every_rayon_worker_waits_for_it() {
        use std::sync::{Arc, OnceLock, mpsc};
        let bytes = vec![7u8; 1 << 22];
        let once: Arc<OnceLock<u128>> = Arc::default();
        let (done, waited) = mpsc::channel();
        let workers = rayon::current_num_threads();
        let h = *once.get_or_init(|| {
            for _ in 0..workers {
                let (once, done) = (once.clone(), done.clone());
                rayon::spawn(move || done.send(*once.wait()).unwrap());
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            super::hash(&bytes)
        });
        assert!((0..workers).all(|_| waited.recv() == Ok(h)));
        assert_eq!(h, super::hash(&bytes));
    }

    #[test]
    fn a_single_bit_flip_in_a_cached_entry_is_rejected() {
        for value in [Some([0.0, 2.0, 3.0]), Some([1_419_222.0, 123_456_789.7, 141.0])] {
            let json = serde_json::to_vec(&value).unwrap();
            let bytes = super::encode("a", 7, &json);
            assert_eq!(super::decode::<Option<[f64; 3]>>("a", 7, &bytes), Some(value));
            assert!([("a", 8), ("b", 7)].iter().all(|(kind, key)| super::decode::<Option<[f64; 3]>>(kind, *key, &bytes).is_none()), "under another's name");
            for byte in 0..bytes.len() {
                for bit in 0..8 {
                    let mut flipped = bytes.clone();
                    flipped[byte] ^= 1 << bit;
                    assert_eq!(super::decode::<Option<[f64; 3]>>("a", 7, &flipped), None, "bit flip at byte {byte} bit {bit} for {value:?} must be rejected");
                }
            }
        }
    }

    #[test]
    fn mutated_tape_metadata_changes_the_cache_key() {
        use ink_core::eval::Ctx;
        use ink_core::graph::{BinOp, Graph, UnOp, Var};
        use ink_core::tape::Tape;
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let half = g.constant(0.5);
        let q = g.bin(BinOp::Div, x, half);
        let fl = g.un(UnOp::Floor, q);
        let prod = g.mul(half, fl);
        let rem = g.sub(x, prod);
        let two = g.constant(2.0);
        let shifted = g.sub(rem, two);
        let zero = g.constant(0.0);
        let f = g.max(zero, shifted);
        let original = Tape::new(&g, f);
        assert!(!original.remainders.is_empty(), "expected remainder metadata");
        let mut cleared = original.clone();
        cleared.remainders.clear();
        let ctx = Ctx::new(0.0, vec![]);
        let k0 = super::region_key(crate::code(), "zero-volume", &[&original], &ctx, ([1.0, 0.0, 0.0], [10.0, 1.0, 1.0]), |_| {}).0;
        let k1 = super::region_key(crate::code(), "zero-volume", &[&cleared], &ctx, ([1.0, 0.0, 0.0], [10.0, 1.0, 1.0]), |_| {}).0;
        assert_ne!(k0, k1, "clearing Tape::remainders must produce a distinct cache key");
    }
}
