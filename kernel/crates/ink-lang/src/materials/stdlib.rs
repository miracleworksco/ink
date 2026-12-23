use super::*;
use std::sync::OnceLock;

pub const LIB: &str = include_str!("../../../../std/materials.ink");

const OTHER_NAMES: &str = "other-names";

pub(super) struct Library {
    pub(super) entries: Vec<(String, serde_json::Value)>,
    pub(super) aliases: Vec<(String, String)>,
    instead: Vec<(String, String)>,
}

/// A material's name: a bare word, or a string where the name reads as a number, as "17-4ph".
fn word(e: &Sexp) -> Option<&str> {
    match &e.k {
        SK::Str(s) => Some(s),
        _ => e.sym(),
    }
}

pub(super) fn library() -> &'static Library {
    static T: OnceLock<Library> = OnceLock::new();
    T.get_or_init(|| {
        let forms = parse(LIB).expect("std/materials.ink parses");
        let mut lib = Library { entries: Vec::new(), aliases: Vec::new(), instead: Vec::new() };
        for f in &forms {
            let Some([def, name, value]) = f.list() else { panic!("std/materials.ink: {f}: every form is (def name (data ...))") };
            if let (Some("def"), Some(name), Some(to)) = (def.sym(), word(name), value.sym()) {
                lib.aliases.push((name.to_string(), to.to_string()));
                continue;
            }
            let (Some("def"), Some(name), Some([data, pairs @ ..])) = (def.sym(), name.sym(), value.list()) else {
                panic!("std/materials.ink: {f}: every form is (def name (data ...))")
            };
            assert!(data.sym() == Some("data"), "std/materials.ink: {name}: every form is (def name (data ...))");
            let pairs = pairs.iter().filter_map(|p| match p.list() {
                Some([k, v]) => Some((word(k)?, v)),
                _ => None,
            });
            if name == OTHER_NAMES {
                lib.instead.extend(pairs.filter_map(|(k, to)| Some((k.to_string(), word(to)?.to_string()))));
            } else {
                let m = pairs.map(|(k, v)| (k.to_string(), v.to_json())).collect();
                lib.entries.push((name.to_string(), serde_json::Value::Object(m)));
            }
        }
        for (name, to) in &lib.aliases {
            assert!(!lib.entries.iter().any(|(n, _)| n == name), "std/materials.ink: duplicate alias {name}");
            assert!(lib.entries.iter().any(|(n, _)| n == to), "std/materials.ink: alias {name}: no material {to}");
        }
        for (name, to) in &lib.instead {
            assert!(lib.entries.iter().any(|(n, _)| n == to) || lib.aliases.iter().any(|(n, _)| n == to), "std/materials.ink: {OTHER_NAMES}: ({name} {to}): no material {to}");
        }
        lib
    })
}

pub fn names() -> Vec<&'static str> {
    library().entries.iter().filter(|(_, v)| v.get("E").is_some()).map(|(n, _)| n.as_str()).collect()
}

/// Which std materials `name` may mean, those sharing the most words with it (a typo's too), not all of them. One is
/// given by its canonical name, or by the alias that shares more: 'nylon' is in nylon-pa12, not in pa12-tecamid12-stock.
pub fn which(name: &str) -> String {
    let all = names();
    let words: Vec<String> = name.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() > 1).map(String::from).collect();
    // A short word only whole: 'not' is no typo of 'hot'.
    let shared = |n: &str| n.split('-').filter(|s| words.iter().any(|w| w == s || (w.len() > 3 && !crate::words::near(w, [*s].into_iter()).is_empty()))).count();
    let mut like: Vec<(usize, &str)> = all
        .iter()
        .map(|n| {
            let known = library().aliases.iter().filter(|(_, to)| to == n).map(|(a, _)| a.as_str());
            known.fold((shared(n), *n), |best, a| if shared(a) > best.0 { (shared(a), a) } else { best })
        })
        .filter(|&(k, _)| k > 0)
        .collect();
    like.sort_by_key(|&(k, n)| (std::cmp::Reverse(k), n));
    let listed = format!("`ink std --section materials` lists all {}", all.len());
    match like.iter().take(4).map(|(_, n)| format!("'{n}'")).collect::<Vec<_>>().as_slice() {
        [] => listed,
        [one] => format!("did you mean {one}? {listed}"),
        some => format!("did you mean one of {}? {listed}", some.join(", ")),
    }
}

pub fn fluids() -> Vec<&'static str> {
    library().entries.iter().filter(|(_, v)| v.get("viscosity").is_some()).map(|(n, _)| n.as_str()).collect()
}

pub fn lookup(name: &str) -> Option<serde_json::Value> {
    let lib = library();
    let canonical = lib.aliases.iter().find(|(n, _)| n == name).map_or(name, |(_, to)| to);
    lib.entries.iter().find(|(n, _)| n == canonical).map(|(n, v)| {
        let mut v = v.clone();
        v["name"] = serde_json::json!(name);
        v["canonical-name"] = serde_json::json!(n);
        v
    })
}

pub fn instead(name: &str) -> Option<&'static str> {
    let key = name.to_ascii_lowercase().replace(['_', ' '], "-");
    let lib = library();
    let own = lib.entries.iter().map(|(n, _)| (n, n));
    own.chain(lib.aliases.iter().map(|(n, _)| (n, n))).chain(lib.instead.iter().map(|(n, to)| (n, to))).find(|(n, _)| **n == key).map(|(_, to)| to.as_str())
}

pub fn refused(name: &str) -> (String, String) {
    match instead(name) {
        Some(to) => (format!("material '{name}' is spelled '{to}'"), format!("write {to}: see canonical grades and compatibility aliases in std/materials.ink")),
        None => (format!("unknown material '{name}'"), which(name)),
    }
}
