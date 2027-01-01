use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

mod files;
mod paths;
mod project;
mod remote;
pub use files::read_file;
pub(crate) use files::{Stamp, allowed, read_source, stamp};
pub(crate) use paths::{ImportDirs, canonical, in_import_dirs, index_read, is_catalog, not_read, real_dir, sibling, source_name};
pub use paths::{
    catalog_above, clean_path, count_ink_files_bounded, default_catalog_dirs, import_dirs, import_dirs_for, import_path, imports_rest_on, installed_import_dirs, shown,
    strip_verbatim_str,
};
pub use project::project_import_problem;
pub(crate) use remote::why as why_not_sent;
pub use remote::{CATALOG as SERVED_CATALOG, asked_for as catalog_server_asked_for, asks_again_of, catalog_server, is_kept as is_kept_catalog, search_catalog_server};

/// Keep one parse per file, including files parsed ahead. Look up by content alone:
/// two files can share syntax, and a load can still be using a file's previous text.
#[derive(Default)]
struct Parsed {
    files: FxMap<PathBuf, Arc<[Sexp]>>,
    content: FxMap<u128, std::sync::Weak<[Sexp]>>,
}

const PARSED_MOST: usize = 1 << 13;

fn parsed() -> std::sync::MutexGuard<'static, Parsed> {
    static PARSED: std::sync::LazyLock<std::sync::Mutex<Parsed>> = std::sync::LazyLock::new(Default::default);
    PARSED.lock().unwrap_or_else(|e| e.into_inner())
}

impl Parsed {
    fn get(&self, key: u128) -> Option<Arc<[Sexp]>> {
        self.content.get(&key)?.upgrade()
    }

    fn keep(&mut self, path: &Path, key: u128, forms: Arc<[Sexp]>) -> Arc<[Sexp]> {
        if self.files.get(path).is_some_and(|old| Arc::ptr_eq(old, &forms)) {
            return forms;
        }
        let full = self.files.len() >= PARSED_MOST;
        if full {
            self.files.clear();
        }
        // A weak reference still holds space for the top-level forms. Reclaim it after edits.
        if self.files.insert(path.to_owned(), forms.clone()).is_some() || full {
            self.content.retain(|_, f| f.strong_count() > 0);
        }
        self.content.insert(key, Arc::downgrade(&forms));
        forms
    }

    // Two loads can both miss and parse at once. Both must take the first one's syntax.
    fn intern(&mut self, path: &Path, key: u128, forms: Arc<[Sexp]>) -> Arc<[Sexp]> {
        self.keep(path, key, self.get(key).unwrap_or(forms))
    }
}

pub(super) fn parse_source(path: &Path, key: u128, src: &str) -> Result<Arc<[Sexp]>, sexp::ParseError> {
    {
        let mut all = parsed();
        if let Some(forms) = all.get(key) {
            return Ok(all.keep(path, key, forms));
        }
    }
    let forms = parse(src)?.into();
    Ok(parsed().intern(path, key, forms))
}

/// As in another process, which has parsed nothing.
#[cfg(test)]
pub(crate) fn forget_parsed() {
    *parsed() = Parsed::default();
}

#[test]
fn the_first_parse_kept_of_a_source_is_the_one_every_load_gets() {
    let parsed = || -> Arc<[Sexp]> { parse("(fn twice (v) (* 2 v))").unwrap().into() };
    let (first, second, mut all) = (parsed(), parsed(), Parsed::default());
    let file = Path::new("family.ink");
    assert!(Arc::ptr_eq(&all.intern(file, 7, first.clone()), &first));
    // A load that parsed the same bytes meanwhile takes the first's forms and drops its own.
    assert!(Arc::ptr_eq(&all.intern(file, 7, second.clone()), &first) && Arc::ptr_eq(&all.get(7).unwrap(), &first));
    assert!(Arc::ptr_eq(&all.intern(file, 8, second.clone()), &second));
}

#[test]
fn edits_release_old_parses_except_while_another_file_or_load_holds_them() {
    let (a, b) = (Path::new("a/part.ink"), Path::new("b/part.ink"));
    let mut all = Parsed::default();
    let forms = || -> Arc<[Sexp]> { parse("(def width 10)").unwrap().into() };
    let old = all.intern(a, 1, forms());
    all.intern(b, 1, forms());
    all.intern(a, 2, forms());
    assert!(Arc::ptr_eq(&all.files[b], &old));
    all.intern(b, 3, forms());
    // Undo while the first load is still running.
    assert!(Arc::ptr_eq(&all.intern(a, 1, forms()), &old));
    drop(old);
    for key in 4..204 {
        all.intern(a, key, forms());
    }
    assert!(all.get(1).is_none() && all.get(3).is_some());
    assert_eq!(all.content.len(), 2);
}

/// The source at `path` read and parsed ahead of a load that will (`profile::prefetch`):
/// the load reads it again, and finds what its bytes parse to.
pub(crate) fn parse_ahead(path: &Path) {
    if let Some(src) = read_source(path) {
        _ = parse_source(&canonical(path), Doc::content_key(src.as_bytes()), &src);
    }
}

fn top_names(forms: &[Sexp], registry: &Registry) -> HashSet<String> {
    const DEFINING: &[&str] = &["def", "fn", "param", "members", "body", "assembly", "require"];
    let mut all = HashSet::new();
    for f in forms {
        let Some([h, n, ..]) = f.list() else { continue };
        let n = match n.list() {
            Some([n, ..]) if matches!(h.sym(), Some("assembly" | "body")) => n,
            _ => n,
        };
        let (Some(h), Some(n)) = (h.sym(), n.sym()) else { continue };
        if DEFINING.contains(&h) || registry.package(h).is_some() {
            all.insert(n.to_string());
        }
    }
    all
}

/// Remember even invalid bytes. A repair may already be on disk by the
/// time the viewer starts watching a failed file.
fn read_text(path: &Path, reads: &mut Vec<(PathBuf, Option<u128>)>) -> std::io::Result<String> {
    let bytes = read_file(path).inspect_err(|_| reads.push((path.to_path_buf(), None)))?;
    String::from_utf8(bytes).map_err(|e| {
        reads.push((path.to_path_buf(), Some(Doc::content_key(e.as_bytes()))));
        std::io::Error::new(std::io::ErrorKind::InvalidData, e.utf8_error())
    })
}

/// Steps of evaluation between asking whether to stop (`Doc::spend`).
pub(super) const ASK_EVERY: usize = 4096;

impl Origin {
    fn file(path: &Path, src: String, dirs: &[PathBuf], project: Option<Arc<Path>>, read_as: As, polygons: Arc<profile::Solved>) -> Self {
        Self {
            src,
            name: shown(path),
            path: path.to_path_buf(),
            base: path.parent().unwrap_or(Path::new(".")).to_path_buf(),
            member: None,
            import_dirs: dirs.to_vec(),
            project,
            polygons,
            from_file: true,
            read_as,
            record_construction: false,
            sweep: None,
            cancel: None,
            guessing: None,
            weighing: None,
            until: None,
            ahead: None,
            downs: Default::default(),
            tilts: Default::default(),
            round: Vec::new(),
            hung: Default::default(),
            left: Default::default(),
            reads: Default::default(),
            read_color: Default::default(),
            as_measured: false,
            met: Default::default(),
        }
    }
}

/// What the loads made for another have read and looked for, as `Doc::files_to_watch`: those that weigh it at another size, or run
/// its solves. They, and the loads made for them, all add to the same.
#[derive(Clone, Default)]
pub struct FilesRead(Arc<std::sync::Mutex<std::collections::BTreeSet<(PathBuf, Option<u128>)>>>);

impl FilesRead {
    pub fn add<'a>(&self, files: impl IntoIterator<Item = &'a (PathBuf, Option<u128>)>) {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for f in files {
            if !all.contains(f) {
                all.insert(f.clone());
            }
        }
    }

    pub(super) fn add_of(&self, loaded: &Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)>) {
        match loaded {
            Ok(d) => self.add(d.files_to_watch()),
            Err((_, files)) => self.add(files),
        }
    }

    pub fn all(&self) -> Vec<(PathBuf, Option<u128>)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
    }

    /// All but `known`.
    pub fn beyond<'a>(&self, known: impl Iterator<Item = &'a (PathBuf, Option<u128>)>) -> Vec<(PathBuf, Option<u128>)> {
        let known: HashSet<_> = known.collect();
        self.0.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|f| !known.contains(f)).cloned().collect()
    }
}

/// Whether a file is as it was read, or as absent as it was.
pub fn is_as_read((path, key): &(PathBuf, Option<u128>)) -> bool {
    match key {
        Some(key) => read_file(path).is_ok_and(|b| Doc::content_key(&b) == *key),
        None => std::fs::metadata(path).is_err(),
    }
}

impl Doc {
    /// Whether a live drawing can start with its wire surroundings already known. A viewer
    /// with the last drawing still up can then do without a guess. The drawing checks again
    /// on its own read of the file, using the same parse while the text stays the same.
    pub fn knows_live_surroundings(registry: &'static Registry, path: &Path, dirs: &[PathBuf], overrides: &[(String, Given)]) -> bool {
        let base = path.parent().unwrap_or(Path::new("."));
        let project = files::published(base);
        let _dirs = ImportDirs::set(dirs, project.as_ref(), base);
        if path.file_name().is_none_or(|name| allowed(base, &name.to_string_lossy()).is_err()) || !matches!(family::lookup(path, None), Ok(None)) {
            return false;
        }
        let Some(src) = read_source(path) else { return false };
        let origin = Origin::file(path, src, dirs, project, As::Live, Default::default());
        warm::stored::Stood::of(&origin, overrides, &Self::empty(registry)).is_some_and(|key| key.has_surroundings(registry))
    }

    pub fn load_file_in(registry: &'static Registry, path: &Path, overrides: &[(String, Given)]) -> R<Doc> {
        Self::load_file_reads(registry, path, overrides).map_err(|(e, _)| e)
    }

    /// At the load pose only. For claims or a change of pose, load the
    /// model with its motion before taking any fields from the graph.
    pub fn load_pose(registry: &'static Registry, path: &Path, overrides: &[(String, Given)]) -> R<Doc> {
        Self::read_mode(registry, path, overrides, false, &[], As::Pose, None, None, None, false).map_err(|(e, _)| e)
    }

    pub fn load_file_with_construction(registry: &'static Registry, path: &Path, overrides: &[(String, Given)]) -> R<Doc> {
        Self::read_mode(registry, path, overrides, false, &[], As::Model, None, None, None, true).map_err(|(e, _)| e)
    }

    pub fn load_file_reads(registry: &'static Registry, path: &Path, overrides: &[(String, Given)]) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        Self::read_file(registry, path, overrides, false, &[])
    }

    pub fn load_file_importing(registry: &'static Registry, path: &Path, overrides: &[(String, Given)], dirs: &[PathBuf]) -> R<Doc> {
        Self::read_file(registry, path, overrides, false, dirs).map_err(|(e, _)| e)
    }

    pub fn load_file_importing_with_construction(registry: &'static Registry, path: &Path, overrides: &[(String, Given)], dirs: &[PathBuf]) -> R<Doc> {
        Self::read_mode(registry, path, overrides, false, dirs, As::Model, None, None, None, true).map_err(|(e, _)| e)
    }

    pub fn given_import_dirs(&self) -> &[PathBuf] {
        self.source.as_ref().map_or(&[], |o| &o.import_dirs)
    }

    pub(super) fn read_file(
        registry: &'static Registry,
        path: &Path,
        overrides: &[(String, Given)],
        claim_materials: bool,
        dirs: &[PathBuf],
    ) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        Self::read_mode(registry, path, overrides, claim_materials, dirs, As::Model, None, None, None, false)
    }

    pub(super) fn read_file_with_construction(
        registry: &'static Registry,
        path: &Path,
        overrides: &[(String, Given)],
        claim_materials: bool,
        dirs: &[PathBuf],
    ) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        Self::read_mode(registry, path, overrides, claim_materials, dirs, As::Model, None, None, None, true)
    }

    /// A drawing only. No command or package querying claims may use this document.
    /// If a deferred default turns out to be referenced, use the ordinary evaluator.
    pub(super) fn needs_full_eval(&self) -> bool {
        let Some(draw) = &self.drawing else { return false };
        let need_dynamics =
            self.ext.iter().any(|e| e.package == "dynamics" && matches!(e.head, "simulate" | "following-error" | "springs" | "command" | "reaction" | "tension" | "rms"));
        let need_rel = draw.deferred_relate && (draw.relations_asked || need_dynamics);
        let need_joint = (draw.deferred_joint_clause || draw.deferred_mass || draw.deferred_limits) && need_dynamics;
        need_rel || need_joint
    }

    pub fn load_drawing(registry: &'static Registry, path: &Path, dirs: &[PathBuf]) -> R<Doc> {
        Self::load_drawing_reads(registry, path, dirs, true).map_err(|(e, _)| e)
    }

    /// Keep the inputs of a failed drawing so a viewer can retry on repair.
    /// Named targets need the ordinary evaluator, including all defaults.
    pub fn load_drawing_reads(registry: &'static Registry, path: &Path, dirs: &[PathBuf], default_target: bool) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        Self::load_drawing_reads_given(registry, path, dirs, default_target, &[])
    }

    /// As `load_drawing_reads`, its params given `overrides` (as `--param`): what reads them at
    /// load (a count, a `range`, a box) reads the values given.
    pub fn load_drawing_reads_given(
        registry: &'static Registry,
        path: &Path,
        dirs: &[PathBuf],
        default_target: bool,
        overrides: &[(String, Given)],
    ) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        Self::load_drawing_swept(registry, path, dirs, default_target, overrides, None, None)
    }

    /// As `load_drawing_reads_given`, knowing the param it is drawn swept by, until `cancel` is set.
    pub fn load_drawing_swept(
        registry: &'static Registry,
        path: &Path,
        dirs: &[PathBuf],
        default_target: bool,
        overrides: &[(String, Given)],
        sweep: Option<&Sweeping>,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        Self::drawing_as(registry, path, dirs, default_target.then_some(As::Drawing), overrides, sweep, cancel)
    }

    /// For a viewer replacing the default assembly's free wires with [Doc::live_wires]
    /// at every pose. Their ordinary fields are valid only at the load pose.
    pub fn load_live_drawing(
        registry: &'static Registry,
        path: &Path,
        dirs: &[PathBuf],
        overrides: &[(String, Given)],
        sweep: Option<&Sweeping>,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        Self::drawing_as(registry, path, dirs, Some(As::Live), overrides, sweep, cancel)
    }

    fn drawing_as(
        registry: &'static Registry,
        path: &Path,
        dirs: &[PathBuf],
        drawing: Option<As>,
        overrides: &[(String, Given)],
        sweep: Option<&Sweeping>,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        let mut drawing_reads = Vec::new();
        if let Some(mode) = drawing {
            match Self::read_mode(registry, path, overrides, false, dirs, mode, sweep, cancel, None, false) {
                Ok(doc) if doc.is_drawn() => return Ok(doc),
                Ok(doc) => drawing_reads.extend(doc.files_to_watch().cloned()),
                Err((_, files)) => drawing_reads = files,
            }
        }
        // The fallback can fail earlier, for example on a claim the drawing skipped.
        Self::read_mode(registry, path, overrides, false, dirs, As::Model, sweep, cancel, None, false).map_err(|(e, mut files)| {
            files.extend(drawing_reads);
            (e, files)
        })
    }

    /// A provisional picture while the drawing loads. Loose wires may ignore
    /// obstacles and moving wires may be drawn only at their load pose. Use
    /// [Doc::live_wires] to show them at another pose. The first provisional
    /// wire triggers `guessing`. `unwired`: of wirings and cables it is only told how many wires there are, and not even what is kept of them is
    /// looked for, which takes longer than all else. Returns None where only the whole load will do.
    pub fn load_guess(
        registry: &'static Registry,
        path: &Path,
        dirs: &[PathBuf],
        overrides: &[(String, Given)],
        sweep: Option<&Sweeping>,
        cancel: Option<&Arc<AtomicBool>>,
        guessing: Option<&Guessing>,
        unwired: bool,
    ) -> Option<Doc> {
        let read = |mode| Self::read_mode(registry, path, overrides, false, dirs, mode, sweep, cancel, guessing, false).ok().filter(Doc::is_drawn);
        // (What reads a wire may not load without one.)
        unwired.then(|| read(As::Unwired)).flatten().or_else(|| read(As::Guess))
    }

    /// Leaves out of a [Doc::load_guess] what nobody has laid yet: how many wires that is. One that was tried and refused
    /// stays, as `refused` shows it.
    pub fn drop_unlaid(&mut self, items: &mut Vec<Item>, refused: &[crate::estimate::Guess]) -> usize {
        let mut wires = HashSet::new();
        if !self.quick() {
            return 0;
        }
        items.retain(|it| {
            let unlaid = self.is_guess(it.shape) && !refused.iter().any(|g| g.label == it.label);
            if unlaid && !crate::loose::tie(it) {
                // (By its own name, of one that chains part.)
                let whole = it.attrs.iter().find_map(|(k, v)| match v {
                    Value::Vec(v) if k == "stretch-of" => match (v.first(), v.last()) {
                        (Some(Value::Str(wire)), Some(Value::Str(of))) => Some(format!("{of}/{wire}")),
                        _ => None,
                    },
                    _ => None,
                });
                wires.insert(whole.unwrap_or_else(|| it.label.clone()));
            }
            !unlaid
        });
        wires.len()
    }

    /// How many stretches of loose or moving wire are provisional.
    pub fn guessed(&self) -> usize {
        self.drawing.as_ref().map_or(0, |d| d.guessed)
    }

    fn is_drawn(&self) -> bool {
        (!self.drawing.as_ref().is_some_and(|draw| draw.deferred) || self.assembly("root").is_some() || self.body("root").is_some()) && !self.needs_full_eval()
    }

    #[allow(clippy::too_many_arguments)]
    fn read_mode(
        registry: &'static Registry,
        path: &Path,
        overrides: &[(String, Given)],
        claim_materials: bool,
        dirs: &[PathBuf],
        read_as: As,
        sweep: Option<&Sweeping>,
        cancel: Option<&Arc<AtomicBool>>,
        guessing: Option<&Guessing>,
        record_construction: bool,
    ) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        let base = path.parent().unwrap_or(Path::new("."));
        let project = files::published(base);
        let _dirs = ImportDirs::set(dirs, project.as_ref(), base);
        // A hosted project has its own cache but a different working directory on every call.
        // Only prefetch hints are relative. Actual reads and source fingerprints stay unchanged.
        let root = std::env::var_os("INK_PROJECT_PREFETCH").and_then(|_| std::env::current_dir().ok());
        let hint_path = |p: &Path| root.as_ref().and_then(|r| p.strip_prefix(r).ok()).unwrap_or(p).to_path_buf();
        let mut hints = graph::Fingerprint::default();
        hints.str("load hints").str(&hint_path(&canonical(path)).to_string_lossy());
        dirs.iter().for_each(|d| _ = hints.str(&hint_path(d).to_string_lossy()));
        if let (Some(_), Some(name)) = (&project, path.file_name()) {
            hints.str("published");
            allowed(base, &name.to_string_lossy()).map_err(|e| (InkError::msg(e), Vec::new()))?;
        }
        let hints = hints.value();
        let polygons = Arc::new(profile::Solved::expecting(hints));
        let mut probes = Vec::new();
        let member = match family::lookup(path, Some(&mut probes)) {
            Ok(member) => member,
            Err(e) => return Err((InkError::msg(e), probes)),
        };
        let source = member.as_ref().map_or(path, |m| m.family.as_path());
        let src = match read_text(source, &mut probes) {
            Ok(src) => src,
            Err(e) => {
                let error = if member.is_some() {
                    InkError::msg(format!("cannot read {}: {e}", shown(source)))
                } else {
                    InkError { hint: sibling(path, &path.display().to_string()), ..InkError::msg(not_read(path, &e)) }
                };
                return Err((error, probes));
            }
        };
        let origin = Origin {
            member,
            record_construction,
            sweep: sweep.cloned(),
            cancel: cancel.cloned(),
            guessing: guessing.cloned(),
            ..Origin::file(path, src, dirs, project, read_as, polygons.clone())
        };
        let mut r = Self::load_origin(registry, origin, overrides, None, claim_materials);
        let reads: Vec<_> = match &mut r {
            Ok(d) => {
                d.lookups.append(&mut probes);
                d.files_to_watch().cloned().collect()
            }
            Err((_, f)) => {
                f.append(&mut probes);
                f.clone()
            }
        };
        profile::remember(hints, &polygons, &reads, hint_path);
        r
    }

    pub(super) fn read(&mut self, name: &str, path: Option<&Path>, bytes: &[u8]) {
        let key = path.map(source_name);
        let label = key.as_deref().unwrap_or(name);
        let mut fp = graph::Fingerprint::default();
        fp.str(label).word(bytes.len() as u64);
        match path {
            // Its source key and its content key (`content_key`) in one pass.
            Some(p) => {
                let mut content = graph::Fingerprint::default();
                fp.raw_with(content.word(bytes.len() as u64), bytes);
                self.files_read.push((p.to_path_buf(), Some(content.value())));
            }
            None => _ = fp.raw(bytes),
        }
        self.sources_read.push(fp.value());
    }

    pub(crate) fn member_record(&mut self, path: &Path) -> Result<Option<serde_json::Value>, String> {
        if path.extension().is_none_or(|x| x != "json") {
            return Ok(None);
        }
        let Some(m) = family::lookup(&path.with_extension("ink"), Some(&mut self.lookups))? else { return Ok(None) };
        self.member_read(&m);
        self.files_read.push((path.to_path_buf(), None));
        Ok(Some(m.record))
    }

    /// A member read: its index, and no file of its name beside it (`family::member_of`).
    fn member_read(&mut self, m: &family::Member) {
        let beside = |x: &str| (m.family.with_file_name(format!("{}.{x}", m.name)), None);
        self.files_read.push(beside("ink"));
        // Importing a virtual member has also checked and read its JSON record.
        let json = beside("json");
        self.note_request(&json.0, &json.0);
        self.lookups.push(json);
        self.read_member_index(&m.index, m.content, &m.name, &m.record);
    }

    /// A family opened directly uses its first record without looking up a member file.
    pub(super) fn read_member_index(&mut self, index: &Path, content: u128, name: &str, record: &serde_json::Value) {
        self.files_read.push((index.to_owned(), Some(content)));
        let mut fp = graph::Fingerprint::default();
        fp.str(&format!("{}#{name}", source_name(index))).str(&record.to_string());
        self.sources_read.push(fp.value());
    }

    pub(crate) fn read_text(&mut self, path: &Path) -> std::io::Result<String> {
        read_text(path, &mut self.files_read)
    }

    /// Where the file a form at `at` writes as `name` is read: any file is found as an import is
    /// (`import_path`). Each place tried before is watched for it.
    pub(super) fn find(&mut self, at: &Sexp, name: &str) -> R<PathBuf> {
        self.lookups_made.insert((self.scope.file, at.line, at.col));
        allowed(self.dir(), name).map_err(|e| {
            self.source_requests.insert(graph::Fingerprint::default().str("denied").str(name).value());
            self.err(at, e)
        })?;
        let (path, absent) = import_path(self.dir(), name);
        self.note_request(&self.dir().join(name), &path);
        self.files_read.extend(absent.into_iter().flat_map(|f| [index_read(&f.with_file_name(family::INDEX)), (f, None)]));
        Ok(path)
    }

    // A link or a fallback on the import path can point to a table already read at the working size.
    // Bind both the requested name and its destination, never the directories searched along the way.
    pub(super) fn note_request(&mut self, requested: &Path, path: &Path) {
        let mut fp = graph::Fingerprint::default();
        fp.str(&paths::requested_name(requested)).str(&source_name(path)).word(u64::from(requested != path));
        self.source_requests.insert(fp.value());
    }

    pub(super) fn record_import(&mut self, spec: &str, path: &Path) {
        if let Some(recorder) = &mut self.construction {
            let requested = canonical(&self.files[self.scope.file as usize].dir).join(spec);
            recorder.imports.insert(requested, path.to_path_buf());
        }
    }

    pub(crate) fn read_again(&mut self, path: &Path) {
        if !self.files_read.iter().any(|(f, _)| f == path) {
            match read_file(path) {
                Ok(bytes) => self.read("", Some(path), &bytes),
                Err(_) => self.files_read.push((path.to_path_buf(), None)),
            }
        }
    }

    pub fn content_key(bytes: &[u8]) -> u128 {
        graph::Fingerprint::default().word(bytes.len() as u64).raw(bytes).value()
    }

    pub fn files_read(&self) -> &[(PathBuf, Option<u128>)] {
        &self.files_read
    }

    /// A load also depends on catalog lookups that could change which file it reads.
    pub fn files_to_watch(&self) -> impl Iterator<Item = &(PathBuf, Option<u128>)> {
        self.files_read.iter().chain(&self.lookups)
    }

    /// What the loads made for this one have read, also from now on: as it is weighed or its solves are run.
    pub fn reads(&self) -> FilesRead {
        self.source.as_ref().map(|o| o.reads.clone()).unwrap_or_default()
    }

    /// Has `files_to_watch` tell what the loads made for this one have read, `and` this.
    pub(super) fn note_reads(&mut self, and: &FilesRead) {
        // A copy kept after the imports must remember what a nested load read, too.
        if self.source.as_ref().is_some_and(|o| o.read_color.load(Ordering::Relaxed)) {
            self.load_reads.read_color.set(true);
        }
        for reads in [&self.reads(), and] {
            let more = reads.beyond(self.files_to_watch());
            self.lookups.extend(more);
        }
    }

    /// A load made for the one `origin` is of, which is to know what it read.
    #[allow(clippy::type_complexity)]
    pub(super) fn load_for(
        registry: &'static Registry,
        origin: Origin,
        overrides: &[(String, Given)],
        coordinates_of: Option<(String, bool)>,
    ) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        let reads = origin.reads.clone();
        let loaded = Self::load_origin(registry, origin, overrides, coordinates_of, false);
        reads.add_of(&loaded);
        loaded
    }

    /// The forms from this revision: as parsed, or (a load started from another process's parsed none of its imports,
    /// `warm`) the file's again where it still holds what was read. Never a newer file's.
    pub fn parsed_forms(&self, path: &Path) -> Option<Arc<[Sexp]>> {
        let key = self
            .files_read
            .iter()
            .find(|(p, _)| p == path)
            .or_else(|| {
                let real = canonical(path);
                self.files_read.iter().find(|(p, _)| p.file_name() == path.file_name() && canonical(p) == real)
            })?
            .1?;
        self.parsed.get(&key).cloned().or_else(|| parsed().get(key)).or_else(|| {
            let text = read_file(path).ok().filter(|b| Doc::content_key(b) == key)?;
            parse_source(&canonical(path), key, std::str::from_utf8(&text).ok()?).ok()
        })
    }

    /// All top-level imports run. Every literal JSON lookup already made here is covered too.
    /// Let the ordinary loader answer for any other possible input, including a generated call.
    pub(super) fn may_read_other_files(&self) -> bool {
        fn possible(f: &Sexp, doc: &Doc, file: u32) -> bool {
            let Some((name, args)) = f.head_args() else { return false };
            match (name, args) {
                ("read-json", [p]) if matches!(&p.k, SK::Str(s) if !s.contains('$')) && doc.lookups_made.contains(&(file, p.line, p.col)) => return false,
                ("font", [Sexp { k: SK::Str(s), .. }, ..]) if font::VENDORED.iter().any(|v| v.0 == s) => (),
                ("import" | "members" | "read-json" | "import-stl" | "font", _) => return true,
                _ if name.contains('$') => return true,
                _ => (),
            }
            f.list().unwrap().iter().any(|child| possible(child, doc, file))
        }
        let Some(origin) = &self.source else { return true };
        let _dirs = ImportDirs::set(&origin.import_dirs, origin.project.as_ref(), &origin.base);
        self.files.iter().enumerate().skip(1).any(|(id, file)| {
            let path = file.member.as_ref().map_or(&file.path, |m| &m.family);
            self.parsed_forms(path).is_none_or(|forms| {
                forms.iter().any(|f| match f.head_args() {
                    Some(("import" | "members", args)) => args.iter().any(|arg| possible(arg, self, id as u32)),
                    _ => possible(f, self, id as u32),
                })
            })
        })
    }

    fn source_inputs(&self) -> impl Iterator<Item = u128> + '_ {
        self.sources_read.iter().chain(&self.source_requests).copied()
    }

    /// Include only the additional inputs of the published sizes. An existing list whose working
    /// size already read everything keeps its original key.
    pub fn sources_with_masses(&self) -> u128 {
        if self.weighing_sources.is_empty() {
            return self.sources();
        }
        let here = self.source_inputs().collect();
        let mut keys: Vec<_> = self.weighing_sources.difference(&here).copied().collect();
        if keys.is_empty() {
            return self.sources();
        }
        keys.sort_unstable();
        let mut fp = graph::Fingerprint::default();
        fp.key(self.sources());
        keys.into_iter().for_each(|key| _ = fp.key(key));
        fp.value()
    }

    pub fn sources(&self) -> u128 {
        let mut fp = graph::Fingerprint::default();
        fp.word(self.sources_read.len() as u64);
        self.sources_read.iter().for_each(|k| _ = fp.key(*k));
        fp.value()
    }

    pub fn load_str_in(registry: &'static Registry, src: &str, name: &str, base: &Path, overrides: &[(String, Given)]) -> R<Doc> {
        Self::load_str_mode(registry, src, name, base, overrides, false)
    }

    pub fn load_str_with_construction(registry: &'static Registry, src: &str, name: &str, base: &Path, overrides: &[(String, Given)]) -> R<Doc> {
        Self::load_str_mode(registry, src, name, base, overrides, true)
    }

    fn load_str_mode(registry: &'static Registry, src: &str, name: &str, base: &Path, overrides: &[(String, Given)], record_construction: bool) -> R<Doc> {
        let origin = Origin {
            src: src.to_string(),
            name: name.to_string(),
            path: name.into(),
            base: base.to_path_buf(),
            member: None,
            import_dirs: Vec::new(),
            project: files::published(base),
            polygons: Default::default(),
            from_file: false,
            read_as: As::Model,
            record_construction,
            sweep: None,
            cancel: None,
            guessing: None,
            weighing: None,
            until: None,
            ahead: None,
            downs: Default::default(),
            tilts: Default::default(),
            round: Vec::new(),
            hung: Default::default(),
            left: Default::default(),
            reads: Default::default(),
            read_color: Default::default(),
            as_measured: false,
            met: Default::default(),
        };
        Self::load_origin(registry, origin, overrides, None, false).map_err(|(e, _)| e)
    }

    pub fn with_coordinates(&self, target: &str) -> R<Doc> {
        self.reloader().ok_or_else(|| InkError::msg("only a document loaded from a source can be loaded again"))?.with_coordinates(target)
    }

    pub(super) fn sweeping(&self) -> Option<&Sweeping> {
        self.source.as_ref()?.sweep.as_ref()
    }

    /// Whether this only looks for wires to settle ahead of another load (`services::route::ahead`).
    pub(super) fn passes(&self) -> bool {
        self.source.as_ref().is_some_and(|s| s.read_as == As::Guess && s.ahead.is_some())
    }

    pub(super) fn may_guess(&self) -> bool {
        self.finding() || self.source.as_ref().is_some_and(|s| s.read_as.guesses())
    }

    /// Whether this load only finds how each assembly stands, and what is round it. Its own wires are guesses to it, kept
    /// ones too: a rest among guesses, or with nothing round it, is asked for by no other load, and what it finds must not
    /// turn on what happens to be kept.
    pub(super) fn finding(&self) -> bool {
        self.source.as_ref().is_some_and(|s| s.downs == hung::Downs::Finding)
    }

    /// Whether this is a picture to show before any wire is laid: it lays none, and asks nothing of them that takes long.
    /// What is kept of them it has.
    pub(super) fn quick(&self) -> bool {
        self.drawing.is_some() && self.source.as_ref().is_some_and(|s| s.read_as.guesses() && s.ahead.is_none())
    }

    /// Whether it is one that looks for no wire.
    pub(super) fn unwired(&self) -> bool {
        self.source.as_ref().is_some_and(|s| s.read_as == As::Unwired)
    }

    // The load and its cache key must agree. A live drawing can
    // replace the wire at each pose. A coordinate load cannot.
    pub(super) fn pose_wires(&self) -> bool {
        self.source.as_ref().is_some_and(|s| s.read_as == As::Pose || self.drawing.is_some() && matches!(s.read_as, As::Live | As::Guess | As::Unwired))
    }

    pub(super) fn guessed_wires(&mut self, count: usize) {
        if let Some(drawing) = &mut self.drawing {
            drawing.guessed += count;
        }
        self.source.as_ref().and_then(|s| s.guessing.as_ref()).inspect(|told| told());
    }

    pub fn states(&self) -> bool {
        self.states
    }

    pub fn reloader(&self) -> Option<Reload> {
        let mut origin = self.source.clone()?;
        if origin.read_as.guesses() {
            origin.read_as = As::Drawing;
        }
        Some(Reload { registry: self.registry, origin, overrides: self.overrides.clone() })
    }

    /// This load's file loaded with `overrides` instead of its own, to weigh what is published for them (`materials::Configuration`).
    pub(crate) fn load_for_weighing(&mut self, overrides: &[(String, Given)], until: Option<&str>) -> Option<R<Doc>> {
        let failed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let origin =
            Origin { read_as: As::Model, sweep: None, guessing: None, ahead: None, weighing: Some(failed.clone()), until: until.map(str::to_string), ..self.source.clone()? };
        let loaded = Self::load_for(self.registry, origin, overrides, None).map_err(|(e, _)| e);
        match &loaded {
            Ok(d) => self.weighing_sources.extend(d.source_inputs()),
            Err(_) => self.weighing_sources.extend(failed.lock().unwrap().drain(..)),
        }
        Some(loaded)
    }

    /// Whether what this load made of a part is what any longer load of the file makes: wires lie by what is round them, and a number
    /// that may be another is the whole file's to refuse.
    pub(crate) fn settled_so_far(&self) -> bool {
        let wired = self.assemblies.iter().any(|a| a.unlaid || !a.wirings.is_empty() || !a.free_wires.is_empty());
        !wired && self.unfounded.is_none() && self.either.is_none() && self.refused.is_empty() && self.measured.borrow().is_empty()
    }

    /// Whether this is such a load.
    pub(crate) fn for_weighing(&self) -> bool {
        self.source.as_ref().is_some_and(|o| o.weighing.is_some())
    }

    /// A load, of one state of the parts catalog: where a part it asked for (or another process)
    /// brought a new one as it ran, what it read before is another's, and it runs again.
    pub(super) fn load_origin(
        registry: &'static Registry,
        origin: Origin,
        overrides: &[(String, Given)],
        coordinates_of: Option<(String, bool)>,
        claim_materials: bool,
    ) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        let mut origin = origin;
        let mut began = remote::current();
        for _ in 0..4 {
            let loaded = Self::load_hung(registry, origin.clone(), overrides, coordinates_of.clone(), claim_materials);
            if loaded.is_err() && !origin.as_measured && origin.met.load(std::sync::atomic::Ordering::Relaxed) {
                origin.reads.add_of(&loaded);
                origin.as_measured = true;
                continue;
            }
            let ended = remote::current();
            // The first parts ever kept are no change.
            if ended == began || (began == 0 && ended == 1) {
                return loaded.map(|mut d| {
                    // A drawing can ask for a catalog frame later than a full load. List the table's
                    // dependencies last in both, keeping the order and multiplicity of ordinary reads.
                    if let Some(rest) = d.files_read.get_mut(1..) {
                        rest.sort_by_key(|(path, _)| crate::old_names::is_of_table(path));
                    }
                    d.unfounded = d.load_reads.take_undefined();
                    let (either, wires) = (d.load_reads.take_either(), d.laid_by_one());
                    d.either = either.clone().or_else(|| wires.clone());
                    let said = [(either, "Nothing is proven of this model until then"), (wires, "Its wires are laid by one, and what they clear is not known until then")];
                    for (why, so) in said {
                        why.into_iter().for_each(|why| d.warn_once(format!("{why}. {so}")));
                    }
                    d.say_measured();
                    d
                });
            }
            began = ended;
        }
        Err((InkError::msg("the parts catalog changed each time this was loaded: try again"), origin.reads.all()))
    }

    pub(super) fn load_origin_once(
        registry: &'static Registry,
        mut origin: Origin,
        overrides: &[(String, Given)],
        coordinates_of: Option<(String, bool)>,
        claim_materials: bool,
    ) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        let _ahead = (!origin.read_as.guesses()).then(|| services::route::ahead::Led::new(&mut origin));
        let _dirs = ImportDirs::set(&origin.import_dirs, origin.project.as_ref(), &origin.base);
        let mut d = Doc::empty(registry);
        if coordinates_of.is_none() && matches!(origin.read_as, As::Drawing | As::Live | As::Guess | As::Unwired) {
            d.drawing = Some(Default::default());
        }
        if origin.record_construction {
            d.construction = Some(Box::new(construction::Recorder::default()));
        }
        d.claim_materials = claim_materials;
        d.overrides = overrides.to_vec();
        d.file = Arc::from(origin.name.as_str());
        (d.coordinates_of, d.states) = coordinates_of.map_or((None, false), |(t, s)| (Some(t), s));
        d.source = Some(origin.clone());
        d.member = origin.member.clone();
        let mut key = d.warm_key(&origin);
        // Which way its wires hang is not looked for again where a copy that is kept says so, here or on disk.
        let first = origin.downs == hung::Downs::Unasked;
        if first
            && let Some(k) = &mut key
            && let Some((downs, (tilts, round))) = Doc::hung_kept(k, &origin).or_else(|| warm::stored::Stood::of(&origin, overrides, &d)?.read(registry))
        {
            (origin.downs, origin.tilts, origin.round) = (downs, tilts, round);
            k.downs.clone_from(&origin.downs);
            d.source = Some(origin.clone());
        }
        let _storing = warm::stored::Storing::new();
        let mut finished = None;
        let mut read = match key.as_ref().and_then(|k| d.finished(k, &origin, first)) {
            Some(copy) => {
                d = copy;
                Ok(())
            }
            None => {
                if key.is_none() {
                    origin.polygons.read_ahead();
                }
                d.warm.clone_from(&key);
                let mut read = d.run_source_as(&origin.src, &origin.name, Some(&origin.path), &origin.base, None, Vec::new()).map(|_| ());
                d.parsed.clear();
                d.path_calls = Default::default();
                d.lists = Default::default();
                if read.is_ok() && !d.refused.is_empty() {
                    return Ok(d);
                }
                if read.is_ok()
                    && let Some((k, _)) = d.overrides.iter().find(|(_, g)| g.case.is_some() && g.text.is_none() && g.value.is_nan())
                {
                    read = Err(InkError::msg(crate::claims::cases_not_everywhere(k, "is declared at the params' values but not at this combination")));
                }
                if read.is_ok() {
                    d.rate_joints();
                    if let Some(key) = key
                        && !d.needs_full_eval()
                    {
                        d.note_reads(&FilesRead::default());
                        finished = d.finished_copy(key);
                    }
                }
                read
            }
        };
        // Even a pass that stopped to ask how a wire hangs may have read paint. A package
        // asking for every item at finish, after the assemblies stand, cannot move one.
        if d.load_reads.read_color.get() {
            origin.read_color.store(true, Ordering::Relaxed);
        }
        d.scope = Scope { file: 1 };
        if read.is_ok() && d.needs_full_eval() {
            return Ok(d);
        }
        if read.is_ok() {
            read = d.downs();
            if read.is_ok() && !matches!(*origin.hung.lock().unwrap(), hung::Hung::Right) {
                return Ok(d);
            }
        }
        if read.is_ok() && d.coordinates_of.is_none() && (d.drawing.is_none() || d.assemblies.iter().any(|a| !a.free_wires.is_empty())) {
            read = d.machine_asked();
        }
        if read.is_ok() && d.coordinates_of.is_none() {
            read = registry.packages.iter().try_for_each(|p| {
                let mut r = Reader::new(&mut d);
                p.finish(&mut r)
            });
        }
        let unsolved = d.unsolved.take().or_else(|| {
            let mut used: Vec<(usize, String)> = d.materialized.borrow().iter().map(|(&k, site)| (k, site.clone())).collect();
            used.sort();
            used.into_iter().find_map(|(k, site)| {
                let (_, e) = d.unsolved_t.iter().find(|(i, _)| d.solves_under(&[k]).contains(i))?;
                Some(InkError {
                    hint: Some(format!(
                        "'{}' is used at load time at {site}, where t = 0. Use it as a field (solved again at each moment), or make the solve close at t = 0",
                        d.params[k].name
                    )),
                    ..e.clone()
                })
            })
        });
        let read = read.and_then(|()| if unsolved.is_none() { d.check_conditions(&d.load_ctx(), None, &[], true, None) } else { Ok(()) });
        let failed = match (read, unsolved) {
            (Ok(()), None) => {
                // Only a load whose wires stood as asked and whose packages finished can answer another edit.
                if let Some(copy) = finished {
                    warm::stored::keep_finished(copy, registry);
                }
                return Ok(d);
            }
            (Ok(()), Some(u)) => u,
            (Err(e), None) => e,
            (Err(mut e), Some(u)) => {
                let note = format!("before this, at {}:{}: {}. What reads its unknowns after it gets no solution", u.file, u.line, u.message);
                e.hint = Some(e.hint.map_or(note.clone(), |h| format!("{h}; {note}")));
                e
            }
        };
        if !d.measured.borrow().is_empty() {
            origin.met.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(keys) = &origin.weighing {
            *keys.lock().unwrap() = d.source_inputs().collect();
        }
        d.files_read.append(&mut d.lookups);
        Err((failed, d.files_read))
    }

    pub(super) fn load_ctx(&self) -> Ctx {
        let mut params = self.load_params();
        for i in (0..self.solves.len()).filter(|&i| self.provided_always(i)) {
            if self.provide_one(i, &mut params, 0.0).is_err() {
                break;
            }
        }
        Ctx::new(0.0, params)
    }

    /// The values `roots` are worked out at as the file loads, a number's or a shape's: what comes of one is what the
    /// file goes by, so a number in it that has no value is noted (`Doc::unfounded`).
    pub(super) fn load_ctx_for(&self, roots: &[NodeId]) -> Ctx {
        let ctx = self.ctx_for(roots);
        for &f in roots.iter().filter(|&&f| self.g.may_lack_a_result(f)) {
            if let Some(why) = validity::no_number(self, &ctx, f) {
                self.load_reads.note_undefined(format!("a number the file goes by as it loads, at {}, has no value: {why}", self.form_at));
            }
        }
        ctx
    }

    /// `load_ctx_for`, but for what the load does not go by.
    pub(super) fn ctx_for(&self, roots: &[NodeId]) -> Ctx {
        self.ctx_with(roots, 0.0, &[])
    }

    /// What these read at this time, with these parameters set.
    pub(super) fn ctx_with(&self, roots: &[NodeId], t: f64, set: &[(usize, f64)]) -> Ctx {
        self.load_reads.note(self.params_read(roots).into_iter().map(load_reads::Read::Param));
        let mut params = self.load_params();
        set.iter().for_each(|&(k, v)| params[k] = v);
        for i in self.solves_read(roots) {
            if self.provide_one(i, &mut params, t).is_err() {
                break;
            }
        }
        Ctx::new(t, params)
    }

    pub(super) fn load_params(&self) -> Vec<f64> {
        let mut params: Vec<f64> = self.params.iter().map(|p| p.default).collect();
        for (k, v) in &self.overrides {
            if let Some(i) = self.params.iter().position(|p| p.name == *k) {
                params[i] = v.value;
            }
        }
        params
    }

    pub(super) fn run_source_as(&mut self, src: &str, name: &str, path: Option<&Path>, base: &Path, ns: Option<&str>, given: Vec<ImportValue>) -> R<usize> {
        let member = path.and(self.member.take());
        let id = if let Some(path) = path {
            let mut f = SourceFile::new(Arc::from(name), canonical(path), ns.map(str::to_string), base.to_path_buf());
            f.given = given;
            f.member = member.clone();
            f.stem = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned);
            self.files.push(Arc::new(f));
            self.files.len() as u32 - 1
        } else {
            0
        };
        self.read(name, member.as_ref().map_or(path, |m| Some(m.family.as_path())), src.as_bytes());
        if let Some(m) = &member {
            self.member_read(m);
        }
        let saved = std::mem::replace(&mut self.file, Arc::from(name));
        let saved_scope = std::mem::replace(&mut self.scope, Scope { file: id });
        self.running.push(id);
        let content = path.map(|_| Doc::content_key(src.as_bytes())).unwrap_or_default();
        let forms = if path.is_none() {
            std_forms().clone()
        } else if let Some(forms) = self.parsed.get(&content) {
            forms.clone()
        } else {
            let file = member.as_ref().map_or(&self.files[id as usize].path, |m| &m.family);
            let forms = parse_source(file, content, src).map_err(|e| InkError {
                message: e.msg,
                file: name.to_string(),
                line: e.line,
                col: e.col,
                hint: None,
                called_from: Vec::new(),
                open: None,
            })?;
            self.parsed.insert(content, forms.clone());
            forms
        };
        let ahead = forms
            .iter()
            .filter_map(|f| match f.list() {
                Some([h, n, ..]) if matches!(h.sym(), Some("def" | "fn" | "param" | "members")) => Some((n.sym()?.to_string(), f.line)),
                _ => None,
            })
            .collect();
        let declared = top_names(&forms, self.registry);
        let before = remote::ahead(&forms);
        let f = self.file_mut(id);
        (f.ahead, f.declared) = (ahead, declared);
        let r = if self.warm.is_some() {
            self.run_root(&forms, base, src)
        } else if self.drawing.is_some() && id > 1 && ns.is_some() {
            self.draw_import(&forms, base, content)
        } else {
            self.run_forms(&forms, base)
        };

        remote::ahead_again(before);
        self.file = saved;
        self.scope = saved_scope;
        self.running.pop();
        r.map(|_| id as usize)
    }

    /// A load just to weigh a part stops at the form that made it, even inside
    /// imports and generated forms. The ordinary load still runs the whole file.
    pub(super) fn made_for_weighing(&self) -> bool {
        self.source.as_ref().and_then(|o| o.until.as_deref()).is_some_and(|part| self.assembly(part).is_some() || self.body(part).is_some())
    }

    pub(super) fn run_forms(&mut self, forms: &[Sexp], base: &Path) -> R<()> {
        for f in forms {
            if !self.refused.is_empty() || self.made_for_weighing() {
                return Ok(());
            }
            let since = self.lists.expanded();
            if let Some((outer, var, list, body)) = author::for_parts(f) {
                let (var, values, count) = self.at_form(f, |d| d.for_values_in(var, list, &mut d.arg_env()))?;
                for value in values {
                    if !self.refused.is_empty() || self.made_for_weighing() {
                        break;
                    }
                    let since = self.lists.expanded();
                    let made = self.at_form(f, |d| d.for_made(f, body, outer, &var, value, &count))?;
                    self.run_forms(&made, base)?;
                    self.forms_done(f, since);
                }
            } else if author::is_let(f) {
                let made = self.at_form(f, |d| d.let_made(f, &mut d.arg_env()))?;
                self.run_forms(&made, base)?;
            } else {
                self.at_form(f, |d| d.top(f, base))?;
            }
            self.forms_done(f, since);
        }
        Ok(())
    }

    /// `f` has run: the text written into the forms it made since is gone, where nothing may keep them.
    fn forms_done(&mut self, f: &Sexp, since: usize) {
        if self.lists.expanded() > since && !author::keeps_forms(f) {
            self.lists.expanded_gone(since);
        }
    }

    pub(super) fn at_form<T>(&mut self, f: &Sexp, run: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let head: Vec<String> = f.list().unwrap_or_default().iter().take(2).filter_map(|x| x.sym().map(str::to_string)).collect();
        self.form_at = format!("{}:{} ({} ...)", self.file, f.line, head.join(" "));
        self.form_name = head.last().cloned().unwrap_or_default();
        let r = run(self)?;
        // A let reads past an error in a name it may not use (`let_made`), but not past this one.
        self.ask_now(f)?;
        for what in self.undefined_at_load.take() {
            let w = format!("{}:{}: {what} in a number used at load time. An undefined case gives 0 (see `ink spec`)", self.file, f.line);
            self.warn_once(w);
        }
        Ok(r)
    }

    pub(super) fn load_eval(&self, f: NodeId) -> f64 {
        if let Some(value) = self.g.as_const(f) {
            return value;
        }
        let ctx = self.load_ctx_for(&[f]);
        self.eval_at_load(f, &ctx)
    }

    /// The 0 of an undefined case and all, with a warning. `load_eval`, but for a number the load does not go by.
    pub(super) fn eval_at_load(&self, f: NodeId, ctx: &Ctx) -> f64 {
        let tape = Tape::new(&self.g, f);
        let cases = ink_core::eval::undefined_cases(&tape, ctx, &[[0.0; 3]]);
        self.undefined_at_load.borrow_mut().extend(cases.iter().map(|u| u.what));
        eval_point(&tape, ctx, [0.0; 3])
    }

    pub(super) fn err(&self, at: &Sexp, msg: impl Into<String>) -> InkError {
        InkError { message: msg.into(), file: self.file.to_string(), line: at.line, col: at.col, hint: comment_hint(at), called_from: Vec::new(), open: None }
    }

    pub(super) fn err_hint(&self, at: &Sexp, msg: impl Into<String>, hint: Option<String>) -> InkError {
        InkError { hint: comment_hint(at).or(hint), ..self.err(at, msg) }
    }

    /// `n` steps of evaluation, or values made. Every so many it asks whether its caller still
    /// waits: a model can ask for more than any machine will finish, and only the load itself can
    /// stop it. (Not whether the call's time limit passed: a call past it still answers what the
    /// loaded model shows.)
    #[inline]
    pub(super) fn spend(&mut self, n: usize, at: &Sexp) -> R<()> {
        if n < self.until_asked {
            self.until_asked -= n;
            return Ok(());
        }
        self.ask_now(at)
    }

    /// Asks whether this load's caller still waits. Left at 0 where it does not, so what reads past an
    /// error (`let_made`) stops again at once.
    pub(super) fn ask_now(&mut self, at: &Sexp) -> R<()> {
        self.until_asked = 0;
        if self.canceller().is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(self.err(at, "cancelled"));
        }
        self.until_asked = ASK_EVERY;
        Ok(())
    }

    pub(super) fn canceller(&self) -> Option<&Arc<AtomicBool>> {
        self.source.as_ref()?.cancel.as_ref()
    }

    /// A read of this load's cancellation for work that may outlive the document.
    pub fn cancelled(&self) -> impl Fn() -> bool + Clone + Sync + use<> {
        let cancel = self.canceller().cloned();
        move || cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
    }

    /// Whether nobody waits for this load any more, for what is long in it and asks as it goes.
    pub(super) fn nobody_waits(&self) -> impl Fn() -> bool + Sync + use<> {
        let cancelled = self.cancelled();
        move || cancelled() || ink_kernel::stop::reached()
    }

    /// What is said where wires were still to settle then.
    pub(super) fn unwaited(&mut self, at: &Sexp) -> InkError {
        let hint = "give the call a larger time limit (timeout_s); the wires that came to rest are kept for the next call";
        self.ask_now(at).err().unwrap_or_else(|| self.err_hint(at, format!("{} while loading, settling these wires", ink_kernel::stop::why()), Some(hint.into())))
    }

    pub(super) fn stopped(&self, at: &Sexp) -> InkError {
        let hint = "give the call a larger time limit (timeout_s); the grids sampled are cached for the next call";
        self.err_hint(at, format!("{} while loading, sampling this", ink_kernel::stop::why()), Some(hint.into()))
    }
}
