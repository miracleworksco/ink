//! Catalog discovery and part counts.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ink::lang::{count_ink_files_bounded, family};
use ink::sexp::Sexp;
use rayon::prelude::*;
use serde_json::{Value as J, json};

use super::{CheckResult, CheckStatus, DoctorEnv};
use crate::winpath;

const MAX_CATALOG_SCAN_ENTRIES: usize = 50_000;

/// Reports the catalog `ink parts` searches and imports read, found as `ink::lang::import_dirs`
/// finds it: `INK_PATH`'s directories when it names any, else the plugin's `catalog-dir` marker and
/// a `catalog/` with a `parts/` beside the binary. The catalog is the first of those holding a
/// non-empty `parts/` (`ink parts`'s rule, and what `(import "parts/...")` reads). A catalog
/// elsewhere on disk resolves for neither, so it is named with the `INK_PATH` that would reach it.
pub(super) fn check_catalog(env: &DoctorEnv, exe_dir: Option<&Path>) -> CheckResult {
    let entries: Vec<PathBuf> = env.ink_path.iter().flat_map(std::env::split_paths).filter(|p| !p.as_os_str().is_empty()).map(|p| winpath::clean_path(&p)).collect();
    let (dirs, missing): (Vec<PathBuf>, Vec<PathBuf>) =
        if entries.is_empty() { (default_catalog_dirs(env, exe_dir), Vec::new()) } else { entries.iter().cloned().partition(|p| p.is_dir()) };
    // An INK_PATH directory inside a catalog's parts/: imports read parts/ beneath it, so the
    // catalog is the directory holding that parts/.
    let misset: Vec<(&PathBuf, PathBuf)> = dirs
        .iter()
        .filter(|d| !d.join("parts").is_dir())
        .filter_map(|d| Some((d, d.ancestors().find(|a| a.file_name().is_some_and(|n| n == "parts"))?.parent()?.to_path_buf())))
        .collect();
    let catalog = dirs.iter().find(|d| has_parts(d));

    let mut details = json!({
        "import_dirs": dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>(),
        "missing_ink_path_entries": missing.iter().map(|d| d.display().to_string()).collect::<Vec<_>>(),
        "path": catalog.map(|d| d.display().to_string()),
        "part_count": 0,
        "truncated": false,
    });
    let found = catalog.map(|dir| {
        let (count, standalone, virt, truncated) = count_catalog_parts(&dir.join("parts"));
        details["part_count"] = json!(count);
        details["truncated"] = json!(truncated);
        if virt > 0 {
            details["parts_standalone"] = json!(standalone);
            details["parts_virtual"] = json!(virt);
        }
        let breakdown = if virt > 0 { format!(" ({standalone} standalone, {virt} virtual)") } else { String::new() };
        (dir, count, format!("{count}{} parts in {}{breakdown}", if truncated { "+" } else { "" }, dir.display()))
    });

    let (status, summary, fix) = if let Some((d, root)) = misset.first() {
        let fixed: Vec<PathBuf> = dirs.iter().map(|e| misset.iter().find(|(m, _)| *m == e).map_or_else(|| e.clone(), |(_, r)| r.clone())).collect();
        let summary = format!(
            "INK_PATH names {}, inside the catalog's parts/; imports and `ink parts` read parts/ beneath an INK_PATH directory, so the catalog's is {}",
            d.display(),
            root.display()
        );
        let status = if found.is_some() { CheckStatus::Warn } else { CheckStatus::Fail };
        (status, summary, Some(export_ink_path(env, &fixed)))
    } else if let Some((_, count, summary)) = found {
        if count == 0 {
            (CheckStatus::Warn, format!("{summary}: its parts/ holds no .ink parts"), Some("Set INK_PATH to a populated Ink catalog directory (the one holding parts/)".into()))
        } else {
            (CheckStatus::Pass, summary, None)
        }
    } else if let Some(server) = env.catalog_server.as_ref().filter(|_| ink::lang::catalog_server_asked_for() || ink::lang::catalog_above(&env.cwd).is_none()) {
        details["server"] = json!(server);
        (
            CheckStatus::Pass,
            format!("none installed: each part is asked of {server} (catalog {}) when a model or a search first names it, then kept", ink::lang::SERVED_CATALOG),
            None,
        )
    } else if let Some((dir, reach)) = unreachable_catalog(env) {
        let summary = format!("a catalog at {} is not on INK_PATH: `ink parts` cannot search it{reach}", dir.display());
        (CheckStatus::Warn, summary, Some(export_ink_path(env, &[dirs.as_slice(), &[dir]].concat())))
    } else if !dirs.is_empty() {
        // INK_PATH names libraries of a model's own: imports read them, but no parts/ catalog.
        let (count, truncated) = dirs.iter().map(|d| count_ink_files_bounded(d, MAX_CATALOG_SCAN_ENTRIES)).fold((0, false), |a, b| (a.0 + b.0, a.1 || b.1));
        let summary = format!("no parts/ catalog on INK_PATH ({count}{} .ink files in {}): `ink parts` has none to search", if truncated { "+" } else { "" }, dirs[0].display());
        let fix = Some("Set INK_PATH to an Ink catalog directory (the one holding parts/)".to_string());
        if count == 0 || env.bundled { (CheckStatus::Warn, summary, fix) } else { (CheckStatus::Pass, summary, None) }
    } else if env.bundled {
        (CheckStatus::Warn, "no Ink part catalog discovered".into(), Some("Set INK_PATH to your Ink catalog directory (the one holding parts/)".into()))
    } else {
        (CheckStatus::Pass, "none (optional: INK_PATH names part libraries a model can import)".into(), None)
    };
    let (status, summary, fix) = match missing.first() {
        Some(m) if status == CheckStatus::Pass => {
            (CheckStatus::Warn, format!("{summary} ({} missing INK_PATH entry)", missing.len()), Some(format!("Remove nonexistent INK_PATH entry: {}", m.display())))
        }
        _ => (status, summary, fix),
    };
    CheckResult { id: "catalog", name: "catalog", status, summary, fix, details }
}

/// A non-empty `parts/` beneath `dir`: what `ink parts` takes for a catalog. Parts kept from a
/// server are not one.
fn has_parts(dir: &Path) -> bool {
    !ink::lang::is_kept_catalog(dir) && dir.join("parts").read_dir().is_ok_and(|mut d| d.next().is_some())
}

/// `ink::lang::default_catalog_dirs`, read from `env`: what imports and `ink parts` read when
/// `INK_PATH` names no directory.
fn default_catalog_dirs(env: &DoctorEnv, exe_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if !env.ink_no_plugins
        && let Some(h) = &env.home_dir
        && let Ok(raw) = std::fs::read_to_string(h.join(".ink").join("plugins").join("parts").join("catalog-dir"))
        && !raw.trim().is_empty()
    {
        out.push(winpath::clean_path(Path::new(raw.trim())));
    }
    if let Some(d) = exe_dir {
        out.extend([Some(d.join("catalog")), d.parent().map(|p| p.join("catalog"))].into_iter().flatten().filter(|c| c.join("parts").is_dir()));
    }
    out.retain(|d| d.is_dir());
    out.dedup();
    out
}

/// A catalog on disk that neither imports nor `ink parts` read by default: `~/.ink/catalog`, or a
/// `catalog/` (or a `catalog/` in its `ink/`) in the working directory or an ancestor, from which only a model
/// beneath that directory imports. Returns its directory and, for the latter, whose imports it serves.
fn unreachable_catalog(env: &DoctorEnv) -> Option<(PathBuf, String)> {
    let home = env.home_dir.iter().map(|h| (h.join(".ink").join("catalog"), None));
    let near = env.cwd.ancestors().flat_map(|a| [(a.join("catalog"), Some(a.to_path_buf())), (a.join("ink").join("catalog"), Some(a.join("ink")))]);
    let (dir, scope) = home.chain(near).find(|(d, _)| has_parts(d))?;
    let reach = scope.map_or_else(String::new, |s| format!(", and only models under {} import from it", s.display()));
    Some((dir, reach))
}

/// The shell line that sets `INK_PATH` to `dirs`.
fn export_ink_path(env: &DoctorEnv, dirs: &[PathBuf]) -> String {
    let joined = std::env::join_paths(dirs).unwrap_or_else(|_| dirs[0].as_os_str().to_owned());
    let v = joined.to_string_lossy();
    if env.is_windows {
        format!("$env:INK_PATH = \"{v}\"")
    } else if v.chars().all(|c| c.is_ascii_alphanumeric() || "/._-:+,@".contains(c)) {
        format!("export INK_PATH={v}")
    } else {
        format!("export INK_PATH='{}'", v.replace('\'', "'\\''"))
    }
}

fn in_catalog_dir(name: &str) -> bool {
    !name.starts_with('.') && name != "selftest" && name != "__pycache__"
}

fn defines_part(forms: &[Sexp]) -> bool {
    forms.iter().any(|f| match f.head_args() {
        Some(("body" | "assembly", [n, ..])) => n.list().and_then(|l| l.first()).unwrap_or(n).sym().is_some(),
        Some(("for", [_, _, made @ ..])) => defines_part(made),
        _ => false,
    })
}

fn file_defines_part(path: &Path) -> bool {
    std::fs::read_to_string(path).ok().and_then(|src| ink::sexp::parse(&src).ok()).is_some_and(|forms| defines_part(&forms))
}

fn read_held_terms(parts_root: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(parts_root.join("held.json")) else { return Vec::new() };
    let Ok(j) = serde_json::from_str::<J>(&text) else { return Vec::new() };
    j["held"].as_array().into_iter().flatten().filter_map(|h| h["terms"].as_str().map(|u| format!("\"{u}\""))).collect()
}

fn held_source_ids(dir: &Path, held: &[String]) -> HashSet<String> {
    if held.is_empty() {
        return HashSet::new();
    }
    let Ok(text) = std::fs::read_to_string(dir.join("sources.json")) else { return HashSet::new() };
    if !held.iter().any(|u| text.contains(u.as_str())) {
        return HashSet::new();
    }
    let Ok(J::Object(map)) = serde_json::from_str::<J>(&text) else { return HashSet::new() };
    map.into_iter()
        .filter(|(_, v)| {
            let s = v.to_string();
            held.iter().any(|u| s.contains(u.as_str()))
        })
        .map(|(k, _)| k)
        .collect()
}

fn json_cites_held_source(v: &J, ids: &HashSet<String>) -> bool {
    if ids.is_empty() {
        return false;
    }
    match v {
        J::Object(m) => m.iter().any(|(k, x)| {
            if k == "source" && x.as_str().is_some_and(|s| ids.contains(s)) {
                return true;
            }
            if k == "sources"
                && let J::Array(items) = x
                && items.iter().any(|i| i.as_str().is_some_and(|s| ids.contains(s)))
            {
                return true;
            }
            json_cites_held_source(x, ids)
        }),
        J::Array(xs) => xs.iter().any(|x| json_cites_held_source(x, ids)),
        _ => false,
    }
}

fn record_is_held(record: &J, raw: Option<&str>, held: &[String], held_ids: &HashSet<String>) -> bool {
    if held.is_empty() {
        return false;
    }
    if json_cites_held_source(record, held_ids) {
        return true;
    }
    match raw {
        Some(s) => held.iter().any(|u| s.contains(u.as_str())),
        None => {
            let s = record.to_string();
            held.iter().any(|u| s.contains(u.as_str()))
        }
    }
}

fn count_indexed_in_dir(dir: &Path, held: &[String]) -> (usize, usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return (0, 0) };
    let mut subdirs = Vec::new();
    let mut standalone_paths = Vec::new();
    let mut has_families = false;
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(name_str) = name.to_str() else { continue };
        if !in_catalog_dir(name_str) {
            continue;
        }
        let p = e.path();
        if p.is_dir() {
            subdirs.push(p);
        } else if name_str == family::INDEX {
            has_families = true;
        } else if p.extension().is_some_and(|x| x == "ink") && p.with_extension("json").is_file() {
            standalone_paths.push(p);
        }
    }
    let held_ids = if !standalone_paths.is_empty() || has_families { held_source_ids(dir, held) } else { HashSet::new() };
    let mut standalone = 0usize;
    for p in standalone_paths {
        if !file_defines_part(&p) {
            continue;
        }
        if !held.is_empty()
            && let Ok(raw) = std::fs::read_to_string(p.with_extension("json"))
            && let Ok(rec) = serde_json::from_str::<J>(&raw)
            && record_is_held(&rec, Some(&raw), held, &held_ids)
        {
            continue;
        }
        standalone += 1;
    }
    let mut virt = 0usize;
    if has_families
        && let Ok(text) = std::fs::read_to_string(dir.join(family::INDEX))
        && let Ok(table) = serde_json::from_str::<J>(&text)
        && let Ok(fams) = family::families(&table)
    {
        for (fam_stem, members) in &fams.list {
            let template = dir.join(format!("{fam_stem}.ink"));
            if !file_defines_part(&template) {
                continue;
            }
            for (member_name, rec) in &members.list {
                if dir.join(format!("{member_name}.ink")).exists() || dir.join(format!("{member_name}.json")).exists() {
                    continue;
                }
                if record_is_held(rec, None, held, &held_ids) {
                    continue;
                }
                virt += 1;
            }
        }
    }
    for sub in subdirs {
        let (s, v) = count_indexed_in_dir(&sub, held);
        standalone += s;
        virt += v;
    }
    (standalone, virt)
}

/// Counts indexed catalog parts (standalone `.ink`+`.json` parts plus virtual `families.json`
/// members, excluding held records) to match `ink parts`'s `parts_indexed`. Falls back to raw
/// `.ink` file count for directories that contain plain `.ink` models without `.json` records.
fn count_catalog_parts(parts_root: &Path) -> (usize, usize, usize, bool) {
    let held = read_held_terms(parts_root);
    let top_dirs: Vec<PathBuf> = std::fs::read_dir(parts_root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(in_catalog_dir) && e.path().is_dir())
        .map(|e| e.path())
        .collect();
    let (standalone, virt) = top_dirs.par_iter().map(|d| count_indexed_in_dir(d, &held)).reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    let total = standalone + virt;
    if total > 0 {
        (total, standalone, virt, false)
    } else {
        let (raw, trunc) = count_ink_files_bounded(parts_root, MAX_CATALOG_SCAN_ENTRIES);
        (raw, raw, 0, trunc)
    }
}
