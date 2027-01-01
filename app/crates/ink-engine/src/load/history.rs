//! The desktop updater replaces its parts directory. Remember just the installed files a drawing
//! used, shared across projects, outside their folders. Only a failed open of that same drawing
//! can consult them. They are never on the search path for a new design, check, order or export.
use super::*;
use ink_open::ink::{self, lang::Doc};
use std::fs;
use std::io::{self, Write};

pub(crate) struct Library {
    catalog: PathBuf,
    store: PathBuf,
}

fn version(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Library {
    pub(crate) fn installed() -> Option<Self> {
        if std::env::var_os("INK_NO_CACHE").is_some() {
            return None;
        }
        let store = PathBuf::from(std::env::var_os("INK_BUILD_PART_HISTORY")?);
        let catalog = ink::lang::installed_import_dirs().into_iter().next()?;
        let library = Self { catalog, store };
        (library.store.is_absolute() && library.release().is_some()).then_some(library)
    }

    fn release(&self) -> Option<String> {
        let release: serde_json::Value = serde_json::from_slice(&fs::read(self.catalog.parent()?.join("release.json")).ok()?).ok()?;
        let id = release["catalog"]["sha256"].as_str()?;
        version(id).then(|| id.to_owned())
    }

    // A parse error can stop before any imports. Keep watching the drawing's dependencies
    // without replacing this attempt's reads or retrying forever on a changed file.
    pub(crate) fn failed_open(&self, shown: &[watch::Entry], previous: &[watch::Entry], files: &mut Vec<watch::Entry>) -> (bool, bool) {
        let parts = self.catalog.join("parts");
        let mut new_paths: HashSet<_> = files.iter().map(|e| e.0.clone()).collect();
        if !files.is_empty() {
            for (path, ..) in shown {
                if !new_paths.remove(path) && !path.starts_with(&self.store) {
                    files.push((path.clone(), watch::Loaded::Verified(watch::stamp(path)), watch::Content::Any));
                }
            }
        }
        // A different branch can require a part that's gone while every part on screen is intact.
        let parts_changed =
            new_paths.iter().any(|p| p.starts_with(&parts)) || shown.iter().any(|(p, stamp, content)| p.starts_with(&parts) && !watch::is_unchanged(p, *stamp, content));
        // When only parts changed, an unfinished edit can keep its last good picture.
        let edited = previous.iter().any(|(p, stamp, content)| !p.starts_with(&parts) && !watch::is_unchanged(p, *stamp, content));
        (parts_changed, edited)
    }

    fn index(&self, path: &Path) -> Option<PathBuf> {
        let real = path.canonicalize().ok()?;
        if real.starts_with(self.catalog.join("parts")) || real.starts_with(&self.store) {
            return None;
        }
        let model = Doc::content_key(real.as_os_str().as_encoded_bytes());
        Some(self.store.join(format!("{model:032x}")))
    }

    pub(crate) fn remember(&self, path: &Path, sources: u128, files: &[(PathBuf, Option<u128>)], reopening: bool, cancel: &AtomicBool) -> io::Result<()> {
        let Some(index) = self.index(path) else { return Ok(()) };
        let parts = self.catalog.join("parts");
        let mut reached = BTreeMap::new();
        let mut model = None;
        for (file, key) in files {
            let Some(key) = *key else { continue };
            if file == path {
                model = Some(key);
            }
            if let Ok(name) = file.strip_prefix(&parts) {
                reached.insert(name, key);
            }
        }
        let Some(model) = model.filter(|_| !reached.is_empty()) else { return Ok(()) };
        // Two windows can finish different opens of this file at once. The lock must
        // outlive the atomic replacement of the index.
        let locks = self.store.join(".locks");
        fs::create_dir_all(&locks)?;
        let lock = fs::File::options().create(true).truncate(false).write(true).open(locks.join(index.file_name().unwrap()))?;
        lock.lock()?;
        let mut versions = revisions(&index)?;
        let inputs = Doc::content_key(&serde_json::to_vec(&reached)?);
        let same = versions.iter().rev().find(|v| v.inputs == inputs);
        // The installer can replace the files and release marker in either order while Ink runs.
        // Reuse unchanged inputs. If a name is taken by different bytes, isolate this copy.
        let separate = || format!("{inputs:032x}{}", uuid::Uuid::new_v4().simple());
        let mut id = same.map(|v| v.catalog.clone()).or_else(|| self.release()).unwrap_or_else(separate);
        if reopening || same.is_none() {
            // A changed notice can rule out the old copy even when all parts match.
            // Try the new release's shared folder before making a separate one.
            let current = same.and_then(|_| self.release()).filter(|release| *release != id);
            let mut alternatives = current.into_iter().chain(std::iter::once_with(separate));
            while let Err(error) = copy_parts(&parts, &self.store.join(&id).join("parts"), &reached) {
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error);
                }
                id = alternatives.next().ok_or(error)?;
            }
        }
        let entry = Revision { catalog: id, model, inputs, sources };
        // A switch can cancel this loader once the drawing is up. A return via Recent
        // won't load it again, so finish saving unless the model itself changed.
        if versions.last() != Some(&entry) && (!cancel.load(Ordering::Relaxed) || matches_file(path, model)) {
            // One record per library used by this project, never one per edit.
            versions.retain(|v| v.catalog != entry.catalog);
            versions.push(entry);
            temporary(&index, &serde_json::to_vec(&versions)?)?.persist(&index)?;
        }
        Ok(())
    }

    pub(crate) fn picture(&self, path: &Path, cache: &BodyCache, cancel: &Arc<AtomicBool>, watched: &mut Arc<Vec<watch::Entry>>) -> Option<LoadedGeometry> {
        let started = SystemTime::now();
        let versions = revisions(&self.index(path)?).ok()?;
        if versions.is_empty() || cancel.load(Ordering::Relaxed) {
            return None;
        }
        let model = Doc::content_key(&fs::read(path).ok()?);
        let other = ink::lang::installed_import_dirs().into_iter().filter(|dir| dir != &self.catalog);
        let mut seen: HashSet<_> = watched.iter().map(|e| e.0.clone()).collect();
        let doc = versions.iter().rev().filter(|v| v.model == model).find_map(|saved| {
            let dirs: Vec<_> = ink_open::import_root(path).into_iter().chain([self.store.join(&saved.catalog)]).chain(other.clone()).collect();
            let doc = Doc::load_saved_drawing(ink::registry(), path, &dirs, cancel).ok()?;
            // The live load can stop at the missing part before reaching a project import.
            // Watch it even on a mismatch so undoing an edit can restore this drawing.
            for read in doc.files_read() {
                if !read.0.starts_with(&self.store) && seen.insert(read.0.clone()) {
                    Arc::make_mut(watched).push(watch::as_read(read.clone(), false));
                }
            }
            (doc.sources() == saved.sources).then_some(doc)
        })?;
        let opts = OpenInputs::default().options(None).ok()?;
        let mut opened = ink_open::open_doc_until(doc, path, &opts, Some(cache), Some(cancel)).ok()?;
        // A saved picture has no later loading pass to finish its moving wires.
        let notes = opened.hang_strands(false, &|| cancel.load(Ordering::Relaxed));
        opened.notes.extend(notes);
        opened.older = true;
        finish_opened(path, opened, path.canonicalize().ok().as_deref(), started, None, None, Some(cancel)).ok()
    }
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
struct Revision {
    catalog: String,
    model: u128,
    inputs: u128,
    sources: u128,
}

fn revisions(index: &Path) -> io::Result<Vec<Revision>> {
    let mut records: Vec<Revision> = match fs::read(index) {
        // A damaged index cannot be used. Let the next successful open rebuild it.
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    records.retain(|r| version(&r.catalog));
    Ok(records)
}

fn copy_parts(parts: &Path, dest: &Path, reached: &BTreeMap<&Path, u128>) -> io::Result<()> {
    let mut folders = HashSet::new();
    for (&name, &key) in reached {
        let src = parts.join(name).canonicalize()?;
        let name = src.strip_prefix(parts).map_err(io::Error::other)?;
        // The notice also identifies the catalog for old part names. Repair missing notices
        // even when every part is intact.
        for dir in name.ancestors().skip(1).take_while(|d| folders.insert(d.to_path_buf())) {
            notices(&parts.join(dir), &dest.join(dir))?;
        }
        let file = dest.join(name);
        if !matches_file(&file, key) {
            let bytes = fs::read(&src)?;
            if Doc::content_key(&bytes) != key {
                return Err(io::Error::other("installed part changed during copy"));
            }
            retain(&file, &bytes)?;
        }
    }
    Ok(())
}

fn matches_file(file: &Path, key: u128) -> bool {
    fs::read(file).is_ok_and(|b| Doc::content_key(&b) == key)
}

fn notices(from: &Path, to: &Path) -> io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().contains("LICENSE") && entry.file_type()?.is_file() {
            let file = to.join(entry.file_name());
            let bytes = fs::read(entry.path())?;
            retain(&file, &bytes)?;
        }
    }
    Ok(())
}

// The parts and notices are shared across projects. Another writer may win even after
// a successful existence check. Only the index may replace an existing file.
fn retain(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let same = || fs::read(file).is_ok_and(|old| old == bytes);
    if !same()
        && let Err(e) = temporary(file, bytes)?.persist_noclobber(file)
        && !same()
    {
        return Err(e.error);
    }
    Ok(())
}

fn temporary(file: &Path, bytes: &[u8]) -> io::Result<tempfile::NamedTempFile> {
    let dir = file.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    Ok(temp)
}

#[test]
fn a_removed_part_can_restore_its_drawing_but_never_an_approval() {
    use crate::{engine::Engine, viewer_mcp::BuildStatus};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let catalog = root.join("installed");
    let project = catalog.join("project");
    let parts = catalog.join("parts");
    let file = project.join("assembly.ink");
    let part = parts.join("pins.ink");
    fs::create_dir_all(&parts).unwrap();
    fs::create_dir_all(&project).unwrap();
    fs::write(parts.join("LICENSE.txt"), "notice").unwrap();
    fs::write(parts.join("families.json"), r#"{"pins":{"members":{"pin":{"r":3}}}}"#).unwrap();
    fs::write(&part, r#"(members info) (def radius (get info "r"))"#).unwrap();
    let drawing = r#"(import "std") (import "parts/pin.ink") (body root (shape (sphere radius)))"#;
    fs::write(&file, drawing).unwrap();
    let start = |version: &str| {
        let mut engine = Engine::with_cache(project.clone(), None, Arc::new(BodyCache::new()));
        fs::write(root.join("release.json"), serde_json::json!({"catalog": {"sha256": version.repeat(64)}}).to_string()).unwrap();
        engine.library = Some(Arc::new(Library { catalog: catalog.clone(), store: root.join("history") }));
        engine.open_sync(file.clone(), None);
        engine
    };
    let live = start("a");
    let original = live.inner.lock().unwrap().snapshot_dto();
    assert!(matches!(original.build, BuildStatus::Ok { .. }));

    // An incomplete edit does not reach the part. If the part changes first, keep the
    // last good picture, but no live dimensions, even without a saved copy of this edit.
    let reload = || {
        live.open_sync(file.clone(), None);
        live.inner.lock().unwrap().snapshot_dto()
    };
    fs::write(&file, format!("{drawing} (")).unwrap();
    let typo = reload();
    assert!(typo.scene_for_file && !typo.older);
    fs::write(parts.join("families.json"), r#"{"pins":{"members":{"pin":{"r":4}}}}"#).unwrap();
    let changed = reload();
    assert!(changed.scene_for_file && changed.older && changed.parts[0].size_mm.is_none());

    // The new part lands before the release marker. Neither drawing may overwrite the other.
    let revised = drawing.replace("sphere radius", "sphere (* 2 radius)");
    fs::write(&file, &revised).unwrap();
    let updated = reload();
    assert!(matches!(updated.build, BuildStatus::Ok { .. }));
    fs::remove_file(parts.join("families.json")).unwrap();
    let withdrawn = reload();
    assert!(withdrawn.older && withdrawn.scene_for_file && withdrawn.parts[0].size_mm.is_none());
    assert_eq!(start("b").inner.lock().unwrap().snapshot_dto().parts[0].hi, updated.parts[0].hi);
    fs::write(&file, drawing).unwrap();
    let switched = reload();
    assert!(switched.older && switched.scene_for_file && switched.bundle_revision > withdrawn.bundle_revision);
    assert_eq!(switched.parts[0].hi, original.parts[0].hi);
    assert_ne!(switched.parts[0].hi, updated.parts[0].hi);
    fs::write(&file, drawing.replace("sphere radius", "sphere 5")).unwrap();
    assert!(!reload().scene_for_file);
    fs::write(&file, drawing).unwrap();
    assert_eq!(reload().parts[0].hi, original.parts[0].hi);

    // The branch on screen still builds. Only the branch we switch to lost its part.
    fs::write(parts.join("nut.ink"), "(def radius 6)").unwrap();
    fs::write(&file, drawing.replace("pin.ink", "nut.ink")).unwrap();
    assert!(matches!(reload().build, BuildStatus::Ok { .. }));
    fs::write(&file, drawing).unwrap();
    let restored = reload();
    assert!(restored.older && restored.parts[0].size_mm.is_none());
    assert_eq!(restored.parts[0].hi, original.parts[0].hi);

    let recovered = start("b");
    let saved = recovered.inner.lock().unwrap().snapshot_dto();
    assert!(saved.older && saved.scene_for_file && saved.bundle_revision > 0);
    assert!(matches!(saved.build, BuildStatus::Failed { .. }) && saved.source_fingerprint.is_none());
    assert!(saved.checks.is_empty() && saved.mass.is_none());
    recovered.open_sync(file.clone(), Some("missing".into()));
    assert!(!recovered.inner.lock().unwrap().snapshot_dto().scene_for_file);
    let other = project.join("another.ink");
    fs::copy(&file, &other).unwrap();
    recovered.open_sync(other, None);
    assert!(!recovered.inner.lock().unwrap().snapshot_dto().scene_for_file);
    fs::write(&file, drawing.replace("sphere radius", "sphere 4")).unwrap();
    assert_eq!(start("b").inner.lock().unwrap().snapshot_dto().bundle_revision, 0);
}
