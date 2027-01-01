use crate::fit;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub(super) mod codec;
pub(crate) use codec::{Blob, Reader, write_pod_vec};
#[cfg(test)]
mod tests;

use codec::{
    FIT, Kind, MADE, MOTION, PAINT, decode_fitted_disk, decode_made, decode_motion, decode_paint, encode_fitted, encode_made, encode_motion, encode_paint, key_path, save_disk,
    save_file,
};

pub type Key = [u8; 32];

/// Whether `t` or a form of it promises a range or a slope (`Keyed::promises`).
fn promising(t: &ink::tape::Tape) -> bool {
    t.ssa.iter().any(|i| matches!(i.op, ink::tape::Op::Within(_) | ink::tape::Op::Lipschitz)) || t.forms.iter().any(|f| promising(f))
}

/// A body's fit: its boxes, how many hold the surface, how many of those are refused (left to
/// their formula), and the refused ones' formulas.
pub struct Fitted {
    pub store: Box<crate::scene::Dump>,
    pub boxes: usize,
    pub refused: usize,
    pub formulas: Option<Refused>,
}

/// Keep the exact geometry digest beside the immutable fit. Hash it once on
/// the worker that decodes or saves it, even for project and catalog fits
/// whose filename alone cannot guarantee what a third party put in them.
struct StoredFit {
    fit: Arc<Fitted>,
    digest: Option<Key>,
}

impl StoredFit {
    fn new(fit: Arc<Fitted>, disk: bool) -> Self {
        let digest = disk.then(|| fit.store.geometry_key(0..fit.store.cells.len()));
        Self { fit, digest }
    }
}

pub struct Refused {
    pub whole: super::program::Program,
    pub own: Vec<super::program::Program>,
    pub sets: Vec<Vec<u32>>,
}

pub struct Motion {
    pub table: crate::motion::Table,
    pub off: (f64, usize),
}

/// What an open's bodies were made from, so a reload can tell what it changed: each body's key and
/// whether it is boxes alone (fitted, none refused, no paint: `Scene::patch` builds such a body again
/// on its own), and a key for the rest of its scene (the other bodies, its formulas, paints, time
/// and variants), none where a body has no key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BodyKeys {
    pub bodies: Vec<Option<(Key, bool)>>,
    pub rest: Option<Key>,
}

impl BodyKeys {
    pub(super) fn of(bodies: Vec<Option<(Key, bool)>>, rest: impl FnOnce(&mut Keyed)) -> BodyKeys {
        let mut h = Keyed::new("scene-rest-v1");
        h.u64(bodies.len() as u64);
        rest(&mut h);
        let mut whole = true;
        for (k, b) in bodies.iter().enumerate() {
            match b {
                None => whole = false,
                Some((_, true)) => {}
                Some((key, false)) => {
                    h.u64(k as u64).bytes(key);
                }
            }
        }
        BodyKeys { rest: whole.then(|| h.done()), bodies }
    }

    /// The bodies `next` changed, each boxes alone before and after, the rest the same; none
    /// where anything else changed.
    pub fn changed(&self, next: &BodyKeys) -> Option<Vec<usize>> {
        if self.rest.is_none() || self.rest != next.rest || self.bodies.len() != next.bodies.len() {
            return None;
        }
        let mut changed = Vec::new();
        for (k, (a, b)) in self.bodies.iter().zip(&next.bodies).enumerate() {
            match (a, b) {
                (Some(a), Some(b)) if a == b => {}
                (Some((_, true)), Some((_, true))) => changed.push(k),
                _ => return None,
            }
        }
        Some(changed)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub reused: usize,
    pub made: usize,
}

#[derive(Default)]
struct Inner {
    generation: u64,
    cleared: u64,
    completed: u64,
    slow_open: Option<Key>,
    fitted: Kept<StoredFit>,
    /// What stands in for bodies not fitted yet (`fit_pass::Fitting::stand_ins`), in memory only.
    stand_ins: Kept<Fitted>,
    formula: Kept<super::Made>,
    motion: Kept<Motion>,
    /// Paints' cells (`paint::paints_kept`), shared across reloads.
    paint: Kept<Option<Arc<crate::paint::Cells>>>,
    /// The latest opens' layers on disk (`begin_in`), by generation.
    layers: Vec<(u64, Arc<Layers>)>,
}

/// The generations whose layers are kept (`begin_in`).
const LAYERED: u64 = 8;

#[derive(Default)]
pub struct BodyCache {
    inner: Mutex<Inner>,
    disk: Option<PathBuf>,
    /// How long an open takes, in seconds, before it is kept whole (`kept`).
    pub(super) worth: f64,
}

/// Where an open looks on disk besides a cache's own directory (each laid out as it is), for its
/// fits, windows, paints and motion: its project's, `.ink/cache/fits` in the nearest folder up from
/// the file that has `.ink/cache` (not past one holding `.git`, nor the home folder), read first and
/// given everything the open makes or takes from the cache's own; and packs prebaked for a catalog
/// (`prebake_fits`), `.fit-cache` beside each catalog the file imports from and any named in
/// `$INK_CATALOG_FIT_CACHE`, read last and never written. Each is found by what it was made from
/// alone (a fit's key, `ink_open` FIT_VERSION), so a pack or a project's cache serves any build,
/// machine, or folder it is moved to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layers {
    pub project: Option<PathBuf>,
    pub packs: Vec<PathBuf>,
}

impl Layers {
    pub fn of(file: &Path) -> Layers {
        let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).and_then(|h| h.canonicalize().ok());
        let mut project = None;
        for d in file.ancestors().skip(1).take_while(|d| Some(*d) != home.as_deref()) {
            if d.join(".ink").join("cache").is_dir() {
                project = Some(d.join(".ink").join("cache").join("fits"));
                break;
            }
            if d.join(".git").exists() {
                break;
            }
        }
        let named = std::env::var_os("INK_CATALOG_FIT_CACHE").map(|v| std::env::split_paths(&v).collect::<Vec<_>>()).unwrap_or_default();
        let beside = ink::lang::import_dirs_for(&file).into_iter().map(|d| d.join(".fit-cache"));
        let mut packs: Vec<PathBuf> = Vec::new();
        for p in named.into_iter().chain(beside) {
            if p.is_dir() && !packs.contains(&p) {
                packs.push(p);
            }
        }
        Layers { project, packs }
    }
}

fn default_fit_cache_dir() -> Option<PathBuf> {
    if std::env::var("INK_FIT_CACHE").is_ok_and(|v| v == "0") {
        return None;
    }
    let env = |key| std::env::var_os(key).filter(|p| !p.is_empty()).map(PathBuf::from);
    let base = if cfg!(target_os = "windows") {
        env("LOCALAPPDATA").or_else(|| env("USERPROFILE").map(|h| h.join("AppData/Local")))
    } else {
        env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|h| h.join(if cfg!(target_os = "macos") { "Library/Caches" } else { ".cache" })))
    }?;
    Some(base.join("ink-viewport").join("fit-v2"))
}

impl BodyCache {
    pub fn new() -> BodyCache {
        BodyCache::default()
    }

    pub fn persistent() -> BodyCache {
        BodyCache { disk: default_fit_cache_dir(), worth: 0.25, ..BodyCache::default() }
    }

    pub fn with_disk(dir: PathBuf) -> BodyCache {
        BodyCache { disk: Some(dir), ..BodyCache::default() }
    }

    /// A preview can do most of the work before the model is complete enough to save.
    /// Remember that cost across the follow-up open of the same file and settings.
    pub(super) fn worth_keeping(&self, key: Key, seconds: f64) -> bool {
        let mut i = self.inner.lock().unwrap();
        if seconds >= self.worth {
            i.slow_open = Some(key);
        }
        i.slow_open == Some(key)
    }

    /// Where whole opens are kept (`kept`): beside the fits.
    pub(super) fn kept_dir(&self) -> Option<PathBuf> {
        Some(self.disk.as_ref()?.with_file_name("open"))
    }

    /// Where bodies packed for the GPU are kept: with the fits.
    pub(super) fn fits_dir(&self) -> Option<PathBuf> {
        self.disk.clone()
    }

    pub(super) fn gpu_cache(&self, fitted: &[Option<Arc<Fitted>>], keys: &[Option<Key>]) -> Option<(PathBuf, Vec<Option<Key>>)> {
        let dir = self.disk.clone()?;
        let i = self.inner.lock().unwrap();
        let digests = fitted
            .iter()
            .zip(keys)
            .map(|(f, key)| {
                let (_, stored) = i.fitted.get(key.as_ref()?)?;
                // An overlapping open may have cleared or replaced the entry.
                Arc::ptr_eq(&stored.fit, f.as_ref()?).then_some(stored.digest).flatten()
            })
            .collect();
        Some((dir, digests))
    }

    pub fn len(&self) -> (usize, usize) {
        let i = self.inner.lock().unwrap();
        (i.fitted.len(), i.formula.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == (0, 0)
    }

    pub fn clear(&self) {
        let mut i = self.inner.lock().unwrap();
        i.cleared = i.generation;
        i.slow_open = None;
        i.fitted.clear();
        i.stand_ins.clear();
        i.formula.clear();
        i.motion.clear();
        i.paint.clear();
    }

    #[cfg(test)]
    pub(super) fn begin(&self) -> u64 {
        self.begin_in(Layers::default())
    }

    /// A new generation, whose reads and writes on disk go through `layers` too.
    pub(super) fn begin_in(&self, layers: Layers) -> u64 {
        let mut i = self.inner.lock().unwrap();
        i.generation += 1;
        let g = i.generation;
        // (The opens still running: one and its refine. An older one's is let go, to the cache's own.)
        i.layers.retain(|(h, _)| h + LAYERED > g);
        i.layers.push((g, Arc::new(layers)));
        g
    }

    pub(super) fn end(&self, g: u64) {
        let mut i = self.inner.lock().unwrap();
        if g <= i.cleared || g < i.completed {
            return;
        }
        i.completed = g;
        i.fitted.retain(|_, e| e.0 >= g);
        i.stand_ins.retain(|_, e| e.0 >= g);
        i.formula.retain(|_, e| e.0 >= g);
        i.motion.retain(|_, e| e.0 >= g);
        i.paint.retain(|_, e| e.0 >= g);
    }

    fn layers(&self, g: u64) -> Arc<Layers> {
        self.inner.lock().unwrap().layers.iter().find(|(h, _)| *h == g).map(|(_, l)| l.clone()).unwrap_or_default()
    }

    /// The value under `k` on disk: in `g`'s project, this cache's own directory (copied to the
    /// project), or a pack, in that order. A cache without a directory reads no layer either.
    fn read_layered<T>(&self, k: &Key, g: u64, kind: &Kind, decode: fn(&[u8]) -> Option<T>) -> Option<T> {
        let own = self.disk.as_ref()?;
        let layers = self.layers(g);
        let read = |dir: &Path, owned: bool| {
            let path = key_path(dir, k, kind);
            let raw = std::fs::read(&path).ok()?;
            let v = kind.body(k, &raw).and_then(decode);
            if v.is_none() && owned {
                let _ = std::fs::remove_file(path);
            }
            Some((v?, raw))
        };
        let project = layers.project.as_deref();
        project
            .and_then(|p| read(p, true))
            .map(|v| v.0)
            .or_else(|| {
                let (v, raw) = read(own, true)?;
                if let Some(p) = project {
                    let _ = save_file(p, k, kind, &[&raw]);
                }
                Some(v)
            })
            .or_else(|| layers.packs.iter().find_map(|p| read(p, false)).map(|v| v.0))
    }

    /// `bytes` kept under `k` in this cache's own directory and `g`'s project.
    fn write_layered(&self, k: &Key, g: u64, kind: &Kind, bytes: &[u8]) {
        if let Some(dir) = &self.disk {
            for dir in std::iter::once(dir).chain(&self.layers(g).project) {
                let _ = save_disk(dir, k, kind, bytes);
            }
        }
    }

    pub(super) fn fitted(&self, k: &Key, g: u64) -> Option<Arc<Fitted>> {
        self.kept_or_disk(k, g, |i| &mut i.fitted, FIT, |bytes| Some(StoredFit::new(Arc::new(decode_fitted_disk(bytes)?), true))).map(|s| s.fit.clone())
    }

    pub(super) fn is_cleared(&self, g: u64) -> bool {
        let i = self.inner.lock().unwrap();
        g <= i.cleared
    }

    #[cfg(test)]
    pub(super) fn keep_fitted(&self, k: Key, g: u64, f: Arc<Fitted>) {
        self.keep_fitted_if(k, g, f, || false);
    }

    #[cfg(test)]
    pub(super) fn keep_finished(&self, k: Key, g: u64, f: Arc<Fitted>) {
        self.keep_fitted_if(k, g, f, || true);
    }

    /// `f`'s file written, then `f` kept in memory unless a clear came after `g`: under the newest
    /// generation if `cancelled`, else under `g` if no later open has completed.
    pub(super) fn keep_fitted_if(&self, k: Key, g: u64, f: Arc<Fitted>, cancelled: impl FnOnce() -> bool) {
        if self.disk.is_some()
            && let Some(bytes) = encode_fitted(&f)
        {
            self.write_layered(&k, g, FIT, &bytes);
        }
        let f = Arc::new(StoredFit::new(f, self.disk.is_some()));
        let mut i = self.inner.lock().unwrap();
        let at = if g <= i.cleared {
            return;
        } else if cancelled() {
            i.generation
        } else if g >= i.completed {
            g
        } else {
            return;
        };
        keep(&mut i.fitted, k, at, f);
    }

    pub(super) fn stand_in(&self, k: &Key, g: u64) -> Option<Arc<Fitted>> {
        let i = &mut *self.inner.lock().unwrap();
        touch(i.cleared, &mut i.stand_ins, k, g)
    }

    pub(super) fn keep_stand_in(&self, k: Key, g: u64, f: Arc<Fitted>) {
        let i = &mut *self.inner.lock().unwrap();
        if g > i.cleared && g >= i.completed {
            keep(&mut i.stand_ins, k, g, f);
        }
    }

    pub(super) fn motion(&self, k: &Key, g: u64) -> Option<Arc<Motion>> {
        self.kept_or_disk(k, g, |i| &mut i.motion, MOTION, decode_motion)
    }

    pub(super) fn keep_motion(&self, k: Key, g: u64, m: Arc<Motion>) {
        self.keep_and_save(k, g, m, |i| &mut i.motion, MOTION, |m| Some(encode_motion(m)));
    }

    pub(super) fn formula(&self, k: &Key, g: u64) -> Option<Arc<super::Made>> {
        self.kept_or_disk(k, g, |i| &mut i.formula, MADE, decode_made)
    }

    pub(super) fn keep_formula(&self, k: Key, g: u64, m: Arc<super::Made>) {
        self.keep_and_save(k, g, m, |i| &mut i.formula, MADE, encode_made);
    }

    pub(crate) fn paint(&self, k: &Key, g: u64) -> Option<Arc<Option<Arc<crate::paint::Cells>>>> {
        self.kept_or_disk(k, g, |i| &mut i.paint, PAINT, decode_paint)
    }

    /// A saved model can be shown without a subsequent full load clearing older generations.
    /// Only the scene should retain the cells read here.
    pub(super) fn saved_paint(&self, k: &Key, g: u64) -> Option<Arc<Option<Arc<crate::paint::Cells>>>> {
        if let Some(tree) = self.read_layered(k, g, PAINT, decode_paint) {
            return Some(Arc::new(tree));
        }
        // If the file disappeared while the source model was open, restore it
        // from that model's tree, without retaining another generation.
        let tree = self.inner.lock().unwrap().paint.get(k)?.1.clone();
        if let Some(bytes) = encode_paint(&tree) {
            self.write_layered(k, g, PAINT, &bytes);
        }
        Some(tree)
    }

    pub(crate) fn keep_paint(&self, k: Key, g: u64, cells: Arc<Option<Arc<crate::paint::Cells>>>) {
        self.keep_and_save(k, g, cells, |i| &mut i.paint, PAINT, encode_paint);
    }

    /// The kept value, else the one on disk (kept from then on), unless a clear came after `g`.
    fn kept_or_disk<T>(&self, k: &Key, g: u64, map: fn(&mut Inner) -> &mut Kept<T>, kind: &Kind, decode: fn(&[u8]) -> Option<T>) -> Option<Arc<T>> {
        {
            let i = &mut *self.inner.lock().unwrap();
            let cleared = i.cleared;
            if let Some(hit) = touch(cleared, map(i), k, g) {
                return Some(hit);
            }
            if g <= cleared {
                return None;
            }
        }
        let v = Arc::new(self.read_layered(k, g, kind, decode)?);
        let i = &mut *self.inner.lock().unwrap();
        if g > i.cleared {
            keep(map(i), *k, g, v.clone());
        }
        Some(v)
    }

    fn keep_and_save<T>(&self, k: Key, g: u64, v: Arc<T>, map: fn(&mut Inner) -> &mut Kept<T>, kind: &Kind, encode: fn(&T) -> Option<Vec<u8>>) {
        if self.disk.is_some()
            && let Some(bytes) = encode(&v)
        {
            self.write_layered(&k, g, kind, &bytes);
        }
        let i = &mut *self.inner.lock().unwrap();
        if g > i.cleared && g >= i.completed {
            keep(map(i), k, g, v);
        }
    }
}

type Kept<T> = HashMap<Key, (u64, Arc<T>)>;

fn touch<T>(cleared: u64, map: &mut Kept<T>, k: &Key, g: u64) -> Option<Arc<T>> {
    if g <= cleared {
        return None;
    }
    map.get_mut(k).map(|e| {
        e.0 = e.0.max(g);
        e.1.clone()
    })
}

fn keep<T>(map: &mut Kept<T>, k: Key, g: u64, v: Arc<T>) {
    map.entry(k).and_modify(|e| e.0 = e.0.max(g)).or_insert((g, v));
}

/// This build of the program, told by its file's size and time: a motion is made by the kernel's
/// solves, which its key's sources and params do not pin down across builds.
pub(super) fn build() -> u64 {
    static BUILD: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *BUILD.get_or_init(|| {
        let exe = if cfg!(target_os = "linux") { Some(PathBuf::from("/proc/self/exe")) } else { std::env::current_exe().ok() };
        // Unknown, this process's own: then no motion is read from another's.
        let Some(m) = exe.and_then(|p| std::fs::metadata(p).ok()) else { return std::process::id() as u64 ^ std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos() as u64) };
        let at = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
        // (An archive may give every file one date of long ago: then it is told by what is in it.)
        if at.as_secs() < 1 << 30 {
            return ink::cache::program().map_or(m.len(), |p| p as u64);
        }
        m.len() ^ (at.as_nanos() as u64).rotate_left(29)
    })
}

pub(crate) struct Keyed(Sha256);

impl Keyed {
    pub fn new(kind: &str) -> Keyed {
        let mut h = Sha256::new();
        h.update(kind.as_bytes());
        h.update([0]);
        Keyed(h)
    }

    pub fn u64(&mut self, v: u64) -> &mut Keyed {
        self.0.update(v.to_le_bytes());
        self
    }

    pub fn bytes(&mut self, v: &[u8]) -> &mut Keyed {
        self.u64(v.len() as u64);
        self.0.update(v);
        self
    }

    pub fn f64(&mut self, v: f64) -> &mut Keyed {
        self.u64(v.to_bits())
    }

    pub fn f64s(&mut self, v: &[f64]) -> &mut Keyed {
        self.u64(v.len() as u64);
        let mut buf = [0u8; 512];
        let mut n = 0usize;
        for &x in v {
            buf[n..n + 8].copy_from_slice(&x.to_bits().to_le_bytes());
            n += 8;
            if n == buf.len() {
                self.0.update(buf);
                n = 0;
            }
        }
        if n > 0 {
            self.0.update(&buf[..n]);
        }
        self
    }

    fn feed_steps<I>(&mut self, len: usize, iter: I) -> &mut Keyed
    where
        I: IntoIterator<Item = (u64, u64, u64, u64, f64)>,
    {
        self.u64(len as u64);
        // 16 steps = 640 bytes (10 SHA-256 blocks) per update instead of 5x8-byte updates per step.
        let mut buf = [0u8; 640];
        let mut n = 0usize;
        for (op, a, b, c, v) in iter {
            buf[n..n + 8].copy_from_slice(&op.to_le_bytes());
            buf[n + 8..n + 16].copy_from_slice(&a.to_le_bytes());
            buf[n + 16..n + 24].copy_from_slice(&b.to_le_bytes());
            buf[n + 24..n + 32].copy_from_slice(&c.to_le_bytes());
            buf[n + 32..n + 40].copy_from_slice(&v.to_bits().to_le_bytes());
            n += 40;
            if n == buf.len() {
                self.0.update(buf);
                n = 0;
            }
        }
        if n > 0 {
            self.0.update(&buf[..n]);
        }
        self
    }

    pub fn steps(&mut self, s: &[fit::Step]) -> &mut Keyed {
        self.feed_steps(s.len(), s.iter().map(|x| (x.op as u64, x.a as u64, x.b as u64, x.c as u64, x.v)))
    }

    pub fn code(&mut self, s: &[crate::compiled::Step]) -> &mut Keyed {
        self.feed_steps(s.len(), s.iter().map(|x| (x.op as u64, x.a as u64, x.b as u64, x.c as u64, x.v)))
    }

    pub fn folded_steps(&mut self, s: &[(u32, crate::compiled::Step)]) -> &mut Keyed {
        self.u64(s.len() as u64);
        let mut buf = [0u8; 768];
        let mut n = 0usize;
        for &(idx, x) in s {
            buf[n..n + 8].copy_from_slice(&(idx as u64).to_le_bytes());
            buf[n + 8..n + 16].copy_from_slice(&(x.op as u64).to_le_bytes());
            buf[n + 16..n + 24].copy_from_slice(&(x.a as u64).to_le_bytes());
            buf[n + 24..n + 32].copy_from_slice(&(x.b as u64).to_le_bytes());
            buf[n + 32..n + 40].copy_from_slice(&(x.c as u64).to_le_bytes());
            buf[n + 40..n + 48].copy_from_slice(&x.v.to_bits().to_le_bytes());
            n += 48;
            if n == buf.len() {
                self.0.update(buf);
                n = 0;
            }
        }
        if n > 0 {
            self.0.update(&buf[..n]);
        }
        self
    }

    pub fn program(&mut self, p: &super::program::Program) -> &mut Keyed {
        self.feed_steps(p.code.len(), p.code.iter().map(|x| (x.op as u64, x.a as u64, x.b as u64, x.c as u64, x.v)))
    }

    /// What lowering `t` (`Program::from_tape`, `fit::lowered`) drops but the kernel reads of it:
    /// each `Within`'s range (its bound over a box is that range alone, `eval_interval`) and each
    /// `Lipschitz`'s slope and frame (a box's slope bound, `cells`), its forms' too. Nothing where
    /// `t` has neither, so such a key is what it was; else each such step and every step their
    /// dropped operands read, so tapes lowered alike but promising otherwise share no key.
    pub fn promises(&mut self, t: &ink::tape::Tape, ctx: &ink::eval::Ctx) -> &mut Keyed {
        if promising(t) {
            self.0.update(b"promises");
            self.promised(t, ctx, false);
        }
        self
    }

    /// `t`'s steps `promises` keys, or (`all`, a form one of them reads) every one of them.
    fn promised(&mut self, t: &ink::tape::Tape, ctx: &ink::eval::Ctx, all: bool) {
        use ink::tape::Op;
        let dropped = |i: &ink::tape::Ins| match i.op {
            Op::Within(_) => Some([i.a, i.b]),
            Op::Lipschitz => Some([i.b, i.c]),
            _ => None,
        };
        let mut read = vec![all; t.ssa.len()];
        for j in t.ssa.iter().filter_map(dropped).flatten() {
            read[j as usize] = true;
        }
        for i in (0..t.ssa.len()).rev() {
            if read[i] {
                let (args, n) = t.ssa[i].args();
                for &j in &args[..n] {
                    read[j as usize] = true;
                }
            }
        }
        self.u64(t.ssa.len() as u64);
        let mut forms = Vec::new();
        for (i, s) in t.ssa.iter().enumerate().filter(|(i, s)| read[*i] || dropped(s).is_some()) {
            let (kind, of) = match s.op {
                Op::Const(v) => (0, v.to_bits()),
                Op::Var(ink::graph::Var::Param(k)) => (1, ctx.params.get(k as usize).copied().unwrap_or(f64::NAN).to_bits()),
                Op::Var(v) => (2, v.axis().map_or(3, |a| a as u64)),
                Op::Un(o) => (3, o as u64),
                Op::Bin(o) => (4, o as u64),
                Op::Select => (5, 0),
                Op::Tag(id) => (6, id.into()),
                Op::Grid(g, m) => (7, u64::from(g) << 8 | u64::from(m)),
                Op::Read => (8, 0),
                Op::Lipschitz => (9, 0),
                Op::Frame => (10, 0),
                Op::Deriv(d) => (11, d.into()),
                Op::Real => (12, 0),
                Op::Within(id) => (13, id),
                Op::CornerReach(a, b) => (14, u64::from(a) << 32 | u64::from(b)),
            };
            for w in [i as u64, kind, of, s.a.into(), s.b.into(), s.c.into()] {
                self.u64(w);
            }
            match s.op {
                Op::Read if read[i] => forms.push(s.c),
                Op::CornerReach(a, b) if read[i] => forms.extend([a, b]),
                _ => {}
            }
        }
        // (A form a dropped operand reads is drawn by no lowered step: all of it. Any other form
        // promising is lowered where the tape reads it, dropping its promises as the tape does.)
        for (f, form) in t.forms.iter().enumerate() {
            let whole = forms.contains(&(f as u32));
            if whole || promising(form) {
                self.u64(f as u64);
                self.promised(form, ctx, whole);
            }
        }
    }

    pub fn grids(&mut self, g: &[Arc<ink::grid::GridData>]) -> &mut Keyed {
        self.u64(g.len() as u64);
        for g in g {
            let d = g.dims();
            self.f64s(&g.origin()).f64(g.h()).u64(d[0] as u64).u64(d[1] as u64).u64(d[2] as u64);
            self.u64(g.values().len() as u64);
            self.0.update(bytemuck::cast_slice::<f32, u8>(g.values()));
        }
        self
    }

    pub fn done(&mut self) -> Key {
        self.0.clone().finalize().into()
    }
}
