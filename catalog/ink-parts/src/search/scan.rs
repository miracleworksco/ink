use super::{Map, in_catalog};
use ink::InkError;
use ink::lang::family::{self, FamilyIndex};
use ink::sexp::Sexp;
use ink_parts_search::Part;
use rayon::prelude::*;
use serde_json::Value as J;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
pub(super) struct Reads {
    pub(super) failed: AtomicBool,
}

impl Reads {
    fn text(&self, path: &Path) -> io::Result<String> {
        std::fs::read_to_string(path).inspect_err(|e| {
            if !matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidData) {
                self.failed.store(true, Ordering::Relaxed);
            }
        })
    }

    fn json(&self, path: &Path) -> Option<J> {
        self.text(path).ok().and_then(|s| serde_json::from_str(&s).ok())
    }

    fn dir(&self, path: &Path) -> io::Result<impl Iterator<Item = std::fs::DirEntry> + use<'_>> {
        let failed = |_: &io::Error| self.failed.store(true, Ordering::Relaxed);
        let entries = std::fs::read_dir(path).inspect_err(failed)?;
        Ok(entries.filter_map(move |entry| entry.inspect_err(failed).ok()))
    }
}

// A full scan tracks read failures and frees each table as it finishes its parts.
fn family_index(dir: &Path, reads: &Reads) -> Result<Option<FamilyIndex>, ()> {
    let path = dir.join(family::INDEX);
    match std::fs::metadata(&path) {
        Ok(m) if m.is_file() => FamilyIndex::parse(reads.text(&path).map_err(|_| ())?.into_bytes(), &path).map(Some).map_err(|_| ()),
        Ok(_) => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => {
            reads.failed.store(true, Ordering::Relaxed);
            Err(())
        }
    }
}

fn files(dir: &Path, indexes: &mut BTreeMap<PathBuf, Option<FamilyIndex>>, out: &mut Vec<PathBuf>, reads: &Reads) {
    let Ok(rd) = reads.dir(dir) else { return };
    for e in rd {
        if !e.file_name().to_str().is_some_and(in_catalog) {
            continue;
        }
        let p = e.path();
        if p.is_dir() {
            files(&p, indexes, out, reads);
        } else if p.extension().is_some_and(|x| x == "ink") && p.with_extension("json").is_file() {
            out.push(p);
        }
    }
    if let Ok(index) = family_index(dir, reads) {
        if let Some(fams) = &index {
            out.extend(fams.names().into_iter().map(|n| dir.join(format!("{n}.ink"))));
        }
        indexes.insert(dir.to_path_buf(), index);
    }
}

/// A part's model text and record; for a member its directory's families.json generates (no
/// file of its own), its record and the family file it is made from, read once for them all.
fn part_source<'a>(path: &Path, index: Option<&'a FamilyIndex>, reads: &Reads) -> Option<(Option<String>, Option<Cow<'a, J>>, Option<PathBuf>)> {
    let record_path = path.with_extension("json");
    if let Some((family, record)) = index.and_then(|f| f.member(path.file_stem()?.to_str()?)) {
        if path.exists() || record_path.exists() {
            return None;
        }
        return Some((None, Some(record), Some(path.with_file_name(format!("{family}.ink")))));
    }
    let record = reads.json(&record_path).map(Cow::Owned);
    Some((Some(reads.text(path).ok()?), record, None))
}

/// What a model says a wire takes hold of, by name: its `(port NAME ...)`s and `(hold NAME ...)`s, as `ports` and `holds`; none
/// for a file that defines no part.
fn defines(src: &str) -> Option<Map> {
    let forms = ink::sexp::parse(src).ok().filter(|forms| defines_part(forms))?;
    let mut out = Map::new();
    fn walk(forms: &[Sexp], out: &mut Map) {
        for f in forms {
            let Some((head, args)) = f.head_args() else { continue };
            match (head, args) {
                ("port" | "hold", [name, _, ..]) => {
                    if let (Some(name), J::Array(names)) = (name.sym(), out.entry(format!("{head}s")).or_insert_with(|| J::Array(Vec::new())))
                        && !names.iter().any(|n| n == name)
                    {
                        names.push(name.into());
                    }
                }
                ("body" | "assembly" | "for", args) => walk(args, out),
                _ => {}
            }
        }
    }
    walk(&forms, &mut out);
    Some(out)
}

fn has(v: &J, any: &dyn Fn(&str) -> bool) -> bool {
    match v {
        J::String(s) => any(s),
        J::Array(xs) => xs.iter().any(|x| has(x, any)),
        J::Object(m) => m.iter().any(|(k, x)| any(k) || has(x, any)),
        _ => false,
    }
}

/// Whether a string of `v` has a held source's terms inside it, or some held terms are no plain
/// words (`holds`): either, a text holding them is written to see.
fn may_hold(v: &J, held: &[String]) -> bool {
    let plain = |u: &str| !u.contains(['"', '\\']) && !u.chars().any(char::is_control) && u.chars().any(|c| !"0123456789,:[]{}.-+eEtrufalsn".contains(c));
    held.iter().any(|u| !plain(u)) || has(v, &|s| held.iter().any(|u| s.contains(u.as_str())))
}

/// Whether a record's JSON text, its sources resolved, holds a held source's terms as a string
/// ("URL"). Its text is written only where they may be (`may_hold`, of it or of its directory's
/// sources): between a JSON text's strings are only its punctuation, numbers, true, false and null.
fn holds(record: Option<&J>, table: &Table, held: &[String]) -> bool {
    let Some(r) = record.filter(|r| table.may_hold || may_hold(r, held)) else { return false };
    let mut r = r.clone();
    if !table.sources.is_empty() {
        resolve(&mut r, &table.sources);
    }
    let text = r.to_string();
    held.iter().any(|u| text.contains(&format!("\"{u}\"")))
}

/// A directory's sources.json and notes.json, and whether a source in it may hold a held
/// source's terms (`may_hold`).
struct Table {
    sources: Map,
    notes: Map,
    may_hold: bool,
}

fn defines_part(forms: &[Sexp]) -> bool {
    forms.iter().any(|f| match f.head_args() {
        Some(("body" | "assembly", [n, ..])) => n.list().and_then(|l| l.first()).unwrap_or(n).sym().is_some(),
        Some(("for", [_, _, made @ ..])) => defines_part(made),
        _ => false,
    })
}

// held.json: {"held": [{"terms": URL, "why": ...}]}
fn held(root: &Path, reads: &Reads) -> Result<Vec<String>, InkError> {
    let path = root.join("held.json");
    let Ok(text) = reads.text(&path) else { return Ok(Vec::new()) };
    let j: J = serde_json::from_str(&text).map_err(|e| InkError::msg(format!("{}: {e}", path.display())))?;
    Ok(j["held"].as_array().into_iter().flatten().filter_map(|h| h["terms"].as_str().map(String::from)).collect())
}

pub(super) fn read_parts(root: &Path, reads: &Reads) -> Result<Vec<Part>, InkError> {
    read_families(root, reads, HashMap::new())
}

pub(super) fn read_families(root: &Path, reads: &Reads, mut reuse: HashMap<String, Vec<Part>>) -> Result<Vec<Part>, InkError> {
    let held = held(root, reads)?;
    let tiers = reads.json(&root.join("source-tiers.json")).unwrap_or_default();
    let conflicts = reads.json(&root.join("mass-known.json")).unwrap_or_default();
    let rd = reads.dir(root).map_err(|e| InkError::msg(format!("cannot read the parts catalog {}: {e}", root.display())))?;
    let mut dirs: Vec<String> = rd.filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().into_string().ok()).filter(|n| in_catalog(n)).collect();
    dirs.sort();
    // Each family's tables freed as its parts are made, for the next family's to reuse.
    let read = |d: &String| Family::read(&root.join(d), d, &held, reads, &tiers).parts(&held, reads, &conflicts);
    if reuse.is_empty() {
        return Ok(dirs.par_iter().flat_map_iter(read).collect());
    }
    // A refresh typically reads one family, already parallel over its members.
    Ok(dirs.iter().flat_map(|d| reuse.remove(d).unwrap_or_else(|| read(d))).collect())
}

/// Read only the families and tables needed by an assembly. A BOM should
/// never have to build a search index for the entire catalog.
pub(super) fn selected(root: &Path, paths: &[&Path]) -> Result<Vec<Part>, InkError> {
    let reads = &Reads::default();
    let held = held(root, reads)?;
    let tiers = reads.json(&root.join("source-tiers.json")).unwrap_or_default();
    let conflicts = reads.json(&root.join("mass-known.json")).unwrap_or_default();
    let mut groups = BTreeMap::new();
    for path in paths {
        if !path.components().all(|c| matches!(c, std::path::Component::Normal(_))) || path.extension().is_none_or(|e| e != "ink") {
            continue;
        }
        if let Some(fam) = path.iter().next().and_then(|f| f.to_str()).filter(|s| in_catalog(s)) {
            groups.entry(fam).or_insert_with(Vec::new).push(root.join(path));
        }
    }
    Ok(groups
        .into_par_iter()
        .flat_map_iter(|(fam, paths)| {
            let mut names = BTreeMap::new();
            for path in &paths {
                if let Some(dir) = path.parent() {
                    names.entry(dir).or_insert_with(Vec::new).extend(path.file_stem().and_then(|n| n.to_str()));
                }
            }
            let indexes = names
                .into_iter()
                .map(|(dir, names)| {
                    // Keep the scan's fallback for tables the model loader cannot read.
                    let index = family::selected_in_dir(dir, names).map(|i| i.map(FamilyIndex::Full)).unwrap_or_else(|_| family_index(dir, reads).ok().flatten());
                    (dir.to_owned(), index)
                })
                .collect();
            Family::from_paths(&root.join(fam), fam, &held, reads, &tiers, paths, indexes).parts(&held, reads, &conflicts)
        })
        .collect())
}

/// The parts at `rels`, if `read_parts` would find every one of them and none is held back: read
/// from their own families' files alone.
pub(super) fn named(root: &Path, rels: &[&str]) -> Result<Option<Vec<Part>>, InkError> {
    let found = |rel: &&str| {
        let path = root.join(rel);
        Path::new(rel).iter().all(|c| c.to_str().is_some_and(in_catalog)) && (path.with_extension("json").is_file() || !path.exists())
    };
    if !rels.iter().all(found) {
        return Ok(None);
    }
    let parts = selected(root, &rels.iter().map(Path::new).collect::<Vec<_>>())?;
    Ok(rels.iter().all(|rel| parts.iter().any(|p| p.rel == *rel && !p.held)).then_some(parts))
}

#[cfg(test)]
pub(super) fn scan(dir: &Path, fam: &str, held: &[String], reads: &Reads) -> Vec<Part> {
    Family::read(dir, fam, held, reads, &J::Null).parts(held, reads, &J::Null)
}

/// A family's directory as read before its parts are: their paths, and each directory's
/// families.json, sources.json and notes.json.
struct Family {
    dir: PathBuf,
    fam: String,
    paths: Vec<PathBuf>,
    indexes: BTreeMap<PathBuf, Option<FamilyIndex>>,
    tables: BTreeMap<PathBuf, Table>,
    /// What each family file defines (none: no part, or unread), found once for all its members.
    templates: HashMap<PathBuf, OnceLock<Option<Map>>>,
}

impl Family {
    fn read(dir: &Path, fam: &str, held: &[String], reads: &Reads, tiers: &J) -> Family {
        let (mut paths, mut indexes) = (Vec::new(), BTreeMap::new());
        files(dir, &mut indexes, &mut paths, reads);
        Self::from_paths(dir, fam, held, reads, tiers, paths, indexes)
    }

    fn from_paths(dir: &Path, fam: &str, held: &[String], reads: &Reads, tiers: &J, paths: Vec<PathBuf>, indexes: BTreeMap<PathBuf, Option<FamilyIndex>>) -> Family {
        let read = |d: &Path, name| -> Map { reads.text(&d.join(name)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default() };
        let mut tables = BTreeMap::new();
        for d in paths.iter().filter_map(|p| p.parent()) {
            if !tables.contains_key(d) {
                let mut sources = read(d, "sources.json");
                for source in sources.values_mut() {
                    if let Some(entry) = source.as_object_mut() {
                        entry.shift_remove("tier");
                    }
                    if let Some(tier) = source["sha256"].as_str().and_then(|h| tiers.get(h)) {
                        source["tier"] = tier.clone();
                    }
                }
                let may_hold = !held.is_empty() && sources.values().any(|e| may_hold(e, held));
                tables.insert(d.to_path_buf(), Table { sources, notes: read(d, "notes.json"), may_hold });
            }
        }
        let templates = indexes
            .iter()
            .filter_map(|(d, i)| Some((d, i.as_ref()?)))
            .flat_map(|(d, f)| f.stems().into_iter().map(move |family| (d.join(format!("{family}.ink")), OnceLock::new())))
            .collect();
        Family { dir: dir.to_path_buf(), fam: fam.to_string(), paths, indexes, tables, templates }
    }

    /// Its parts, in order of their paths.
    fn parts(&self, held: &[String], reads: &Reads, conflicts: &J) -> Vec<Part> {
        let mut parts: Vec<Part> = self.paths.par_iter().filter_map(|p| self.part(p, held, reads, conflicts)).collect();
        parts.sort_by(|a, b| a.rel.cmp(&b.rel));
        parts
    }

    fn part(&self, p: &Path, held: &[String], reads: &Reads, conflicts: &J) -> Option<Part> {
        let (dir, fam) = (&self.dir, &self.fam);
        let parent = p.parent()?;
        let (src, record, template) = part_source(p, self.indexes.get(parent)?.as_ref(), reads)?;
        let made = match (src, &template) {
            (Some(src), _) => defines(&src),
            (None, Some(t)) => {
                let read = || reads.text(t).ok().and_then(|s| defines(&s));
                self.templates.get(t).map_or_else(read, |once| once.get_or_init(read).clone())
            }
            (None, None) => None,
        }?;
        let table = self.tables.get(parent)?;
        let record = record.as_deref();
        let is_held = holds(record, table, held);
        let mut said: Map =
            ["family", "geometry-table"].into_iter().filter_map(|k| record?.get(k)?.as_str()).filter_map(|k| Some((k.to_string(), table.notes.get(k)?.clone()))).collect();
        let at = |p: &Path| format!("{fam}/{}", p.strip_prefix(dir).unwrap_or(p).display());
        let template = template.as_deref().map(at);
        if let Some(disagreement) = conflicts.get(format!("parts/{}", at(&p.with_extension("json")))) {
            said.insert("mass-disagreement".into(), disagreement.clone());
        }
        let mut part = Part::of_record_in(&at(p), p.file_stem()?.to_str()?, fam, record, made, said, template.as_deref(), &table.sources);
        part.held = is_held;
        Some(part)
    }
}

pub(super) fn resolve(v: &mut J, sources: &Map) {
    let sub = |x: &mut J| {
        if let Some(e) = x.as_str().and_then(|id| sources.get(id)) {
            *x = e.clone();
        }
    };
    match v {
        J::Object(m) => m.iter_mut().for_each(|(k, x)| {
            if k == "source" {
                sub(x);
            } else if k == "sources"
                && let J::Array(items) = x
            {
                items.iter_mut().for_each(sub);
            }
            resolve(x, sources);
        }),
        J::Array(xs) => xs.iter_mut().for_each(|x| resolve(x, sources)),
        _ => {}
    }
}
