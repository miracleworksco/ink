use super::*;

thread_local! {
    static LOCAL_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Within a load (`ImportDirs`): its `import_dirs`, read once, and each real path found
    /// (`canonical`), so its every import asks the file system for neither again.
    static LOADING: std::cell::RefCell<Option<Loading>> = const { std::cell::RefCell::new(None) };
}

impl Doc {
    /// A saved picture must resolve parts and renamed paths in the same catalog.
    /// Look only beside the files and in the supplied directories, even on a nested read.
    pub fn load_saved_drawing(registry: &'static Registry, path: &Path, dirs: &[PathBuf], cancel: &Arc<AtomicBool>) -> R<Doc> {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                LOCAL_ONLY.set(self.0);
            }
        }
        let _restore = Restore(LOCAL_ONLY.replace(true));
        Self::load_live_drawing(registry, path, dirs, &[], None, Some(cancel)).map_err(|(e, _)| e)
    }
}

struct Loading {
    dirs: std::rc::Rc<[PathBuf]>,
    /// A checkout supplies catalog paths only, never an implicit search root for arbitrary files.
    checkout: bool,
    /// Where catalog parts asked of a server are kept (`remote::kept_dir`).
    kept: Option<PathBuf>,
    /// The directory of the model loaded.
    model: PathBuf,
    /// `canonical` of each path asked.
    canonical: HashMap<PathBuf, PathBuf>,
    /// `real_dir` of each directory asked: none where it has no real path.
    real: HashMap<PathBuf, Option<PathBuf>>,
    project: Option<Arc<Path>>,
}

/// The published project this load's model is in (`files::published`).
pub(super) fn project() -> Option<Arc<Path>> {
    LOADING.with_borrow(|l| l.as_ref()?.project.clone())
}

/// Strips Windows extended-length verbatim prefixes (`\\?\C:\...`, `\\?\UNC\server\share`,
/// and forward-slash variants `//?/C:/...`, `//?/UNC/...`) while leaving normal paths intact.
pub fn strip_verbatim_str(raw: &str) -> String {
    let is_drive = |s: &str| {
        let b = s.as_bytes();
        b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
    };
    for (prefix, unc, out_unc) in [(r"\\?\", r"UNC\", r"\\"), ("//?/", "UNC/", "//")] {
        if let Some(rest) = raw.strip_prefix(prefix) {
            if rest.as_bytes().get(..4).is_some_and(|head| head.eq_ignore_ascii_case(unc.as_bytes()))
                && let Some(tail) = rest.get(4..)
            {
                return format!("{out_unc}{tail}");
            }
            if is_drive(rest) {
                return rest.to_string();
            }
        }
    }
    raw.to_string()
}

/// Returns `path` with any Windows `\\?\` verbatim prefix removed.
pub fn clean_path(path: &Path) -> PathBuf {
    match path.to_str() {
        Some(s) => PathBuf::from(strip_verbatim_str(s)),
        None => path.to_path_buf(),
    }
}

fn push_unique_dir(out: &mut Vec<PathBuf>, d: PathBuf, clean: bool) {
    if d.is_dir() {
        let c = d.canonicalize().unwrap_or(d);
        let c = if clean { clean_path(&c) } else { c };
        if !out.contains(&c) {
            out.push(c);
        }
    }
}

/// Where this load finds the catalog parts kept from a server, after every import directory.
pub(super) fn kept_dir() -> Option<PathBuf> {
    if LOCAL_ONLY.get() {
        return None;
    }
    LOADING.with_borrow(|l| l.as_ref().map(|l| l.kept.clone())).unwrap_or_else(remote::kept_dir)
}

/// Directories imports may resolve against for a file or project directory `path`:
/// `import_dirs()` (`INK_PATH` or auto-discovered catalog roots) first, then ancestor
/// directories holding a `parts/` or `catalog/parts/` catalog.
pub fn import_dirs_for(path: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for d in installed_import_dirs() {
        push_unique_dir(&mut dirs, d, true);
    }
    let start = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
    for a in start.ancestors() {
        if a.join("parts").is_dir() {
            push_unique_dir(&mut dirs, a.to_path_buf(), true);
        }
        if a.join("catalog").join("parts").is_dir() {
            push_unique_dir(&mut dirs, a.join("catalog"), true);
        }
    }
    dirs.extend(kept_import_dirs().iter().map(|d| clean_path(d)));
    dirs
}

/// Counts `.ink` files beneath `root`, stopping after scanning `limit` directory entries.
/// Returns `(count, truncated)`.
pub fn count_ink_files_bounded(root: &Path, limit: usize) -> (usize, bool) {
    let mut stack = vec![root.to_path_buf()];
    let mut count = 0usize;
    let mut scanned = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            scanned += 1;
            if scanned > limit {
                return (count, true);
            }
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                if !entry.file_name().to_string_lossy().starts_with('.') {
                    stack.push(path);
                }
            } else if ft.is_file() && path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ink")) {
                count += 1;
            }
        }
    }
    (count, false)
}

/// Auto-discovered default catalog directories used when `INK_PATH` is unset or empty:
/// 1. `~/.ink/plugins/parts/catalog-dir` (reading the path stored inside if it is an existing
///    directory, skipped when `INK_NO_PLUGINS=1|true` so isolated runs ignore installed plugins);
/// 2. Sibling `catalog/` next to the running binary (or `../catalog/` when the binary lives in
///    `bin/`), when it holds a `parts/` subdirectory.
pub fn default_catalog_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let no_plugins = matches!(std::env::var("INK_NO_PLUGINS").as_deref(), Ok("1" | "true"));
    if !no_plugins && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).filter(|h| !h.is_empty()) {
        let marker = Path::new(&home).join(".ink").join("plugins").join("parts").join("catalog-dir");
        if let Ok(raw) = std::fs::read_to_string(&marker) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                push_unique_dir(&mut out, PathBuf::from(trimmed), false);
            }
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for cand in [dir.join("catalog"), dir.parent().map(|p| p.join("catalog")).unwrap_or_default()] {
            if !cand.as_os_str().is_empty() && cand.join("parts").is_dir() {
                push_unique_dir(&mut out, cand, false);
            }
        }
    }
    out
}

/// The directories imports are read from, in order: those installed here, then where catalog parts
/// asked of a server are kept. Not all of those are made yet: the next load may make one.
pub fn import_dirs() -> Vec<PathBuf> {
    installed_import_dirs().into_iter().chain(kept_import_dirs()).collect()
}

/// `import_dirs` less the parts kept from a server: where a whole catalog may be.
pub fn installed_import_dirs() -> Vec<PathBuf> {
    with_import_dirs(|d| d.to_vec())
}

/// What decides where `file`'s imports are found besides the files that are there: the folders looked in, those of the
/// parts kept from a server and that server (a later state of its catalog is another folder, and changes no file), and
/// the published project the file may not reach out of.
pub fn imports_rest_on(file: &Path) -> u128 {
    let mut fp = crate::graph::Fingerprint::default();
    let project = files::published(files::here(file.parent().unwrap_or(file)));
    for dirs in [import_dirs_for(file), kept_import_dirs(), project.iter().map(|p| p.to_path_buf()).collect()] {
        fp.word(dirs.len() as u64);
        dirs.iter().for_each(|d| _ = fp.str(&d.to_string_lossy()));
    }
    fp.str(&catalog_server().unwrap_or_default()).word(remote::asked_for() as u64);
    fp.value()
}

fn kept_import_dirs() -> Vec<PathBuf> {
    kept_dir().filter(|d| remote::is_kept(d) || catalog_server().is_some()).map_or_else(Vec::new, |d| remote::generations(&d))
}

/// The parts catalog `dir` is in the checkout or project of: a parts/, or catalog/parts/, in it or a
/// folder above it, with the catalog's notice. Without that, a parts/ may be a project's own.
pub fn catalog_above(dir: &Path) -> Option<PathBuf> {
    let dir = dir.canonicalize().ok()?;
    let all = dir.ancestors().flat_map(|a| [a.to_path_buf(), a.join("catalog")]);
    all.filter(|d| !remote::is_kept(d)).find(|d| d.join("parts").join(crate::old_names::NOTICE).is_file())
}

/// Whether this `parts` is the catalog's, a whole one with its notice or one kept from a server, and not a project's own.
pub(crate) fn is_catalog(parts: &Path) -> bool {
    let kept = || parts.parent().is_some_and(|d| kept_import_dirs().iter().any(|k| canonical(k) == canonical(d)));
    parts.join(crate::old_names::NOTICE).is_file() || kept()
}

/// Whether a parts catalog is installed: a directory of the load's holds a parts/ with something in
/// it, as `ink parts` finds one, or the model is in the checkout of one (`catalog_above`). A folder
/// the model itself is in is no catalog otherwise.
fn catalog_installed() -> bool {
    let model = LOADING.with_borrow(|l| l.as_ref().and_then(|l| l.model.canonicalize().ok()));
    model.as_ref().is_some_and(|m| catalog_above(m).is_some())
        || with_import_dirs(|dirs| {
            let own = |d: &PathBuf| model.as_ref().is_some_and(|m| m.starts_with(d));
            dirs.iter().any(|d| !own(d) && d.join("parts").read_dir().is_ok_and(|mut d| d.next().is_some()))
        })
}

/// `installed_import_dirs`, read once a load.
fn with_import_dirs<T>(f: impl FnOnce(&[PathBuf]) -> T) -> T {
    match LOADING.with_borrow(|l| l.as_ref().map(|l| l.dirs.clone())) {
        Some(dirs) => f(&dirs),
        None => f(&read_import_dirs()),
    }
}

fn read_import_dirs() -> Vec<PathBuf> {
    if LOCAL_ONLY.get() {
        return Vec::new();
    }
    let dirs = std::env::var_os("INK_PATH").unwrap_or_default();
    // Kept parts come last, and only once lately asked about, wherever else they are named.
    let mut ink_path: Vec<PathBuf> = std::env::split_paths(&dirs).filter(|d| !d.as_os_str().is_empty() && !remote::is_kept(d)).map(|d| d.canonicalize().unwrap_or(d)).collect();
    if ink_path.is_empty() {
        ink_path = default_catalog_dirs();
    }
    ink_path
}

pub(crate) struct ImportDirs(Option<Loading>);

impl ImportDirs {
    pub(crate) fn set(dirs: &[PathBuf], project: Option<&Arc<Path>>, model: &Path) -> Self {
        let kept = if LOCAL_ONLY.get() { None } else { remote::kept_dir() };
        let of_kept = |d: &Path| remote::is_kept(d) || kept.as_ref().is_some_and(|k| remote::generation(k, d).is_some());
        let mut dirs: Vec<_> =
            dirs.iter().filter(|d| !d.as_os_str().is_empty()).map(|d| d.canonicalize().unwrap_or_else(|_| d.clone())).filter(|d| !of_kept(d)).chain(read_import_dirs()).collect();
        let model = files::here(model).to_path_buf();
        let checkout = dirs.is_empty() && project.is_none() && !LOCAL_ONLY.get();
        if checkout {
            dirs.extend(catalog_above(&model));
        }
        let loading = Loading { dirs: dirs.into(), checkout, kept, model, canonical: HashMap::new(), real: HashMap::new(), project: project.cloned() };
        Self(LOADING.replace(Some(loading)))
    }
}

impl Drop for ImportDirs {
    fn drop(&mut self) {
        LOADING.set(self.0.take());
    }
}

pub(crate) fn canonical(path: &Path) -> PathBuf {
    if let Some(real) = LOADING.with_borrow(|l| l.as_ref().and_then(|l| l.canonical.get(path).cloned())) {
        return real;
    }
    let real = path.canonicalize().unwrap_or_else(|_| {
        let dir = path.parent().map(|d| if d.as_os_str().is_empty() { Path::new(".") } else { d });
        dir.and_then(real_dir).zip(path.file_name()).map_or_else(|| path.to_path_buf(), |(d, n)| d.join(n))
    });
    LOADING.with_borrow_mut(|l| l.as_mut().map(|l| l.canonical.insert(path.to_path_buf(), real.clone())));
    real
}

/// A directory's real path, if it has one: as `canonicalize`, kept a load.
pub(crate) fn real_dir(dir: &Path) -> Option<PathBuf> {
    match LOADING.with_borrow(|l| l.as_ref().map(|l| l.real.get(dir).cloned())) {
        Some(Some(real)) => real,
        Some(None) => {
            let real = dir.canonicalize().ok();
            LOADING.with_borrow_mut(|l| l.as_mut().map(|l| l.real.insert(dir.to_path_buf(), real.clone())));
            real
        }
        None => dir.canonicalize().ok(),
    }
}

/// Where a file of `base` reads the file a model writes as `p`: beside it, else in the first import
/// directory holding it, a part of a family or its record too, else as the catalog's server has it
/// (`remote::find`); and each place tried before.
pub fn import_path(base: &Path, p: &str) -> (PathBuf, Vec<PathBuf>) {
    resolve(base, p, !LOCAL_ONLY.get())
}

pub(super) fn resolve(base: &Path, p: &str, fetch: bool) -> (PathBuf, Vec<PathBuf>) {
    let member = |f: &Path| if f.extension().is_some_and(|x| x == "json") { family::has_member(&f.with_extension("ink")) } else { family::has_member(f) };
    let there = |f: &Path| f.exists() || !matches!(member(f), Ok(false));
    let beside = base.join(p);
    if there(&beside) || Path::new(p).is_absolute() {
        return (beside, vec![]);
    }
    let mut tried = vec![beside.clone()];
    // A part kept from a server is of one state of its catalog, and reads that.
    if p.starts_with("parts/")
        && let Some(f) = kept_dir().and_then(|k| remote::generation(&k, base)).map(|g| g.join(p)).filter(|f| there(f))
    {
        return (f, tried);
    }
    for f in in_import_dirs(p) {
        if there(&f) {
            return (f, tried);
        }
        tried.push(f);
    }
    let elsewhere = |q: &str| there(&base.join(q)) || in_import_dirs(q).iter().any(|f| there(f));
    if fetch && let Some(f) = remote::find(p, catalog_installed, elsewhere) {
        return (f, tried);
    }
    if p.starts_with("parts/") {
        tried.extend(kept_dir().iter().flat_map(|d| remote::generations(d)).map(|d| d.join(p)));
    }
    tried.remove(0);
    (beside, tried)
}

/// `p` in each import directory the load may read it from.
pub(crate) fn in_import_dirs(p: &str) -> Vec<PathBuf> {
    if LOADING.with_borrow(|l| l.as_ref().is_some_and(|l| l.checkout)) && remote::name(p).is_none() {
        return Vec::new();
    }
    with_import_dirs(|d| d.iter().filter(|d| files::reachable(d, Path::new(p)).is_ok()).map(|d| d.join(p)).collect())
}

/// `path` below an import directory, the first holding it, written with `/`.
fn under_import_dirs(path: &Path) -> Option<String> {
    let cleaned = clean_path(path);
    let kept = kept_dir().and_then(|k| remote::generation(&k, path).or_else(|| remote::generation(&clean_path(&k), &cleaned)));
    with_import_dirs(|dirs| {
        dirs.iter()
            .chain(&kept)
            .find_map(|d| path.strip_prefix(d).ok().or_else(|| cleaned.strip_prefix(clean_path(d)).ok()).filter(|r| !r.as_os_str().is_empty()))
            .map(|r| r.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"))
    })
}

pub(crate) fn source_name(path: &Path) -> String {
    requested_name(&canonical(path))
}

/// The same name before following links, including a link to an entire directory.
pub(super) fn requested_name(path: &Path) -> String {
    match under_import_dirs(path) {
        Some(r) => format!("imp:{r}"),
        None => format!("raw:{}", path.display()),
    }
}

pub fn shown(path: &Path) -> String {
    // Canonicalize only the parent: a file symlink stays in its directory and a virtual family member (`POL-1997.ink`) resolves.
    let real = path
        .file_name()
        .and_then(|name| {
            let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
            real_dir(dir).map(|d| d.join(name))
        })
        .unwrap_or_else(|| path.canonicalize().unwrap_or_else(|_| path.to_path_buf()));
    // Backslashes start escapes in a model.
    under_import_dirs(&real).unwrap_or_else(|| clean_path(path).display().to_string())
}

pub(crate) fn not_read(path: &Path, e: &std::io::Error) -> String {
    let index = path.with_file_name(family::INDEX);
    match family::read_index(path.parent().unwrap_or(Path::new(""))) {
        Ok(Some(_)) if e.kind() == std::io::ErrorKind::NotFound && path.extension().is_some_and(|x| x == "ink") => {
            format!("cannot read {}: no such file, and {} names no member {}", shown(path), shown(&index), path.file_stem().unwrap_or_default().to_string_lossy())
        }
        _ => format!("cannot read {}: {e}", shown(path)),
    }
}

pub(crate) fn index_read(index: &Path) -> (PathBuf, Option<u128>) {
    (index.to_path_buf(), read_file(index).ok().map(|b| Doc::content_key(&b)))
}

pub(crate) fn sibling(path: &Path, written: &str) -> Option<String> {
    let label = match written.trim_end_matches('/') {
        "" if written.starts_with('/') => "/",
        s => s,
    };
    if path.is_dir() {
        let mut inks: Vec<String> = std::fs::read_dir(path)
            .ok()?
            .filter_map(|e| {
                let e = e.ok()?;
                let name = e.file_name().into_string().ok()?;
                (name.ends_with(".ink") && std::fs::metadata(e.path()).ok().is_some_and(|m| m.is_file())).then_some(name)
            })
            .collect();
        inks.sort();
        let such = inks.iter().take(3).map(|n| if label == "/" { format!("\"/{n}\"") } else { format!("\"{label}/{n}\"") }).collect::<Vec<_>>().join(", ");
        return Some(match inks.len() {
            0 => format!("{label} is a directory, with no .ink file in it: name a model file"),
            n => format!("{label} is a directory: name a model file in it ({n} .ink: {such}{})", if n > 3 { ", ..." } else { "" }),
        });
    }
    let name = path.file_name()?.to_str()?;
    let mut names: Vec<String> = std::fs::read_dir(path.parent()?).ok()?.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
    if let Ok(Some((fams, _))) = family::read_index(path.parent()?) {
        names.extend(fams.names().into_iter().map(|n| format!("{n}.ink")));
    }
    let found = near(name, names.iter().map(String::as_str).filter(|n| *n != name)).into_iter().next()?;
    let dir = label.rsplit_once('/').map_or(String::new(), |(d, _)| format!("{d}/"));
    Some(format!("did you mean \"{dir}{found}\"?"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_verbatim_handles_drive_unc_and_multibyte_utf8_without_panicking() {
        assert_eq!(strip_verbatim_str(r"\\?\C:\Users\Alice\part.ink"), r"C:\Users\Alice\part.ink");
        assert_eq!(strip_verbatim_str(r"\\?\C:\Users\日本語\part.ink"), r"C:\Users\日本語\part.ink");
        assert_eq!(strip_verbatim_str(r"\\?\UNC\server\share\part.ink"), r"\\server\share\part.ink");
        assert_eq!(strip_verbatim_str(r"\\?\unc\server\share\日本語\part.ink"), r"\\server\share\日本語\part.ink");
        assert_eq!(strip_verbatim_str("//?/C:/Users/日本語/part.ink"), "C:/Users/日本語/part.ink");
        assert_eq!(strip_verbatim_str("//?/UNC/server/share/日本語/part.ink"), "//server/share/日本語/part.ink");

        // Multi-byte UTF-8 where byte index 4 after `\\?\` or `//?/` falls inside a code point.
        assert_eq!(strip_verbatim_str(r"\\?\日本語\part.ink"), r"\\?\日本語\part.ink");
        assert_eq!(strip_verbatim_str(r"\\?\a😀\part.ink"), r"\\?\a😀\part.ink");
        assert_eq!(strip_verbatim_str(r"\\?\aéé\part.ink"), r"\\?\aéé\part.ink");
        assert_eq!(strip_verbatim_str("//?/日本語/part.ink"), "//?/日本語/part.ink");
        assert_eq!(strip_verbatim_str("//?/a😀/part.ink"), "//?/a😀/part.ink");

        // `shown` strips verbatim prefixes and never panics on non-ASCII verbatim paths.
        assert_eq!(shown(Path::new(r"\\?\C:\Users\日本語\missing.ink")), r"C:\Users\日本語\missing.ink");
        assert_eq!(shown(Path::new(r"\\?\UNC\server\share\missing.ink")), r"\\server\share\missing.ink");
        assert_eq!(shown(Path::new(r"\\?\日本語\missing.ink")), r"\\?\日本語\missing.ink");
    }
}
