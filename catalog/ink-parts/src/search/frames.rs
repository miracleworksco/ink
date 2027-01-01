use super::cache::Seen;
use super::{Map, in_catalog, registry, scan};
use ink::InkError;
use ink::graph::{Fingerprint, NodeId};
use ink::lang::{Doc, Registry, Value, family};
use ink_parts_search::{self as search, Part};
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const PHYSICAL: [&str; 8] = ["color", "metallic", "roughness", "transmission", "density", "material", "mass", "mass-params"];
const OFFERED: [&str; 12] = ["speed", "torque", "force", "tension", "radial-load", "axial-load", "moment-x", "moment-y", "moment-z", "duty-load", "mean-speed", "rms-torque"];

/// What makes a part's export: this crate and all that loading the part in
/// `reg` runs; the whole program where a package of `reg` does not say its code.
pub(super) fn export_code(reg: &Registry) -> Option<u128> {
    reg.code().map(|c| ink::cache::key(crate::code(), c)).or_else(ink::cache::program)
}

fn rating_reads(v: &J, out: &mut Vec<String>) {
    match v {
        J::Object(o) => {
            if let Some(what) = o.get("read").and_then(J::as_str) {
                let what = o.get("on").and_then(J::as_str).map_or_else(|| what.to_string(), |f| format!("{what} on its {f}"));
                if !out.contains(&what) {
                    out.push(what);
                }
            }
            o.values().for_each(|v| rating_reads(v, out));
        }
        J::Array(a) => a.iter().for_each(|v| rating_reads(v, out)),
        _ => {}
    }
}

pub(super) fn frames(root: &Path, p: &Part, key: bool) -> (Map, Option<String>, Vec<(PathBuf, Option<u128>)>, usize) {
    #[cfg(test)]
    assert!(rayon::current_thread_index().is_none(), "catalog model loads need a loader stack");
    let mut d = match Doc::load_file_in(registry(), &root.join(&p.rel), &[]) {
        Ok(d) => d,
        Err(e) => return (Map::from_iter([("error".into(), json!(e.message))]), None, Vec::new(), 0),
    };
    let mut j = Map::new();
    let hash = Some(format!("{:032x}", Fingerprint::default().key(d.sources()).value()));
    // files_to_watch starts with the actual reads, then the extra probes.
    // An extra probe such as old-names.json in another library invalidates
    // the cache if it appears but is not itself a model import.
    let reads = d.files_read().len();
    let inputs = d.files_to_watch().cloned().collect();
    let own = |n: &str| !n.contains('.');
    let params: Map = d.written_params().filter(|(_, p)| own(&p.name)).map(|(_, p)| (p.name.clone(), json!(search::round(p.default)))).collect();
    let summary = p.summary();
    if !params.is_empty() {
        if let Some(J::Array(offers)) = summary.get("suppliers") {
            let offers: Vec<J> = offers
                .iter()
                .cloned()
                .map(|mut offer| {
                    let overrides: Map =
                        params.keys().filter_map(|n| offer.get(n).or_else(|| offer.get(format!("{n}-mm"))).filter(|v| v.is_number()).map(|v| (n.clone(), v.clone()))).collect();
                    if !overrides.is_empty() {
                        offer["params"] = J::Object(overrides);
                    }
                    offer
                })
                .collect();
            j.insert("suppliers".into(), json!(offers));
        }
        j.insert("params".into(), J::Object(params));
    }
    // Loading assigns a published body or assembly mass to the bodies it
    // covers. Ask the same material resolver as ink mass about every leaf.
    let mut missing = Vec::new();
    let mut inputs_used = BTreeSet::new();
    for it in d.default_items().unwrap_or_default() {
        let density = ink::materials::attr(&mut d.g, &it.label, &it.attrs, "density").ok().flatten();
        match density {
            Some(rho) if d.published.iter().any(|(k, _)| d.g.var(ink::graph::Var::Param(*k as u32)) == rho) => {
                inputs_used.insert("mass");
            }
            Some(rho) if d.g.as_const(rho).is_none_or(|v| ink::materials::density_error(v).is_none()) => {
                inputs_used.insert(if it.attrs.iter().any(|(k, _)| k == "density") { "density" } else { "material" });
            }
            _ => missing.push(it.label),
        }
    }
    let complete = missing.is_empty() && !inputs_used.is_empty();
    let ctx = d.pose(&[], 0.0).ok().map(|pose| pose.each(&d, &[]).0);
    let num = |e: NodeId| ctx.as_ref().map_or(J::Null, |c| json!((d.scalar(e, c) * 1e6).round() / 1e6 + 0.0));
    let frame_map = |fs: &[(String, ink::lang::Xf)]| -> J {
        J::Object(
            fs.iter()
                .map(|(n, xf)| {
                    let axis = |j: usize| json!([num(xf.r[0][j]), num(xf.r[1][j]), num(xf.r[2][j])]);
                    (n.clone(), json!({"origin": xf.t.map(num), "x": axis(0), "z": axis(2)}))
                })
                .collect(),
        )
    };
    j.insert("bodies".into(), J::Object(d.bodies.iter().filter(|b| own(&b.name)).map(|b| (b.name.clone(), frame_map(&b.frames))).collect()));
    j.insert("assemblies".into(), J::Object(d.assemblies.iter().filter(|a| own(&a.name)).map(|a| (a.name.clone(), frame_map(&a.frames))).collect()));
    let mut rated = Map::new();
    for b in d.bodies.iter().filter(|b| own(&b.name)) {
        let Some((_, Value::Data(data))) = b.attrs.iter().find(|(n, _)| n == "ratings") else { continue };
        let Some(by_name) = data.value().as_object().filter(|o| !o.is_empty()) else { continue };
        let mut takes = Vec::new();
        by_name.values().for_each(|r| rating_reads(r, &mut takes));
        let derives: Vec<(String, Vec<String>)> = match b.attrs.iter().find(|(n, _)| n == "derives") {
            Some((_, Value::Vec(entries))) => entries.iter().filter_map(Doc::derived_reads).collect(),
            _ => vec![],
        };
        while let Some((i, d)) = takes.iter().enumerate().find_map(|(i, t)| derives.iter().position(|(m, _)| m == t).map(|d| (i, d))) {
            let made = takes.remove(i);
            for read in &derives[d].1 {
                // Authors state a radial component. Only the model supplies the four-way measurement.
                let read = if read == "four-way-load" { "radial-load" } else { read.as_str() };
                if !takes.iter().any(|t| t == read) && read != made {
                    takes.push(read.to_string());
                }
            }
        }
        let state: Vec<&String> = takes.iter().filter(|t| !OFFERED.contains(&t.split(' ').next().unwrap_or(t))).collect();
        rated.insert(b.name.clone(), json!({"ratings": by_name.keys().collect::<Vec<_>>(), "reads": takes, "state": state}));
    }
    if !rated.is_empty() {
        j.insert("rated".into(), J::Object(rated));
    }
    let mut trust = search::grade(&summary, &j, complete);
    trust["coverage"]["mass_inputs"] = json!(inputs_used);
    if !missing.is_empty() {
        trust["coverage"]["missing_mass"] = json!(missing);
    }
    j.insert("trust".into(), trust);
    if key && let Some(k) = ctx.and_then(|c| shape_key(&mut d, &c.params)) {
        j.insert("shape".into(), json!(k));
    }
    (j, hash, inputs, reads)
}

pub(super) fn outside(root: &Path, read: &[(PathBuf, Option<u128>)]) -> Option<PathBuf> {
    let normalize = |p: &Path| {
        p.components().fold(PathBuf::new(), |mut q, c| {
            match c {
                Component::CurDir => {}
                Component::ParentDir => {
                    q.pop();
                }
                _ => q.push(c),
            }
            q
        })
    };
    let resolve = |p: &Path| {
        if let Ok(c) = p.canonicalize() {
            return c;
        }
        let mut suffix = Vec::new();
        let mut cur = p;
        while let Some(name) = cur.file_name() {
            suffix.push(name.to_os_string());
            let Some(parent) = cur.parent() else { break };
            if let Ok(mut base) = parent.canonicalize() {
                suffix.into_iter().rev().for_each(|n| base.push(n));
                return base;
            }
            cur = parent;
        }
        normalize(p)
    };
    let in_stamped = |base: &Path, p: &Path| {
        let Ok(rel) = p.strip_prefix(base) else { return false };
        rel.components().all(|c| match c {
            Component::Normal(s) => s.to_str().is_some_and(super::in_catalog),
            _ => false,
        })
    };
    let raw_has_excluded = |base: &Path, p: &Path| {
        p.strip_prefix(base).is_ok_and(|rel| rel.components().any(|c| matches!(c, Component::Normal(s) if s.to_str().is_none_or(|n| !super::in_catalog(n)))))
    };
    let root_norm = normalize(root);
    let root_canon = root.canonicalize().unwrap_or_else(|_| root_norm.clone());
    read.iter().find_map(|(p, _)| {
        let lexical = normalize(p);
        // Resolve the original path `p` (NOT `lexical`) so OS symlink+`..` traversal
        // (e.g. `.jump/../helper.ink` where `.jump -> .helpers/subdir`) resolves accurately.
        let resolved = resolve(p);
        let lexical_ok = in_stamped(&root_norm, &lexical) || in_stamped(&root_canon, &lexical);
        let resolved_ok = in_stamped(&root_canon, &resolved);
        let raw_excluded = raw_has_excluded(&root_norm, p) || raw_has_excluded(&root_canon, p);
        (!(lexical_ok && resolved_ok) || raw_excluded).then_some(resolved)
    })
}

/// Reuse a part while its own record and every import lookup agree, including
/// files whose absence allowed a virtual member or standalone file to load.
pub(super) fn kept_frames(root: &Path, p: &Part, seen: &Seen, shape: bool) -> (Map, Option<String>, bool, Vec<(PathBuf, Option<u128>)>) {
    let kind = if shape { "parts-export" } else { "parts-shown" };
    let mut fp = Fingerprint::default();
    let dirs: Vec<String> = ink::lang::import_dirs().iter().map(|d| d.display().to_string()).collect();
    fp.word(search::FORMAT as u64).str(&root.display().to_string()).str(&dirs.join("\n")).str(&p.rel).str(p.head());
    let key = ink::cache::enabled().then(|| export_code(registry())).flatten().map(|code| ink::cache::key(code, fp.value()));
    let now = |path: &Path| {
        let once = seen.lock().unwrap_or_else(|e| e.into_inner()).entry(path.to_path_buf()).or_default().clone();
        *once.get_or_init(|| ink::lang::read_file(path).map(|b| Doc::content_key(&b)).map_err(|e| e.kind()))
    };
    let hex = |k: Option<u128>| k.map_or(J::Null, |k| json!(format!("{k:032x}")));
    if let Some(kept) = key.and_then(|key| ink::cache::load::<J>(kind, key))
        && let (Some(files), Some(frames)) = (kept["files"].as_array(), kept["frames"].as_object())
        && let Some(reads) = kept["reads"].as_u64()
        && files.iter().all(|f| {
            f[0].as_str().is_some_and(|path| match now(Path::new(path)) {
                Ok(key) => hex(Some(key)) == f[1],
                Err(std::io::ErrorKind::NotFound) => f[1].is_null(),
                Err(_) => false,
            })
        })
    {
        let read = files
            .iter()
            .take(if shape { reads as usize } else { files.len() })
            .filter_map(|f| Some((PathBuf::from(f[0].as_str()?), f[1].as_str().and_then(|k| u128::from_str_radix(k, 16).ok()))))
            .collect();
        return (frames.clone(), kept["hash"].as_str().map(String::from), true, read);
    }
    let (frames, hash, mut inputs, reads) = frames(root, p, shape);
    // A failed load may not have read what it lacked, so its reads are incomplete.
    if let (Some(_), Some(key)) = (&hash, key)
        && (shape || outside(root, &inputs[..reads]).is_none())
    {
        let files: Vec<J> = inputs.iter().map(|(path, k)| json!([path.display().to_string(), hex(*k)])).collect();
        ink::cache::store(kind, key, &json!({"files": files, "reads": reads, "frames": frames, "hash": hash}));
    }
    if shape {
        inputs.truncate(reads);
    }
    (frames, hash, false, inputs)
}

fn shape_key(d: &mut Doc, params: &[f64]) -> Option<String> {
    fn roots(v: &Value, out: &mut Vec<NodeId>) {
        match v {
            Value::Field(f, _) => out.push(*f),
            Value::Print(p) => out.extend(p.nodes()),
            Value::Point(p) => out.extend(p),
            Value::Frame(xf, _) => out.extend(xf.r.iter().flatten().chain(&xf.t)),
            Value::Vec(vs) => vs.iter().for_each(|v| roots(v, out)),
            _ => {}
        }
    }
    fn hash(v: &Value, h: &HashMap<NodeId, u128>, fp: &mut Fingerprint) {
        match v {
            Value::Field(f, _) => _ = fp.word(1).key(h[f]),
            Value::Print(p) => {
                fp.word(9).word(u64::from(p.bridge.as_ref().is_some_and(|b| b.fail_on_unbridged)));
                p.nodes().into_iter().for_each(|n| _ = fp.key(h[&n]));
            }
            Value::Point(p) => p.iter().for_each(|n| _ = fp.word(2).key(h[n])),
            Value::Frame(xf, _) => xf.r.iter().flatten().chain(&xf.t).for_each(|n| _ = fp.word(3).key(h[n])),
            Value::Str(s) => _ = fp.word(4).str(s),
            Value::Vec(vs) => {
                fp.word(5).word(vs.len() as u64);
                vs.iter().for_each(|v| hash(v, h, fp));
            }
            Value::Data(x) => _ = fp.word(6).str(&x.value().to_string()),
            Value::Fn(_) => _ = fp.word(7),
            Value::Relation(_) => _ = fp.word(8),
        }
    }
    let items: Vec<(Value, Value, Vec<(String, Value)>)> = d
        .default_items()
        .ok()?
        .into_iter()
        .map(|it| {
            let at = it.instance.map_or(Value::list(vec![]), |(_, xf)| Value::Frame(xf, Arc::from([])));
            let attrs = it.attrs.iter().filter(|(k, _)| PHYSICAL.contains(&k.as_str())).cloned().collect();
            (Value::Field(it.shape, None), at, attrs)
        })
        .collect();
    let mut nodes = Vec::new();
    for (shape, at, attrs) in &items {
        [shape, at].into_iter().chain(attrs.iter().map(|(_, v)| v)).for_each(|v| roots(v, &mut nodes));
    }
    let h = d.g.fingerprints(&nodes, params, false);
    let mut keys: Vec<u128> = items
        .iter()
        .map(|(shape, at, attrs)| {
            let mut fp = Fingerprint::default();
            hash(shape, &h, &mut fp);
            hash(at, &h, &mut fp);
            attrs.iter().for_each(|(k, v)| hash(v, &h, fp.str(k)));
            fp.value()
        })
        .collect();
    keys.sort_unstable();
    let mut fp = Fingerprint::default();
    fp.word(keys.len() as u64);
    keys.iter().for_each(|k| _ = fp.key(*k));
    Some(format!("{:032x}", fp.value()))
}

pub(super) fn export(root: &Path, file: &str, only: &[String]) -> Result<J, InkError> {
    let parts = scan::read_parts(root, &scan::Reads::default())?;
    let only: HashSet<&str> = only.iter().map(|t| &t["parts/".len()..]).collect();
    if let Some(t) = only.iter().find(|t| !parts.iter().any(|p| p.rel == **t)) {
        let hint = ink::lang::closest(t, parts.iter().map(|p| p.rel.as_str())).map(|c| c.replacen('\'', "'parts/", 1));
        return Err(InkError { hint, ..InkError::msg(format!("the catalog has no part parts/{t}")) });
    }
    let seen = Seen::default();
    let loaded = AtomicUsize::new(0);
    let (lines, away): (Vec<String>, Vec<Option<String>>) = crate::each_on_loaders(&parts, rayon::current_num_threads(), |p| {
        let load = only.is_empty() || only.contains(p.rel.as_str());
        let (frames, hash, kept, read) = if load { kept_frames(root, p, &seen, true) } else { Default::default() };
        let away = outside(root, &read).map(|f| format!("parts/{} reads {}", p.rel, f.display()));
        if load && !kept {
            loaded.fetch_add(1, Ordering::Relaxed);
        }
        let mut o = hash.map(|h| Map::from_iter([("hash".into(), json!(h))])).unwrap_or_default();
        o.extend(frames);
        (p.export(o), away)
    })
    .into_iter()
    .unzip();
    let away: Vec<String> = away.into_iter().flatten().collect();
    if let [first, ..] = away.as_slice() {
        return Err(InkError {
            hint: Some("a part reads only the catalog's files: std is (import \"std\")".into()),
            ..InkError::msg(format!(
                "{first}, outside the catalog: an export holds only the catalog's files{}",
                if away.len() > 1 { format!(" ({} parts read outside it)", away.len()) } else { String::new() }
            ))
        });
    }
    let mut files = BTreeMap::new();
    texts(root, "", &mut files);
    let files: Vec<String> = files.iter().map(|(p, t)| format!("{}:{}", json!(p), json!(t))).collect();
    let text = format!("{{\"format\":{},\"parts\":[\n{}\n],\n\"files\":{{\n{}\n}}}}\n", search::FORMAT, lines.join(",\n"), files.join(",\n"));
    std::fs::write(file, &text).map_err(|e| InkError::msg(format!("cannot write {file}: {e}")))?;
    let families = parts.iter().map(Part::family).collect::<BTreeSet<_>>().len();
    Ok(json!({"catalog": root.display().to_string(), "export": file, "parts": parts.len(), "loaded": loaded.into_inner(), "families": families, "bytes": text.len()}))
}

fn standalone(text: &str, name: &str, family: &str) -> String {
    let mut done = false;
    let mut out: String = text
        .split_inclusive('\n')
        .map(|l| {
            let trimmed = l.trim_end();
            let words = (!done).then(|| trimmed.strip_prefix("(members ")?.strip_suffix(')')).flatten().filter(|x| !x.is_empty() && !x.contains(['(', ')']));
            let mut replace = |x: &str, extra: &str| {
                done = true;
                format!("(def {x} (read-json \"{name}.json\")){extra}{}", &l[trimmed.len()..])
            };
            match words.map(|w| w.split(' ').collect::<Vec<_>>()).as_deref() {
                Some([x]) => replace(x, ""),
                Some([x, n]) => replace(x, &format!("\n(def {n} \"{name}\")")),
                _ => l.to_string(),
            }
        })
        .collect();
    if !done {
        let nl = if out.ends_with('\n') || out.is_empty() { "" } else { "\n" };
        out += &format!(
            "{nl}; member {name} of parts/{family}: its (members ...) reads its record from the families.json beside parts/{family}, so this text loads only as that file there\n"
        );
    }
    out
}

fn texts(dir: &Path, rel: &str, out: &mut BTreeMap<String, String>) {
    // Family files and families.json are left out: the members are the parts.
    let at = |n: &str| if rel.is_empty() { n.to_string() } else { format!("{rel}/{n}") };
    let mut skip = vec![family::INDEX.to_string()];
    if let Ok(Some((fams, _))) = family::in_dir(dir) {
        for (family, members) in &fams.list {
            let file = format!("{family}.ink");
            let path = at(&file);
            skip.push(file.clone());
            let Ok(text) = std::fs::read_to_string(dir.join(&file)) else { continue };
            for (name, record) in &members.list {
                out.insert(at(&format!("{name}.ink")), standalone(&text, name, &path));
                out.insert(at(&format!("{name}.json")), serde_json::to_string_pretty(record).unwrap_or_default() + "\n");
            }
        }
    }
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(name) = e.file_name().into_string() else { continue };
        if !in_catalog(&name) || skip.contains(&name) {
            continue;
        }
        let r = at(&name);
        if e.path().is_dir() {
            texts(&e.path(), &r, out);
        } else if let Ok(t) = std::fs::read_to_string(e.path())
            && !t.contains('\0')
        {
            out.insert(r, t);
        }
    }
}
