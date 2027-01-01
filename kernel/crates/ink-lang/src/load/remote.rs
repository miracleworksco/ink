//! The parts catalog where none is installed: each part a model names is asked of the catalog's
//! server (`INK_PARTS_URL`, ink.parts) with all it loads, and kept (`INK_CATALOG_CACHE`,
//! ~/.ink/catalog, in the folder of this Ink's catalog: `CATALOG`). Files are kept from a server, so each name is checked here (`name`).
//!
//! What is kept is in generations, folders numbered in turn: each holds parts of one state of the
//! server's catalog, whole, and a file once in it never changes. When the server's catalog does,
//! every part kept is asked again into the next generation, and one rename (`Kept::write`) makes
//! that the one read: stopped before it, all is as it was. A part the new catalog has no more
//! stays in its own generation, with its own shared files. A part reads only its own generation
//! (`files::reachable`), so none ever meets another state's shared file. A load that found another
//! generation read when it ended than when it began is loaded again (`Doc::load_origin`), so a
//! design never has parts of two.
//!
//! Asked with `curl`, as `ink buy` asks vendors: the kernel links no TLS.

use super::*;
use rayon::prelude::*;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SERVER: &str = "https://ink.parts";
/// Which of the server's catalogs this Ink reads, for parts and for search, and the folder what it sends is kept
/// in. A new one when an older Ink cannot read what the catalog says: each then has a catalog and a folder of its own.
pub const CATALOG: &str = "v2";
/// Beside the generations: which is read, what is in it, of which catalog, and (when it was
/// written) when the server last said that catalog is still its own.
const KEPT: &str = "on-demand.json";
const STAGE: &str = ".next";
/// How long what is kept is used unasked.
const FRESH: Duration = Duration::from_secs(24 * 3600);
/// How long a server that failed, or a part it has not, is not asked again.
const PAUSE: Duration = Duration::from_secs(60);
const ASKED_AT_ONCE: usize = 64;
/// The most an answer may be (the server's own is 32 MiB of text, written as JSON), and a refresh.
const ANSWER_MOST: u64 = 64 << 20;
const REFRESH_MOST: usize = 512 << 20;
const FILES_MOST: usize = 20_000;
const TEXT_MOST: usize = 16 << 20;

thread_local! {
    /// The catalog parts the file being loaded names: the first one missing brings them all.
    static AHEAD: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

static DOWN: Mutex<Option<(Instant, String)>> = Mutex::new(None);
static MISSING: Mutex<Option<HashMap<String, (Instant, String)>>> = Mutex::new(None);

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn on(name: &str) -> bool {
    matches!(var(name).as_deref(), Some("1" | "true"))
}

/// Whether a server is asked even where a catalog is installed.
pub fn asked_for() -> bool {
    on("INK_REMOTE_CATALOG")
}

/// The server asked, unless `INK_OFFLINE` or `INK_NO_REMOTE_CATALOG` says to ask none. This
/// crate's own tests ask only one they name.
pub fn catalog_server() -> Option<String> {
    if on("INK_OFFLINE") || on("INK_NO_REMOTE_CATALOG") {
        return None;
    }
    let url = var("INK_PARTS_URL").or_else(|| (!cfg!(test)).then(|| SERVER.to_string()))?;
    (url.starts_with("https://") || url.starts_with("http://")).then(|| url.trim_end_matches('/').to_string())
}

/// Where the generations are kept, made or not: its real path, as every import directory's is.
/// None where a catalog someone put there is.
pub(super) fn kept_dir() -> Option<PathBuf> {
    let dir = match var("INK_CATALOG_CACHE") {
        Some(d) => PathBuf::from(d),
        None if cfg!(test) => return None,
        None => PathBuf::from(var("HOME").or_else(|| var("USERPROFILE"))?).join(".ink").join("catalog"),
    };
    let dir = std::path::absolute(dir).ok()?;
    if dir.join("parts").exists() {
        return None;
    }
    let dir = dir.join(CATALOG);
    let made = dir.ancestors().find_map(|a| Some((a, a.canonicalize().ok()?)));
    Some(made.map_or_else(|| dir.clone(), |(a, real)| dir.strip_prefix(a).ok().filter(|r| !r.as_os_str().is_empty()).map_or_else(|| real.clone(), |r| real.join(r))))
}

/// Whether `dir` holds parts kept from a server, not an installed catalog: a few parts of the
/// catalog, which a search must not take for all of it, and maybe an older Ink's. By a link it is the same.
pub fn is_kept(dir: &Path) -> bool {
    let kept =
        |dir: &Path| dir.join(KEPT).is_file() || dir.join(CATALOG).join(KEPT).is_file() || dir.parent().is_some_and(|d| generation(d, dir).is_some() && d.join(KEPT).is_file());
    kept(dir) || dir.canonicalize().is_ok_and(|d| kept(&d)) || dir.join("parts").canonicalize().is_ok_and(|parts| parts.parent().is_some_and(kept))
}

/// The generation of `dir`, the kept parts, that `path` is in: its folder.
pub(super) fn generation(dir: &Path, path: &Path) -> Option<PathBuf> {
    let first = path.strip_prefix(dir).ok()?.components().next()?.as_os_str();
    first.to_str()?.parse::<u64>().ok().map(|_| dir.join(first))
}

/// The generation parts are found in now, of all kept.
pub(crate) fn current() -> u64 {
    kept_dir().map_or(0, |dir| Kept::read(&dir).generation)
}

/// Every generation of `dir` a load may read, as import directories: the one parts are found in,
/// those withdrawn parts are left in, and the next, which a load may make.
pub(super) fn generations(dir: &Path) -> Vec<PathBuf> {
    let kept = Kept::read(dir);
    let mut all: Vec<u64> = kept.withdrawn.values().copied().collect();
    all.sort_unstable_by(|a, b| b.cmp(a));
    all.dedup();
    let now = [kept.generation].into_iter().filter(|g| *g > 0);
    now.chain(all).chain([kept.generation + 1]).map(|g| dir.join(g.to_string())).collect()
}

/// A catalog file's name, plain on every computer: parts/, then names of no surprise.
pub(super) fn name(p: &str) -> Option<&str> {
    let plain =
        |s: &str| !s.is_empty() && !s.starts_with('.') && !s.ends_with(['.', ' ']) && !s.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) && !s.chars().any(char::is_control);
    let kind = p.ends_with(".ink") || p.ends_with(".json") || (p.ends_with(".txt") && p.rsplit('/').next()?.contains("LICENSE"));
    (kind && p.len() <= 512 && p.strip_prefix("parts/")?.split('/').all(plain)).then_some(p)
}

/// Whether `at` is kept whole: a computer that lost power may leave a file with nothing in it.
fn has(at: &Path) -> bool {
    at.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn fresh(dir: &Path) -> bool {
    dir.join(KEPT).metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age < FRESH))
}

/// Where parts are kept that a load reading them would ask the server about again. One that started past where it
/// read them (`warm::stored`) would not: it would have them as they were for good.
pub fn asks_again_of() -> Option<PathBuf> {
    kept_dir().filter(|dir| !fresh(dir) && catalog_server().is_some())
}

/// Names the catalog parts `forms`, a file's, imports, until they are named anew: gives those before.
pub(crate) fn ahead(forms: &[Sexp]) -> Vec<String> {
    let names = forms.iter().filter_map(|f| match f.list() {
        Some([h, p, ..]) if h.sym() == Some("import") => match &p.k {
            SK::Str(p) => name(p).map(str::to_string),
            _ => None,
        },
        _ => None,
    });
    let names = names.collect();
    AHEAD.with_borrow_mut(|a| std::mem::replace(a, names))
}

pub(crate) fn ahead_again(names: Vec<String>) {
    AHEAD.with_borrow_mut(|a| *a = names);
}

/// The kept file `p`, a catalog file no import directory holds, asked for if it is not kept or
/// not lately asked about. A server that does not answer leaves what is kept in use.
/// `installed`: a parts catalog is, so no server is asked, unless `INK_REMOTE_CATALOG=1`.
/// `elsewhere`: whether an import directory holds another of the file's parts, which is then not
/// asked for.
pub(super) fn find(p: &str, installed: impl FnOnce() -> bool, elsewhere: impl Fn(&str) -> bool) -> Option<PathBuf> {
    let (p, dir) = (name(p)?, kept_dir()?);
    let kept = Kept::read(&dir);
    let at = kept.find(&dir, p);
    // Before anything is asked: a refresh asks for what is named.
    if at.is_some() && !kept.names(p) {
        note(&dir, p, kept.generation);
    }
    let settled = at.is_some() && fresh(&dir);
    let server = (!settled && why(p).is_none()).then(catalog_server).flatten().filter(|_| asked_for() || !installed());
    let Some(server) = server else { return at };
    let others = AHEAD.with_borrow(|a| a.iter().filter(|q| *q != p && kept.find(&dir, q).is_none() && !elsewhere(q)).cloned().collect());
    if let Err(e) = update(&server, &dir, p, others) {
        *locked(&DOWN) = Some((Instant::now(), e));
    }
    Kept::read(&dir).find(&dir, p)
}

/// Why `p` was not got from the server, asked lately.
pub(crate) fn why(p: &str) -> Option<String> {
    let lately = |(at, e): &(Instant, String)| (at.elapsed() < PAUSE).then(|| e.clone());
    let missing = locked(&MISSING).as_ref().and_then(|m| m.get(p)).and_then(lately);
    missing.or_else(|| locked(&DOWN).as_ref().and_then(lately))
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Kept {
    catalog: String,
    /// The folder `parts` are in: none yet is 0.
    generation: u64,
    /// Each part a design names; what they load is kept too.
    parts: std::collections::BTreeSet<String>,
    /// Each part the catalog has no more, and the generation it was last in.
    withdrawn: std::collections::BTreeMap<String, u64>,
}

fn cannot(dir: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |e| format!("cannot keep parts in {}: {e}", dir.display())
}

fn lock(dir: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::create(dir.join(".lock"))
}

impl Kept {
    fn read(dir: &Path) -> Kept {
        std::fs::read(dir.join(KEPT)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Makes this what is kept, all at once. `asked`: when the server was, if not now.
    fn write(&self, dir: &Path, asked: Option<std::time::SystemTime>) -> std::io::Result<()> {
        use std::io::Write;
        let tmp = dir.join(STAGE).with_extension("json");
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        if let Some(asked) = asked {
            file.set_modified(asked)?;
        }
        file.sync_all()?;
        std::fs::rename(&tmp, dir.join(KEPT))
    }

    fn names(&self, p: &str) -> bool {
        self.parts.contains(p) || self.withdrawn.contains_key(p)
    }

    fn find(&self, dir: &Path, p: &str) -> Option<PathBuf> {
        let g = *self.withdrawn.get(p).unwrap_or(&self.generation);
        (g > 0).then(|| dir.join(g.to_string()).join(p)).filter(|at| has(at))
    }
}

/// Keeps `p`, in generation `found` as what another part loads, for itself: the next generation has
/// it too. Waits for a refresh under way, which did not ask for it: where that left it behind, it
/// is kept in `found`, as a part withdrawn is. A folder that cannot be written keeps no more parts.
fn note(dir: &Path, p: &str, found: u64) {
    let Some(_lock) = lock(dir).ok().filter(|l| l.lock().is_ok()) else { return };
    let asked = dir.join(KEPT).metadata().and_then(|m| m.modified()).ok();
    let mut kept = Kept::read(dir);
    if asked.is_none() || kept.names(p) {
        return;
    }
    if kept.find(dir, p).is_some() {
        kept.parts.insert(p.to_string());
    } else if has(&dir.join(found.to_string()).join(p)) {
        kept.withdrawn.insert(p.to_string(), found);
    }
    _ = kept.write(dir, asked);
}

/// Asks for `p`, and `others` with it. One process at a time: another's wait finds it kept.
fn update(server: &str, dir: &Path, p: &str, others: Vec<String>) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(cannot(dir))?;
    let lock = lock(dir).map_err(cannot(dir))?;
    lock.lock().map_err(cannot(dir))?;
    let mut kept = Kept::read(dir);
    let known = kept.find(dir, p).is_some();
    if known && fresh(dir) {
        return Ok(());
    }
    let mut names = vec![p.to_string()];
    names.extend(others);
    let mut got = Staged::new(dir)?;
    // Asked about a part it has: the server answers whether its catalog changed, or with the new one's.
    let same = known.then_some(kept.catalog.as_str()).filter(|c| !c.is_empty());
    if !got.ask(server, &names, same)? {
        return kept.write(dir, None).map_err(cannot(dir));
    }
    let new = kept.generation == 0 || kept.catalog != got.catalog;
    if new {
        let rest: Vec<String> = kept.parts.iter().chain(kept.withdrawn.keys()).filter(|q| !names.contains(q)).cloned().collect();
        got.ask(server, &rest, None)?;
        names.extend(rest);
    }
    let now = dir.join(kept.generation.to_string());
    got.whole((!new).then_some(&*now))?;
    let missing: HashMap<String, String> = std::mem::take(&mut got.missing).into_iter().collect();
    for q in &names {
        if !missing.contains_key(q) {
            kept.withdrawn.remove(q);
            kept.parts.insert(q.clone());
        } else if !kept.withdrawn.contains_key(q) && kept.find(dir, q).is_some() {
            // Named by a design, or only loaded by a part until now.
            kept.parts.remove(q);
            kept.withdrawn.insert(q.clone(), kept.generation);
        }
    }
    kept.catalog = got.catalog.clone();
    if new {
        kept.generation += 1;
        let next = dir.join(kept.generation.to_string());
        // Left by a refresh stopped before it was read.
        _ = std::fs::remove_dir_all(&next);
        std::fs::rename(&got.stage, &next).map_err(cannot(dir))?;
    } else {
        got.add(&now)?;
    }
    kept.write(dir, None).map_err(cannot(dir))?;
    if new {
        // The one before stays until the next: a load under way may be reading it.
        for at in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
            let n = at.file_name().and_then(|n| n.to_str()?.parse::<u64>().ok());
            if n.is_some_and(|n| n + 1 < kept.generation && !kept.withdrawn.values().any(|g| *g == n)) {
                _ = std::fs::remove_dir_all(at);
            }
        }
    }
    let mut all = locked(&MISSING);
    let all = all.get_or_insert_default();
    all.retain(|_, (at, _)| at.elapsed() < PAUSE);
    all.extend(missing.into_iter().map(|(q, why)| (q, (Instant::now(), why))));
    Ok(())
}

/// Files as they arrive, in a folder of their own until all have.
struct Staged<'a> {
    dir: &'a Path,
    stage: PathBuf,
    catalog: String,
    /// In the order they were sent: each after what it loads, so none is ever found without it.
    files: Vec<String>,
    seen: HashSet<String>,
    bytes: usize,
    missing: Vec<(String, String)>,
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.stage);
    }
}

impl<'a> Staged<'a> {
    fn new(dir: &'a Path) -> Result<Self, String> {
        let stage = dir.join(STAGE);
        _ = std::fs::remove_dir_all(&stage);
        std::fs::create_dir(&stage).map_err(cannot(dir))?;
        Ok(Staged { dir, stage, catalog: String::new(), files: Vec::new(), seen: HashSet::new(), bytes: 0, missing: Vec::new() })
    }

    /// Asks for `names`, unless the server's catalog is still `same`: whether they were sent.
    fn ask(&mut self, server: &str, names: &[String], same: Option<&str>) -> Result<bool, String> {
        let mut left: std::collections::VecDeque<&str> = names.iter().map(String::as_str).collect();
        while !left.is_empty() {
            let now: Vec<(&str, &str)> = left.drain(..left.len().min(ASKED_AT_ONCE)).map(|n| ("part", n)).collect();
            let (status, body) = get(server, "bundle", &now, same)?;
            if status == 304 && same.is_some() {
                return Ok(false);
            }
            let bad = || format!("{server} sent what is no catalog bundle");
            let body: serde_json::Value = serde_json::from_slice(&body).map_err(|_| refused(server, status, None))?;
            // All it was asked for missing is an answer too (404).
            let Some(missing) = body["missing"].as_object().filter(|_| status == 200 || status == 404) else { return Err(refused(server, status, Some(&body))) };
            self.missing.extend(missing.iter().map(|(p, why)| (p.clone(), why.as_str().unwrap_or("it has no such part").to_string())));
            let catalog = body["catalog"].as_str().filter(|c| !c.is_empty()).ok_or_else(bad)?;
            if !self.catalog.is_empty() && self.catalog != catalog {
                return Err(format!("{server}'s catalog changed as it was read: try again"));
            }
            self.catalog = catalog.to_string();
            for (path, text) in body["files"].as_object().ok_or_else(bad)? {
                let (Some(path), Some(text)) = (name(path), text.as_str().filter(|t| !t.is_empty() && t.len() <= TEXT_MOST)) else {
                    return Err(format!("{server} sent a file no catalog has: {path:?}"));
                };
                self.keep(path, text)?;
            }
            let later: Vec<&str> = body["later"].as_array().ok_or_else(bad)?.iter().filter_map(|p| p.as_str()).collect();
            let again: Vec<&str> = now.iter().map(|n| n.1).filter(|n| later.contains(n)).collect();
            if again.len() == now.len() {
                return Err(bad());
            }
            // Each is sent, refused or put off: one left out is no answer about it.
            if let Some((_, n)) = now.iter().find(|(_, n)| !self.seen.contains(*n) && !missing.contains_key(*n) && !later.contains(n)) {
                return Err(format!("{server} left {n} out of its answer"));
            }
            left.extend(again);
        }
        Ok(true)
    }

    fn keep(&mut self, path: &str, text: &str) -> Result<(), String> {
        if !self.seen.insert(path.to_string()) {
            return Ok(());
        }
        self.bytes += text.len();
        if self.seen.len() > FILES_MOST || self.bytes > REFRESH_MOST {
            return Err(format!("the catalog's server sent more than {FILES_MOST} files or {} MB for the parts kept", REFRESH_MOST >> 20));
        }
        let at = self.stage.join(path);
        at.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&at, text)).map_err(cannot(self.dir))?;
        self.files.push(path.to_string());
        Ok(())
    }

    /// Whether each file reads as what it is, and what each model loads was sent with it or is in
    /// `kept`; then all of them are on the disk, not only given to the system to write.
    fn whole(&self, kept: Option<&Path>) -> Result<(), String> {
        fn loads(form: &Sexp, out: &mut Vec<String>) {
            let Some(items) = form.list() else { return };
            if let [h, p, ..] = items
                && matches!(h.sym(), Some("import" | "read-json"))
                && let SK::Str(p) = &p.k
            {
                out.push(p.to_string());
            }
            items.iter().for_each(|f| loads(f, out));
        }
        let there = |at: &str| self.seen.contains(at) || kept.is_some_and(|k| name(at).is_some_and(|at| has(&k.join(at))));
        self.files.par_iter().try_for_each(|path| {
            let at = self.stage.join(path);
            let bytes = std::fs::read(&at).map_err(cannot(self.dir))?;
            let broken = || format!("the catalog's server sent {path} broken");
            if path.ends_with(".json") {
                serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).map_err(|_| broken())?;
            } else if path.ends_with(".ink") {
                let mut names = Vec::new();
                parse(std::str::from_utf8(&bytes).map_err(|_| broken())?).map_err(|_| broken())?.iter().for_each(|f| loads(f, &mut names));
                let beside = Path::new(path).parent().unwrap_or(Path::new(""));
                let word = |p: PathBuf| p.to_string_lossy().replace('\\', "/");
                if let Some(n) = names.iter().find(|n| *n != "std" && !there(&word(files::flat(&beside.join(n)))) && !there(n)) {
                    return Err(format!("the catalog's server sent {path} without {n}, which it loads"));
                }
            }
            std::fs::File::options().write(true).open(&at).and_then(|f| f.sync_all()).map_err(cannot(self.dir))
        })
    }

    /// Each file into generation `now`, of the same catalog. What is there already stays: another
    /// text for it would be another catalog's.
    fn add(&self, now: &Path) -> Result<(), String> {
        for path in &self.files {
            let (from, at) = (self.stage.join(path), now.join(path));
            if has(&at) {
                if std::fs::read(&at).ok() != std::fs::read(&from).ok() {
                    return Err(format!("the catalog's server sent another {path} for the same catalog"));
                }
                continue;
            }
            let folder = at.parent().unwrap_or(now);
            let put = || {
                std::fs::create_dir_all(folder)?;
                // A link someone put here leads nowhere else.
                if folder.canonicalize()? != folder {
                    return Err(std::io::Error::other("its folder is a link"));
                }
                std::fs::rename(&from, &at)
            };
            put().map_err(|e| format!("cannot write {}: {e}", at.display()))?;
        }
        Ok(())
    }
}

/// The catalog server's own answer to a search, where one is asked: its JSON, an error's too.
pub fn search_catalog_server(query: &[(&str, &str)]) -> Option<Result<serde_json::Value, String>> {
    let server = catalog_server()?;
    Some(get(&server, "search", query, None).and_then(|(status, body)| {
        let j: Option<serde_json::Value> = serde_json::from_slice(&body).ok();
        match j {
            Some(j) if matches!(status, 200 | 400) && j.is_object() => Ok(j),
            j => Err(refused(&server, status, j.as_ref())),
        }
    }))
}

fn refused(server: &str, status: u16, body: Option<&serde_json::Value>) -> String {
    if status == 404 {
        return format!("the parts service for this version of Ink is not reachable: {server} has no catalog {CATALOG}");
    }
    match body.and_then(|b| b["error"]["message"].as_str()) {
        Some(m) => format!("{server}: {m}"),
        None => format!("{server} answered {status}, not as a parts catalog does"),
    }
}

fn get(server: &str, what: &str, query: &[(&str, &str)], same: Option<&str>) -> Result<(u16, Vec<u8>), String> {
    let mut url = format!("{server}/_/catalog/{CATALOG}/{what}");
    for (i, (k, v)) in query.iter().enumerate() {
        url += &format!("{}{k}=", if i == 0 { '?' } else { '&' });
        for b in v.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => url.push(b as char),
                _ => url += &format!("%{b:02X}"),
            }
        }
    }
    let run = |zipped: bool| {
        use std::io::Read;
        let mut curl = Command::new("curl");
        // -q, first: no ~/.curlrc. No redirect is followed.
        curl.args(["-q", "-sS", "-g", "--proto", "=https,http", "--connect-timeout", "5", "--max-time", "60", "-A", "ink", "-w", "\n%{http_code}"]);
        if zipped {
            curl.arg("--compressed");
        }
        if let Some(same) = same {
            curl.arg("-H").arg(format!("If-None-Match: W/\"{same}\""));
        }
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut curl, 0x0800_0000); // CREATE_NO_WINDOW
        let mut child = curl.arg(&url).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let mut body = Vec::new();
        let read = child.stdout.take().map_or(Ok(0), |out| out.take(ANSWER_MOST + 1).read_to_end(&mut body));
        if read.is_err() || body.len() as u64 > ANSWER_MOST {
            _ = child.kill();
        }
        let mut said = String::new();
        child.stderr.take().map(|e| e.take(4096).read_to_string(&mut said));
        child.wait().map(|status| (status, body, said))
    };
    let cannot = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => format!("{server} is asked for parts with curl, which is not installed"),
        _ => format!("cannot run curl to ask {server}: {e}"),
    };
    let mut done = run(true).map_err(cannot)?;
    // A curl built with no zlib refuses the option.
    if done.0.code() == Some(2) {
        done = run(false).map_err(cannot)?;
    }
    let (status, mut body, said) = done;
    if body.len() as u64 > ANSWER_MOST {
        return Err(format!("{server} sent more than {} MB", ANSWER_MOST >> 20));
    }
    if !status.success() {
        return Err(format!("{server} did not answer ({})", said.trim()));
    }
    let end = body.iter().rposition(|b| *b == b'\n').unwrap_or(0);
    let code = std::str::from_utf8(&body[end..]).ok().and_then(|s| s.trim().parse().ok());
    body.truncate(end);
    code.map(|c| (c, body)).ok_or_else(|| format!("{server} gave no HTTP status"))
}
