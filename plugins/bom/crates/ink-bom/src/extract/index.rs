//! A lazy index of every catalog record name: `<stem>.json` files and `families.json` members.

use crate::catalog::CatalogRecord;
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub(super) struct CatalogIndex {
    /// Lowercase stem → catalog `.json` paths in root and walk order.
    pub(super) json_files: HashMap<String, Vec<(usize, PathBuf)>>,
    /// Lowercase family member name → every `(root, dir holding families.json, member name)` naming it,
    /// in walk order. Names are read without building records; [`CatalogIndex::family_member`]
    /// checks them against the family table itself when one is used.
    family_names: HashMap<String, Vec<(usize, PathBuf, String)>>,
}

pub(super) type Match = (CatalogRecord, String, serde_json::Value);

// A valid helper table is not a purchase. A damaged candidate must not make
// another maker's record look like the only match.
pub(super) fn read(path: &Path) -> Result<Option<Match>, String> {
    let unreadable = || format!("Cannot read catalog record {}. Check the catalog before ordering.", path.display());
    let stem = path.file_stem().and_then(|s| s.to_str()).ok_or_else(unreadable)?;
    let raw = if path.extension().is_some_and(|e| e == "ink") {
        ink::lang::family::member_of(path).map_err(|_| unreadable())?.ok_or_else(unreadable)?.record
    } else {
        serde_json::from_slice(&std::fs::read(path).map_err(|_| unreadable())?).map_err(|_| unreadable())?
    };
    Ok(CatalogRecord::parse(&raw, Some(&path.with_extension("json").to_string_lossy())).map(|record| (record, stem.to_owned(), raw)))
}

/// One catalog directory as read: its `.json` records and family member names, then its subdirectories.
struct ScannedDir {
    dir: PathBuf,
    json_files: Vec<PathBuf>,
    family_names: Vec<String>,
    subdirs: Vec<ScannedDir>,
}

impl ScannedDir {
    /// Directories are read side by side; each keeps its entries in reading order, so the merge
    /// is the same walk.
    fn scan(dir: PathBuf) -> Self {
        let mut out = ScannedDir { dir, json_files: Vec::new(), family_names: Vec::new(), subdirs: Vec::new() };
        let Ok(entries) = std::fs::read_dir(&out.dir) else { return out };
        let mut subdirs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                subdirs.push(path);
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let Some(fname) = path.file_name().and_then(|s| s.to_str()) else { continue };
            if fname == ink::lang::family::INDEX {
                out.family_names = family_names(&path).unwrap_or_else(|| match ink::lang::family::in_dir(&out.dir) {
                    Ok(Some((fams, _))) => fams.names().map(str::to_owned).collect(),
                    _ => Vec::new(),
                });
            } else if fname.ends_with(".json") && fname != "catalog.json" && fname != "index.json" && path.file_stem().and_then(|s| s.to_str()).is_some() {
                out.json_files.push(path);
            }
        }
        out.subdirs = subdirs.into_par_iter().map(ScannedDir::scan).collect();
        out
    }
}

/// The member names of a `families.json`, in [`ink::lang::family::Families::names`] order (each
/// family's groups depth first, a group's own members before its subgroups), read without
/// building a single record: the catalog's tables run to 26 MB of records, and the index needs
/// only their names. `None` when the file is not shaped as a family table.
fn family_names(path: &Path) -> Option<Vec<String>> {
    family_names_in(&std::fs::read(path).ok()?)
}

fn family_names_in(bytes: &[u8]) -> Option<Vec<String>> {
    use serde::Deserialize;
    use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
    #[derive(Deserialize)]
    struct Group {
        #[serde(default)]
        members: Names,
        #[serde(default)]
        groups: Vec<Group>,
    }
    /// An object's keys in order, its values skipped.
    #[derive(Default)]
    struct Names(Vec<String>);
    impl<'de> Deserialize<'de> for Names {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct Keys;
            impl<'de> Visitor<'de> for Keys {
                type Value = Names;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("an object")
                }
                fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Names, A::Error> {
                    let mut keys = Vec::new();
                    while let Some((k, IgnoredAny)) = m.next_entry::<String, IgnoredAny>()? {
                        keys.push(k);
                    }
                    Ok(Names(keys))
                }
            }
            d.deserialize_map(Keys)
        }
    }
    /// The index: each family's name and its top group, in order.
    struct Index(Vec<Group>);
    impl<'de> Deserialize<'de> for Index {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct Tables;
            impl<'de> Visitor<'de> for Tables {
                type Value = Index;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("an object of family tables")
                }
                fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Index, A::Error> {
                    let mut tables = Vec::new();
                    while let Some((_, g)) = m.next_entry::<IgnoredAny, Group>()? {
                        tables.push(g);
                    }
                    Ok(Index(tables))
                }
            }
            d.deserialize_map(Tables)
        }
    }
    fn walk(g: Group, out: &mut Vec<String>) {
        out.extend(g.members.0);
        for sub in g.groups {
            walk(sub, out);
        }
    }
    let Index(tables) = serde_json::from_slice(bytes).ok()?;
    let mut out = Vec::new();
    for g in tables {
        walk(g, &mut out);
    }
    Some(out)
}

impl CatalogIndex {
    pub(super) fn build(dirs: &[PathBuf]) -> Self {
        let mut idx = CatalogIndex { json_files: HashMap::new(), family_names: HashMap::new() };
        let roots: Vec<PathBuf> = dirs.iter().map(|root| root.join("parts")).filter(|p| p.is_dir()).collect();
        for (root, scanned) in roots.into_par_iter().map(ScannedDir::scan).collect::<Vec<_>>().into_iter().enumerate() {
            idx.merge(root, scanned);
        }
        idx
    }

    /// A directory’s own files, then its subdirectories, in root order.
    fn merge(&mut self, root: usize, s: ScannedDir) {
        for name in s.family_names {
            self.family_names.entry(name.to_ascii_lowercase()).or_default().push((root, s.dir.clone(), name));
        }
        for path in s.json_files {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                self.json_files.entry(stem.to_ascii_lowercase()).or_default().push((root, path));
            }
        }
        for sub in s.subdirs {
            self.merge(root, sub);
        }
    }

    /// `(root, dir holding families.json, member name)` of the family member named `key` (lowercase):
    /// the first, in walk order, that its family table really lists.
    pub(super) fn family_member(&self, key: &str) -> Option<&(usize, PathBuf, String)> {
        self.family_names.get(key)?.iter().find(|(_, dir, name)| matches!(ink::lang::family::in_dir(dir), Ok(Some((fams, _))) if fams.member(name).is_some()))
    }

    /// A literal SKU or MPN may refer to several products within one catalog.
    /// An earlier catalog shadows later ones. Helpers and references are not products.
    pub(super) fn alternatives(&self, key: &str) -> Result<Vec<Match>, String> {
        let files = self.json_files.get(key).map_or(&[][..], Vec::as_slice);
        let members = self.family_names.get(key).map_or(&[][..], Vec::as_slice);
        let mut paths = files.iter().cloned().chain(members.iter().map(|(root, dir, name)| (*root, dir.join(format!("{name}.ink"))))).collect::<Vec<_>>();
        // Keep file precedence over virtual records of the same product.
        paths.sort_by_key(|(root, _)| *root);
        let mut products: Vec<Match> = Vec::new();
        let mut first = None;
        let mut excluded = None;
        for (root, path) in paths {
            if first.is_some_and(|f| f != root) {
                break;
            }
            let Some((record, stem, raw)) = read(&path)? else { continue };
            if raw["product"] == "reference" {
                excluded = Some(format!("The catalog has only a reference model for {stem}. Specify the product to order."));
                continue;
            }
            if !record.is_bought() {
                if let (Some(seller), Some(code)) = (raw["catalog-supplier"].as_str(), raw["vendor-designation"].as_str()) {
                    excluded = Some(format!("{seller} lists {code} without a manufacturer number or offer. Confirm the product before ordering."));
                }
                continue;
            }
            first = Some(root);
            if let (Some(maker), Some(number)) = (&record.manufacturer, &record.mpn)
                && products.iter().any(|(r, _, _)| r.made_by(maker) && r.mpn.as_ref().is_some_and(|n| n.trim().eq_ignore_ascii_case(number.trim())))
            {
                continue;
            }
            products.push((record, stem, raw));
        }
        if products.is_empty()
            && let Some(reason) = excluded
        {
            return Err(reason);
        }
        Ok(products)
    }

    /// Every lowercase catalog name: `.json` stems, then family members (unchecked; see
    /// [`CatalogIndex::family_member`]).
    pub(super) fn keys(&self) -> impl Iterator<Item = &String> {
        self.json_files.keys().chain(self.family_names.keys())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colliding_skus_follow_root_priority_and_count_products_once() {
        let dir = std::env::temp_dir().join(format!("ink-bom-collisions-{}", std::process::id()));
        let roots = [dir.join("project"), dir.join("installed")];
        let project = roots[0].join("parts");
        let installed = roots[1].join("parts");
        let write = |folder: &Path, name: &str, record: serde_json::Value| {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join(format!("{name}.json")), record.to_string()).unwrap();
        };
        let rev = serde_json::json!({"manufacturer":"REV Robotics", "mpn":"REV-21-2618"});
        let reference = serde_json::json!({"manufacturer":"WestCoast Products", "product":"reference"});
        for number in ["WCP-0418", "WCP-0583"] {
            write(&project.join("mechanisms"), number, reference.clone());
            write(&project.join("split"), number, serde_json::json!({"shapes": []}));
        }
        write(&project, "WCP-0418", serde_json::json!({"manufacturer":"WestCoast Products","mpn":"WCP-0418"}));
        write(&project, "families", serde_json::json!({"F":{"members":{"WCP-0583":{"manufacturer":"WestCoast Products","mpn":"WCP-0583"}}}}));
        write(&project, "REV-21-2618", rev.clone());
        write(&project.join("mechanisms"), "REV-21-2618", rev);
        write(&installed, "WCP-0583", serde_json::json!({"manufacturer":"Other","mpn":"WCP-0583"}));
        let index = CatalogIndex::build(&roots);
        for number in ["WCP-0418", "WCP-0583", "REV-21-2618"] {
            let products = index.alternatives(&number.to_ascii_lowercase()).unwrap();
            assert_eq!(products.len(), 1);
            assert_eq!(products[0].0.mpn.as_deref(), Some(number));
            assert!(products[0].0.path.as_ref().is_some_and(|p| Path::new(p).starts_with(&project)));
        }
        write(&project, "REV-21-3005-train", reference);
        write(&project, "MBA-W1", serde_json::json!({"name":"Shim", "family":"shim", "catalog-supplier":"MBA", "vendor-designation":"W1"}));
        let updated = CatalogIndex::build(&roots);
        assert!(updated.alternatives("mba-w1").is_err());
        assert!(updated.alternatives("rev-21-3005-train").is_err());
        let reversed = CatalogIndex::build(&[roots[1].clone(), roots[0].clone()]);
        let products = reversed.alternatives("wcp-0583").unwrap();
        assert_eq!(products.len(), 1);
        assert!(products[0].0.made_by("Other"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn family_names_are_read_in_the_family_tables_own_order() {
        // Groups nest, a group's own members come before its subgroups' (whatever the key order),
        // and records of any shape are skipped.
        let index = serde_json::json!({
            "F": {
                "groups": [
                    {"members": {"F-2": {"d": 2}}, "groups": [{"members": {"F-3": {}, "f-1x": {"x": [1, {"y": null}]}}}]},
                    {"record": {"d": 9}, "members": {"F-4": {"a": "s"}}}
                ],
                "record": {"family": "F"},
                "members": {"F-1": {"name": "one"}}
            },
            "G": {"members": {"G-608": {}, "608": {"k": {"j": 1}}}},
            "H": {}
        });
        let want: Vec<String> = ink::lang::family::families(&index).expect("a valid table").names().map(str::to_owned).collect();
        assert_eq!(want, ["F-1", "F-2", "F-3", "f-1x", "F-4", "G-608", "608"]);
        assert_eq!(family_names_in(&serde_json::to_vec(&index).unwrap()), Some(want));
        assert_eq!(family_names_in(b"[1, 2]"), None);
        assert_eq!(family_names_in(b"{\"F\": {\"members\": [\"F-1\"]}}"), None);
    }
}
