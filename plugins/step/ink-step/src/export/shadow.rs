//! Shadow Ink tree generation and source patching for thread overrides and exact `opening-2d`
//! verification.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::ink_cli::InkCtx;
use crate::ink_eval::{NAMED_THREADS, OpeningCall, SExpr, TRAPEZOID, ThreadRecord, parse_sexp};

/// The sources a shadow of the model substitutes for `--threads tap-drill|nominal`: each file
/// the threads came from, with the thread functions it calls (`thread-iso`) or defines (a
/// catalog's named thread) made the cylinders the export wrote.
pub(super) fn shadow_thread_patches(threads: &[ThreadRecord], mode: &str) -> Result<BTreeMap<PathBuf, String>, String> {
    let mut thread_ops: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
    for r in threads {
        let file = fs::canonicalize(&r.source_file).unwrap_or_else(|_| r.source_file.clone());
        thread_ops.entry(file).or_default().insert(r.op.clone());
    }
    let tap = mode == "tap-drill";
    let mut patches = BTreeMap::new();
    for (tf, ops_in) in &thread_ops {
        let mut src = fs::read_to_string(tf).map_err(|e| format!("read {}: {e}", tf.display()))?;
        for op in ops_in {
            src = if op == "thread-iso" {
                let override_fn = if tap { "(fn thread-iso (d p) (circle-2d (- (* 0.5 d) (* 0.5412659 p))))" } else { "(fn thread-iso (d p) (circle-2d (* 0.5 d)))" };
                inject_thread_override(&src, override_fn)
            } else if op == "pipe-profile" {
                let body = if tap { "(- (len2 x y) (- (/ d 2) (* taper z) depth))" } else { "(- (len2 x y) (- (/ d 2) (* taper z)))" };
                replace_thread_fn(&src, op, "d p angle depth taper", body)
            } else if op == TRAPEZOID.0 {
                let body = if tap { "(- (len2 x y) (* 0.5 minor))" } else { "(- (len2 x y) (* 0.5 d))" };
                replace_thread_fn(&src, op, &TRAPEZOID.2.join(" "), body)
            } else if let Some(&(_, _, k)) = NAMED_THREADS.iter().find(|(n, _, _)| n == op) {
                let body = if tap { format!("(circle-2d (- (* 0.5 d) (* {} p)))", 0.5 * k) } else { "(circle-2d (* 0.5 d))".into() };
                replace_thread_fn(&src, op, "d p", &body)
            } else {
                src
            };
        }
        patches.insert(tf.clone(), src);
    }
    Ok(patches)
}

/// Relative imports can cross search roots, but never volumes. Keep one common
/// ancestor per drive or UNC share, each in a separate part of the shadow.
fn shadow_trees(dirs: &[PathBuf], shadow_dir: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut bases = BTreeMap::new();
    for dir in dirs {
        let volume = dir.ancestors().last().unwrap();
        let base = bases.entry(volume).or_insert_with(|| dir.clone());
        while !dir.starts_with(&*base) {
            base.pop();
        }
    }
    let split = bases.len() > 1;
    bases
        .into_values()
        .enumerate()
        .map(|(i, base)| {
            let target = if split { shadow_dir.join(i.to_string()) } else { shadow_dir.to_owned() };
            (base, target)
        })
        .collect()
}

fn shadow_path(trees: &[(PathBuf, PathBuf)], path: &Path) -> Option<PathBuf> {
    trees.iter().find_map(|(base, target)| path.strip_prefix(base).ok().map(|rel| target.join(rel)))
}

fn mirror_tree_with_overrides(src_root: &Path, dst_root: &Path, overrides: &BTreeMap<PathBuf, String>) -> Result<(), String> {
    fs::create_dir_all(dst_root).map_err(|e| e.to_string())?;
    let mut real_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    real_dirs.insert(src_root.to_path_buf());
    for f in overrides.keys().filter(|f| f.starts_with(src_root)) {
        let mut cur = f.parent();
        while let Some(d) = cur {
            real_dirs.insert(d.to_path_buf());
            if d == src_root {
                break;
            }
            cur = d.parent();
        }
    }
    for dir in &real_dirs {
        let rel = dir.strip_prefix(src_root).map_err(|e| e.to_string())?;
        let dst_dir = dst_root.join(rel);
        fs::create_dir_all(&dst_dir).map_err(|e| e.to_string())?;
        let entries = fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
        for ent in entries {
            let ent = ent.map_err(|e| e.to_string())?;
            let ep = ent.path();
            let canon = fs::canonicalize(&ep).unwrap_or_else(|_| ep.clone());
            let dst_entry = dst_dir.join(ent.file_name());
            if let Some(content) = overrides.get(&canon) {
                fs::write(&dst_entry, content).map_err(|e| e.to_string())?;
            } else if real_dirs.contains(&canon) {
                // Directory aliases must lead to the patched copy, too.
                #[cfg(unix)]
                if ep != canon {
                    let target = dst_root.join(canon.strip_prefix(src_root).map_err(|e| e.to_string())?);
                    std::os::unix::fs::symlink(target, &dst_entry).map_err(|e| e.to_string())?;
                    continue;
                }
                fs::create_dir_all(&dst_entry).map_err(|e| e.to_string())?;
            } else if !dst_entry.exists() {
                #[cfg(unix)]
                {
                    let _ = std::os::unix::fs::symlink(&ep, &dst_entry);
                }
                #[cfg(not(unix))]
                {
                    if ep.is_file() {
                        let _ = fs::copy(&ep, &dst_entry);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Mirror the entire import graph so canonicalizing an intermediate module cannot
/// escape the verification tree.
pub(super) fn build_shadow(ink_path: &Path, patches: &BTreeMap<PathBuf, String>, loaded_files: &BTreeSet<PathBuf>, shadow_dir: &Path) -> Result<(PathBuf, InkCtx), String> {
    let model = fs::canonicalize(ink_path).map_err(|e| e.to_string())?;
    let mut sources = patches.clone();
    for path in loaded_files.iter().chain([&model]) {
        if !sources.contains_key(path) {
            let src = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
            sources.insert(path.clone(), src);
        }
    }

    let paths = std::env::var_os("INK_PATH").unwrap_or_default();
    let mut roots: Vec<_> = std::env::split_paths(&paths).filter(|p| !p.as_os_str().is_empty()).collect();
    let trees = shadow_roots(&sources, shadow_dir, &mut roots)?;
    let root = shadow_path(&trees, &model).ok_or("model outside shadow roots")?;
    let ink_path = std::env::join_paths(roots).map_err(|e| e.to_string())?;
    // Absolute imports would bypass the mirror, reading real helical threads
    // even when the imported file has a tap-drill override in the shadow.
    for src in sources.values_mut() {
        for (_, range, path) in imports(src).into_iter().rev() {
            let path = Path::new(&path);
            if path.is_absolute()
                && let Some(target) = shadow_path(&trees, path.canonicalize().as_deref().unwrap_or(path))
            {
                src.replace_range(range, &format!("{target:?}"));
            }
        }
    }
    for (base, target) in trees {
        mirror_tree_with_overrides(&base, &target, &sources)?;
    }
    Ok((root, InkCtx::with_ink_path(ink_path)))
}

/// Replace roots in place. Prepending only the roots STEP used would make
/// Ink skip an earlier member whenever STEP mistakenly chose a later file.
fn shadow_roots(sources: &BTreeMap<PathBuf, String>, shadow_dir: &Path, roots: &mut [PathBuf]) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let mut dirs: Vec<_> = sources.keys().filter_map(|p| p.parent().map(Path::to_owned)).collect();
    let mut mirrored = Vec::new();
    for path in roots {
        if let Ok(root) = path.canonicalize()
            && sources.keys().any(|p| p.starts_with(&root))
        {
            dirs.push(root.clone());
            mirrored.push((path, root));
        }
    }
    let trees = shadow_trees(&dirs, shadow_dir);
    for (path, root) in mirrored {
        *path = shadow_path(&trees, &root).ok_or("import directory outside shadow roots")?;
    }
    Ok(trees)
}

#[cfg(windows)]
#[test]
fn shadow_separates_volumes_and_keeps_relative_imports() {
    let model = PathBuf::from(r"C:\work\project");
    let parts = PathBuf::from(r"D:\catalog\parts");
    let trees = shadow_trees(&[model.clone(), parts.clone(), model.join("sub")], Path::new("shadow"));
    let file = shadow_path(&trees, &model.join("bolt.ink")).unwrap();
    let part = shadow_path(&trees, &parts.join("bolt.ink")).unwrap();
    assert_ne!(file, part);
    assert_eq!(shadow_path(&trees, &model.join("sub")).unwrap(), file.parent().unwrap().join("sub"));
}

#[test]
fn shadow_keeps_unloaded_roots_in_search_order() {
    let tmp = crate::verify::TempDir::new("step-shadow-order").unwrap();
    let dir = tmp.path.canonicalize().unwrap();
    let mut roots = [dir.join("early"), dir.join("late")];
    for root in &roots {
        fs::create_dir(root).unwrap();
    }
    // Simulate a replay that missed the first root. Ink must still see it first.
    let sources = BTreeMap::from([(dir.join("model.ink"), String::new()), (roots[1].join("p.ink"), String::new())]);
    shadow_roots(&sources, &dir.join("shadow"), &mut roots).unwrap();
    assert_eq!(roots, [dir.join("early"), dir.join("shadow/late")]);
}

/// Advance past a `;...` line comment or `"..."` string literal at `bytes[i]`.
fn skip_comment_or_string(bytes: &[u8], mut i: usize) -> usize {
    match bytes[i] {
        b';' => {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            i
        }
        b'"' => {
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            (i + 1).min(bytes.len())
        }
        _ => i + 1,
    }
}

/// The end (exclusive) of the balanced form opening at `bytes[start] == b'('`, skipping strings
/// and comments.
fn form_end(bytes: &[u8], start: usize) -> Option<usize> {
    let (mut i, mut depth) = (start, 0usize);
    while i < bytes.len() {
        match bytes[i] {
            b';' | b'"' => {
                i = skip_comment_or_string(bytes, i);
                continue;
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// End of each top-level import, its quoted path's byte range and its value.
fn imports(src: &str) -> Vec<(usize, std::ops::Range<usize>, String)> {
    let bytes = src.as_bytes();
    let mut imports = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b';' | b'"' => i = skip_comment_or_string(bytes, i),
            b'(' => {
                let Some(end) = form_end(bytes, i) else { break };
                let space = |mut j: usize| {
                    while j < end {
                        match bytes[j] {
                            b';' => j = skip_comment_or_string(bytes, j),
                            b if b.is_ascii_whitespace() => j += 1,
                            _ => break,
                        }
                    }
                    j
                };
                let head = space(i + 1);
                if src[head..end].starts_with("import") {
                    let start = space(head + "import".len());
                    if bytes.get(start) == Some(&b'"') {
                        let range = start..skip_comment_or_string(bytes, start);
                        if let Ok(forms) = parse_sexp(&src[range.clone()])
                            && let [SExpr::Str(path)] = forms.as_slice()
                        {
                            imports.push((end, range, path.clone()));
                        }
                    }
                }
                i = end;
            }
            _ => i += 1,
        }
    }
    imports
}

/// `src` with each `(opening-2d ...)` form recorded in `calls` replaced by the exact Ink it was
/// exported as, and how many recorded forms it could not replace (not found, or evaluated to
/// different shapes).
pub(super) fn rewrite_openings(src: &str, calls: &[&OpeningCall]) -> (String, usize) {
    let mut exact: Vec<(&SExpr, Option<&str>)> = Vec::new();
    for c in calls {
        match exact.iter_mut().find(|(f, _)| f.structural_eq(&c.form)) {
            Some((_, e)) if *e != Some(c.exact_ink.as_str()) => *e = None,
            Some(_) => {}
            None => exact.push((&c.form, Some(c.exact_ink.as_str()))),
        }
    }
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let (mut i, mut copied) = (0usize, 0usize);
    let mut replaced = vec![false; exact.len()];
    while i < bytes.len() {
        match bytes[i] {
            b';' | b'"' => i = skip_comment_or_string(bytes, i),
            b'(' if src[i + 1..].trim_start().starts_with("opening-2d") => {
                let hit = form_end(bytes, i).and_then(|end| {
                    let form = parse_sexp(&src[i..end]).ok()?.into_iter().next()?;
                    let (idx, (_, e)) = exact.iter().enumerate().find(|(_, (f, _))| f.structural_eq(&form))?;
                    Some((end, idx, (*e)?))
                });
                match hit {
                    Some((end, idx, e)) => {
                        out.push_str(&src[copied..i]);
                        out.push_str(e);
                        copied = end;
                        i = end;
                        replaced[idx] = true;
                    }
                    None => i += 1,
                }
            }
            _ => i += 1,
        }
    }
    out.push_str(&src[copied..]);
    let missed = exact.iter().enumerate().filter(|(idx, (_, e))| e.is_none() || !replaced[*idx]).count();
    (out, missed)
}

/// `src` with the body of `(fn NAME (PARAMS) ...)` replaced by `body` (the original kept under
/// another name, unread), where a line of the file starts defining it.
fn replace_thread_fn(src: &str, name: &str, params: &str, body: &str) -> String {
    let head = format!("(fn {name} ");
    let at = if src.starts_with(&head) { Some(0) } else { src.find(&format!("\n{head}")).map(|i| i + 1) };
    match at {
        Some(at) => format!("{}(fn {name} ({params}) {body})\n(fn {name}-helical-unread {}", &src[..at], &src[at + head.len()..]),
        None => src.to_string(),
    }
}

fn inject_thread_override(src: &str, override_fn: &str) -> String {
    if let Some((end, _, _)) = imports(src).into_iter().find(|(_, _, name)| name == "std") {
        format!("{}\n{override_fn}\n{}", &src[..end], &src[end..])
    } else {
        format!("{override_fn}\n{src}")
    }
}
