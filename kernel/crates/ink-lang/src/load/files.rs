//! The files a model names: how any of them is read, and which a published project may reach.

use super::*;
use std::io::{Error, ErrorKind, Read};
use std::path::Component;
use std::time::{Duration, SystemTime};

/// The most a mesh or a font may hold, and a source or record. Parsed, text can take 130 times its
/// size (64 MiB of bare numbers took 8.5 GB): so 2 GB at most. The catalog's largest record is 2.4 MB.
const BINARY_MOST: u64 = 256 << 20;
const TEXT_MOST: u64 = 16 << 20;

/// The marker of a project that was published, or opened from where it was.
const ORIGIN: &str = ".ink/origin.json";

/// Reads a file a model names: every one is read here. Only a regular file of a sensible size,
/// asked of the file once open, so what is read is what was asked about. Opened so that a pipe
/// nobody writes to is an error, not a wait.
pub fn read_file(path: &Path) -> std::io::Result<Vec<u8>> {
    let refused = |why: String| Error::new(ErrorKind::InvalidInput, why);
    if let Some(name) = path.file_name() {
        reachable(path.parent().unwrap_or(Path::new("")), Path::new(name)).map_err(refused)?;
    }
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, if cfg!(target_os = "linux") { 0o4000 } else { 4 }); // O_NONBLOCK
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(refused(format!("it is {}, not a file", if meta.is_dir() { "a directory" } else { "a device or a pipe" })));
    }
    let binary = path.extension().is_some_and(|x| ["stl", "ttf", "otf"].iter().any(|b| x.eq_ignore_ascii_case(b)));
    let most = if binary { BINARY_MOST } else { TEXT_MOST };
    let mut bytes = Vec::with_capacity(meta.len().min(most) as usize + 1);
    // A file can grow as it is read, and some say they hold nothing.
    if meta.len() > most || file.take(most + 1).read_to_end(&mut bytes)? as u64 > most {
        return Err(refused(format!("it is over {} MiB, the most Ink reads of such a file", most >> 20)));
    }
    Ok(bytes)
}

/// What a file's record says of its contents without reading them: a file with the same stamp holds what it did.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Stamp {
    pub(crate) len: u64,
    pub(crate) modified: SystemTime,
    /// When it last changed by the system's own clock, whatever its date was set to since.
    pub(crate) changed: SystemTime,
    /// Which file it is, however its path is spelled: 0 where the system does not say.
    pub(crate) file: (u64, u64),
}

/// Only trust a stamp that predates the read by two seconds. On a coarse clock two saves can have the same
/// length and both times, even if the file was replaced and its inode reused. Compare the bytes in that case.
pub(crate) fn stamp(path: &Path, began: SystemTime) -> std::io::Result<Option<Stamp>> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Ok(None);
    }
    #[cfg(unix)]
    let (changed, file) = {
        use std::os::unix::fs::MetadataExt;
        let since = Duration::new(meta.ctime().max(0) as u64, meta.ctime_nsec().max(0) as u32);
        (SystemTime::UNIX_EPOCH.checked_add(since), (meta.dev(), meta.ino()))
    };
    #[cfg(windows)]
    let (changed, file) = (change_time(path)?, (0, 0));
    #[cfg(not(any(unix, windows)))]
    let (changed, file) = (None, (0, 0));
    let Some((changed, modified)) = changed.zip(meta.modified().ok()) else { return Ok(None) };
    let old = |t| began.duration_since(t).is_ok_and(|d| d.as_secs() >= 2);
    Ok((old(changed) && old(modified)).then_some(Stamp { len: meta.len(), modified, changed, file }))
}

/// Std does not say it yet (`windows_change_time`). None on a disk that keeps none (FAT).
#[cfg(windows)]
fn change_time(path: &Path) -> std::io::Result<Option<SystemTime>> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    /// FILE_BASIC_INFO, its times in 100 ns since 1601.
    #[repr(C)]
    #[derive(Default)]
    struct Basic {
        created: i64,
        read: i64,
        written: i64,
        changed: i64,
        attributes: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(file: *mut std::ffi::c_void, class: i32, info: *mut Basic, size: u32) -> i32;
    }
    const READ_ATTRIBUTES: u32 = 0x80;
    const TO_1970: u64 = 116_444_736_000_000_000;
    let file = std::fs::File::options().access_mode(READ_ATTRIBUTES).open(path)?;
    let mut info = Basic::default();
    // SAFETY: the handle is open while `file` lives, and `info` is the struct that class 0 fills, of the size given.
    let known = unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), 0, &mut info, size_of::<Basic>() as u32) } != 0;
    let since = (info.changed as u64).checked_sub(TO_1970).filter(|_| known && info.changed > 0);
    Ok(since.and_then(|t| SystemTime::UNIX_EPOCH.checked_add(Duration::new(t / 10_000_000, (t % 10_000_000) as u32 * 100))))
}

pub(crate) fn read_source(path: &Path) -> Option<String> {
    String::from_utf8(read_file(path).ok()?).ok()
}

/// The published project `dir` is in: the nearest folder from it up that holds `ORIGIN`, by its real path.
pub(super) fn published(dir: &Path) -> Option<Arc<Path>> {
    real_dir(here(dir))?.ancestors().find(|d| d.join(ORIGIN).symlink_metadata().is_ok()).map(Arc::from)
}

pub(super) fn here(dir: &Path) -> &Path {
    if dir.as_os_str().is_empty() { Path::new(".") } else { dir }
}

/// Whether a file of `dir` may name the file it writes as `name`, and what is read for that (a
/// family's table, a member's record): of a published project, not where one leads elsewhere.
pub(crate) fn allowed(dir: &Path, name: &str) -> Result<(), String> {
    if paths::project().is_none() && kept(dir).is_none() {
        return Ok(());
    }
    let p = Path::new(name);
    [p.to_path_buf(), p.with_extension("json"), p.with_file_name(family::INDEX)].iter().try_for_each(|p| reachable(dir, p))
}

/// Whether this load may touch `dir`/`name`: anything, unless its model is in a published project
/// (`published`). A stranger may have made that, so it reaches only what is inside its folder and
/// the import directories. Answered from the words of the path and of each link on its way, never
/// by following one: on Windows, to touch a network path is to send it the user's login.
pub(super) fn reachable(dir: &Path, name: &Path) -> Result<(), String> {
    // What a server sent reads only what it sent, whoever's model it is in.
    if let Some((kept, real)) = kept(dir) {
        let why = if rooted(name) { Some("is an absolute or network path".to_string()) } else { leaves(&kept, real, name, "catalog") };
        return why.map_or(Ok(()), |why| Err(format!("\"{}\" {why}: a part from the catalog's server reads only the catalog's files", name.display())));
    }
    let Some(project) = paths::project() else { return Ok(()) };
    let why = if rooted(name) {
        Some("is an absolute or network path".to_string())
    } else {
        match real_dir(here(dir)) {
            Some(real) if real.starts_with(&project) => leaves(&project, real, name, "project"),
            _ => {
                // An import directory above the project is there for its catalog, not all that is in it.
                let at = flat(&dir.join(name));
                let within = |d: &PathBuf| if project.starts_with(d) { at.starts_with(d.join("parts")) } else { at.starts_with(d) };
                (!import_dirs().iter().any(within)).then(|| "leads out of the parts catalog".to_string())
            }
        }
    };
    why.map_or(Ok(()), |why| Err(format!("\"{}\" {why}: a published project ({ORIGIN}) reads only what is inside its own folder and the parts catalog", name.display())))
}

/// The generation of the parts kept from a server that `dir` is in, and its real path: where it is
/// in none but among them, all of them.
fn kept(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let kept = paths::kept_dir()?;
    let real = real_dir(here(dir)).filter(|d| d.starts_with(&kept))?;
    Some((remote::generation(&kept, &real).unwrap_or(kept), real))
}

/// Absolute on any system, or a network path, whichever this one is.
fn rooted(p: &Path) -> bool {
    let p = p.as_os_str().as_encoded_bytes();
    matches!(p, [b'/' | b'\\', ..]) || matches!(p, [d, b':', ..] if d.is_ascii_alphabetic())
}

pub(super) fn flat(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => _ = out.pop(),
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// How `name`, from `at` in `project` (both real paths; `what` it is), leaves it, if it does: step by step, each link by what it says.
fn leaves(project: &Path, mut at: PathBuf, name: &Path, what: &str) -> Option<String> {
    let steps = |p: &Path| p.components().rev().map(|c| c.as_os_str().to_owned()).collect::<Vec<_>>();
    let (mut left, mut links) = (steps(name), 0);
    let mut out = format!("leads out of the {what}");
    while let Some(step) = left.pop() {
        if step == ".." {
            if at == project {
                return Some(out);
            }
            at.pop();
            continue;
        }
        at.push(&step);
        if let Ok(to) = at.read_link() {
            links += 1;
            out = format!("goes through the link {}, which leads out of the {what}", at.strip_prefix(project).unwrap_or(&at).display());
            at.pop();
            let to = match to.strip_prefix(project) {
                Ok(inside) => {
                    at = project.to_path_buf();
                    inside
                }
                Err(_) if rooted(&to) || links > 40 => return Some(out),
                Err(_) => &to,
            };
            left.extend(steps(to));
        }
    }
    None
}
