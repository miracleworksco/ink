//! Cross-platform Windows path normalization and `.exe` executable resolution.
//!
//! Keeps `\\?\` verbatim prefixes from `std::fs::canonicalize()` out of environment variables,
//! `file://` URIs, and display strings, normalizes mixed `/` and `\` separators when joining
//! relative manifest paths, and resolves `.exe`/`.cmd`/`.bat` suffixes for Windows binaries.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

const WINDOWS_EXE_EXTS: &[&str] = &[".exe", ".cmd", ".bat", ".ps1"];
const WINDOWS_RESOLVE_EXTS: &[&str] = &[".exe", ".cmd", ".bat"];

pub use ink::lang::{clean_path, strip_verbatim_str};

fn is_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_absolute_any_platform(raw: &str) -> bool {
    raw.starts_with('/') || raw.starts_with('\\') || is_windows_drive_prefix(raw)
}

/// Canonicalizes `path` and strips any Windows `\\?\` verbatim prefix.
pub fn canonical_clean(path: &Path) -> std::io::Result<PathBuf> {
    path.canonicalize().map(|p| clean_path(&p))
}

/// Joins a relative path that may contain `/` or `\` separators onto `base`.
/// Absolute paths (Unix or Windows drive/UNC) are returned cleaned without `base`.
pub fn join_normalized(base: &Path, raw: &str) -> PathBuf {
    let cleaned_raw = strip_verbatim_str(raw.trim());
    if is_absolute_any_platform(&cleaned_raw) {
        return PathBuf::from(cleaned_raw);
    }
    let mut out = clean_path(base);
    for seg in cleaned_raw.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        out.push(seg);
    }
    out
}

/// Appends a suffix (e.g. `.exe`) to a path's filename without replacing existing dots.
pub fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = OsString::from(path.as_os_str());
    os.push(suffix);
    PathBuf::from(os)
}

fn has_windows_exe_ext(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    WINDOWS_EXE_EXTS.iter().any(|ext| lower.ends_with(ext))
}

/// Resolves an executable path relative to `base`, adding Windows executable suffixes
/// (`.exe`, `.cmd`, `.bat`) when `is_windows` is true and the bare path is absent.
pub fn resolve_executable_for_platform(base: &Path, raw: &str, is_windows: bool) -> Option<PathBuf> {
    let candidate = join_normalized(base, raw);
    if candidate.is_file() {
        return Some(candidate);
    }
    if is_windows && !has_windows_exe_ext(&candidate) {
        for ext in WINDOWS_RESOLVE_EXTS {
            let with_ext = append_suffix(&candidate, ext);
            if with_ext.is_file() {
                return Some(with_ext);
            }
        }
    }
    None
}

/// Finds an executable named `base_name` in `dirs` in priority order.
pub fn find_binary_in_dirs(dirs: &[PathBuf], base_name: &str, is_windows: bool) -> Option<PathBuf> {
    for dir in dirs {
        if let Some(found) = resolve_executable_for_platform(dir, base_name, is_windows) {
            return Some(found);
        }
    }
    None
}

/// Checks whether a Windows NTFS Mark-of-the-Web (`:Zone.Identifier`) stream exists on `path`.
/// Downloaded portable zips that have not been unblocked carry this stream and can trigger
/// SmartScreen/Defender delays or blocks on first launch.
pub fn has_windows_zone_identifier(path: &Path) -> bool {
    #[cfg(windows)]
    {
        let ads = append_suffix(path, ":Zone.Identifier");
        std::fs::metadata(ads).is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_verbatim_handles_drive_unc_and_normal_paths() {
        assert_eq!(strip_verbatim_str(r"\\?\C:\Users\Will Smith\My Apps\ink.exe"), r"C:\Users\Will Smith\My Apps\ink.exe");
        assert_eq!(strip_verbatim_str(r"\\?\c:\work\part.ink"), r"c:\work\part.ink");
        assert_eq!(strip_verbatim_str(r"\\?\UNC\fileserver\cad share\bot.ink"), r"\\fileserver\cad share\bot.ink");
        assert_eq!(strip_verbatim_str(r"\\?\unc\srv\share\a.ink"), r"\\srv\share\a.ink");
        assert_eq!(strip_verbatim_str("//?/C:/Users/Will/ink.exe"), "C:/Users/Will/ink.exe");
        assert_eq!(strip_verbatim_str("//?/UNC/srv/share/a.ink"), "//srv/share/a.ink");
        assert_eq!(strip_verbatim_str("/opt/ink/bin/ink"), "/opt/ink/bin/ink");
        assert_eq!(strip_verbatim_str("relative/path.ink"), "relative/path.ink");
        assert_eq!(strip_verbatim_str(r"\\?\C:\Users\日本語\part.ink"), r"C:\Users\日本語\part.ink");
        assert_eq!(strip_verbatim_str(r"\\?\UNC\server\share\日本語\part.ink"), r"\\server\share\日本語\part.ink");
        assert_eq!(strip_verbatim_str(r"\\?\日本語\part.ink"), r"\\?\日本語\part.ink");
        assert_eq!(strip_verbatim_str(r"\\?\a😀\part.ink"), r"\\?\a😀\part.ink");
        assert_eq!(strip_verbatim_str("//?/日本語/part.ink"), "//?/日本語/part.ink");
    }

    #[test]
    fn join_normalized_handles_spaces_and_backslashes() {
        let base = Path::new("/tmp/My Ink Plugins");
        assert_eq!(join_normalized(base, r"verify\bin\ink-verify"), PathBuf::from("/tmp/My Ink Plugins/verify/bin/ink-verify"));
        assert_eq!(join_normalized(base, "./bin/tool with spaces"), PathBuf::from("/tmp/My Ink Plugins/bin/tool with spaces"));
        assert_eq!(join_normalized(base, r"\\?\C:\Program Files\Ink\ink.exe"), PathBuf::from(r"C:\Program Files\Ink\ink.exe"));
    }

    #[test]
    fn resolve_executable_handles_windows_suffixes_and_dotted_names() {
        let dir = std::env::temp_dir().join(format!("ink-winpath-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let spaced = dir.join("My Plugins").join("verify").join("bin");
        std::fs::create_dir_all(&spaced).unwrap();
        let exe = spaced.join("ink-verify.exe");
        let dotted = spaced.join("ink.v2.exe");
        let cmd = spaced.join("ink-pcb.cmd");
        std::fs::write(&exe, "").unwrap();
        std::fs::write(&dotted, "").unwrap();
        std::fs::write(&cmd, "").unwrap();

        let root = dir.join("My Plugins");
        assert_eq!(resolve_executable_for_platform(&root, r"verify\bin\ink-verify", true), Some(exe.clone()));
        assert_eq!(resolve_executable_for_platform(&root, "verify/bin/ink-verify", true), Some(exe.clone()));
        assert_eq!(resolve_executable_for_platform(&root, "verify/bin/ink-verify.exe", true), Some(exe));
        assert_eq!(resolve_executable_for_platform(&root, "verify/bin/ink.v2", true), Some(dotted));
        assert_eq!(resolve_executable_for_platform(&root, "verify/bin/ink-pcb", true), Some(cmd));
        assert_eq!(resolve_executable_for_platform(&root, "verify/bin/ink-verify", false), None);
        assert_eq!(resolve_executable_for_platform(&root, "verify/bin/missing.exe", true), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
