use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

mod files;
mod paths;
mod remote;
pub use files::read_file;
pub(crate) use files::{allowed, read_source};
pub(crate) use paths::{ImportDirs, canonical, in_import_dirs, index_read, not_read, real_dir, sibling, source_name};
pub use paths::{
    catalog_above, clean_path, count_ink_files_bounded, default_catalog_dirs, import_dirs, import_dirs_for, import_path, imports_rest_on, installed_import_dirs, shown,
    strip_verbatim_str,
};
pub(crate) use remote::why as why_not_sent;
pub use remote::{asked_for as catalog_server_asked_for, catalog_server, is_kept as is_kept_catalog, search_catalog_server};

/// Each source parsed in this process, by its content key (`Doc::content_key`): what parsing
/// its text makes, so a load that reads the same bytes again finds them parsed. Filled by loads
/// and by `parse_ahead`; emptied past `PARSED_MOST`.
static PARSED: std::sync::LazyLock<std::sync::Mutex<FxMap<u128, Arc<[Sexp]>>>> = std::sync::LazyLock::new(Default::default);
const PARSED_MOST: usize = 1 << 13;

fn parsed(content: u128) -> Option<Arc<[Sexp]>> {
    PARSED.lock().unwrap_or_else(|e| e.into_inner()).get(&content).cloned()
}

/// The one parse of this content every load in the process shares: `forms` unless another load
/// kept its own first, then that one. Two imports of one file on two threads both find nothing
/// parsed and both parse it: each keeping its own, functions that should share syntax would not.
fn intern_parsed(content: u128, forms: Arc<[Sexp]>) -> Arc<[Sexp]> {
    intern(&mut PARSED.lock().unwrap_or_else(|e| e.into_inner()), content, forms)
}

fn intern(all: &mut FxMap<u128, Arc<[Sexp]>>, content: u128, forms: Arc<[Sexp]>) -> Arc<[Sexp]> {
    if all.len() >= PARSED_MOST {
        all.clear();
    }
    all.entry(content).or_insert(forms).clone()
}

#[test]
fn the_first_parse_kept_of_a_source_is_the_one_every_load_gets() {
    let parsed = || -> Arc<[Sexp]> { parse("(fn twice (v) (* 2 v))").unwrap().into() };
    let (first, second, mut all) = (parsed(), parsed(), FxMap::default());
    assert!(Arc::ptr_eq(&intern(&mut all, 7, first.clone()), &first));
    // A load that parsed the same bytes meanwhile takes the first's forms and drops its own.
    assert!(Arc::ptr_eq(&intern(&mut all, 7, second.clone()), &first) && Arc::ptr_eq(&all[&7], &first));
    assert!(Arc::ptr_eq(&intern(&mut all, 8, second.clone()), &second));
}

/// The source at `path` read and parsed ahead of a load that will (`profile::prefetch`):
/// the load reads it again, and finds what its bytes parse to.
pub(crate) fn parse_ahead(path: &Path) {
    let Some(src) = read_source(path) else { return };
    let content = Doc::content_key(src.as_bytes());
    if parsed(content).is_none()
        && let Ok(forms) = parse(&src)
    {
        intern_parsed(content, forms.into());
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

impl Doc {
    pub fn load_file_in(registry: &'static Registry, path: &Path, overrides: &[(String, Given)]) -> R<Doc> {
        Self::load_file_reads(registry, path, overrides).map_err(|(e, _)| e)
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
        let mut drawing_reads = Vec::new();
        if default_target {
            match Self::read_mode(registry, path, overrides, false, dirs, As::Drawing, sweep, cancel, None, false) {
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

    /// As `load_drawing_swept`, for a picture until that is done: loose wires that would take long to settle are laid as
    /// if nothing were in their way (`guessed`), which `guessing` is told at the first of them. None where only the whole
    /// load will do.
    pub fn load_guess(
        registry: &'static Registry,
        path: &Path,
        dirs: &[PathBuf],
        overrides: &[(String, Given)],
        sweep: Option<&Sweeping>,
        cancel: Option<&Arc<AtomicBool>>,
        guessing: Option<&Guessing>,
    ) -> Option<Doc> {
        Self::read_mode(registry, path, overrides, false, dirs, As::Guess, sweep, cancel, guessing, false).ok().filter(Doc::is_drawn)
    }

    /// How many stretches of its loose wires are not where they will come to rest. None: it is the model itself.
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
        let mut hints = graph::Fingerprint::default();
        hints.str("load hints").str(&canonical(path).to_string_lossy());
        dirs.iter().for_each(|d| _ = hints.str(&d.to_string_lossy()));
        if let (Some(_), Some(name)) = (&project, path.file_name()) {
            hints.str("published");
            allowed(base, &name.to_string_lossy()).map_err(|e| (InkError::msg(e), Vec::new()))?;
        }
        let (hints, polygons) = (hints.value(), Arc::<profile::Solved>::default());
        let read = profile::prefetch(hints);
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
            src,
            name: shown(path),
            path: path.to_path_buf(),
            base: base.to_path_buf(),
            member,
            import_dirs: dirs.to_vec(),
            project,
            polygons: polygons.clone(),
            from_file: true,
            read_as,
            record_construction,
            sweep: sweep.cloned(),
            cancel: cancel.cloned(),
            guessing: guessing.cloned(),
            ahead: None,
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
        profile::remember(hints, &read, &polygons, &reads);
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
        self.lookups.push(beside("json"));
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
        allowed(self.dir(), name).map_err(|e| self.err(at, e))?;
        let (path, absent) = import_path(self.dir(), name);
        self.files_read.extend(absent.into_iter().flat_map(|f| [index_read(&f.with_file_name(family::INDEX)), (f, None)]));
        Ok(path)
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

    /// The forms from this revision, if still cached. Never read a newer file off disk.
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
        self.parsed.get(&key).cloned().or_else(|| parsed(key))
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
            ahead: None,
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
        self.source.as_ref().is_some_and(Origin::passes)
    }

    pub(super) fn may_guess(&self) -> bool {
        self.source.as_ref().is_some_and(|s| s.read_as == As::Guess)
    }

    pub fn states(&self) -> bool {
        self.states
    }

    pub fn reloader(&self) -> Option<Reload> {
        let mut origin = self.source.clone()?;
        if origin.read_as == As::Guess {
            origin.read_as = As::Drawing;
        }
        Some(Reload { registry: self.registry, origin, overrides: self.overrides.clone() })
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
        let mut began = remote::current();
        for _ in 0..4 {
            let loaded = Self::load_origin_once(registry, origin.clone(), overrides, coordinates_of.clone(), claim_materials);
            let ended = remote::current();
            // The first parts ever kept are no change.
            if ended == began || (began == 0 && ended == 1) {
                return loaded;
            }
            began = ended;
        }
        Err((InkError::msg("the parts catalog changed each time this was loaded: try again"), Vec::new()))
    }

    fn load_origin_once(
        registry: &'static Registry,
        mut origin: Origin,
        overrides: &[(String, Given)],
        coordinates_of: Option<(String, bool)>,
        claim_materials: bool,
    ) -> Result<Doc, (InkError, Vec<(PathBuf, Option<u128>)>)> {
        let _ahead = (origin.read_as != As::Guess).then(|| services::route::ahead::Led::new(&mut origin));
        let _dirs = ImportDirs::set(&origin.import_dirs, origin.project.as_ref(), &origin.base);
        let mut d = Doc::empty(registry);
        if coordinates_of.is_none() && origin.read_as != As::Model {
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
        let key = d.warm_key(&origin);
        let mut read = match key.as_ref().and_then(|k| Doc::finished(k, &origin)) {
            Some(copy) => {
                d = copy;
                Ok(())
            }
            None => {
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
                        d.keep_finished(key);
                    }
                }
                read
            }
        };
        d.scope = Scope { file: 1 };
        if read.is_ok() && d.needs_full_eval() {
            return Ok(d);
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
            (Ok(()), None) => return Ok(d),
            (Ok(()), Some(u)) => u,
            (Err(e), None) => e,
            (Err(mut e), Some(u)) => {
                let note = format!("before this, at {}:{}: {}. What reads its unknowns after it gets no solution", u.file, u.line, u.message);
                e.hint = Some(e.hint.map_or(note.clone(), |h| format!("{h}; {note}")));
                e
            }
        };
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

    pub(super) fn load_ctx_for(&self, roots: &[NodeId]) -> Ctx {
        let mut params = self.load_params();
        for i in self.solves_read(roots) {
            if self.provide_one(i, &mut params, 0.0).is_err() {
                break;
            }
        }
        Ctx::new(0.0, params)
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
        } else if let Some(forms) = self.parsed.get(&content).cloned().or_else(|| parsed(content)) {
            self.parsed.entry(content).or_insert_with(|| forms.clone());
            forms
        } else {
            let forms: Arc<[Sexp]> =
                parse(src).map_err(|e| InkError { message: e.msg, file: name.to_string(), line: e.line, col: e.col, hint: None, called_from: Vec::new(), open: None })?.into();
            let forms = intern_parsed(content, forms);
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

    pub(super) fn run_forms(&mut self, forms: &[Sexp], base: &Path) -> R<()> {
        for f in forms {
            if !self.refused.is_empty() {
                return Ok(());
            }
            let since = self.lists.expanded();
            if let Some((outer, var, list, body)) = author::for_parts(f) {
                let (var, values) = self.at_form(f, |d| d.for_values_in(var, list, &mut d.arg_env()))?;
                for (val, text) in values {
                    let since = self.lists.expanded();
                    let made = self.at_form(f, |d| d.for_made(f, body, outer, &var, val, text))?;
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
        let (tape, ctx) = (Tape::new(&self.g, f), self.load_ctx_for(&[f]));
        let cases = ink_core::eval::undefined_cases(&tape, &ctx, &[[0.0; 3]]);
        self.undefined_at_load.borrow_mut().extend(cases.iter().map(|u| u.what));
        eval_point(&tape, &ctx, [0.0; 3])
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

    /// Whether nobody waits for this load any more, for what is long in it and asks as it goes.
    pub(super) fn nobody_waits(&self) -> impl Fn() -> bool + Sync + use<> {
        let cancel = self.canceller().cloned();
        move || cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) || ink_kernel::stop::reached()
    }

    /// What is said where wires were still to settle then.
    pub(super) fn unwaited(&mut self, at: &Sexp) -> InkError {
        let hint = "give the call a larger time limit (timeout_s); the wires that came to rest are kept for the next call";
        self.ask_now(at).err().unwrap_or_else(|| self.err_hint(at, "the call's time limit (timeout_s) passed while loading, settling these wires", Some(hint.into())))
    }

    pub(super) fn stopped(&self, at: &Sexp) -> InkError {
        let hint = "give the call a larger time limit (timeout_s); the grids sampled are cached for the next call";
        self.err_hint(at, "the call's time limit (timeout_s) passed while loading, sampling this", Some(hint.into()))
    }
}
