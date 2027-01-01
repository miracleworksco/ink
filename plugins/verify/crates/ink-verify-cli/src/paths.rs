//! Path safety and atomic output writes: inputs and outputs never alias, and either every
//! output lands or none does.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
struct PathIdentity {
    canonical: PathBuf,
    inode: Option<(u64, u64)>,
    is_dir: bool,
}

impl PathIdentity {
    fn aliases(&self, other: &Self) -> bool {
        self.canonical == other.canonical || matches!((self.inode, other.inode), (Some(a), Some(b)) if a == b)
    }
}

fn has_trailing_separator(p: &Path) -> bool {
    let s = p.to_string_lossy();
    s.ends_with('/') || (std::path::MAIN_SEPARATOR != '/' && s.ends_with(std::path::MAIN_SEPARATOR))
}

fn resolve_path_identity(raw: &Path) -> Result<PathIdentity, String> {
    if raw.as_os_str().is_empty() {
        return Err("empty path is not allowed".into());
    }
    let abs = if raw.is_absolute() { raw.to_path_buf() } else { std::env::current_dir().map_err(|e| format!("read current dir: {e}"))?.join(raw) };

    // Walk components left-to-right in filesystem order, following both live AND dangling
    // symlinks (capped at 40 hops) before processing any following `..` or child components.
    let mut cur = PathBuf::new();
    let mut pending: Vec<PathBuf> = abs.components().map(|c| PathBuf::from(c.as_os_str())).collect();
    pending.reverse();
    let mut hops = 0usize;

    while let Some(part) = pending.pop() {
        let Some(comp) = part.components().next() else {
            continue;
        };
        match comp {
            Component::Prefix(p) => cur.push(p.as_os_str()),
            Component::RootDir => cur.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if let Ok(canon) = fs::canonicalize(&cur) {
                    cur = canon;
                }
                cur.pop();
            }
            Component::Normal(seg) => {
                cur.push(seg);
                if let Ok(canon) = fs::canonicalize(&cur) {
                    cur = canon;
                } else if let Ok(link_target) = fs::read_link(&cur) {
                    hops += 1;
                    if hops > 40 {
                        return Err(format!("symlink loop while resolving '{}'", raw.display()));
                    }
                    let expanded = if link_target.is_absolute() {
                        cur = PathBuf::new();
                        link_target
                    } else {
                        cur.pop();
                        link_target
                    };
                    let mut extra: Vec<PathBuf> = expanded.components().map(|c| PathBuf::from(c.as_os_str())).collect();
                    extra.reverse();
                    pending.extend(extra);
                }
            }
        }
    }

    let meta = fs::metadata(&cur).ok();
    let is_dir = has_trailing_separator(raw) || meta.as_ref().is_some_and(fs::Metadata::is_dir);
    #[cfg(unix)]
    let inode = {
        use std::os::unix::fs::MetadataExt;
        meta.as_ref().map(|m| (m.dev(), m.ino()))
    };
    #[cfg(not(unix))]
    let inode = None;

    Ok(PathIdentity { canonical: cur, inode, is_dir })
}

/// Reject directory targets, parent/child overlapping outputs, and any path aliasing between
/// inputs and outputs (or between outputs), including through live/dangling symlinks and hard links.
pub fn ensure_distinct_outputs(inputs: &[&Path], outputs: &[&Path]) -> Result<(), String> {
    let in_ids: Vec<(&Path, PathIdentity)> = inputs.iter().map(|&p| Ok((p, resolve_path_identity(p)?))).collect::<Result<_, String>>()?;
    let out_ids: Vec<(&Path, PathIdentity)> = outputs.iter().map(|&p| Ok((p, resolve_path_identity(p)?))).collect::<Result<_, String>>()?;

    for (out_p, out_id) in &out_ids {
        if out_id.is_dir {
            return Err(format!("output path '{}' is a directory", out_p.display()));
        }
        for (in_p, in_id) in &in_ids {
            if out_id.aliases(in_id) {
                return Err(format!("output path '{}' aliases input '{}' and would overwrite it", out_p.display(), in_p.display()));
            }
        }
    }
    for i in 0..out_ids.len() {
        for j in (i + 1)..out_ids.len() {
            if out_ids[i].1.aliases(&out_ids[j].1) {
                return Err(format!("output paths '{}' and '{}' refer to the same file", out_ids[i].0.display(), out_ids[j].0.display()));
            }
            if out_ids[i].1.canonical.starts_with(&out_ids[j].1.canonical) || out_ids[j].1.canonical.starts_with(&out_ids[i].1.canonical) {
                return Err(format!("output paths '{}' and '{}' overlap as file and parent directory", out_ids[i].0.display(), out_ids[j].0.display()));
            }
        }
    }
    Ok(())
}

/// Stage every output file in its destination directory first, re-verify distinctness after
/// creating parent directories, then atomically rename all staged files into place. Existing
/// entries (including symlinks) remain untouched if any staging or rename step fails.
pub fn write_outputs_atomically(inputs: &[&Path], writes: &[(&Path, &str)]) -> Result<(), String> {
    let dests: Vec<&Path> = writes.iter().map(|&(p, _)| p).collect();
    ensure_distinct_outputs(inputs, &dests)?;

    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(writes.len());
    let pid = std::process::id();

    for &(dest, content) in writes {
        if has_trailing_separator(dest) || dest.is_dir() {
            cleanup_temp_files(&staged);
            return Err(format!("output path '{}' is a directory", dest.display()));
        }
        let parent = match dest.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        if let Err(e) = fs::create_dir_all(parent) {
            cleanup_temp_files(&staged);
            return Err(format!("create dir '{}': {e}", parent.display()));
        }
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let fname = dest.file_name().and_then(|s| s.to_str()).unwrap_or("out");
        let tmp = parent.join(format!(".{fname}.ink-tmp-{pid}-{seq}"));
        if let Err(e) = fs::write(&tmp, content) {
            let _ = fs::remove_file(&tmp);
            cleanup_temp_files(&staged);
            return Err(format!("stage '{}': {e}", dest.display()));
        }
        staged.push((tmp, dest.to_path_buf()));
    }

    // Re-check aliases and directory conflicts now that parent directories exist.
    if let Err(e) = ensure_distinct_outputs(inputs, &dests) {
        cleanup_temp_files(&staged);
        return Err(e);
    }

    // Move any pre-existing directory entries (including symlinks) to sibling backup names so
    // rollback preserves the exact original entry type without dereferencing symlinks.
    let mut backups: Vec<(PathBuf, Option<PathBuf>)> = Vec::with_capacity(staged.len());
    for (idx, (tmp, dest)) in staged.iter().enumerate() {
        if dest.is_dir() {
            cleanup_temp_files(&staged[idx..]);
            restore_backups(&backups);
            return Err(format!("output path '{}' is a directory", dest.display()));
        }
        let backup = if fs::symlink_metadata(dest).is_ok() {
            let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let parent = dest.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            let fname = dest.file_name().and_then(|s| s.to_str()).unwrap_or("out");
            let bak = parent.join(format!(".{fname}.ink-bak-{pid}-{seq}"));
            if let Err(e) = fs::rename(dest, &bak) {
                cleanup_temp_files(&staged[idx..]);
                restore_backups(&backups);
                return Err(format!("back up '{}': {e}", dest.display()));
            }
            Some(bak)
        } else {
            None
        };
        if let Err(e) = fs::rename(tmp, dest) {
            if let Some(bak) = backup {
                let _ = fs::rename(&bak, dest);
            }
            cleanup_temp_files(&staged[idx..]);
            restore_backups(&backups);
            return Err(format!("publish '{}': {e}", dest.display()));
        }
        backups.push((dest.clone(), backup));
    }

    for (_, bak) in backups {
        if let Some(b) = bak {
            let _ = fs::remove_file(b);
        }
    }
    Ok(())
}

fn cleanup_temp_files(staged: &[(PathBuf, PathBuf)]) {
    for (tmp, _) in staged {
        let _ = fs::remove_file(tmp);
    }
}

fn restore_backups(backups: &[(PathBuf, Option<PathBuf>)]) {
    for (dest, bak) in backups.iter().rev() {
        match bak {
            Some(b) => {
                let _ = fs::rename(b, dest);
            }
            None => {
                let _ = fs::remove_file(dest);
            }
        }
    }
}
