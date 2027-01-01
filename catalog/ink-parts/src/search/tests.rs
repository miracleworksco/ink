use super::{cache, frames, scan};
use serde_json::json;
use std::fs;
use std::sync::Arc;

#[test]
fn the_index_and_export_keys_hold_the_code_that_makes_them_not_the_program() {
    use ink::lang::{Form, Package, Reader, Registry};
    let program = ink::cache::program().unwrap();
    assert_ne!(crate::code(), program);
    let made = fs::read_to_string(concat!(env!("OUT_DIR"), "/code.rs")).unwrap();
    for file in ["/src/search.rs", "/src/search/cache.rs", "/src/search/scan.rs", "/src/search/frames.rs", "/../parts-search/src/lib.rs", "/../parts-search/Cargo.toml"] {
        assert!(made.contains(&format!("{file:?}")), "code() does not hold {file}");
    }
    struct Coded(Option<u128>);
    impl Package for Coded {
        fn name(&self) -> &'static str {
            "coded"
        }
        fn forms(&self) -> &'static [&'static str] {
            &[]
        }
        fn code(&self) -> Option<u128> {
            self.0
        }
        fn read(&self, r: &mut Reader, form: &ink::sexp::Sexp, _: &str, _: &[ink::sexp::Sexp]) -> Result<Arc<dyn Form>, ink::InkError> {
            Err(r.err(form, "no forms"))
        }
    }
    static ONE: Coded = Coded(Some(1));
    static TWO: Coded = Coded(Some(2));
    static UNSAID: Coded = Coded(None);
    let code = |p: &'static Coded| frames::export_code(&Registry::new(Vec::leak(vec![&ink::Shape as &dyn Package, &crate::Parts, p]))).unwrap();
    let one = code(&ONE);
    assert_eq!(one, code(&ONE));
    assert!(one != program && one != crate::code());
    assert_ne!(one, code(&TWO), "each package's code is in it: a part's load runs them all");
    assert_eq!(code(&UNSAID), program, "where a package does not say its code, the whole program");
    let dir = std::env::temp_dir().join(format!("ink-parts-key-test-{}", std::process::id()));
    let _ = fs::create_dir_all(dir.join("parts"));
    let (got, before) = cache::search_index_key(&dir);
    let expect = |code| {
        ink::cache::ask(code, "parts-search", |fp| {
            fp.raw(dir.as_os_str().as_encoded_bytes()).key(before.as_ref().unwrap().timed);
            true
        })
    };
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(got, expect(crate::code()), "search_index must key on crate::code()");
    assert_ne!(got, expect(program), "search_index must not key on the whole binary");
}

#[test]
fn a_nested_record_resolves_its_own_sources() {
    let dir = std::env::temp_dir().join(format!("ink-parts-nested-{}", std::process::id()));
    let sub = dir.join("hmi/panel-sounders");
    fs::create_dir_all(&sub).unwrap();
    fs::write(dir.join("hmi/sources.json"), r#"{"S": {"title": "stale parent copy"}}"#).unwrap();
    fs::write(sub.join("sources.json"), r#"{"S": {"title": "recaptured", "revision": "new"}}"#).unwrap();
    fs::write(sub.join("X.ink"), "(body part (shape (sphere 1)))\n").unwrap();
    fs::write(sub.join("X.json"), r#"{"name": "X", "family": "F", "geometry-table": "t.json#rows/X", "sources": ["S"]}"#).unwrap();
    fs::write(sub.join("notes.json"), r#"{"F": {"note": "a"}, "t.json#rows/X": {"estimated": {"h": "b"}}, "Y": {"note": "c"}}"#).unwrap();
    let parts = scan::scan(&dir.join("hmi"), "hmi", &[], &scan::Reads::default());
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].summary()["sources"], json!([{"title": "recaptured", "revision": "new"}]));
    assert_eq!(parts[0].summary()["estimated"], json!({"h":"b"}));
    assert_eq!(parts[0].summary()["notes"], json!({"F": {"note": "a"}}));
}

#[test]
fn a_catalog_is_read_once_until_it_changes() {
    let dir = std::env::temp_dir().join(format!("ink-parts-since-{}", std::process::id()));
    let cat = dir.join("cat");
    fs::create_dir_all(cat.join("f/sub")).unwrap();
    fs::create_dir_all(dir.join("away")).unwrap();
    fs::write(cat.join("f/sub/a.json"), "{}").unwrap();
    fs::write(dir.join("away/t.json"), "{}").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join("away/t.json"), cat.join("f/t.json")).unwrap();
    let changes: [&dyn Fn(); 4] = [
        &|| fs::write(cat.join("f/sub/a.json"), "{\"x\": 1}").unwrap(),
        &|| fs::write(cat.join("f/b.ink"), "").unwrap(),
        &|| fs::remove_file(cat.join("f/sub/a.json")).unwrap(),
        &|| fs::write(dir.join("away/t.json"), "{\"y\": 2}").unwrap(),
    ];
    for change in changes {
        let since = [cache::Since::now(&cat), cache::Since::Stamped(cache::stamp(&cat, false))];
        assert!(since.iter().all(|s| s.unchanged(&cat)));
        change();
        assert!(since.iter().all(|s| !s.unchanged(&cat)));
    }
    fs::remove_dir_all(&dir).unwrap();
    let dir = std::env::temp_dir().join(format!("ink-parts-once-{}", std::process::id()));
    fs::create_dir_all(dir.join("cat/fam")).unwrap();
    let cat = dir.join("cat").canonicalize().unwrap();
    fs::write(cat.join("fam/a.ink"), "(body a (shape (sphere 1)))\n").unwrap();
    for (linked, name) in [(false, "a"), (true, "b")] {
        fs::write(cat.join("fam/a.json"), format!("{{\"name\": \"{name}\"}}")).unwrap();
        #[cfg(unix)]
        if linked {
            std::os::unix::fs::symlink(cat.join("fam/a.json"), cat.join("fam/link.json")).unwrap();
        }
        let first = cache::Kept::now(&cat).unwrap().0;
        assert!(Arc::ptr_eq(&first, &cache::Kept::now(&cat).unwrap().0));
        #[cfg(target_os = "linux")]
        assert_eq!(matches!(first.since, cache::Since::Watched { .. }), !linked, "searched again, a catalog is watched");
        fs::create_dir_all(cat.join("fam/__pycache__")).unwrap();
        fs::write(cat.join("fam/__pycache__/m.cpython-312.pyc"), [0u8; 8]).unwrap();
        fs::write(cat.join("fam/.a.json.swp"), "").unwrap();
        assert!(Arc::ptr_eq(&first, &cache::Kept::now(&cat).unwrap().0));
        fs::write(cat.join("fam/a.json"), format!("{{\"name\": \"{name}2\"}}")).unwrap();
        assert!(!Arc::ptr_eq(&first, &cache::Kept::now(&cat).unwrap().0));
        fs::remove_dir_all(cat.join("fam/__pycache__")).unwrap();
        fs::remove_file(cat.join("fam/.a.json.swp")).unwrap();
    }
    #[cfg(unix)]
    fs::remove_file(cat.join("fam/link.json")).unwrap();
    #[cfg(target_os = "linux")]
    {
        let since = cache::Since::now(&cat);
        fs::hard_link(cat.join("fam/a.json"), dir.join("outside.json")).unwrap();
        let linked = cache::Since::now(&cat);
        fs::write(dir.join("outside.json"), "{}").unwrap();
        assert!(!since.unchanged(&cat), "a new external hard link must invalidate the catalog");
        assert!(!linked.unchanged(&cat), "a change through an existing hard link must invalidate the catalog");
        fs::remove_file(dir.join("outside.json")).unwrap();
    }
    // Replacing an ancestor of the catalog sends no event to the old directory.
    let since = cache::Since::now(&cat);
    #[cfg(target_os = "linux")]
    assert!(matches!(since, cache::Since::Watched { .. }));
    let away = dir.with_extension("moved");
    fs::rename(&dir, &away).unwrap();
    fs::create_dir_all(&cat).unwrap();
    assert!(!since.unchanged(&cat));
    fs::remove_dir_all(away).unwrap();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_family_refresh_keeps_the_other_records_but_observes_catalog_wide_holds() {
    let cat = std::env::temp_dir().join(format!("ink-parts-refresh-{}", std::process::id()));
    for name in ["motor", "wheel"] {
        let dir = cat.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("p.ink"), "(body p (shape (sphere 1)))").unwrap();
        fs::write(dir.join("p.json"), json!({"name": name, "sources":[{"terms":"held-source"}]}).to_string()).unwrap();
    }
    let read = |old| cache::Kept::read(&cat, None, cache::snapshot(&cat), old).unwrap().0;
    let old = read(None);
    fs::write(cat.join("motor/p.json"), r#"{"name":"changed"}"#).unwrap();
    let changed = read(Some(old));
    assert_eq!(changed.catalog.parts[0].summary()["name"], "changed");
    assert_eq!(changed.catalog.parts[1].summary()["name"], "wheel");
    assert!(!changed.catalog.parts[1].held);
    fs::write(cat.join("held.json"), r#"{"held":[{"terms":"held-source"}]}"#).unwrap();
    let held = read(Some(changed));
    assert!(!held.catalog.parts[0].held && held.catalog.parts[1].held);
    fs::remove_dir_all(cat).unwrap();
}

#[test]
fn selected_members_follow_table_edits_and_repairs() {
    let dir = std::env::temp_dir().join(format!("ink-parts-selected-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let fam = dir.join("f");
    fs::create_dir_all(&fam).unwrap();
    fs::write(fam.join("item.ink"), "(members spec)\n(body a (shape (sphere 1)))\n").unwrap();
    let index = fam.join("families.json");
    let write = |name| fs::write(&index, json!({"item":{"record":{"name":name},"groups":[{"members":{"p":{},"q":{}}}]}}).to_string()).unwrap();
    let read = || scan::named(&dir, &["f/p.ink", "f/q.ink"]).unwrap().map(|parts| parts[0].summary()["name"].clone());
    write("oak");
    assert_eq!(read(), Some(json!("oak")));
    let mtime = fs::metadata(&index).unwrap().modified().unwrap();
    write("ash");
    fs::File::options().append(true).open(&index).unwrap().set_modified(mtime).unwrap();
    assert_eq!(read(), Some(json!("ash")));
    fs::write(&index, "{").unwrap();
    assert_eq!(read(), None);
    write("elm");
    assert_eq!(read(), Some(json!("elm")));
    fs::write(fam.join("q.json"), "{}").unwrap();
    assert_eq!(read(), None, "a record beside a generated member is ambiguous");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_summary_resolves_its_sources_as_resolving_its_record_would() {
    use ink_parts_search::Part;
    let sources = json!({"S": {"title": "std", "source": "T", "sources": ["T", "U"]}, "T": {"title": "upstream"}, "U": "a plain entry"});
    let sources = sources.as_object().unwrap();
    let record = json!({
        "name": "x", "kind": {"text": "y", "source": "S"}, "sources": ["S", "missing", 3, {"source": "T"}], "source": "U",
        "suppliers": [{"supplier": "A", "number": "1", "source": "S", "sources": "S"}], "aliases": [{"name": "z", "sources": ["T"]}],
        "frame-of-reference": {"axes": "z up", "source": "T"}, "geometry": {"bore": 5, "source": "S"}
    });
    let notes: serde_json::Map<String, serde_json::Value> = serde_json::from_value(json!({"F": {"note": "kept as written", "source": "S"}})).unwrap();
    let mut resolved = record.clone();
    scan::resolve(&mut resolved, sources);
    let in_place = Part::of_family_record("f/x.ink", "x", "f", Some(resolved), notes.clone(), None);
    let as_read = Part::of_record_in("f/x.ink", "x", "f", Some(&record), Default::default(), notes, None, sources);
    assert_eq!(as_read.head(), in_place.head());
    assert_eq!(as_read.export(Default::default()), in_place.export(Default::default()));
    assert_eq!(as_read.summary()["sources"][0]["sources"], json!([{"title": "upstream"}, "a plain entry"]), "an entry's own sources resolve too");
    assert_eq!(as_read.summary()["notes"]["F"]["source"], "S", "notes are not a record's: shown as written");
}

#[test]
fn a_part_is_found_by_the_ports_and_holds_its_model_has() {
    use ink_parts_search::{Catalog, Query, answer};
    let dir = std::env::temp_dir().join(format!("ink-parts-with-{}", std::process::id()));
    let fam = dir.join("f");
    fs::create_dir_all(&fam).unwrap();
    let made = "(members m)\n(body part (shape (sphere 1)) (for i (range 2) (port way-$i (at) (pins a))) (takes (way-0 way-1) 5V))\n(assembly root (instance p part) (port way-0 (frame-of p way-0)))\n";
    for (name, ink) in [("bare", "(body part (shape (sphere 1)))\n"), ("clip", "(body part (shape (sphere 1)) (hold clip (at) (grip 2)))\n"), ("switch", made)] {
        fs::write(fam.join(format!("{name}.ink")), ink).unwrap();
    }
    for name in ["bare", "clip"] {
        fs::write(fam.join(format!("{name}.json")), format!(r#"{{"name": "{name}"}}"#)).unwrap();
    }
    fs::write(fam.join("families.json"), r#"{"switch": {"members": {"s-1": {"name": "limit switch"}}}}"#).unwrap();
    let c = Catalog::new(scan::scan(&fam, "f", &[], &scan::Reads::default()));
    fs::remove_dir_all(&dir).unwrap();
    let ask = |words: &[&str], with| {
        let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        answer(&c, &Query { words: &words, family: Some("f"), with, ..Default::default() }, &|_| Some(Default::default())).map_err(|e| e.message)
    };
    let names = |with| ask(&[], with).unwrap()["parts"].clone();
    assert_eq!(names(None), json!(["bare", "clip", "s-1"]));
    assert_eq!((names(Some("port")), names(Some("hold"))), (json!(["s-1"]), json!(["clip"])));
    assert_eq!(ask(&["limit", "switch"], Some("port")).unwrap()["parts"][0]["ports"], json!(["way-$i", "way-0"]), "a match names them");
    assert!(ask(&[], Some("wire")).unwrap_err().contains("expects port"));
}

#[test]
fn a_part_is_held_by_the_terms_its_sources_hold() {
    let dir = std::env::temp_dir().join(format!("ink-parts-held-{}", std::process::id()));
    let fam = dir.join("f");
    fs::create_dir_all(&fam).unwrap();
    let terms = "https://example.com/terms";
    fs::write(fam.join("sources.json"), format!(r#"{{"S": {{"terms": "{terms}"}}, "T": {{"terms": "https://example.com/other"}}}}"#)).unwrap();
    for (name, source) in [("held", "S"), ("free", "T"), ("named", "https://example.com/terms/more")] {
        fs::write(fam.join(format!("{name}.ink")), "(body part (shape (sphere 1)))\n").unwrap();
        fs::write(fam.join(format!("{name}.json")), format!(r#"{{"name": "{name}", "sources": ["{source}"]}}"#)).unwrap();
    }
    let parts = scan::scan(&fam, "f", &[terms.to_string()], &scan::Reads::default());
    fs::remove_dir_all(&dir).unwrap();
    let held: Vec<(&str, bool)> = parts.iter().map(|p| (p.rel.as_str(), p.held)).collect();
    assert_eq!(held, [("f/free.ink", false), ("f/held.ink", true), ("f/named.ink", false)], "held by a source naming its terms, not by a longer text holding them");
}

#[test]
fn the_index_pack_follows_every_change_and_reads_back_what_was_read() {
    let dir = std::env::temp_dir().join(format!("ink-parts-index-test-{}", std::process::id()));
    let (cat, packs) = (dir.join("cat"), dir.join("packs"));
    fs::create_dir_all(cat.join("fam")).unwrap();
    fs::create_dir_all(&packs).unwrap();
    fs::write(cat.join("fam/a.ink"), "(body a (shape (sphere 1)))\n").unwrap();
    fs::write(cat.join("fam/a.json"), r#"{"name": "oak", "geometry": {"bore": 5}}"#).unwrap();
    fs::write(cat.join("fam/m.ink"), "(members m)\n(body part (shape (sphere m.d)))\n").unwrap();
    fs::write(cat.join("fam/families.json"), r#"{"m": {"members": {"m-1": {"name": "elm one", "d": 1}}}}"#).unwrap();
    let pack_of = |before: u128| packs.join(format!("{before:032x}.pack"));
    let read = |kept: bool| -> Vec<String> {
        let [_, before] = cache::stamps(&cat).unwrap();
        let (c, was, _) = cache::search_index_at(&cat, Some(&pack_of(before)), Some(before), Default::default()).unwrap();
        assert_eq!(was, kept, "read from its pack: {kept}");
        c.parts.iter().map(|p| p.export(Default::default())).collect()
    };
    let names = |lines: &[String]| -> Vec<String> { lines.iter().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["name"].as_str().unwrap().to_string()).collect() };
    let first = read(false);
    assert_eq!(names(&first), ["oak", "elm one"]);
    assert_eq!(read(true), first, "a pack reads back the parts as read");

    // Edited at the same size and time: its inode's change time and the catalog's still differ.
    let record = cat.join("fam/a.json");
    let mtime = fs::metadata(&record).unwrap().modified().unwrap();
    fs::write(&record, r#"{"name": "ash", "geometry": {"bore": 5}}"#).unwrap();
    fs::File::options().append(true).open(&record).unwrap().set_modified(mtime).unwrap();
    assert_eq!(names(&read(false)), ["ash", "elm one"]);

    // A surrogate pair takes the full JSON fallback. The member still inherits its group's record.
    let table = cat.join("fam/families.json");
    fs::write(&table, r#"{"m":{"record":{"name":"elm \ud83c\udf33"},"members":{"m-1":{"d":1}}}}"#).unwrap();
    let fallback = read(false);
    assert_eq!(names(&fallback), ["ash", "elm 🌳"]);
    fs::write(&table, r#"{"m":{"record":{"name":"elm 🌳"},"members":{"m-1":{"d":1}}}}"#).unwrap();
    assert_eq!(read(false), fallback, "both readers give the same export");

    fs::write(cat.join("fam/families.json"), r#"{"m": {"members": {"m-1": {"name": "elm one", "d": 1}, "m-2": {"name": "elm two", "d": 2}}}}"#).unwrap();
    assert_eq!(names(&read(false)), ["ash", "elm one", "elm two"]);
    fs::remove_file(&record).unwrap();
    assert_eq!(names(&read(false)), ["elm one", "elm two"]);
    let now = read(true);

    // A pack cut short, or of other bytes, is read again from the catalog and written whole.
    let [_, before] = cache::stamps(&cat).unwrap();
    let bytes = fs::read(pack_of(before)).unwrap();
    for broken in [bytes[..bytes.len() / 2].to_vec(), b"corrupt".to_vec(), [&bytes[..40], &[0xff; 8][..], &bytes[48..]].concat()] {
        fs::write(pack_of(before), broken).unwrap();
        assert_eq!(read(false), now);
        assert_eq!(read(true), now);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Where a pack cannot be written, each search reads the catalog itself.
        fs::remove_file(pack_of(before)).unwrap();
        fs::set_permissions(&packs, fs::Permissions::from_mode(0o555)).unwrap();
        let writable = fs::write(packs.join("probe"), "").is_ok();
        if !writable {
            assert_eq!(read(false), now);
            assert_eq!(read(false), now);
        }
        fs::set_permissions(&packs, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert!(fs::read_dir(&packs).unwrap().flatten().all(|e| e.path().extension().is_some_and(|x| x == "pack" || e.file_name() == "probe")), "no write is left half done");
    fs::remove_dir_all(&dir).unwrap();
}

/// A search's shown frames, kept across processes, follow every file a load looked for: here
/// (`change`) one appears that makes the import an error.
fn shown_frames_follow(name: &str, files: &[(&str, &str)], change: &[(&str, &str)]) {
    let dir = std::env::temp_dir().join(format!("ink-parts-shown-{name}-{}", std::process::id()));
    fs::create_dir_all(dir.join("cat/fam")).unwrap();
    // Its real path: a load outside the catalog is not kept.
    let cat = dir.join("cat").canonicalize().unwrap();
    files.iter().for_each(|(f, text)| fs::write(cat.join(f), text).unwrap());
    fs::write(cat.join("fam/p.json"), r#"{"name": "p"}"#).unwrap();
    let parts = scan::scan(&cat.join("fam"), "fam", &[], &scan::Reads::default());
    let p = parts.iter().find(|p| p.rel == "fam/p.ink").expect("p is a part");
    // Each as another process would, for search and for export.
    let shown = |shape| {
        let (m, _, kept, _) = frames::kept_frames(&cat, p, &cache::Seen::default(), shape);
        (m, kept)
    };
    for shape in [false, true] {
        let (first, _) = shown(shape);
        assert!(first.get("error").is_none(), "{name}: {first:?}");
        assert_eq!(shown(shape), (first, ink::cache::enabled()), "{name}: kept while nothing changes");
    }
    change.iter().for_each(|(f, text)| fs::write(cat.join(f), text).unwrap());
    for shape in [false, true] {
        let (after, kept) = shown(shape);
        let fresh = frames::frames(&cat, p, shape).0;
        assert!(!kept && after == fresh, "{name}: as a load now reads it, not as kept\n{after:?}\n{fresh:?}");
        assert!(after.get("error").is_some(), "{name}: the import is now an error: {after:?}");
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn shown_frames_follow_an_index_that_claims_an_imported_file() {
    shown_frames_follow(
        "claimed",
        &[("fam/helper.ink", "(def d 4)\n"), ("fam/p.ink", "(import \"std\")\n(import \"helper.ink\" as h)\n(body p (shape (sphere h.d)) (frame top (at (move 0 0 h.d))))\n")],
        &[("fam/hf.ink", "(members spec)\n(def d spec.d)\n"), ("fam/families.json", r#"{"hf": {"members": {"helper": {"d": 5}}}}"#)],
    );
}

#[test]
fn shown_frames_follow_a_record_beside_an_imported_member() {
    shown_frames_follow(
        "beside",
        &[
            ("fam/w.ink", "(import \"std\")\n(members spec)\n(def d (get spec \"d\"))\n(body part (shape (sphere d)))\n"),
            ("fam/families.json", r#"{"w": {"members": {"w-1": {"d": 7}}}}"#),
            ("fam/p.ink", "(import \"std\")\n(import \"w-1.ink\" as w)\n(body p (shape (sphere w.d)) (frame top (at (move 0 0 w.d))))\n"),
        ],
        &[("fam/w-1.json", r#"{"d": 9}"#)],
    );
}

#[test]
fn a_catalog_changed_as_it_is_read_is_read_again() {
    let dir = std::env::temp_dir().join(format!("ink-parts-unsteady-{}", std::process::id()));
    let cat = dir.join("cat");
    fs::create_dir_all(cat.join("fam")).unwrap();
    fs::write(cat.join("fam/a.ink"), "(body a (shape (sphere 1)))\n").unwrap();
    fs::write(cat.join("fam/a.json"), r#"{"name": "oak"}"#).unwrap();
    let before = cache::snapshot(&cat).unwrap();
    // Its family moved away as it is read, and back before the next search.
    fs::rename(cat.join("fam"), dir.join("fam")).unwrap();
    let (read, _) = cache::Kept::read(&cat, None, Some(before), None).unwrap();
    fs::rename(dir.join("fam"), cat.join("fam")).unwrap();
    assert!(read.catalog.parts.is_empty());
    assert!(!read.since.unchanged(&cat), "read as it changed, it is read again, not kept");
    let (again, _) = cache::Kept::read(&cat, None, cache::snapshot(&cat), None).unwrap();
    assert_eq!(again.catalog.parts.len(), 1);
    assert!(again.since.unchanged(&cat), "read steady, it is kept");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn shown_frames_do_not_cache_parts_importing_from_hidden_dirs() {
    let dir = std::env::temp_dir().join(format!("ink-parts-hidden-helper-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("cat/fam/.helpers")).unwrap();
    let cat = dir.join("cat").canonicalize().unwrap();
    fs::write(cat.join("fam/.helpers/helper.ink"), "(def d 4)\n").unwrap();
    fs::write(cat.join("fam/p.ink"), "(import \"std\")\n(import \".helpers/helper.ink\" as h)\n(body p (shape (sphere h.d)) (frame top (at (move 0 0 h.d))))\n").unwrap();
    fs::write(cat.join("fam/p.json"), r#"{"name": "pin"}"#).unwrap();
    let parts = scan::scan(&cat.join("fam"), "fam", &[], &scan::Reads::default());
    let p = parts.iter().find(|p| p.rel == "fam/p.ink").expect("p is a part");
    let (first, _, kept1, read1) = frames::kept_frames(&cat, p, &cache::Seen::default(), false);
    assert!(first.get("error").is_none() && !kept1, "{first:?}");
    assert!(frames::outside(&cat, &read1).is_some(), "hidden helper import must be treated as outside the stamped catalog");
    // Adding a conflicting families.json inside `.helpers` (skipped by catalog stamp) must be seen.
    fs::write(cat.join("fam/.helpers/hf.ink"), "(members spec)\n(def d spec.d)\n").unwrap();
    fs::write(cat.join("fam/.helpers/families.json"), r#"{"hf": {"members": {"helper": {"d": 5}}}}"#).unwrap();
    let (after, _, kept2, _) = frames::kept_frames(&cat, p, &cache::Seen::default(), false);
    assert!(!kept2 && after.get("error").is_some(), "hidden helper conflict must not serve stale cached frame: kept={kept2} {after:?}");

    // Failed loads have no complete list of inputs. A repair outside the watch must take effect.
    let (kept, _) = cache::Kept::read(&cat, None, None, None).unwrap();
    let loaded = || kept.loaded(&kept.catalog.parts[0], &cache::Seen::default()).0;
    assert!(loaded().contains_key("error"));
    fs::remove_file(cat.join("fam/.helpers/families.json")).unwrap();
    assert_eq!(loaded(), first);

    // A symlink inside a hidden directory pointing to a visible file must ALSO be treated as outside.
    #[cfg(unix)]
    {
        fs::create_dir_all(cat.join("fam/.links")).unwrap();
        fs::write(cat.join("fam/visible.ink"), "(def r 3)\n").unwrap();
        std::os::unix::fs::symlink(cat.join("fam/visible.ink"), cat.join("fam/.links/helper.ink")).unwrap();
        fs::write(cat.join("fam/q.ink"), "(import \"std\")\n(import \".links/helper.ink\" as h)\n(body q (shape (sphere h.r)) (frame top (at (move 0 0 h.r))))\n").unwrap();
        fs::write(cat.join("fam/q.json"), r#"{"name": "pin2"}"#).unwrap();
        let qparts = scan::scan(&cat.join("fam"), "fam", &[], &scan::Reads::default());
        let q = qparts.iter().find(|x| x.rel == "fam/q.ink").expect("q is a part");
        let (qfirst, _, qkept1, qread1) = frames::kept_frames(&cat, q, &cache::Seen::default(), false);
        assert!(qfirst.get("error").is_none() && !qkept1, "{qfirst:?}");
        assert!(frames::outside(&cat, &qread1).is_some(), "hidden symlink pointing to visible file must be outside");
        fs::write(cat.join("fam/.links/hf.ink"), "(members spec)\n(def r spec.r)\n").unwrap();
        fs::write(cat.join("fam/.links/families.json"), r#"{"hf": {"members": {"helper": {"r": 5}}}}"#).unwrap();
        let (qafter, _, qkept2, _) = frames::kept_frames(&cat, q, &cache::Seen::default(), false);
        assert!(!qkept2 && qafter.get("error").is_some(), "hidden symlink conflict must not serve stale cached frame: kept={qkept2} {qafter:?}");

        // A symlink combined with `..` (both hidden `.jump` and visible `vjump` pointing to
        // `.helpers2/subdir`) resolves inside `.helpers2` and must be treated as outside.
        fs::create_dir_all(cat.join("fam/.helpers2/subdir")).unwrap();
        fs::write(cat.join("fam/.helpers2/helper.ink"), "(def d 6)\n").unwrap();
        std::os::unix::fs::symlink(cat.join("fam/.helpers2/subdir"), cat.join("fam/.jump")).unwrap();
        std::os::unix::fs::symlink(cat.join("fam/.helpers2/subdir"), cat.join("fam/vjump")).unwrap();
        for (name, imp) in [("j", ".jump/../helper.ink"), ("v", "vjump/../helper.ink")] {
            fs::write(
                cat.join(format!("fam/{name}.ink")),
                format!("(import \"std\")\n(import \"{imp}\" as h)\n(body {name} (shape (sphere h.d)) (frame top (at (move 0 0 h.d))))\n"),
            )
            .unwrap();
            fs::write(cat.join(format!("fam/{name}.json")), format!("{{\"name\": \"pin-{name}\"}}")).unwrap();
            let jparts = scan::scan(&cat.join("fam"), "fam", &[], &scan::Reads::default());
            let j = jparts.iter().find(|x| x.rel == format!("fam/{name}.ink")).expect("part");
            let (jfirst, _, jkept1, jread1) = frames::kept_frames(&cat, j, &cache::Seen::default(), false);
            assert!(jfirst.get("error").is_none() && !jkept1, "{name}: {jfirst:?}");
            assert!(frames::outside(&cat, &jread1).is_some(), "{name}: symlink + .. traversal into hidden dir must be outside");
        }
        fs::write(cat.join("fam/.helpers2/hf.ink"), "(members spec)\n(def d spec.d)\n").unwrap();
        fs::write(cat.join("fam/.helpers2/families.json"), r#"{"hf": {"members": {"helper": {"d": 9}}}}"#).unwrap();
        for name in ["j", "v"] {
            let jparts = scan::scan(&cat.join("fam"), "fam", &[], &scan::Reads::default());
            let j = jparts.iter().find(|x| x.rel == format!("fam/{name}.ink")).expect("part");
            let (jafter, _, jkept2, _) = frames::kept_frames(&cat, j, &cache::Seen::default(), false);
            assert!(!jkept2 && jafter.get("error").is_some(), "{name}: conflict must not serve stale cached frame: kept={jkept2} {jafter:?}");
        }
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn search_index_without_before_stamp_marks_read_failure_unsteady() {
    let dir = std::env::temp_dir().join(format!("ink-parts-unsteady-nobefore-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let cat = dir.join("cat");
    fs::create_dir_all(cat.join("fam")).unwrap();
    // A symlink loop on families.json triggers ELOOP (works even as root) and flags reads.failed.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(cat.join("fam/families.json"), cat.join("fam/families.json")).unwrap();
        fs::write(cat.join("fam/a.ink"), "(body a (shape (sphere 1)))\n").unwrap();
        fs::write(cat.join("fam/a.json"), r#"{"name": "oak"}"#).unwrap();
        let (_, _, steady) = cache::search_index_at(&cat, None, None, Default::default()).unwrap();
        assert!(!steady, "a scan with read failures must not be marked steady when before is None");
        let (kept, _) = cache::Kept::read(&cat, None, None, None).unwrap();
        assert!(!kept.since.unchanged(&cat), "Kept::read must not retain an incomplete catalog when before is None");
    }
    fs::remove_dir_all(&dir).unwrap();
}
