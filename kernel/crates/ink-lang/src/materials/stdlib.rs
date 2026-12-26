use super::*;
use std::sync::OnceLock;

pub const LIB: &str = include_str!("../../../../std/materials.ink");

const OTHER_NAMES: &str = "other-names";

pub(super) struct Library {
    pub(super) entries: Vec<(String, serde_json::Value)>,
    pub(super) aliases: Vec<(String, String)>,
    instead: Vec<(String, String)>,
    stock_classes: Vec<(String, String)>,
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
        let mut lib = Library { entries: Vec::new(), aliases: Vec::new(), instead: Vec::new(), stock_classes: Vec::new() };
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
            if name == "stock-classes" {
                for (k, v) in pairs {
                    lib.stock_classes.push((k.to_owned(), word(v).expect("stock class name").to_owned()));
                }
            } else if name == OTHER_NAMES {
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

/// A grade or family identified in a description. This supplies no grade-specific properties.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stock {
    pub name: &'static str,
    pub class: &'static str,
}

fn stock(name: &str) -> Option<Stock> {
    let lib = library();
    let Some(name) = instead(name) else {
        let key = name.to_ascii_lowercase().replace(['_', ' '], "-");
        let (name, family) = lib.stock_classes.iter().find(|(n, _)| *n == key)?;
        return Some(match family.as_str() {
            "aluminum" | "steel" => Stock { name: family, class: "metal" },
            _ => Stock { name, class: family },
        });
    };
    let canonical = lib.aliases.iter().find(|(n, _)| n == name).map_or(name, |(_, to)| to);
    let (name, data) = lib.entries.iter().find(|(n, _)| n == canonical)?;
    Some(Stock { name, class: data["class"].as_str()? })
}

/// A complete grade wins. In supplier prose read words and their pairs (FR-4,
/// PET-G, 17-4PH), ignoring the plating on a named substrate.
pub fn stocks(description: &str) -> Vec<Stock> {
    if let Some(exact) = stock(description.trim()) {
        return vec![exact];
    }
    let lower = description.to_ascii_lowercase();
    let words: Vec<_> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let plating = |i: usize| {
        matches!(words[i], "zinc" | "nickel" | "tin" | "chrome" | "chromium" | "silver" | "gold" | "cadmium" | "copper")
            && words.get(i + 1).is_some_and(|w| matches!(*w, "plated" | "coated" | "passivated" | "galvanized" | "galvanised" | "clad"))
    };
    let mut found = Vec::new();
    for (i, word) in words.iter().enumerate() {
        if plating(i) {
            continue;
        }
        found.extend(stock(word));
        if let Some(next) = words.get(i + 1).filter(|_| !plating(i + 1)) {
            found.extend(stock(&format!("{word}-{next}")).or_else(|| stock(&format!("{word}{next}"))));
        }
    }
    found
}

/// A mixed description cannot certify a single stock class for pricing or purchasing.
pub fn stock_class(description: &str) -> Option<&'static str> {
    let found = stocks(description);
    let first = found.first()?.class;
    found.iter().all(|s| s.class == first).then_some(first)
}

/// What a pull may be reckoned on breaking a material at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strength {
    pub mpa: f64,
    /// The entry it is from.
    pub name: &'static str,
    /// Is it a specification's minimum, and not a typical value?
    pub minimum: bool,
    /// A reference metal was selected without an explicit grade or temper.
    pub assumed: bool,
}

/// Tensile strength, or yield where tensile is unavailable. A grade or condition
/// must match in full. The words in supplier prose only identify a family.
/// A short library alias can supply a reference stock, never a proof of its grade.
pub fn strength(description: &str) -> Option<Strength> {
    let key = description.trim().to_ascii_lowercase().replace([' ', '_'], "-").replace("aluminium", "aluminum");
    let key = ["anodized-", "zinc-plated-", "nickel-plated-", "copper-plated-"].iter().find_map(|p| key.strip_prefix(p)).unwrap_or(&key);
    // A fire rating gives no mechanical property.
    let key = key.strip_suffix("-(ul-94v-0)").unwrap_or(key);
    let key = match key {
        "nylon" | "polyamide" | "pa" => "pa12",
        "nylon-6/6" | "polyamide-66" | "polyamide-pa66" => "pa66",
        "carbon-steel" | "mild-steel" => "steel",
        "stainless-steel" => "stainless-304",
        _ => key,
    };
    // An exact designation can omit the library's family prefix or product form.
    // A different form (6061-T6 sheet vs extrusion) must not match.
    let entries = &library().entries;
    let matches = |name: &str| {
        if name == key {
            return true;
        }
        let Some(("aluminum" | "brass" | "stainless", rest)) = name.split_once('-') else { return false };
        let Some((grade, "extrusion" | "sheet" | "rod" | "bar")) = rest.rsplit_once('-') else { return false };
        grade.contains('-') && (key == rest || key == grade || name.rsplit_once('-').is_some_and(|(stock, _)| key == stock))
    };
    let ((name, data), assumed) = if let Some(entry) = entries.iter().find(|(n, _)| matches(n)) {
        (entry, false)
    } else {
        let canonical = stock(spelled(key)?)?.name;
        let entry = entries.iter().find(|(n, _)| n == canonical)?;
        let grade = matches!(key, "a36" | "astm-a36" | "steel-a36" | "adc12" | "aluminum-adc12" | "a383" | "aluminum-a383" | "c93200" | "sae-660");
        (entry, !grade && entry.1["class"] == "metal")
    };
    if !matches!(data["class"].as_str(), Some("metal" | "plastic" | "elastomer" | "composite")) {
        return None;
    }
    let (key, mpa) = ["tensile", "yield"].into_iter().find_map(|k| Some((k, data[k].as_f64()?)))?;
    Some(Strength { mpa, name, minimum: data["strength-kind"].as_str()?.contains(&format!("{key}: specification minimum")), assumed })
}

/// Compare screw lengths on a reference stock when only the family is known.
/// Include tensile-only records too. The least value here is not a lower bound on an unspecified grade.
pub fn family_reference(family: &str) -> Option<Strength> {
    library()
        .entries
        .iter()
        .filter(|(name, _)| name.split('-').next().is_some_and(|head| head == family || (family == "nylon" && matches!(head, "pa6" | "pa12" | "pa66"))))
        .filter_map(|(name, _)| strength(name))
        .min_by(|a, b| a.mpa.total_cmp(&b.mpa))
        .map(|s| Strength { assumed: true, ..s })
}

/// The library's name for the material `name` is a spelling of: in any case, with a space or a `_` for a `-`, and a
/// grade alone (`6061`, `316L`) for its metal's.
pub fn spelled(name: &str) -> Option<&'static str> {
    let key = name.trim().to_ascii_lowercase().replace(['_', ' '], "-").replace("aluminium", "aluminum");
    instead(&key).or_else(|| ["aluminum", "stainless"].iter().find_map(|metal| instead(&format!("{metal}-{key}"))))
}

/// Normalize spelling only when the library name keeps the stated grade and temper.
/// An alias can give 5052 H32 its properties without renaming the stock to aluminum-5052.
pub(crate) fn own_name(name: &str) -> Option<&'static str> {
    if written(name).is_some() {
        return None;
    }
    let to = spelled(name)?;
    if let Some(Stock { name: full, class: "metal" }) = stock(to) {
        let stated = |w: &str| name.split(['-', '_', ' ']).any(|word| word.eq_ignore_ascii_case(w));
        if full.split('-').any(|w| stated(w) && !to.split('-').any(|t| t == w)) {
            return None;
        }
    }
    Some(to)
}

pub fn lookup(name: &str) -> Option<serde_json::Value> {
    if let Some(v) = written(name) {
        return Some(v);
    }
    let mut v = written(spelled(name)?)?;
    // Preserve the stated grade and temper on (material ...) as on a string attribute.
    if own_name(name).is_none() {
        v["name"] = serde_json::json!(name);
    }
    Some(v)
}

/// The material the library has under this very name.
pub(super) fn written(name: &str) -> Option<serde_json::Value> {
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
