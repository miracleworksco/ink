//! The model as it was last opened, kept on disk: what the language and the bodies' bounds came to, by
//! the files it all came from. A model opened again with every one of them unchanged is this, at once, but where a load of it
//! may come to something else (`Opened::checking`); its fits and paint trees are in `cache`, by their keys.
//!
//! What it rests on is what a live reload watches: each file read, by its bytes and its real path, and
//! each looked for and absent; with what decides where imports are found (`imports_rest_on`), what the open was asked
//! (`Options`), and how it is written (`format`): there is no file to migrate.
//!
//! Each build of Ink keeps its own. Where this one has none yet, another's is shown (`Opened::older`): a picture for the
//! while, whose answers may be others than this build's. After an update the model itself can take a minute.
use super::cache::{self, BodyCache, Key, Keyed};
use super::*;
use crate::strands::Hanging;
use cache::codec::{OPEN, Reader};
use format::{Fits, Kept, Pack, Rests, deflated, inflated, pack, unpack};
use std::collections::HashMap;
use std::path::PathBuf;

mod format;

/// The models kept, and their bytes together: the oldest used goes first.
const MOST: usize = 64;
const BYTES: u64 = 512 << 20;

/// What else than its files an open of `path` with `o` rests on.
pub(super) fn place(path: &Path, o: &Options) -> Option<Key> {
    // (Every option by name: a new one is to be thought of here. Those let go say when and in what order a model
    // is fitted, which is all the same once it is.)
    let Options {
        grid,
        windows_per_s,
        most_windows,
        own,
        within,
        boxes,
        motion_seconds,
        seconds,
        fit,
        fit_grid,
        web_share,
        fit_mm,
        fit_seconds: _,
        stand_ins: _,
        over_whole: _,
        unwired: _,
        fit_in_background: _,
        save_fit_seconds: _,
        pieces,
        target,
        params,
        sweep,
        eye: _,
        strands: _,
    } = o;
    // (What a slider asks changes with every step of it: only a file as it is written is kept.)
    if !params.is_empty() || sweep.is_some() || !fit || *web_share || std::env::var_os("INK_NO_CACHE").is_some() {
        return None;
    }
    let real = path.canonicalize().ok()?;
    let mut h = Keyed::new("ink-open");
    h.bytes(&format::meaning()).bytes(path.as_os_str().as_encoded_bytes()).bytes(real.as_os_str().as_encoded_bytes());
    let rests = ink::lang::imports_rest_on(&real);
    h.u64(rests as u64).u64((rests >> 64) as u64);
    // (Where a relative path leads from here is asked of each file, with its real path: see `unchanged`.)
    if let Some(root) = import_root_of(&real) {
        h.bytes(root.as_os_str().as_encoded_bytes());
    }
    h.bytes(target.as_deref().unwrap_or_default().as_bytes()).u64(target.is_some() as u64);
    h.f64s(&[*grid, *windows_per_s, *within, *motion_seconds, *seconds, *fit_grid, fit_mm.unwrap_or(f64::NAN)]);
    h.u64(*most_windows as u64).u64(*own as u64).u64(*boxes as u64).u64(*pieces as u64);
    Some(h.done())
}

/// The file `build` keeps it in, one build's beside another's.
fn file_of(dir: &Path, k: &Key, build: u64) -> PathBuf {
    let hex: String = k.iter().map(|b| format!("{b:02x}")).collect();
    dir.join(format!("{hex}-{build:016x}.open"))
}

/// The newest file another build kept of it (not one it left empty, as below). This build tries one once: what the numbers in it stand for may be other
/// than here in ways `format::meaning` does not see, and a picture that brings Ink down is not to do so at every open.
fn another_builds(dir: &Path, k: &Key) -> Option<PathBuf> {
    let own = file_of(dir, k, cache::build());
    let of_it = own.file_name()?.to_str()?.split('-').next()?.to_string();
    let its = std::fs::read_dir(dir).ok()?.flatten().filter(|e| e.file_name().to_str().is_some_and(|n| n.ends_with(".open") && n.split('-').next() == Some(&of_it)));
    let kept = its.filter_map(|e| Some((e.metadata().ok().filter(|m| m.len() > 0)?.modified().ok()?, e.path())));
    let (_, newest) = kept.max()?;
    // (Nothing in it, until this build has the model.)
    std::fs::write(own, []).ok()?;
    Some(newest)
}

fn unchanged(rests: &Rests) -> bool {
    use rayon::prelude::*;
    rests.par_iter().all(|(p, was)| match was {
        Some((key, real)) => p.canonicalize().is_ok_and(|r| r == *real) && ink::lang::read_file(p).is_ok_and(|b| ink::lang::Doc::content_key(&b) == *key),
        None => std::fs::metadata(p).is_err(),
    })
}

/// A model kept, or found just as it was kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keeping {
    /// Kept now, or not worth keeping.
    New,
    /// What was kept of it already is what it came to again.
    Same,
}

/// `opened` kept for the next open of `path`, where nothing of it is still to be fitted. One with strands is kept by who
/// finds where they hang (`Unhung`).
pub(super) fn keep(path: &Path, o: &Options, cache: &BodyCache, opened: &Opened) -> Keeping {
    let whole = (opened.strands.is_none() && opened.guessed == 0).then(|| made(path, o, cache, opened)).flatten();
    whole.map_or(Keeping::New, |(dir, key, kept)| write(&dir, &key, &kept))
}

/// What is kept of `opened`, and where: none where something of it is still to be fitted, or it is not worth it.
fn made(path: &Path, o: &Options, cache: &BodyCache, opened: &Opened) -> Option<(PathBuf, Key, Kept)> {
    // (A guess proves nothing: the model behind it does.)
    let done = if opened.guessed > 0 { opened.fit.lacking.is_empty() } else { opened.fit.pending == 0 };
    let done = done && opened.fit.rough.is_empty() && opened.fit.unfit.is_empty();
    let dir = cache.kept_dir().filter(|_| opened.shapes.grids.is_empty())?;
    let settings = opened.settings?;
    let worth = cache.worth_keeping(settings, opened.load_s + opened.boxes_s);
    if !done {
        return None;
    }
    // A warm edit can take less than a restart. Refresh a model already kept by this
    // build, excluding the empty marker left by another_builds.
    if !worth && std::fs::metadata(file_of(&dir, &settings, cache::build())).ok()?.len() == 0 {
        return None;
    }
    // (Another state of the catalog, or another folder of it, may have come while it was opened.)
    let key = place(path, o).filter(|&key| settings == key)?;
    let mut rests: Rests = Vec::new();
    let mut seen = HashMap::new();
    for (p, k) in &opened.file_keys {
        match seen.insert(p, k) {
            None => {}
            Some(was) if was == k => continue,
            // Edited as it was read: it is of neither.
            Some(_) => return None,
        }
        let was = match k {
            Some(k) => Some((*k, p.canonicalize().ok()?)),
            None => None,
        };
        rests.push((p.clone(), was));
    }
    let d = &opened.dump;
    let digests = opened.gpu_cache.as_ref().map(|(_, digests)| digests);
    let fit = |i: usize| match (opened.fit_keys[i], opened.store(i)) {
        (Some(key), Some(s)) => {
            // (The cache has none of a fit another open kept first: it is what it always was.)
            let digest = digests.and_then(|d| d[i]).unwrap_or_else(|| s.geometry_key(0..s.cells.len()));
            Some(Some((key, digest, s.cells.len() as u32)))
        }
        (None, None) => Some(None),
        _ => None,
    };
    let fits = (0..d.bodies.len()).map(fit).collect::<Option<Fits>>()?;
    // Paint cut just for a preview has no key. Only keep the full model.
    if opened.shapes.parts.iter().zip(&opened.paint_keys).any(|(p, k)| p.paint.is_some() && k.is_none()) {
        return None;
    }
    let mut rest = Vec::new();
    pack(opened, &mut rest);
    let (lo, hi, cell, bodies, instances) = (d.lo, d.hi, d.cell, d.bodies.clone(), d.instances.clone());
    Some((dir, key, Kept { rests, lo, hi, cell, bodies, instances, fits, hangs: None, cut: opened.motion_cut, rest: deflated(&rest) }))
}

fn write(dir: &Path, key: &Key, kept: &Kept) -> Keeping {
    // One at a time, whoever is done first: a picture for the while is not put over what the model came to.
    static WRITING: Mutex<()> = Mutex::new(());
    let mut out = Vec::new();
    kept.put(&mut out);
    let _one = WRITING.lock();
    let file = file_of(dir, key, cache::build());
    let whole = |k: &Kept| !k.cut && k.hangs.as_ref().is_none_or(|h| h.found);
    if !whole(kept) {
        let was = std::fs::read(&file).ok();
        let was = was.as_ref().and_then(|raw| Kept::get(&mut Reader(OPEN.body(key, raw)?)));
        if was.is_some_and(|was| whole(&was) && unchanged(&was.rests)) {
            return Keeping::Same;
        }
    }
    if std::fs::read(&file).is_ok_and(|was| OPEN.body(key, &was).is_some_and(|was| *was == out)) {
        return Keeping::Same;
    }
    let whole = [&OPEN.magic[..], &OPEN.checksum(key, &out), &out].concat();
    // Written whole under a name of its own, then renamed in place.
    let tmp = file.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::create_dir_all(dir).is_ok() && std::fs::write(&tmp, &whole).and_then(|()| std::fs::rename(&tmp, &file)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    prune(dir);
    Keeping::New
}

/// Where a model's strands hang (`Opened::hung`), as its next open has them with nothing settled again.
#[derive(Clone, Debug, PartialEq)]
pub struct Hangs {
    pub hung: Vec<Hanging>,
    /// What of that is a guess, in words.
    pub said: Vec<String>,
    /// Whether every wire is laid, and was looked for all along the timeline; else this is a picture for the while.
    pub found: bool,
}

impl Opened {
    /// Its strands where these are, the rods of each where its instances are.
    fn hang(&mut self, hangs: Hangs) -> Option<()> {
        for i in hangs.hung.iter().flat_map(|h| h.first..h.first + crate::strands::PIECES) {
            let xf = self.dump.instances.get(i)?.xf;
            if let Some(m) = &mut self.motion {
                *m.base.get_mut(i)? = xf;
            }
        }
        self.hung = hangs.hung.clone().into();
        self.notes.extend(hangs.said.iter().cloned());
        self.hangs = Some(hangs);
        Some(())
    }
}

/// A model with strands, or a guess at one, whole but for where its wires are: kept once that is known, and before that
/// with where they are so far.
pub struct Unhung(PathBuf, Key, Kept);

impl Unhung {
    pub fn of(path: &Path, o: &Options, cache: &BodyCache, opened: &Opened) -> Option<Unhung> {
        (opened.strands.is_some() || opened.guessed > 0).then_some(())?;
        made(path, o, cache, opened).map(|(dir, key, kept)| Unhung(dir, key, kept))
    }

    /// `placed`: where each instance is, a strand's pieces along it.
    pub fn keep(&mut self, hangs: Hangs, placed: &[[f32; 12]]) {
        self.2.instances.iter_mut().zip(placed).for_each(|(i, &xf)| i.xf = xf);
        self.2.hangs = Some(hangs);
        write(&self.0, &self.1, &self.2);
    }
}

/// The oldest used dropped past `MOST` models or `BYTES`; those nothing reads any more go so.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut all: Vec<_> = entries.flatten().filter_map(|e| e.metadata().ok().map(|m| (m.modified().ok(), m.len(), e.path()))).collect();
    all.sort_by_key(|e| std::cmp::Reverse(e.0));
    let mut bytes = 0;
    for (i, (_, len, path)) in all.iter().enumerate() {
        bytes += len;
        if i > 0 && (i >= MOST || bytes > BYTES) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The model kept of `path`, if every file it came from is as it was and every body is still kept, packed for the GPU or as
/// its fit. A printer of 3.2 million boxes: its fits took 0.22 s of the 0.4 s this was, and are not read for a picture.
pub(super) fn open(path: &Path, o: &Options, cache: &BodyCache) -> Option<Opened> {
    let began = Instant::now();
    let key = place(path, o)?;
    let dir = cache.kept_dir()?;
    let own = file_of(&dir, &key, cache::build());
    let older = !own.exists();
    let file = if older { another_builds(&dir, &key)? } else { own };
    let raw = std::fs::read(&file).ok()?;
    let mut r = Reader(OPEN.body(&key, &raw)?);
    let Kept { rests, lo, hi, cell, bodies, instances, fits, hangs, cut, rest: chunks } = Kept::get(&mut r).filter(|_| r.0.is_empty())?;
    // (Their metadata before their bytes, as a load takes it.)
    let file_keys: Vec<_> = rests.iter().map(|(p, was)| (p.clone(), was.as_ref().map(|(k, _)| *k))).collect();
    let files = rests.iter().map(|(p, _)| (p.clone(), std::fs::metadata(p).ok())).collect();
    // A load of it would come to the same, but where its wires were still to settle, another build made it, or the server
    // of its catalog parts would be asked about them again.
    let lately = ink::lang::asks_again_of().is_none_or(|dir| rests.iter().flat_map(|(_, was)| was).all(|(_, real)| !real.starts_with(&dir)));
    let whole = !older && lately && !cut && hangs.as_ref().is_none_or(|h| h.found);
    let dump = Dump { lo, hi, cell, bodies, instances, ..Dump::default() };
    if fits.len() != dump.bodies.len() || dump.instances.iter().any(|i| i.body as usize >= dump.bodies.len()) {
        return None;
    }
    let fit_keys: Vec<Option<Key>> = fits.iter().map(|f| f.map(|(key, ..)| key)).collect();
    let dir = cache.fits_dir()?;
    // Side by side: whether it is as it was, its bodies' packed words, and the rest of it. Edited, the rest is let go of.
    let generation = std::sync::LazyLock::new(|| cache.begin_in(Layers::of(path)));
    let edited = AtomicBool::new(false);
    let (same, (ready, rest)) = rayon::join(
        || {
            let same = unchanged(&rests);
            edited.store(!same, Ordering::Relaxed);
            same
        },
        || {
            rayon::join(
                || Scene::ready(&dump, &dir, &fits, Anchor::Block(3), &edited),
                || {
                    let body = inflated(&chunks, &edited)?;
                    let mut r = Reader(&body);
                    let mut x = unpack(&mut r).filter(|_| r.0.is_empty())?;
                    // A shared paint must reopen as one tree, even with an empty in-memory cache.
                    if edited.load(Ordering::Relaxed) {
                        return None;
                    }
                    let paints = fit_pass::kept_all(&x.paint_keys, |key| cache.saved_paint(key, *generation));
                    for (part, key) in x.shapes.parts.iter_mut().zip(&x.paint_keys) {
                        if let Some(key) = key {
                            part.paint.as_mut()?.cells = paints[key].as_deref()?.clone();
                        }
                    }
                    Some(x)
                },
            )
        },
    );
    if !same {
        return None;
    }
    let mut opened = rest?;
    let placed = dump.instances.len();
    if [opened.looks.len(), opened.finishes.len(), opened.body_info.len()] != [dump.bodies.len(); 3] || [opened.labels.len(), opened.piece_of.len()] != [placed; 2] {
        return None;
    }
    opened.fitted = vec![None; fit_keys.len()];
    if ready.is_none() {
        // (Each key read once: a scene knows bodies that share a fit by its being one object.)
        let kept = fit_pass::kept_all(&fit_keys, |k| cache.fitted(k, *generation));
        opened.fitted = fit_keys.iter().map(|k| k.as_ref().map_or(Some(None), |k| kept[k].clone().map(Some))).collect::<Option<_>>()?;
        opened.gpu_cache = cache.gpu_cache(&opened.fitted, &fit_keys);
    }
    opened.fit.cache.reused = fit_keys.iter().flatten().count();
    (opened.dump, opened.fit_keys, opened.ready) = (dump, fit_keys, ready);
    (opened.files, opened.file_keys, opened.older, opened.checking) = (files, file_keys, older, !whole);
    if let Some(hangs) = hangs {
        opened.hang(hangs)?;
    }
    opened.load_s = began.elapsed().as_secs_f64();
    if let Ok(f) = std::fs::File::options().append(true).open(&file) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
    Some(opened)
}

/// What `cache` keeps of this build's, as another whose std had another text left it.
#[cfg(test)]
pub(crate) fn as_another_build_left_it(cache: &BodyCache) {
    let (dir, ours) = (cache.kept_dir().unwrap(), format!("-{:016x}.open", cache::build()));
    for path in std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()) {
        let Some(name) = path.file_name().unwrap().to_str().unwrap().strip_suffix(&ours) else { continue };
        let key: Key = std::array::from_fn(|i| u8::from_str_radix(&name[2 * i..2 * i + 2], 16).unwrap());
        let raw = std::fs::read(&path).unwrap();
        let mut kept = Kept::get(&mut Reader(OPEN.body(&key, &raw).unwrap())).unwrap();
        let mut opened = unpack(&mut Reader(&inflated(&kept.rest, &AtomicBool::new(false)).unwrap())).unwrap();
        opened.sources ^= 1;
        let (mut rest, mut out) = (Vec::new(), Vec::new());
        pack(&opened, &mut rest);
        kept.rest = deflated(&rest);
        kept.put(&mut out);
        std::fs::write(file_of(&dir, &key, !cache::build()), [&OPEN.magic[..], &OPEN.checksum(&key, &out), &out].concat()).unwrap();
        std::fs::remove_file(path).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A design folder of its own: `main.ink`, and what it imports.
    fn design(name: &str) -> (PathBuf, PathBuf, BodyCache) {
        let dir = std::env::temp_dir().join(format!("ink-kept-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        let write = |f: &str, text: &str| std::fs::write(dir.join(f), text).unwrap();
        write(
            "lib/peg.ink",
            "(import \"std\")\n(def look (read-json \"look.json\"))\n(body peg (shape (cylinder-z (get look \"r\") 9)) (attr color (select x (vec 0.8 0.1 0.1) (vec 0.1 0.1 0.8))) (attr material \"abs\") (attr grain \"brushed\") (frame top (at (move 0 0 4.5))))\n",
        );
        write("lib/look.json", "{\"r\": 2.5}");
        // A part that turns, one whose shape reads t (marched from its formula), a bought one, and a belt on its wheels.
        write(
            "main.ink",
            "(import \"std\")\n(t-span 0s 1s)\n(import \"lib/peg.ink\" as p)\n(body swells (shape (sphere (+ 3 (* 1.0 (sin (* 3rad/s t)))))) (attr color (vec 0.2 0.6 0.3)))\n\
             (def s (* 6 (/ t 1s)))\n(fn wheel (n) (subtract (extrude-z (gt-pulley-teeth-2d n 2 0) -3.5 3.5) (cylinder-z 2.5 10)))\n\
             (body p24 (shape (wheel 24)))\n(body p60 (shape (wheel 60)))\n(body drum (shape (subtract (cylinder-z 8 7) (cylinder-z 2.5 10))))\n\
             (assembly root (instance still p.peg) (instance turns p.peg (at (move 12 0 0)) (turn z (* 90deg/s t))) (instance swells swells (at (move 0 14 0)))\n\
             (instance a p24 (at) (turn z (* (/ 180 pi) (/ s (sync-pitch-r 2 24))))) (instance b p60 (at (move 47 0 0))) (instance i drum (at (move 17 12.472988 0)))\n\
             (drive belt (timing-belt gt2-2mm 6) (pulley a 24) (pulley b 60) (idler i 8) (teeth 92) (advance s)))\n",
        );
        let cache = BodyCache::with_disk(dir.join("cache").join("fit-v2"));
        (dir.join("main.ink"), dir, cache)
    }

    fn options() -> Options {
        Options { grid: 60.0, fit_grid: 60.0, fit_seconds: 0.0, pieces: true, ..Options::default() }
    }

    fn opened(path: &Path, cache: &BodyCache) -> Opened {
        open_cached(path, &options(), Some(cache)).unwrap()
    }

    /// Everything of a scene that is drawn, to the bit.
    fn drawn(x: Opened) -> impl PartialEq + std::fmt::Debug {
        let words = (x.labels.clone(), x.body_info.clone(), x.windowed.clone(), x.what.clone(), x.notes.clone());
        let (s, t, m) = x.scene().unwrap();
        let bits = |v: &[f32]| v.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        let moving = s
            .moving
            .as_ref()
            .map(|m| m.parts.iter().map(|p| (p.name.clone(), p.formula.code.clone(), p.own.iter().map(|o| o.code.clone()).collect::<Vec<_>>())).collect::<Vec<_>>());
        let table = m.map(|m| (m.times, m.base, m.group_xf.to_vec(), m.trains));
        (words, (s.tree, s.meta, bits(&s.surf), s.xf, s.inst_body, s.boxes), (t.irec, t.looks, t.roots, t.clear_instances), moving, table)
    }

    #[test]
    fn a_model_opened_again_is_drawn_as_it_was_left() {
        let (path, dir, cache) = design("again");
        let first = opened(&path, &cache);
        assert_eq!((first.kept, first.checking), (Keeping::New, false));
        assert!(first.motion.as_ref().is_some_and(|m| !m.trains.trains.is_empty()) && !first.shapes.parts.is_empty());
        // Another process: nothing in memory.
        let next = BodyCache::with_disk(dir.join("cache").join("fit-v2"));
        let kept = open_kept(&path, &options(), &next).expect("nothing changed");
        assert!(!kept.checking && kept.sources == first.sources && kept.keys == first.keys && kept.file_keys.len() > 3);
        assert_eq!(drawn(kept), drawn(first));
        // The load behind it finds it the same, and is itself never the picture kept.
        let again = opened(&path, &next);
        assert_eq!((again.kept, again.checking), (Keeping::Same, false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_slow_preview_keeps_the_model_once_complete() {
        let (path, dir, mut cache) = design("slow-preview");
        let preview = open_unless(&path, &options(), Some(&cache), FitNow::For(0.0), None).unwrap();
        assert!(preview.fit.pending > 0);
        assert!(!cache.kept_dir().unwrap().exists());
        cache.worth = f64::INFINITY;
        let done = opened(&path, &cache);
        let next = BodyCache::with_disk(dir.join("cache/fit-v2"));
        let kept = open_kept(&path, &options(), &next).expect("the complete model at the next start");
        assert_eq!(drawn(kept), drawn(done));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_fast_edit_refreshes_a_model_that_was_worth_keeping() {
        let (path, dir, mut cache) = design("fast-edit");
        // Force the two sides of the threshold regardless of machine speed.
        cache.worth = f64::INFINITY;
        let first = opened(&path, &cache);
        let saved = cache.kept_dir().unwrap();
        assert!(!saved.exists());
        std::fs::create_dir_all(&saved).unwrap();
        std::fs::write(file_of(&saved, &first.settings.unwrap(), cache::build()), []).unwrap();
        assert!(made(&path, &options(), &cache, &first).is_none());
        cache.worth = 0.0;
        keep(&path, &options(), &cache, &first);
        let fresh = || BodyCache::with_disk(dir.join("cache/fit-v2"));
        let mut cache = fresh();
        assert!(open_kept(&path, &options(), &cache).is_some());
        cache.worth = f64::INFINITY;
        std::fs::write(dir.join("lib/look.json"), r#"{"r":3.5}"#).unwrap();
        let edited = opened(&path, &cache);
        let kept = open_kept(&path, &options(), &fresh()).expect("the edited model at the next start");
        assert_eq!(drawn(kept), drawn(edited));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_another_build_kept_is_shown_and_said_to_be_its() {
        let (path, dir, cache) = design("update");
        let first = opened(&path, &cache);
        as_another_build_left_it(&cache);
        // (And one that never had the model, since.)
        let its = std::fs::read_dir(cache.kept_dir().unwrap()).unwrap().next().unwrap().unwrap().path();
        let unfinished = its.with_file_name(its.file_name().unwrap().to_str().unwrap().replace(&format!("{:016x}", !cache::build()), "0000000000000002"));
        std::fs::write(&unfinished, []).unwrap();
        let kept = open_kept(&path, &options(), &cache).expect("the files are as they were");
        assert!(kept.older && kept.checking);
        assert_eq!(drawn(kept), drawn(first));
        // Shown once: had it brought this build down, it would again.
        assert!(open_kept(&path, &options(), &cache).is_none());
        // Then this build's own is, whatever another keeps after it.
        let again = opened(&path, &cache);
        assert_eq!((again.kept, again.older), (Keeping::New, false));
        assert!(open_kept(&path, &options(), &cache).is_some_and(|x| !x.checking && !x.older));
        assert!(its != unfinished && std::fs::read_dir(cache.kept_dir().unwrap()).unwrap().count() == 3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shared_paint_is_still_one_tree_when_reopened() {
        let (path, dir, cache) = design("paint");
        let field: String = (1..30).map(|i| format!(" (sin (* x 0.{i:02}))")).collect();
        let block = format!("(shape (box 10 10 10)) (attr color (vec (clamp (+{field}) 0 1) 0 1))");
        std::fs::write(&path, format!("(import \"std\") (body a {block}) (body b {block}) (assembly root (instance a a) (instance b b (at (move 12 0 0))))")).unwrap();
        let first = opened(&path, &cache);
        let fresh = || BodyCache::with_disk(dir.join("cache").join("fit-v2"));
        let next = fresh();
        let kept = open_kept(&path, &options(), &next).unwrap();
        for x in [&first, &kept] {
            let cells: Vec<_> = x.shapes.parts.iter().filter_map(|p| p.paint.as_ref()?.cells.as_ref()).collect();
            assert_eq!(cells.len(), 2);
            assert!(Arc::ptr_eq(cells[0], cells[1]));
        }
        let expected = drawn(first);
        assert_eq!(drawn(kept), expected);
        // Losing the tree means loading from source, never drawing the part without it.
        let root = cache.fits_dir().unwrap();
        let paint = std::fs::read_dir(root)
            .unwrap()
            .flatten()
            .flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten())
            .find(|p| p.path().extension().is_some_and(|e| e == "paint"))
            .unwrap();
        std::fs::remove_file(paint.path()).unwrap();
        assert!(open_kept(&path, &options(), &next).is_none());
        assert_eq!(drawn(open_kept(&path, &options(), &cache).unwrap()), expected);
        assert!(paint.path().exists(), "a warm tree must repair its missing file");
        assert_eq!(drawn(open_kept(&path, &options(), &fresh()).unwrap()), expected);
        std::fs::remove_file(paint.path()).unwrap();
        assert_eq!(drawn(opened(&path, &fresh())), expected);
        assert_eq!(drawn(open_kept(&path, &options(), &fresh()).unwrap()), expected);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bodies_of_one_shape_share_its_one_fit() {
        // A scene draws a fit once by which object it is, and has the formula of its refused boxes from the first body.
        let (path, dir, cache) = design("shared");
        let copies: String =
            (0..24).map(|i| format!("(body b{i} (shape (sphere 3)) (attr color (vec 0.{i:02} 0.5 0.5)))\n(instance i{i} b{i} (at (move {} 0 0)))\n", 9 * i)).collect();
        let (bodies, placed): (Vec<_>, Vec<_>) = copies.lines().partition(|l| l.starts_with("(body"));
        std::fs::write(&path, format!("(import \"std\")\n{}\n(assembly root {})\n", bodies.join("\n"), placed.join(" "))).unwrap();
        opened(&path, &cache);
        let fits = |x: &Opened| x.fitted.iter().flatten().map(|f| Arc::as_ptr(f) as usize).collect::<std::collections::HashSet<_>>().len();
        let again = || open_kept(&path, &options(), &BodyCache::with_disk(dir.join("cache").join("fit-v2"))).unwrap();
        for _ in 0..8 {
            // (Its scene never built, its bodies were never packed.)
            let kept = again();
            assert_eq!((kept.fitted.len(), fits(&kept), kept.ready.is_none()), (24, 1, true));
        }
        // Packed by a scene, they are drawn the same with no fit read.
        let from_fits = drawn(again());
        let packed = again();
        assert_eq!((fits(&packed), packed.ready.is_some(), packed.fit.cache.reused), (0, true, 24));
        assert_eq!(drawn(packed), from_fits);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_fit_another_open_kept_first_is_drawn_again_all_the_same() {
        // Two opens at once fit the same body: the cache keeps the first one's, and knows no digest of the other's.
        let (path, dir, cache) = design("twice");
        let mut other = opened(&path, &cache);
        let boxes = |x: &Opened| x.fitted.iter().flatten().map(|f| f.boxes).sum::<usize>();
        assert!(boxes(&other) > 0);
        let whole = drawn(opened(&path, &cache));
        for f in other.fitted.iter_mut().flatten() {
            let s = &f.store;
            let store = Dump {
                lo: s.lo,
                hi: s.hi,
                cell: s.cell,
                compiled: s.compiled.clone(),
                bodies: s.bodies.clone(),
                instances: s.instances.clone(),
                cells: s.cells.clone(),
                programs: s.programs.clone(),
                quads: s.quads.clone(),
                atoms: s.atoms.clone(),
                atom_idx: s.atom_idx.clone(),
                ops: s.ops.clone(),
            };
            *f = Arc::new(Fitted { store: Box::new(store), boxes: f.boxes, refused: f.refused, formulas: None });
        }
        other.gpu_cache = cache.gpu_cache(&other.fitted, &other.fit_keys);
        assert!(other.gpu_cache.as_ref().unwrap().1.iter().all(Option::is_none), "none of them is the cache's own");
        std::fs::remove_dir_all(dir.join("cache").join("open")).unwrap();
        assert_eq!(keep(&path, &options(), &cache, &other), Keeping::New);
        let kept = open_kept(&path, &options(), &BodyCache::with_disk(dir.join("cache").join("fit-v2"))).unwrap();
        assert!(kept.ready.is_some(), "drawn with no fit read");
        assert_eq!(drawn(kept), whole);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_kept_is_shown_of_a_model_that_would_open_otherwise() {
        let (path, dir, cache) = design("traps");
        opened(&path, &cache);
        let kept = |o: &Options| open_kept(&path, o, &cache).is_some();
        assert!(kept(&options()));
        let file = |f: &str| dir.join(f);
        let of = std::fs::read_dir(file("cache/open")).unwrap().next().unwrap().unwrap().path();
        // A file it read, however deep, by its bytes and not its time.
        for f in ["main.ink", "lib/peg.ink", "lib/look.json"] {
            let was = std::fs::read(file(f)).unwrap();
            std::fs::write(file(f), [&was[..], b" "].concat()).unwrap();
            assert!(!kept(&options()), "{f} edited");
            std::fs::write(file(f), &was).unwrap();
            assert!(kept(&options()), "{f} written as it was");
            std::fs::rename(file(f), file("away")).unwrap();
            assert!(!kept(&options()), "{f} gone");
            std::fs::rename(file("away"), file(f)).unwrap();
        }
        // One it looked for, and did not find: a family's table beside its import would name parts there.
        std::fs::write(file("lib/families.json"), "{}").unwrap();
        assert!(!kept(&options()), "a table where there was none");
        std::fs::remove_file(file("lib/families.json")).unwrap();
        // The same bytes by another road: what they name beside them is read elsewhere.
        #[cfg(unix)]
        {
            std::fs::create_dir(file("other")).unwrap();
            std::fs::rename(file("lib/peg.ink"), file("other/peg.ink")).unwrap();
            std::os::unix::fs::symlink(file("other/peg.ink"), file("lib/peg.ink")).unwrap();
            assert!(!kept(&options()), "a link where there was a file");
            std::fs::remove_file(file("lib/peg.ink")).unwrap();
            std::fs::rename(file("other/peg.ink"), file("lib/peg.ink")).unwrap();
        }
        // Another question of the same files.
        assert!(!kept(&Options { target: Some("root/still".into()), ..options() }));
        assert!(!kept(&Options { params: vec![("d".into(), Given::from(1.0))], ..options() }));
        assert!(!kept(&Options { fit_grid: 70.0, ..options() }));
        assert!(!kept(&Options { pieces: false, ..options() }));
        // Its motion cut short is a picture for the while: a load with time has more of it.
        let hurried = Options { motion_seconds: 1e-9, ..options() };
        assert!(open_cached(&path, &hurried, Some(&cache)).unwrap().motion_cut);
        assert!(open_kept(&path, &hurried, &cache).is_some_and(|x| x.checking));
        // Its files, or what else it was opened by, another as it was opened.
        let mut x = opened(&path, &cache);
        assert!(made(&path, &options(), &cache, &x).is_some());
        x.file_keys.push((x.file_keys[0].0.clone(), Some(1)));
        assert!(made(&path, &options(), &cache, &x).is_none());
        x.file_keys.pop();
        x.settings = Some([0; 32]);
        assert!(made(&path, &options(), &cache, &x).is_none());
        assert!(kept(&options()));
        // Its fits gone, or half a file of it.
        let fits = dir.join("cache").join("fit-v2");
        std::fs::rename(&fits, file("fits")).unwrap();
        assert!(open_kept(&path, &options(), &BodyCache::with_disk(fits.clone())).is_none());
        std::fs::rename(file("fits"), &fits).unwrap();
        let whole = std::fs::read(&of).unwrap();
        for n in [0, 9, whole.len() / 2, whole.len() - 1] {
            std::fs::write(&of, &whole[..n]).unwrap();
            assert!(!kept(&options()), "{n} bytes of {}", whole.len());
        }
        for at in [9, whole.len() / 3, whole.len() - 1] {
            let mut worn = whole.clone();
            worn[at] ^= 4;
            std::fs::write(&of, worn).unwrap();
            assert!(!kept(&options()), "a bit of byte {at} turned");
        }
        std::fs::write(&of, &whole).unwrap();
        assert!(kept(&options()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A mass is published for a size this model is not: the file is loaded at that size too, and reads there what it does not
    /// here. Whether it loads there or not, and whoever weighs it, what it read is behind the picture.
    #[test]
    fn what_another_size_of_the_file_read_is_behind_the_picture() {
        let (path, dir, cache) = design("other-size");
        let four = dir.join("four.json");
        let part = "(import \"std\")\n(param n 2)\n(def long (len (range n)))\n(def r (if (> long 3) (get (read-json \"four.json\") \"r\") 1))\n\
             (body rail (shape (box (* 10 long) 10 (* 10 r))) (attr mass 8g) (attr mass-params (data n 4)))\n";
        let drawn = "(body gauge (shape (box 5 5 (+ 5 (* 10000 (/ (attr-of rail density) 1g/mm3))))))\n\
             (assembly root (instance a rail) (instance b gauge (at (move 0 20 0))))\n";
        // Only the load that simulates it asks what it weighs.
        let simulated = "(gravity 0 0 0)\n(t-span 0 1s)\n(def q (simulate 0))\n(assembly (axis (s 0)) (instance c rail (at) (slide x s)))\n\
             (assembly root (instance a (axis q)))\n(load push root/a/c (force 0.002N 0 0))\n";
        // Not there, nothing in it that is asked for, and as it should be.
        for (rest, was) in [(drawn, None), (drawn, Some("{}")), (drawn, Some("{\"r\": 1}")), (simulated, Some("{\"r\": 1}"))] {
            std::fs::write(&path, format!("{part}{rest}")).unwrap();
            _ = std::fs::remove_file(&four);
            was.into_iter().for_each(|text| std::fs::write(&four, text).unwrap());
            let first = open_cached(&path, &options(), Some(&cache)).unwrap();
            let read = |x: &Opened| x.file_keys.iter().find(|f| f.0.ends_with("four.json")).map(|f| f.1.is_some());
            assert_eq!(read(&first), Some(was.is_some()), "{was:?} {rest}");
            assert!(first.files.len() == first.file_keys.len() && first.files.iter().any(|f| f.0.ends_with("four.json") && f.1.is_some() == was.is_some()));
            assert!(first.file_keys.iter().all(ink::lang::is_as_read), "loaded stale data for {was:?} {rest}");
            // Nothing has changed: it is the model at once, with none loaded behind it.
            let kept = open_kept(&path, &options(), &cache).expect("the files are as they were");
            assert!(!kept.checking && read(&kept) == read(&first), "{was:?} {rest}");
            std::fs::write(&four, "{\"r\": 2}").unwrap();
            assert!(open_kept(&path, &options(), &cache).is_none(), "{was:?} {rest}");
            let now = open_cached(&path, &options(), Some(&cache)).unwrap();
            assert!(now.dump.hi != first.dump.hi, "{was:?} {rest}: {:?}", now.dump.hi);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_oldest_kept_go_first() {
        let dir = std::env::temp_dir().join(format!("ink-kept-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = |i: u64| std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + i);
        for i in 0..MOST as u64 + 5 {
            let f = std::fs::File::create(dir.join(format!("{i}.open"))).unwrap();
            f.set_modified(at(i)).unwrap();
        }
        prune(&dir);
        assert!(!dir.join("4.open").exists() && dir.join("5.open").exists() && std::fs::read_dir(&dir).unwrap().count() == MOST);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
