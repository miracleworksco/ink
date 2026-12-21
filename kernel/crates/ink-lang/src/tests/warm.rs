//! A file loaded again starts from a copy of its last load after its imports (`warm`): what it
//! makes is what a load from the start makes, and any change to what the copy read is seen.

use super::*;

fn write(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).unwrap();
}

fn root(w: f64) -> String {
    format!(
        "(import \"std\")\n(import \"a.ink\" as a)\n; the routine\n(param w {w})\n(def size (+ a.a-size w))\n(body plate (shape (box size 2 2)))\n\
         (assembly root (instance p plate) (instance q a.part (at (move 10 0 0))))\n"
    )
}

/// The top-level forms of `root`: a load of it as it was runs none of them again.
const FORMS: usize = 6;

/// model.ink imports a.ink (and a.json), which imports b.ink, which imports c.ink.
fn model(dir: &Path) -> PathBuf {
    write(dir, "c.ink", "(def c-size 3)\n");
    write(dir, "b.ink", "(import \"c.ink\" as c)\n(def b-size (* 2 c.c-size))\n(body peg (shape (box b-size 1 1)))\n");
    write(dir, "a.json", "{\"extra\": 1}");
    write(dir, "a.ink", "(import \"b.ink\" as b)\n(def spec (read-json \"a.json\"))\n(def a-size (+ b.b-size (get spec \"extra\")))\n(assembly part (instance peg b.peg))\n");
    write(dir, "model.ink", &root(5.0));
    dir.join("model.ink")
}

fn load(path: &Path, overrides: &[(String, Given)], dirs: &[PathBuf]) -> R<Doc> {
    Doc::load_file_importing(&CORE, path, overrides, dirs)
}

/// The same load from the start, keeping nothing.
fn cold(path: &Path, overrides: &[(String, Given)], dirs: &[PathBuf]) -> R<Doc> {
    crate::warm::COLD.set(true);
    let d = load(path, overrides, dirs);
    crate::warm::COLD.set(false);
    d
}

fn value(d: &Doc, name: &str) -> f64 {
    let Some((_, Value::Field(f, _))) = d.defs.iter().find(|(n, _)| n == name) else { panic!("no {name}") };
    d.load_eval(*f)
}

/// Everything a load makes, in the order it made it.
fn made(d: &R<Doc>) -> String {
    let Ok(d) = d else { return format!("{:?}", d.as_ref().err()) };
    let bodies: Vec<_> = d.bodies.iter().map(|b| (&b.name, b.shape)).collect();
    let instances: Vec<_> = d.assemblies.iter().flat_map(|a| a.instances.iter().map(move |i| (&a.name, &i.name, &i.child, i.at))).collect();
    let params: Vec<_> = d.params.iter().map(|p| (&p.name, p.default)).collect();
    let defs: Vec<_> = d.defs.iter().map(|(n, _)| n).collect();
    let files: Vec<_> = d.files.iter().map(|f| (&f.name, &f.path, &f.ns, &f.dir_canon)).collect();
    format!(
        "{:?}\n{bodies:?}\n{instances:?}\n{params:?}\n{defs:?}\n{files:?}\n{:?}\n{:x}\n{:?}\n{:?}",
        d.g.nodes,
        d.load_warnings,
        d.sources(),
        d.files_read(),
        d.requires.iter().map(|r| &r.name).collect::<Vec<_>>()
    )
}

fn same_time(path: &Path, f: impl FnOnce()) {
    let at = std::fs::metadata(path).unwrap().modified().unwrap();
    f();
    std::fs::File::options().write(true).open(path).unwrap().set_modified(at).unwrap();
}

#[test]
fn a_file_edited_after_its_imports_loads_from_where_they_left_it_making_what_a_cold_load_makes() {
    let dir = Scratch::new("warm-edit");
    let m = model(&dir);
    let first = load(&m, &[], &[]).unwrap();
    assert_eq!((first.resumed, value(&first, "size")), (0, 12.0));
    assert_eq!(made(&Ok(first)), made(&cold(&m, &[], &[])));
    // Loaded again as it is (a copy of the whole load, every form run), then with its routine
    // edited, then with a comment added (each starting after its two imports).
    for (text, size, resumed) in [(root(5.0), 12.0, FORMS), (root(7.0), 14.0, 2), (format!("{}; a note\n", root(7.0)), 14.0, 2)] {
        write(&dir, "model.ink", &text);
        let again = load(&m, &[], &[]);
        let d = again.as_ref().unwrap();
        assert_eq!((d.resumed, value(d, "size")), (resumed, size));
        assert_eq!(made(&again), made(&cold(&m, &[], &[])));
    }
    // An edit before the imports, or to them, loads from the start.
    write(&dir, "model.ink", &format!("; a comment first\n{}", root(7.0)));
    let d = load(&m, &[], &[]);
    assert_eq!(d.as_ref().unwrap().resumed, 0);
    assert_eq!(made(&d), made(&cold(&m, &[], &[])));
}

#[test]
fn an_import_edited_at_the_same_length_and_time_is_read_again_however_deep() {
    let dir = Scratch::new("warm-deep");
    let m = model(&dir);
    load(&m, &[], &[]).unwrap();
    for (file, from, to, size) in [("c.ink", "3", "4", 14.0), ("a.json", "1", "2", 15.0)] {
        let path = dir.join(file);
        same_time(&path, || std::fs::write(&path, std::fs::read_to_string(&path).unwrap().replace(from, to)).unwrap());
        let d = load(&m, &[], &[]);
        assert_eq!((d.as_ref().unwrap().resumed, value(d.as_ref().unwrap(), "size")), (0, size), "{file} edited");
        assert_eq!(made(&d), made(&cold(&m, &[], &[])));
        assert_eq!(load(&m, &[], &[]).unwrap().resumed, FORMS, "and kept again");
    }
    // A syntax error in an import is the error a cold load gives.
    write(&dir, "c.ink", "(def c-size");
    let d = load(&m, &[], &[]);
    assert!(d.as_ref().is_err_and(|e| e.file.ends_with("c.ink") && e.message.starts_with("unclosed")), "{:?}", d.as_ref().err());
    assert_eq!(made(&d), made(&cold(&m, &[], &[])));
}

#[cfg(unix)]
#[test]
fn a_symlink_swapped_is_read_through_its_new_target() {
    let dir = Scratch::new("warm-symlink");
    let m = model(&dir);
    write(&dir, "c1.ink", "(def c-size 3)\n");
    write(&dir, "c2.ink", "(def c-size 8)\n");
    std::fs::remove_file(dir.join("c.ink")).unwrap();
    std::os::unix::fs::symlink("c1.ink", dir.join("c.ink")).unwrap();
    let before = load(&m, &[], &[]).unwrap();
    let swap = |to: &str| {
        std::fs::remove_file(dir.join("c.ink")).unwrap();
        std::os::unix::fs::symlink(to, dir.join("c.ink")).unwrap();
    };
    swap("c2.ink");
    let d = load(&m, &[], &[]);
    let after = d.as_ref().unwrap();
    assert_eq!((after.resumed, value(after, "size")), (0, 22.0));
    assert_ne!(after.sources(), before.sources());
    assert_eq!(made(&d), made(&cold(&m, &[], &[])));
    // A directory swapped for one with the same files: the same text, read at other real paths.
    std::fs::create_dir_all(dir.join("one")).unwrap();
    std::fs::create_dir_all(dir.join("two")).unwrap();
    for d in ["one", "two"] {
        write(&dir.join(d), "lib.ink", "(def k 2)\n");
    }
    std::os::unix::fs::symlink("one", dir.join("lib")).unwrap();
    write(&dir, "use.ink", "(import \"std\")\n(import \"lib/lib.ink\" as l)\n(def k l.k)\n");
    let u = dir.join("use.ink");
    load(&u, &[], &[]).unwrap();
    std::fs::remove_file(dir.join("lib")).unwrap();
    std::os::unix::fs::symlink("two", dir.join("lib")).unwrap();
    let d = load(&u, &[], &[]);
    assert_eq!(d.as_ref().unwrap().resumed, 0);
    assert_eq!(made(&d), made(&cold(&u, &[], &[])));
}

#[test]
fn other_params_or_import_directories_are_other_loads() {
    let dir = Scratch::new("warm-settings");
    let m = model(&dir);
    let w = |v: f64| vec![("w".to_string(), Given { value: v, unit: None, text: None, case: None })];
    for (overrides, size) in [(w(9.0), 16.0), (vec![], 12.0), (w(9.0), 16.0), (w(-0.0), 7.0)] {
        let d = load(&m, &overrides, &[]);
        assert_eq!(value(d.as_ref().unwrap(), "size"), size);
        assert_eq!(made(&d), made(&cold(&m, &overrides, &[])));
    }
    // An import found in the first directory given that has it; one put in an earlier one is found there.
    for (d, k) in [("one", 1), ("two", 2), ("three", 3)] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
        if d != "one" {
            write(&dir.join(d), "lib.ink", &format!("(def k {k})\n"));
        }
    }
    write(&dir, "lib-user.ink", "(import \"std\")\n(import \"lib.ink\" as l)\n(def k l.k)\n");
    let u = dir.join("lib-user.ink");
    let dirs = |ds: &[&str]| ds.iter().map(|d| dir.join(d)).collect::<Vec<_>>();
    for (ds, k, resumed) in [(dirs(&["two", "three"]), 2.0, 0), (dirs(&["three"]), 3.0, 0), (dirs(&["two", "three"]), 2.0, 3)] {
        let d = load(&u, &[], &ds);
        assert_eq!((d.as_ref().unwrap().resumed, value(d.as_ref().unwrap(), "k")), (resumed, k), "{ds:?}");
        assert_eq!(made(&d), made(&cold(&u, &[], &ds)));
    }
    write(&dir.join("one"), "lib.ink", "(def k 1)\n");
    let ds = dirs(&["one", "two", "three"]);
    load(&u, &[], &ds).unwrap();
    std::fs::remove_file(dir.join("one/lib.ink")).unwrap();
    let d = load(&u, &[], &ds);
    assert_eq!((d.as_ref().unwrap().resumed, value(d.as_ref().unwrap(), "k")), (0, 2.0), "the import now found in the second");
    write(&dir.join("one"), "lib.ink", "(def k 1)\n");
    let d = load(&u, &[], &ds);
    assert_eq!((d.as_ref().unwrap().resumed, value(d.as_ref().unwrap(), "k")), (0, 1.0), "and in the first again");
}

#[test]
fn a_name_the_imports_read_that_the_file_defines_later_is_the_error_a_cold_load_gives() {
    let dir = Scratch::new("warm-ahead");
    write(&dir, "p.ink", "(param k 1)\n(def twice (* 2 k))\n");
    let text = "(import \"std\")\n(import \"p.ink\" as p (k (abs -3)))\n(def out p.twice)\n";
    write(&dir, "m.ink", text);
    let m = dir.join("m.ink");
    assert_eq!(value(&load(&m, &[], &[]).unwrap(), "out"), 6.0);
    write(&dir, "m.ink", &format!("{text}(def abs 1)\n"));
    let d = load(&m, &[], &[]);
    let e = d.as_ref().err().map(|e| e.message.as_str()).unwrap_or_default();
    assert!(e.contains("is the built-in abs, but this file defines its own"), "the import's (abs -3) reads the built-in, the file defines its own after it: {e}");
    assert_eq!(made(&d), made(&cold(&m, &[], &[])));
    // A name it did not read may come and go.
    write(&dir, "m.ink", text);
    load(&m, &[], &[]).unwrap();
    write(&dir, "m.ink", &format!("{text}(def sqrt 1)\n"));
    let d = load(&m, &[], &[]);
    assert_eq!(d.as_ref().unwrap().resumed, 2);
    assert_eq!(made(&d), made(&cold(&m, &[], &[])));
}

#[test]
fn loads_on_many_threads_at_once_make_what_one_cold_load_makes() {
    let dir = Scratch::new("warm-threads");
    let m = model(&dir);
    load(&m, &[], &[]).unwrap();
    write(&dir, "model.ink", &root(6.0));
    let want = made(&cold(&m, &[], &[]));
    let got: Vec<String> = std::thread::scope(|s| {
        let runs: Vec<_> = (0..8).map(|_| s.spawn(|| (0..3).map(|_| made(&load(&m, &[], &[]))).collect::<Vec<_>>())).collect();
        runs.into_iter().flat_map(|r| r.join().unwrap()).collect()
    });
    assert!(got.iter().all(|g| *g == want));
}

#[test]
fn only_so_many_copies_are_kept() {
    let dir = Scratch::new("warm-most");
    for i in 0..crate::warm::MOST + 3 {
        write(&dir, &format!("m{i}.ink"), "(import \"std\")\n(def a 1)\n");
        load(&dir.join(format!("m{i}.ink")), &[], &[]).unwrap();
        assert!(crate::warm::kept().len() <= crate::warm::MOST);
    }
}

/// Loaded again after `change`: what a cold load makes, a failure as it fails.
fn changed(m: &Path, change: impl FnOnce()) -> R<Doc> {
    change();
    let d = load(m, &[], &[]);
    assert_eq!(made(&d), made(&cold(m, &[], &[])));
    d
}

fn fails_with(d: &R<Doc>, said: &str) {
    let Err(e) = d else { panic!("loads, where it should fail saying {said}") };
    assert!(e.message.contains(said), "{said}: {}", e.message);
}

#[test]
fn a_family_index_come_beside_an_import_is_the_error_a_cold_load_gives() {
    let dir = Scratch::new("warm-index-come");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    write(&dir.join("sub"), "part.ink", "(def k 2)\n");
    write(&dir, "m.ink", "(import \"std\")\n(import \"sub/part.ink\" as p)\n(def out p.k)\n");
    let m = dir.join("m.ink");
    load(&m, &[], &[]).unwrap();
    assert_eq!(load(&m, &[], &[]).unwrap().resumed, 3);
    let index = dir.join("sub").join(family::INDEX);
    fails_with(&changed(&m, || std::fs::write(&index, r#"{"fam": {"members": {"part": {}}}}"#).unwrap()), "names member part");
    fails_with(&changed(&m, || std::fs::write(&index, "{").unwrap()), "");
    assert!(changed(&m, || std::fs::remove_file(&index).unwrap()).is_ok());
    // An index come that names it not is read, and the file loads as it did.
    let d = changed(&m, || std::fs::write(&index, r#"{"fam": {"members": {"other": {}}}}"#).unwrap());
    assert_eq!((d.as_ref().unwrap().resumed, value(d.as_ref().unwrap(), "out")), (0, 2.0));
}

#[test]
fn a_file_come_beside_a_virtual_member_is_the_error_a_cold_load_gives() {
    let dir = Scratch::new("warm-member-file");
    std::fs::create_dir_all(dir.join("v")).unwrap();
    write(&dir.join("v"), family::INDEX, r#"{"fam": {"members": {"m1": {"size": 3}}}}"#);
    write(&dir.join("v"), "fam.ink", "(members spec)\n(def size (get spec \"size\"))\n");
    write(&dir, "m.ink", "(import \"std\")\n(import \"v/m1.ink\" as m)\n(def out m.size)\n");
    let m = dir.join("m.ink");
    assert_eq!(value(&load(&m, &[], &[]).unwrap(), "out"), 3.0);
    assert_eq!(load(&m, &[], &[]).unwrap().resumed, 3);
    for file in ["m1.json", "m1.ink"] {
        let path = dir.join("v").join(file);
        fails_with(&changed(&m, || write(&dir.join("v"), file, "{}")), "names member m1");
        let d = changed(&m, || std::fs::remove_file(&path).unwrap());
        assert_eq!(value(d.as_ref().unwrap(), "out"), 3.0);
    }
}

#[test]
fn a_family_index_beside_json_an_import_reads_is_read_as_a_cold_load_reads_it() {
    let dir = Scratch::new("warm-json-index");
    std::fs::create_dir_all(dir.join("j")).unwrap();
    write(&dir.join("j"), "foo.json", r#"{"extra": 4}"#);
    write(&dir, "r.ink", "(def spec (read-json \"j/foo.json\"))\n(def e (get spec \"extra\"))\n");
    write(&dir, "m.ink", "(import \"std\")\n(import \"r.ink\" as r)\n(def out r.e)\n");
    let m = dir.join("m.ink");
    let index = dir.join("j").join(family::INDEX);
    // Of another length: the index's own reading goes by its length and time.
    let naming = |name: &str, extra: u32| format!(r#"{{"fam": {{"members": {{"{name}": {{"extra": {extra}}}}}}}}}"#);
    // Absent, then come; there naming another, then edited.
    for before in [None, Some(naming("bar", 9))] {
        _ = std::fs::remove_file(&index);
        if let Some(text) = &before {
            write(&dir.join("j"), family::INDEX, text);
        }
        assert_eq!(value(&load(&m, &[], &[]).unwrap(), "out"), 4.0);
        assert_eq!(load(&m, &[], &[]).unwrap().resumed, 3, "{before:?}");
        fails_with(&changed(&m, || std::fs::write(&index, naming("foo", 10)).unwrap()), "names member foo");
        fails_with(&changed(&m, || std::fs::write(&index, "{").unwrap()), "");
    }
}

#[test]
fn a_copy_of_a_whole_load_is_the_caller_s_own() {
    let dir = Scratch::new("warm-own");
    let m = model(&dir);
    let want = made(&cold(&m, &[], &[]));
    let mut first = load(&m, &[], &[]).unwrap();
    first.load_warnings.push("the caller's own".into());
    first.defs.clear();
    for _ in 0..2 {
        let d = load(&m, &[], &[]);
        assert_eq!(d.as_ref().unwrap().resumed, FORMS);
        assert_eq!(made(&d), want);
        d.unwrap().load_warnings.push("and this one's".into());
    }
}

#[test]
fn files_opened_in_turn_are_each_loaded_from_a_copy() {
    let dir = Scratch::new("warm-turns");
    let files: Vec<PathBuf> = (0..5)
        .map(|i| {
            let sub = dir.join(format!("m{i}"));
            std::fs::create_dir_all(&sub).unwrap();
            model(&sub)
        })
        .collect();
    for m in &files {
        assert_eq!(load(m, &[], &[]).unwrap().resumed, 0);
    }
    for m in files.iter().chain(&files) {
        let d = load(m, &[], &[]);
        assert_eq!(d.as_ref().unwrap().resumed, FORMS, "{}", m.display());
        assert_eq!(made(&d), made(&cold(m, &[], &[])));
    }
    // A file of one of them edited: its load, and only its, starts again.
    write(&dir.join("m2"), "b.ink", "(import \"c.ink\" as c)\n(def b-size (* 3 c.c-size))\n(body peg (shape (box b-size 1 1)))\n");
    for (i, m) in files.iter().enumerate() {
        let d = load(m, &[], &[]);
        assert_eq!(d.as_ref().unwrap().resumed, if i == 2 { 0 } else { FORMS });
        assert_eq!(made(&d), made(&cold(m, &[], &[])));
    }
    // Forgotten: loaded from the start again.
    crate::warm::forget_warm(Some(&files[0]));
    assert_eq!(load(&files[0], &[], &[]).unwrap().resumed, 0);
    assert_eq!(load(&files[1], &[], &[]).unwrap().resumed, FORMS);
}

/// What a load with coordinates makes besides `made`: its coordinates, each read where it was.
fn made_with_coordinates(d: &R<Doc>) -> String {
    let coords = d.as_ref().map(|d| {
        let coords: Vec<_> = d.coords.iter().map(|c| (&c.name, c.param, c.value, c.jet, c.passed)).collect();
        (coords, &d.coordinate_params, d.state_t, d.states, &d.coordinates_of, d.claim_materials)
    });
    format!("{}\n{coords:?}", made(d))
}

/// `d` loaded again with coordinates of `target` (`Reload::with_coordinates`), and from the start, keeping nothing.
fn coordinates(d: &Doc, target: &str, states: bool) -> (R<Doc>, R<Doc>) {
    let r = d.reloader().unwrap();
    let load = |r: &crate::Reload| if states { r.with_states(target) } else { r.with_coordinates(target) };
    let warm = load(&r);
    crate::warm::COLD.set(true);
    let cold = load(&r);
    crate::warm::COLD.set(false);
    (warm, cold)
}

/// lift.ink: an assembly whose argument a load with coordinates of what instances it holds as one.
const LIFT: &str = "(body weight (shape (- x 1)))\n(assembly (lift (height 0)) (instance weight weight (at) (slide z height)))\n\
                    (assembly (mount (pos 0)) (instance lift (lift pos)))\n";

#[test]
fn a_load_with_coordinates_starts_where_the_imports_of_a_load_without_left_off() {
    let dir = Scratch::new("warm-coords");
    write(&dir, "lift.ink", LIFT);
    write(&dir, "model.ink", "(import \"std\")\n(import \"lift.ink\" as l)\n(param h 2)\n(assembly root (instance m (l.mount h)))\n");
    let m = dir.join("model.ink");
    let first = load(&m, &[], &[]).unwrap();
    assert_eq!((first.resumed, first.coords.len()), (0, 0));
    // The imports, read and built, are not run again: the load starts after them.
    let (warm, cold) = coordinates(&first, "root", false);
    assert_eq!(warm.as_ref().unwrap().resumed, 2, "starts after the two imports");
    assert_eq!(warm.as_ref().unwrap().coords.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["m.pos"]);
    assert_eq!(made_with_coordinates(&warm), made_with_coordinates(&cold));
    // The other way: a load without coordinates from a copy a load with them kept.
    crate::warm::forget_warm(Some(&m));
    let (warm, _) = coordinates(&first, "root", false);
    assert_eq!(warm.as_ref().unwrap().resumed, 0, "nothing kept to start from");
    let plain = load(&m, &[], &[]);
    assert_eq!(plain.as_ref().unwrap().resumed, 2, "starts after the imports of the load with coordinates");
    assert_eq!(made_with_coordinates(&plain), made_with_coordinates(&cold_load(&m)));
    // Nor from one that claims materials (`ink require`'s), which only checks after the forms read.
    crate::warm::forget_warm(Some(&m));
    let claiming = Doc::read_file(&CORE, &m, &[], true, &[]).map_err(|(e, _)| e).unwrap();
    assert!(claiming.claim_materials);
    let (warm, cold) = coordinates(&claiming, "root", false);
    assert_eq!(warm.as_ref().unwrap().resumed, 2, "starts after the imports of the load claiming materials");
    assert_eq!(made_with_coordinates(&warm), made_with_coordinates(&cold));
    // As states, a package's form reads that as it loads (`Doc::states`): a load of its own.
    let (warm, cold) = coordinates(&first, "root", true);
    assert_eq!(warm.as_ref().unwrap().resumed, 0, "as states, not from a copy of a load without");
    assert_eq!(made_with_coordinates(&warm), made_with_coordinates(&cold));
}

fn cold_load(m: &Path) -> R<Doc> {
    cold(m, &[], &[])
}

#[test]
fn a_load_with_coordinates_of_an_assembly_an_import_builds_runs_that_import_again() {
    let dir = Scratch::new("warm-coords-imported");
    write(&dir, "lift.ink", LIFT);
    write(&dir, "rooted.ink", "(import \"lift.ink\" as l)\n(assembly root (instance m (l.mount 1)))\n");
    write(&dir, "again.ink", "(import \"rooted.ink\")\n(def unused 1)\n");
    // Each file, then the assembly of it to hold coordinates of, and those it holds.
    let cases = [
        // An assembly the import defines, by its name there.
        ("named", "(import \"lift.ink\" as l)\n(def after 1)\n", "l.mount", vec!["lift.height"]),
        // A root an import defines unnamed, and one an import of an import does.
        ("inherited", "(import \"rooted.ink\")\n(def after 1)\n", "root", vec!["m.pos"]),
        ("inherited-twice", "(import \"again.ink\")\n(def after 1)\n", "root", vec!["m.pos"]),
    ];
    for (tag, src, target, held) in cases {
        let m = dir.join(format!("{tag}.ink"));
        write(&dir, &format!("{tag}.ink"), src);
        let first = load(&m, &[], &[]).unwrap_or_else(|e| panic!("{tag}: {e:?}"));
        let (warm, cold) = coordinates(&first, target, false);
        let d = warm.as_ref().unwrap_or_else(|e| panic!("{tag}: {e:?}"));
        assert_eq!(d.resumed, 0, "{tag}: the copy after the imports built {target} without coordinates");
        assert_eq!(d.coords.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), held, "{tag}");
        assert_eq!(made_with_coordinates(&warm), made_with_coordinates(&cold), "{tag}");
        // Nor does a load without coordinates start from the copy that load kept.
        crate::warm::forget_warm(Some(&m));
        coordinates(&first, target, false).0.unwrap();
        let plain = load(&m, &[], &[]);
        assert_eq!(plain.as_ref().unwrap().resumed, 0, "{tag}: its imports built {target} with coordinates");
        assert_eq!(made_with_coordinates(&plain), made_with_coordinates(&cold_load(&m)), "{tag}");
    }
}

#[test]
fn repeated_paths_share_only_this_loads_constant_inputs() {
    let dir = Scratch::new("warm-path");
    let m = dir.join("model.ink");
    let part = dir.join("drive.ink");
    let source = r#"(import "std")
(import "drive.ink" as drive)
(def route (belt-loop-path drive.wheels))
(def again (belt-loop-path drive.wheels))
(def length (path-length again))
(body link (shape (box 4 2 1)))
(assembly root (instance a link (path-link-at route 0 4)) (instance b link (path-link-at again 0 4)) (instance c link (path-link-at route 4 4)))
"#;
    write(&dir, "model.ink", source);
    let wheels = |x| format!("(def wheels (vec (vec 0 0 10 1) (vec {x} 0 10 1)))");
    write(&dir, "drive.ink", &wheels(40));
    for x in [40, 50, 40] {
        same_time(&part, || write(&dir, "drive.ink", &wheels(x)));
        let loaded = load(&m, &[], &[]);
        let d = loaded.as_ref().unwrap();
        assert_eq!(d.resumed, 0);
        assert!((value(d, "length") - (2.0 * x as f64 + 20.0 * std::f64::consts::PI)).abs() < 1e-9);
        let (Some(Value::Vec(route)), Some(Value::Vec(again))) = (d.def("route"), d.def("again")) else { panic!("missing routes") };
        assert!(Arc::ptr_eq(route, again));
        assert!(d.path_calls.is_empty());
        assert_eq!(made(&loaded), made(&cold(&m, &[], &[])));
        // Applying the same functions as values bypasses direct-call reuse.
        let plain = source
            .replace("(belt-loop-path drive.wheels)", "(apply belt-loop-path (vec drive.wheels))")
            .replace("(path-link-at again 0 4)", "(apply path-link-at (vec again 0 4))");
        let reference = Doc::load_str_in(&CORE, &plain, &m.display().to_string(), &dir, &[]).unwrap();
        assert_eq!(format!("{:?}", d.g.nodes), format!("{:?}", reference.g.nodes));
        assert_eq!(format!("{:?}", d.checks), format!("{:?}", reference.checks));
        let frames = |doc: &Doc| doc.assembly("root").unwrap().instances.iter().map(|i| i.at).collect::<Vec<_>>();
        assert_eq!(frames(d), frames(&reference));
        assert_ne!(frames(d)[0], frames(d)[2]);
    }
}

#[test]
fn cable_routing_tracks_moved_cards_and_proves_every_pair_clear() {
    let dir = Scratch::new("routed-cards");
    let file = dir.join("controller.ink");
    let source = std::fs::read_to_string("../../demos/controller.ink").unwrap();
    let mut cuts = Vec::new();
    for pose in [0., 1. / 3., 2. / 3., 1., 0.] {
        write(&dir, "controller.ink", &source.replace("(param pose 0)", &format!("(param pose {pose})")));
        let start = std::time::Instant::now();
        let mut d = load(&file, &[], &[]).unwrap();
        let ms = start.elapsed().as_secs_f64() * 1000.;
        let Some(Value::Vec(values)) = d.def("cuts") else { panic!("missing cut list") };
        let lengths: Vec<_> = values
            .iter()
            .map(|v| match v {
                Value::Field(f, _) => d.load_eval(*f),
                _ => panic!("expected length"),
            })
            .collect();
        assert_eq!(lengths.len(), 11);
        eprintln!("pose {pose} rebuilt in {ms:.3} ms, mm {lengths:?}");
        assert_ne!(cuts.last(), Some(&lengths));
        cuts.push(lengths);
        assert!(load(&file, &[], &[]).unwrap().resumed > d.resumed);
        let ctx = d.ctx(&[], 0.).unwrap();
        let items = d.items("root").unwrap();
        let target = d.target("root");
        let mut v = view::ModelView::new(d, ctx);
        let plan = interfere::plan(&mut v, items, target.as_ref(), None, None).unwrap();
        assert!(plan.unbounded_items.is_empty() && plan.unsolved_items.is_empty() && !plan.planning_incomplete);
        let pairs = plan.run(&mut v, None, &|_| None).unwrap();
        assert!(!pairs.is_empty());
        for pair in pairs {
            assert_eq!(pair.status(), claims::Status::Holds, "{:?} at {pose}", pair.items);
        }
    }
    assert_eq!(cuts.first(), cuts.last());
}
