use std::path::PathBuf;

/// Whether writing to `p` would land on this process's stdout (lexical `/dev/stdout`-style
/// aliases, the same inode, or the same character device including the controlling terminal).
pub(super) fn is_stdout_path(p: &std::path::Path) -> bool {
    let norm: Vec<std::path::Component<'_>> = p.components().collect();
    let lex_stdout =
        norm == [
            std::path::Component::RootDir,
            std::path::Component::Normal("dev".as_ref()),
            std::path::Component::Normal("stdout".as_ref()),
        ] || norm
            == [
                std::path::Component::RootDir,
                std::path::Component::Normal("dev".as_ref()),
                std::path::Component::Normal("fd".as_ref()),
                std::path::Component::Normal("1".as_ref()),
            ]
            || norm
                == [
                    std::path::Component::RootDir,
                    std::path::Component::Normal("proc".as_ref()),
                    std::path::Component::Normal("self".as_ref()),
                    std::path::Component::Normal("fd".as_ref()),
                    std::path::Component::Normal("1".as_ref()),
                ];
    if lex_stdout {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        // On Linux, field 7 (`tty_nr`) in `/proc/self/stat` is the exact kernel dev_t
        // of the controlling terminal (`/dev/tty`). Resolving `/dev/tty` to `tty_nr` on
        // BOTH stdout and the target path handles every direction symmetrically:
        // stdout=/dev/pts/N + path=/dev/tty AND stdout=/dev/tty + path=/dev/pts/N.
        let ctty_rdev = std::fs::read_to_string("/proc/self/stat")
            .ok()
            .and_then(|stat| {
                stat.rsplit_once(')')
                    .and_then(|(_, tail)| tail.split_whitespace().nth(4))
                    .and_then(|s| s.parse::<u64>().ok())
            })
            .filter(|&r| r != 0);
        let tty_meta = std::fs::metadata("/dev/tty").ok();
        let is_dev_tty = |m: &std::fs::Metadata| {
            tty_meta.as_ref().is_some_and(|tm| {
                (tm.dev() == m.dev() && tm.ino() == m.ino())
                    || (tm.file_type().is_char_device()
                        && m.file_type().is_char_device()
                        && tm.rdev() == m.rdev())
            })
        };
        let null_meta = std::fs::metadata("/dev/null").ok();
        let is_dev_null = |m: &std::fs::Metadata| {
            null_meta.as_ref().is_some_and(|nm| {
                (nm.dev() == m.dev() && nm.ino() == m.ino())
                    || (nm.file_type().is_char_device()
                        && m.file_type().is_char_device()
                        && nm.rdev() == m.rdev())
            })
        };
        let effective_char_rdev = |m: &std::fs::Metadata| -> Option<u64> {
            if !m.file_type().is_char_device() {
                return None;
            }
            if is_dev_tty(m) {
                ctty_rdev.or(Some(m.rdev()))
            } else {
                Some(m.rdev())
            }
        };
        let stdout_meta =
            std::fs::metadata("/dev/fd/1").or_else(|_| std::fs::metadata("/proc/self/fd/1"));
        if let (Ok(sm), Ok(pm)) = (stdout_meta, std::fs::metadata(p)) {
            if sm.dev() == pm.dev() && sm.ino() == pm.ino() {
                return true;
            }
            // If stdout was opened via `/dev/tty` and inherited across `setsid()`
            // (`ctty_rdev` is `None`), userspace cannot identify which PTY backs it, so
            // refuse any non-`/dev/null` character device output path conservatively.
            if is_dev_tty(&sm)
                && ctty_rdev.is_none()
                && pm.file_type().is_char_device()
                && !is_dev_null(&pm)
            {
                return true;
            }
            if let (Some(sr), Some(pr)) = (effective_char_rdev(&sm), effective_char_rdev(&pm))
                && sr == pr
            {
                return true;
            }
        }
    }
    false
}

fn normalize_lexical(path: &std::path::Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn resolve_output_path(path: &std::path::Path) -> PathBuf {
    let mut cur = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    for _ in 0..40 {
        if let Ok(canon) = std::fs::canonicalize(&cur) {
            return canon;
        }
        if let Ok(target) = std::fs::read_link(&cur) {
            cur = if target.is_absolute() {
                target
            } else {
                cur.parent().map(|d| d.join(&target)).unwrap_or(target)
            };
            continue;
        }
        let mut tail = Vec::new();
        let mut probe = cur.as_path();
        while let Some(name) = probe.file_name() {
            tail.push(name.to_os_string());
            let Some(parent) = probe.parent() else {
                break;
            };
            if let Ok(canon_parent) = std::fs::canonicalize(parent) {
                let mut out = canon_parent;
                for comp in tail.into_iter().rev() {
                    out.push(comp);
                }
                return normalize_lexical(&out);
            }
            probe = parent;
        }
        break;
    }
    normalize_lexical(&cur)
}

pub(super) fn output_paths_collide(a: &std::path::Path, b: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let null_meta = std::fs::metadata("/dev/null").ok();
        let is_dev_null = |m: &std::fs::Metadata| {
            null_meta.as_ref().is_some_and(|nm| {
                (nm.dev() == m.dev() && nm.ino() == m.ino())
                    || (nm.file_type().is_char_device()
                        && m.file_type().is_char_device()
                        && nm.rdev() == m.rdev())
            })
        };
        if let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            if is_dev_null(&ma) && is_dev_null(&mb) {
                return false;
            }
            if ma.dev() == mb.dev() && ma.ino() == mb.ino() {
                return true;
            }
            if ma.file_type().is_char_device()
                && mb.file_type().is_char_device()
                && ma.rdev() == mb.rdev()
            {
                return true;
            }
        }
    }
    resolve_output_path(a) == resolve_output_path(b)
}
