use ink::InkError;
use ink::lang::Registry;
use ink::lang::command::Args;
use ink_parts_search::{self as search, Part};
use serde_json::{Value as J, json};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

mod cache;
mod frames;
mod scan;
#[cfg(test)]
mod tests;

type Map = serde_json::Map<String, J>;

static REGISTRY: OnceLock<&'static Registry> = OnceLock::new();

fn registry() -> &'static Registry {
    REGISTRY.get().copied().unwrap_or_else(ink::registry)
}

fn in_catalog(name: &str) -> bool {
    !name.starts_with('.') && name != "selftest" && name != "__pycache__"
}

fn catalog() -> Result<PathBuf, InkError> {
    ink::lang::installed_import_dirs().into_iter().map(|d| d.join("parts")).find(|p| p.read_dir().is_ok_and(|mut d| d.next().is_some())).ok_or_else(|| InkError {
        hint: Some("put a parts catalog at parts/ in a directory INK_PATH names (ink spec --section 'parts package')".into()),
        ..InkError::msg("no parts catalog is installed")
    })
}

/// A new name may affect a fit. Exclude known presentation, edge and
/// standard defaults, rather than trying to recognize all geometry in prose.
fn report_estimate(key: &str) -> bool {
    let key = key.strip_prefix("geometry.").unwrap_or(key);
    !matches!(
        key,
        "appearance"
            | "appearance.color"
            | "appearance.roughness"
            | "finish"
            | "finishing"
            | "color"
            | "colour"
            | "grain"
            | "label"
            | "branding"
            | "markings"
            | "symbols"
            | "finish-density"
            | "coating"
            | "section-properties"
            | "model-section-properties"
            | "manufacturing-targets"
            | "detail-defaults"
            | "preferred-lengths"
            | "thread"
            | "threads"
            | "thread-profile"
            | "thread-form"
            | "thread-major"
            | "thread-fit"
            | "thread-clearance"
            | "thread-length-policy"
            | "thread-allowance"
            | "internal-thread-allowance"
            | "thread-depth-allowance"
            | "tap-major"
            | "tap-allowance"
            | "edge-break"
            | "edge-breaks"
            | "chamfer"
            | "chamfers"
            | "chamfer-height"
            | "tip-chamfer"
            | "head-chamfer"
            | "face-chamfer"
            | "underhead-radius"
            | "runout"
            | "bore-entry"
    )
}

fn has_estimates(summary: &Map) -> bool {
    let report = |value: &J| match value {
        J::Object(m) => m.keys().any(|k| report_estimate(k)),
        J::Array(a) => a.iter().any(|v| v.as_str().is_none_or(report_estimate)),
        J::String(note) => !note.trim().is_empty(),
        J::Null | J::Bool(false) => false,
        _ => true,
    };
    // A member and its family can use different forms (a list and an
    // object, for example). In that case the default stays in notes.
    summary.get("estimated").is_some_and(report) || summary.get("notes").and_then(J::as_object).is_some_and(|notes| notes.values().any(|n| n.get("estimated").is_some_and(report)))
}

pub(super) fn parts_with_estimates(doc: &ink::lang::Doc, items: &[ink::lang::Item]) -> Vec<String> {
    use std::collections::{BTreeMap, BTreeSet};
    let mut families = BTreeMap::<_, BTreeSet<_>>::new();
    for (name, _) in items.iter().filter_map(|i| i.instance.as_ref()) {
        let Some(path) = doc.body(name).and_then(|b| doc.record_path(b)) else { continue };
        let Some(root) = path.ancestors().find(|p| p.file_name().is_some_and(|n| n == "parts")) else { continue };
        families.entry(root.to_owned()).or_default().insert(path.strip_prefix(root).unwrap().to_owned());
    }
    let mut names = Vec::new();
    for (root, paths) in families {
        let paths = paths.iter().map(PathBuf::as_path).collect::<Vec<_>>();
        let Ok(parts) = scan::selected(&root, &paths) else { continue };
        for part in parts {
            if has_estimates(&part.summary()) {
                names.push(format!("parts/{}", part.rel));
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

/// The same default-model evidence as full parts info, for paths relative
/// to a resolved parts directory. Omit held or unreadable parts.
pub fn info_trust(reg: &'static Registry, root: &std::path::Path, paths: &[&std::path::Path]) -> Result<std::collections::HashMap<String, J>, InkError> {
    REGISTRY.get_or_init(|| reg);
    let parts = scan::selected(root, paths)?;
    let evidence = crate::each_on_loaders(&parts, rayon::current_num_threads(), |p| {
        if p.held {
            return None;
        }
        let trust = frames::frames(root, p, false).0.shift_remove("trust")?;
        Some((p.rel.clone(), trust))
    });
    Ok(evidence.into_iter().flatten().collect())
}

pub(crate) fn cmd_parts(reg: &'static Registry, a: &Args, stop: &(dyn Fn() -> bool + Sync)) -> Result<J, InkError> {
    REGISTRY.get_or_init(|| reg);
    let text: Vec<String> = a.file.iter().chain(&a.extra).cloned().collect();
    // Before the catalog: help needs none installed.
    if a.get("help").is_some() || text.iter().any(|t| t == "-h" || t == "--help") || (text == ["help"] && a.get("family").is_none()) {
        return Ok(json!({ "plain": crate::HELP }));
    }
    let root = match catalog() {
        Ok(root) => root,
        Err(none) => return if a.get("export").is_some() { Err(none) } else { asked(&text, a, none) },
    };
    if let Some(file) = a.get("export") {
        if !text.iter().all(|t| t.starts_with("parts/") && t.ends_with(".ink")) || a.opts.keys().any(|k| !["export", "compact"].contains(&k.as_str())) {
            return Err(InkError::msg("--export writes the whole catalog: it takes import paths (the parts it loads) and no other words or options"));
        }
        return frames::export(&root, file, &text);
    }
    let strict = a.flag("strict")?;
    let q = search::Query {
        words: &text,
        family: a.get("family"),
        limit: a.get("limit"),
        offset: a.get("offset"),
        most_terms: None,
        strict,
        with: a.get("with"),
        fields: a.get("fields"),
    };
    let loaded = AtomicUsize::new(0);
    // Parts named by their paths are read from their own families' files. The whole catalog is
    // read only to say what a path no part has could have meant.
    let named = search::paths(&text).filter(|_| q.family.is_none());
    let named = named.and_then(|t| t.iter().map(|p| p.strip_prefix("parts/").map(str::to_string)).collect::<Option<Vec<_>>>());
    let named = match named {
        Some(rels) if !rels.is_empty() => scan::named(&root, &rels.iter().map(String::as_str).collect::<Vec<_>>())?,
        _ => None,
    };
    let (answer, was) = if let Some(parts) = named {
        let show = |p: &Part| {
            (!stop()).then(|| {
                loaded.fetch_add(1, Ordering::Relaxed);
                frames::frames(&root, p, false).0
            })
        };
        (search::answer(&search::Catalog::new(parts), &q, &show), None)
    } else {
        let (kept, was) = cache::Kept::now(&root)?;
        let seen = cache::Seen::default();
        let show = |p: &Part| {
            (!stop()).then(|| {
                let (m, now) = kept.loaded(p, &seen);
                loaded.fetch_add(usize::from(now), Ordering::Relaxed);
                m
            })
        };
        (search::answer(&kept.catalog, &q, &show), Some(was))
    };
    let mut answer = answer.map_err(|r| InkError { hint: r.hint, ..InkError::msg(r.message) })?;
    let mut out = Map::new();
    for field in ["exact_matches", "partial_matches"] {
        if let Some(n) = answer.shift_remove(field) {
            out.insert(field.into(), n);
        }
    }
    out.insert("catalog".into(), json!(root.display().to_string()));
    if let Some(was) = was {
        out.insert("catalog_kept".into(), json!(was));
    }
    if let Some(n) = answer.shift_remove("parts_indexed") {
        out.insert("parts_indexed".into(), n);
    }
    // A listing reads the index alone: it loads no model.
    if !search::lists(&text) {
        out.insert("parts_loaded".into(), json!(loaded.into_inner()));
    }
    out.extend(answer);
    Ok(J::Object(out))
}

/// The answer of the catalog's server, where no catalog is installed (`none`: what that is).
fn asked(text: &[String], a: &Args, none: InkError) -> Result<J, InkError> {
    let mut query: Vec<(&str, &str)> = text.iter().map(|w| ("q", w.as_str())).collect();
    query.extend(["family", "limit", "offset", "with", "fields"].into_iter().filter_map(|k| Some((k, a.get(k)?))));
    if a.flag("strict")? {
        query.push(("strict", "1"));
    }
    let Some(server) = ink::lang::catalog_server() else { return Err(none) };
    // In a catalog's checkout, its imports ask no server, so nor does its search.
    if !ink::lang::catalog_server_asked_for()
        && let Some(dir) = std::env::current_dir().ok().and_then(|d| ink::lang::catalog_above(&d))
    {
        return Err(InkError { hint: Some(format!("the catalog in {} is searched once INK_PATH names it (INK_REMOTE_CATALOG=1 asks {server} instead)", dir.display())), ..none });
    }
    let Some(answer) = ink::lang::search_catalog_server(&query) else { return Err(none) };
    let answer =
        answer.map_err(|e| InkError { hint: Some("a search needs the catalog's server, or a catalog on INK_PATH. Parts already used still load".into()), ..InkError::msg(e) })?;
    let J::Object(mut answer) = answer else { return Err(none) };
    if answer.get("ok") == Some(&J::Bool(false)) {
        let said = |k: &str| answer["error"][k].as_str().map(String::from);
        return Err(InkError { hint: said("hint"), ..InkError::msg(said("message").unwrap_or_default()) });
    }
    let mut out = Map::new();
    for field in ["exact_matches", "partial_matches"] {
        if let Some(n) = answer.shift_remove(field) {
            out.insert(field.into(), n);
        }
    }
    out.insert("catalog".into(), json!(server));
    out.extend(answer);
    Ok(J::Object(out))
}
