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
    // This test evicts every file in the process. Other tests need to reload their own copies.
    const CHILD: &str = "INK_TEST_WARM_CAPACITY";
    if std::env::var_os(CHILD).is_none() {
        let result = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", std::thread::current().name().unwrap()]).env(CHILD, "1").output().unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(result.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&result.stderr));
        return;
    }
    let dir = Scratch::new("warm-most");
    for i in 0..crate::warm::MOST + 3 {
        write(&dir, &format!("m{i}.ink"), "(import \"std\")\n(def a 1)\n");
        load(&dir.join(format!("m{i}.ink")), &[], &[]).unwrap();
        assert!(crate::warm::kept().len() <= crate::warm::MOST);
    }
    let kept = crate::warm::kept();
    assert_eq!(kept.len(), crate::warm::MOST);
    assert!(!kept.iter().any(|k| k.path() == dir.join("m0.ink")));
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
    let naming = |name: &str, extra: u32| format!(r#"{{"fam": {{"members": {{"{name}": {{"extra": {extra}}}}}}}}}"#);
    // The index can appear, grow or change just the three letters of the member's name.
    for before in [None, Some(naming("bar", 9)), Some(naming("bar", 10))] {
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

/// `run` where loads write what they keep to disk and read it, as other processes do (`warm::stored`).
fn on_disk<T>(run: impl FnOnce() -> T) -> T {
    crate::warm::stored::ON.set(true);
    let r = run();
    crate::warm::stored::ON.set(false);
    r
}

/// `m` loaded as another process would: with nothing kept in this one.
fn elsewhere(m: &Path) -> R<Doc> {
    crate::warm::forget_warm(Some(m));
    let d = on_disk(|| load(m, &[], &[]));
    assert_eq!(made(&d), made(&cold(m, &[], &[])));
    d
}

/// A proof reads a machine's joints from a load without its wires. Kept as the load every check starts from, it hid a
/// short circuit in an imported cabinet from all of them.
#[test]
fn a_load_without_wires_is_kept_apart_from_one_with_them() {
    let dir = Scratch::new("warm-unwired");
    write(
        &dir,
        "box.ink",
        r#"(import "std")
(body term (shape (box 20 20 20)) (port out (at (move 0 0 10)) (pins + -) (pitch 8)))
(assembly cabinet (instance a term) (instance b term (at (move 80 0 0)))
  (wiring wires (wire short a/out/+ b/out/- (pvc-wire 20 "red"))))
"#,
    );
    write(&dir, "model.ink", "(import \"std\")\n(import \"box.ink\" as c)\n(param h 2)\n(assembly root (instance m c.cabinet (at (move 0 0 h))))\n");
    let m = dir.join("model.ink");
    let wires = |d: &Doc| d.assemblies.iter().map(|a| a.wirings.len()).sum::<usize>();
    let first = load(&m, &[], &[]).unwrap();
    let wired = wires(&first);
    assert!(wired > 0);
    // In one process, and from what another wrote.
    for disk in [false, true] {
        crate::warm::forget_warm(Some(&m));
        let joints = || first.reloader().unwrap().unwired().with_coordinates("root").unwrap();
        let joints = if disk { on_disk(joints) } else { joints() };
        assert!(wires(&joints) < wired, "the load for the joints leaves the wires out");
        if disk {
            crate::warm::forget_warm(Some(&m));
        }
        let read = || load(&m, &[], &[]);
        let after = if disk { on_disk(read) } else { read() };
        assert_eq!(wires(after.as_ref().unwrap()), wired, "on disk: {disk}");
        assert_eq!(made(&after), made(&cold(&m, &[], &[])));
    }
}

/// What a document holds of nearly every kind: functions and closures, records read whole and in part, a family's
/// member, text, frames, a published mass, a relation, a sheet, claims, a list held twice.
const HOLDS: &str = r#"(import "std")
(import "v/m1.ink" as m)
(param w 12 (tol -0.1 0.1) (limits 2 40))
(def half (/ w 2))
(param label "Ada" (len 1 9))
(def table (read-json "table.json"))
(def row (get (get table "rows") "r7"))
(def small (read-json "small.json"))
(fn grow (x ...) (map (lambda (i) (+ i w)) x))
(def adder (let ((k 3mm)) (lambda (v) (+ v k (get small "a")))))
(def many (vec 1 2.5in (grow 1 2) (grow 1 2)))
(def twice (vec many many))
(def sheet-a (sheet (polygon (vec (vec 0 0) (vec 40 0) (vec 40 30) (vec 0 30))) (vec) 2 0.4 (vec (sheet-bend (vec 20 30) (vec 20 0) 90 2))))
(body plate (shape (box w (adder 4) 3)) (attr mass 20g) (frame top (at (move 0 0 1.5) (rot-z 30))))
(body bent (shape (sheet-folded sheet-a)))
(body (peg (d 4)) (shape (cylinder-z (/ d 2) m.size)) (attr density 0.00785g/mm3))
(assembly root (instance a plate) (instance b (peg 6) (frame-of a top) (turn z (* 10deg/s t)) (limits -90 90)) (instance c bent (at (move 60 0 0))))
(require wide (value w > 1))
"#;

fn holds(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir.join("v")).unwrap();
    write(&dir.join("v"), family::INDEX, r#"{"fam": {"members": {"m1": {"size": 3}, "m2": {"size": 4}}}}"#);
    write(&dir.join("v"), "fam.ink", "(members spec name)\n(def size (get spec \"size\"))\n(def called name)\n");
    let rows: Vec<String> = (0..60).map(|i| format!(r#""r{i}": {{"n": {i}.25, "s": "{}"}}"#, "x".repeat(150))).collect();
    write(dir, "table.json", &format!(r#"{{"rows": {{{}}}}}"#, rows.join(", ")));
    write(dir, "small.json", r#"{"a": 0.1, "b": [1, 2]}"#);
    write(dir, "holds.ink", HOLDS);
    write(dir, "model.ink", MODEL);
    dir.join("model.ink")
}

/// Reads of the import what a load after it may.
const MODEL: &str = r#"(import "std")
(import "holds.ink" as h)
(def n (get h.row "n"))
(def again (get (get h.table "rows") "r8"))
(def grown (nth (h.grow 5) 0))
(def added (h.adder n))
(def listed (len h.twice))
(body peg2 (shape (min (shape-of h.plate) (move (shape-of h.bent) 20 0 0))))
(assembly root (instance all h.root) (instance p peg2 (frame-of all/b)) (instance q (h.peg 2) (at (move 0 0 40))))
(require wide (value h.w > 1))
"#;

#[test]
fn a_single_command_keeps_only_the_imports_for_its_coordinate_reload() {
    let dir = Scratch::new("warm-single");
    let m = holds(&dir);
    elsewhere(&m).unwrap();
    let copies = || crate::warm::kept().iter().filter(|k| k.path() == m).count();
    crate::single_command(false);
    assert_eq!(elsewhere(&m).unwrap().resumed, 2);
    assert_eq!(copies(), 0);

    crate::single_command(true);
    let d = elsewhere(&m).unwrap();
    assert_eq!(copies(), 1);
    // Disk reads are off now. The reload takes the saved imports.
    let (warm, cold) = coordinates(&d, "root", false);
    assert_eq!(warm.as_ref().unwrap().resumed, 2);
    assert_eq!(made_with_coordinates(&warm), made_with_coordinates(&cold));
    assert_eq!(copies(), 0);
    crate::warm::ONE_SHOT.set(None);
}

#[test]
fn another_process_starts_from_what_this_one_kept_on_disk() {
    let dir = Scratch::new("warm-disk");
    let m = holds(&dir);
    let first = elsewhere(&m).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(first.resumed, 0);
    let d = elsewhere(&m).unwrap();
    assert_eq!(d.resumed, 2, "starts after the imports");
    // What the rest of the file reads of them is there, and what they hold is counted.
    for name in ["n", "grown", "added", "listed"] {
        assert_eq!(value(&d, name), value(&first, name), "{name}");
    }
    let said = |d: &Doc| {
        let defs: Vec<_> = d.defs.iter().map(|(n, v)| (n.clone(), format!("{v:?}"))).collect();
        let params: Vec<_> =
            d.params.iter().enumerate().map(|(i, p)| (p.name.clone(), p.tol, d.param_limits.get(&i).copied(), d.param_said.get(&i).map(|s| s.unit.name))).collect();
        let checks = format!("{:?} {:?} {:?}", d.checks, d.texts, d.solves);
        (defs, params, checks, d.lists.held(), d.asserts.iter().map(|a| (a.name.clone(), a.text.clone())).collect::<Vec<_>>())
    };
    let whole = said(&cold(&m, &[], &[]).unwrap());
    assert_eq!(said(&d), whole);
    assert_eq!(said(&first), whole);
    // A list standing twice is still one, held once.
    let Some(Value::Vec(twice)) = d.def("h.twice") else { panic!("no list") };
    assert!(matches!(&twice[..], [Value::Vec(a), Value::Vec(b)] if Arc::ptr_eq(a, b)));
    // The file edited after its imports starts there; before them, or what they read, it does not.
    write(&dir, "model.ink", &format!("{MODEL}(def more (* 2 h.w))\n"));
    let d = elsewhere(&m).unwrap();
    assert_eq!((d.resumed, value(&d, "more")), (2, 24.0));
    for (file, text) in [("small.json", r#"{"a": 0.2, "b": [1, 2]}"#), ("holds.ink", &*HOLDS.replace("(param w 12 ", "(param w 13 "))] {
        same_time(&dir.join(file), || write(&dir, file, text));
        assert_eq!(elsewhere(&m).unwrap().resumed, 0, "{file} edited");
        assert_eq!(elsewhere(&m).unwrap().resumed, 2, "and kept again");
    }
    write(&dir, "model.ink", &format!("; first\n{MODEL}"));
    assert_eq!(elsewhere(&m).unwrap().resumed, 0);
    // Coordinates of an assembly its imports built are another load's.
    let d = elsewhere(&m).unwrap();
    for (target, resumed) in [("root", 2), ("h.root", 0)] {
        crate::warm::forget_warm(Some(&m));
        let (warm, cold) = on_disk(|| coordinates(&d, target, false));
        assert_eq!(warm.as_ref().unwrap().resumed, resumed, "{target}");
        assert_eq!(made_with_coordinates(&warm), made_with_coordinates(&cold), "{target}");
    }
}

/// What a parts list reads of its bodies' own files: a load from disk has parsed only the file it was asked for.
#[test]
fn a_load_from_disk_has_the_forms_of_every_file_it_read() {
    let dir = Scratch::new("warm-disk-forms");
    let m = holds(&dir);
    // Text no other test's load parses meanwhile.
    write(&dir, "holds.ink", &format!("{HOLDS}; {}\n", dir.display()));
    elsewhere(&m).unwrap();
    crate::load::forget_parsed();
    crate::warm::forget_warm(Some(&m));
    let d = on_disk(|| load(&m, &[], &[])).unwrap();
    assert_eq!(d.resumed, 2);
    crate::load::forget_parsed();
    let files: Vec<PathBuf> = d.files_read().iter().filter(|(p, k)| k.is_some() && p.extension().is_some_and(|x| x == "ink")).map(|f| f.0.clone()).collect();
    assert_eq!(files.len(), 3, "{files:?}");
    for f in &files {
        assert_eq!(format!("{:?}", d.parsed_forms(f)), format!("{:?}", parse(&std::fs::read_to_string(f).unwrap()).ok()), "{}", f.display());
    }
    // One changed since is not what was read.
    crate::load::forget_parsed();
    write(&dir, "holds.ink", "(def w 1)\n");
    assert!(d.parsed_forms(&dir.join("holds.ink")).is_none());
}

/// Every worker loading at once leaves none for another to wait on.
#[test]
fn loads_from_disk_on_every_worker_at_once_end() {
    let dir = Scratch::new("warm-disk-workers");
    let m = holds(&dir);
    elsewhere(&m).unwrap();
    // (Rayon's own pool: the one a load's threads would ask.)
    let resumed = rayon::broadcast(|_| {
        crate::warm::forget_warm(Some(&m));
        on_disk(|| load(&m, &[], &[])).unwrap().resumed
    });
    assert!(resumed.iter().all(|&n| n >= 2), "{resumed:?}");
}

/// What a file's loads ask first is told whole, never by a load that started past most of it.
#[test]
fn a_load_from_disk_and_those_after_it_leave_the_hints_as_they_were() {
    let dir = Scratch::new("warm-disk-hints");
    write(&dir, "a.ink", "(import \"std\")\n(body part (shape (extrude-z (polygon (vec (vec 0 0) (vec 9 0) (vec 9 7) (vec 0 7))) 0 1)))\n");
    write(&dir, "m.ink", "(import \"std\")\n(import \"a.ink\" as a)\n(def k 1)\n");
    let m = dir.join("m.ink");
    elsewhere(&m).unwrap();
    let partial = |d: &Doc| d.source.as_ref().unwrap().polygons.partial.load(std::sync::atomic::Ordering::Relaxed);
    assert!(!partial(&load(&m, &[], &[]).unwrap()));
    crate::warm::forget_warm(Some(&m));
    for resumed in [2, 3] {
        let d = on_disk(|| load(&m, &[], &[])).unwrap();
        assert_eq!((d.resumed, partial(&d)), (resumed, true));
    }
}

/// A param given a value starts from the load without it where only the file itself declares it.
#[test]
fn a_param_of_the_file_itself_given_a_value_starts_after_the_imports() {
    let dir = Scratch::new("warm-given");
    write(&dir, "a.ink", "(param k 2)\n(param word \"a\")\n(body part (shape (box k k k)))\n");
    write(&dir, "m.ink", "(import \"std\")\n(import \"a.ink\")\n(import \"a.ink\" as a)\n(param w 5 (cases 6 7))\n(param say \"yes\" (len 1 4))\n(def out (* w k a.k))\n");
    let m = dir.join("m.ink");
    let number = |n: &str, v: f64| (n.to_string(), Given::from(v));
    let given: Vec<(Vec<(String, Given)>, f64, usize)> = vec![
        (vec![number("w", 6.0)], 24.0, 3),
        (vec![number("w", 7.0), ("say".into(), Given::text("no"))], 28.0, 3),
        // An import's own, by its name or its namespace's, or one no file has there.
        (vec![number("k", 3.0)], 30.0, 0),
        (vec![number("a.k", 3.0)], 30.0, 0),
        (vec![("word".into(), Given::text("b"))], 20.0, 0),
        (vec![("w".into(), Given::case(1))], 28.0, 0),
    ];
    let try_all = |fresh: bool| {
        for (o, out, resumed) in &given {
            if fresh {
                crate::warm::forget_warm(Some(&m));
            }
            let d = load(&m, o, &[]);
            assert_eq!((d.as_ref().unwrap().resumed, value(d.as_ref().unwrap(), "out")), (*resumed, *out), "{o:?}, fresh {fresh}");
            assert_eq!(made(&d), made(&cold(&m, o, &[])), "{o:?}");
            assert_eq!(format!("{:?}", d.unwrap().overrides), format!("{:?}", cold(&m, o, &[]).unwrap().overrides));
        }
    };
    load(&m, &[], &[]).unwrap();
    try_all(false);
    on_disk(|| {
        crate::warm::forget_warm(Some(&m));
        load(&m, &[], &[]).unwrap();
        try_all(true);
        // And the other way: what a load given one kept is a start for a load given none.
        crate::warm::forget_warm(Some(&m));
        write(&dir, "a.ink", "(param k 4)\n(param word \"a\")\n(body part (shape (box k k k)))\n");
        assert_eq!(load(&m, &[number("w", 6.0)], &[]).unwrap().resumed, 0);
        crate::warm::forget_warm(Some(&m));
        let d = load(&m, &[], &[]);
        assert_eq!((d.as_ref().unwrap().resumed, value(d.as_ref().unwrap(), "out")), (3, 80.0));
        assert_eq!(made(&d), made(&cold(&m, &[], &[])));
    });
}

/// A param's case is worked out where it is declared: a load that starts after that has it from the copy.
#[test]
fn a_case_of_an_imports_param_is_what_it_was_when_the_file_is_edited() {
    let dir = Scratch::new("warm-case");
    write(&dir, "a.ink", "(param k 2 (cases 3 4))\n(param word \"a\" (cases \"bb\" \"ccc\"))\n(def long (if (== word \"bb\") 2 1))\n");
    let text = "(import \"std\")\n(import \"a.ink\")\n(def out (+ k (* 10 long)))\n";
    let m = dir.join("m.ink");
    for (o, out) in [(vec![("k".to_string(), Given::case(1))], 14.0), (vec![("word".to_string(), Given::case(0))], 22.0)] {
        for (edit, resumed) in [("", 0), ("(def more 1)\n", 2), ("(def more 2)\n", 2)] {
            write(&dir, "m.ink", &format!("{text}{edit}"));
            let d = load(&m, &o, &[]);
            assert_eq!((d.as_ref().unwrap().resumed, value(d.as_ref().unwrap(), "out")), (resumed, out), "{o:?} {edit}");
            assert_eq!(made(&d), made(&cold(&m, &o, &[])));
        }
    }
}

/// A file changed while it was being loaded has the stamp it has now and the content it had: it is compared by its bytes.
#[test]
fn a_file_changed_as_it_was_loaded_is_not_taken_for_what_it_was() {
    let dir = Scratch::new("warm-changed-midway");
    let m = model(&dir);
    let c = dir.join("c.ink");
    let began = std::time::SystemTime::now();
    let old = began - std::time::Duration::from_secs(60);
    std::fs::File::options().write(true).open(&c).unwrap().set_modified(old).unwrap();
    assert!(crate::load::stamp(&c, began).unwrap().is_none());
    load(&m, &[], &[]).unwrap();
    let k = crate::warm::kept().iter().rev().find(|k| k.path() == m).cloned().unwrap();
    // Changed (its ctime) as the load began, whatever its times say it was modified.
    assert!(k.stamps().all(|s| s.is_none()));
}

#[test]
fn a_kept_file_cut_short_or_changed_is_no_start() {
    let dir = Scratch::new("warm-disk-torn");
    let m = holds(&dir);
    elsewhere(&m).unwrap();
    let kept = on_disk(|| crate::warm::stored::kept_file(&m).unwrap());
    let whole = std::fs::read(&kept).unwrap();
    for torn in [&whole[..whole.len() - 1], &whole[..whole.len() / 2], &whole[..5], &[]] {
        std::fs::write(&kept, torn).unwrap();
        assert_eq!(elsewhere(&m).unwrap().resumed, 0);
    }
    assert_eq!(elsewhere(&m).unwrap().resumed, 2);
    for at in (0..whole.len()).step_by(whole.len() / 40) {
        let mut bytes = std::fs::read(&kept).unwrap();
        bytes[at] ^= 0x10;
        std::fs::write(&kept, &bytes).unwrap();
        assert_eq!(elsewhere(&m).unwrap().resumed, 0, "byte {at}");
    }
}

/// A form no one said how to write: its document is loaded from the start by each process.
#[test]
fn a_document_holding_what_cannot_be_written_is_not_kept() {
    struct Dial;
    impl Form for Dial {
        fn name(&self) -> &str {
            "dial"
        }
    }
    struct Dials;
    impl Package for Dials {
        fn name(&self) -> &'static str {
            "dials"
        }
        fn forms(&self) -> &'static [&'static str] {
            &["dial"]
        }
        fn code(&self) -> Option<u128> {
            Some(1)
        }
        fn read(&self, _: &mut Reader, _: &Sexp, _: &str, _: &[Sexp]) -> R<Arc<dyn Form>> {
            Ok(Arc::new(Dial))
        }
    }
    static WITH: Registry = Registry::new(&[&Dials]);
    let dir = Scratch::new("warm-disk-dial");
    let m = dir.join("m.ink");
    for (name, form, resumed) in [("plain", "", 2), ("dialled", "(dial)", 0)] {
        write(&dir, "a.ink", &format!("(def k 2)\n{form}\n"));
        write(&dir, "m.ink", &format!("(import \"std\")\n(import \"a.ink\" as a)\n(def {name} a.k)\n"));
        for resumed in [0, resumed] {
            crate::warm::forget_warm(Some(&m));
            assert_eq!(on_disk(|| Doc::load_file_importing(&WITH, &m, &[], &[])).unwrap().resumed, resumed, "{name}");
        }
    }
}

/// An import states a mass for another size of a body a count built, and reads its density as it loads: that is found in
/// the whole file, so not even an error further down it may stay in what is kept after the imports.
#[test]
fn a_mass_published_for_another_size_is_found_again_from_a_kept_copy() {
    let dir = Scratch::new("warm-published");
    write(&dir, "size.json", "{\"n\": 4}");
    write(
        &dir,
        "part.ink",
        "(import \"std\")\n(param n 2)\n(body rail (shape (box (* 10 (len (range n))) 10 10)) (attr mass 8g) (attr mass-params (read-json \"size.json\")))\n\
         (def rho (attr-of rail density))\n(def seen (by-body rail density))\n",
    );
    let model = |rest: &str| format!("(import \"std\")\n(import \"part.ink\" as p)\n{rest}(def rho p.rho)\n(assembly root (instance a p.rail))\n");
    let (good, bad) = (model(""), model("(def wrong (nothing 1))\n"));
    write(&dir, "model.ink", &good);
    let m = dir.join("model.ink");
    // 8 g is published for 40 mm of it.
    let weighs = |d: Doc| assert!((value(&d, "rho") - 0.002).abs() < 1e-9, "{}", value(&d, "rho"));
    weighs(cold(&m, &[], &[]).unwrap());
    on_disk(|| load(&m, &[], &[]).map(weighs)).unwrap();
    weighs(on_disk(|| elsewhere(&m)).unwrap());
    write(&dir, "model.ink", &bad);
    fails_with(&on_disk(|| elsewhere(&m)), "unknown");
    fails_with(&load(&m, &[], &[]), "unknown");
    write(&dir, "model.ink", &good);
    weighs(load(&m, &[], &[]).unwrap());
    weighs(on_disk(|| elsewhere(&m)).unwrap());
    write(&dir, "size.json", "{\"n\": 8}");
    assert!((value(&on_disk(|| elsewhere(&m)).unwrap(), "rho") - 0.001).abs() < 1e-9);
}

/// The machine accepts at most two sections. It must still get the rail's density from
/// the four-section rail its maker weighed. Actually asking for four still fails.
#[test]
fn weighing_a_nested_part_stops_inside_the_import() {
    let dir = Scratch::new("published-inside");
    write(&dir, "part.ink", r#"(import "std") (param n 2) (body rail (shape (box (* 10 (len (range n))) 10 10)) (attr mass 8g) (attr mass-params (data n 4))) (param finish 0)"#);
    write(&dir, "machine.ink", r#"(let ((coat 1)) (import "part.ink" as p (finish coat)) (def stop (nth (vec 0 1 2) (len (range p.n)))))"#);
    write(&dir, "print.ink", r#"(import "std") (import "machine.ink" as m) (def rho (attr-of m.p.rail density)) (def seen (by-body m.p.rail density))"#);
    let file = dir.join("print.ink");
    let d = cold(&file, &[], &[]).unwrap();
    assert!((value(&d, "rho") - 0.002).abs() < 1e-9);
    fails_with(&cold(&file, &[("m.p.n".into(), Given::from(4.))], &[]), "index 4 out of range");
}

/// Parts published for one other size are weighed in one short load of the file, not one each: forty took 9 s where they took 0.4.
/// A load that was cancelled is no answer, and is made again.
#[test]
fn parts_published_for_one_size_share_a_load_and_a_cancelled_one_is_made_again() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = Scratch::new("published-shared");
    let part = |name: &str| format!("(body {name} (shape (box (* 10 (len (range n))) 10 10)) (attr mass 8g) (attr mass-params (data n 4)))\n");
    write(&dir, "m.ink", &format!("(import \"std\")\n(param n 2)\n{}{}{}(assembly root (instance a a))\n", part("a"), part("b"), part("c")));
    let mut d = cold(&dir.join("m.ink"), &[], &[]).unwrap();
    let cancel = Arc::new(AtomicBool::new(true));
    d.source.as_mut().unwrap().cancel = Some(cancel.clone());
    let all: Vec<usize> = (0..d.solves.len()).collect();
    d.settle_masses(&all);
    assert_eq!((d.found.len(), d.configurations.len()), (0, 0));
    cancel.store(false, Ordering::Relaxed);
    d.settle_masses(&all);
    assert_eq!((d.found.len(), d.configurations.len()), (3, 1));
}

/// A part gone from the first catalog is still in an older one behind it. The table that says so may change while the process lives, and a load
/// already made does not outlast it. A project's own part of that name is its own.
#[test]
fn a_part_gone_from_the_catalog_is_refused_from_an_older_one_as_soon_as_its_table_says_so() {
    let dir = Scratch::new("gone-part");
    let dirs = [dir.join("new"), dir.join("old")];
    for d in dirs.iter().chain([&dir.join("own")]) {
        std::fs::create_dir_all(d.join("parts/m")).unwrap();
    }
    let part = "(import \"std\") (body part (shape (sphere 1)))";
    write(&dirs[1], "parts/m/part.ink", part);
    dirs.iter().for_each(|d| write(&d.join("parts"), "LICENSE.txt", "a catalog"));
    let design = "(import \"parts/m/part.ink\" as p) (assembly root (instance cell p.part))";
    write(&dir, "main.ink", design);
    let main = dir.join("main.ink");
    // Imports resolve the catalog root even when the table itself does not exist yet.
    let watched = dirs[0].canonicalize().unwrap().join("parts").join("old-names.json");
    let (says, none) = (r#"{"paths":{"m/part.ink":{"gone":"nobody makes it"}},"frames":[]}"#, r#"{"paths":{},"frames":[]}"#);
    for table in [None, Some(says), Some(none), Some(says)] {
        if let Some(t) = table {
            std::fs::write(&watched, t).unwrap();
        }
        for _ in 0..2 {
            let d = load(&main, &[], &dirs);
            if table == Some(says) {
                assert!(d.err().expect("the old copy is refused").message.ends_with("m/part.ink no more. nobody makes it"));
            } else {
                let d = d.unwrap_or_else(|e| panic!("{e:?}"));
                assert!(d.files_to_watch().any(|(f, key)| *f == watched && key.is_some() == table.is_some()), "the load rests on the table");
            }
        }
    }
    write(&dir.join("own"), "parts/m/part.ink", part);
    write(&dir.join("own"), "main.ink", design);
    load(&dir.join("own/main.ink"), &[], &dirs).unwrap_or_else(|e| panic!("{e:?}"));
}

/// A design that counts, chooses and draws an outline by what it measures of a part that is an estimate loads as it did where the part was
/// not marked, from the start or from a copy, and every answer about it is an estimate. One that only places by it is one where it reads it.
#[test]
fn a_design_built_by_a_number_measured_on_an_estimate_loads_and_is_an_estimate() {
    let dir = Scratch::new("measured");
    let write = |name: &str, text: &str| write(&dir, name, text);
    let part = |shape: &str| write("part.ink", &format!("(body box1 (shape {shape}) (frame top (at (move 0 0 (tag \"estimated: how thick\" 6)))))"));
    let head = "(import \"std\")\n(import \"part.ink\" as p)\n(def hi (nth (bounds (shape-of p.box1)) 1))\n(def w (nth hi 0))\n(body far (shape (box 1 1 1)))\n";
    let main = dir.join("main.ink");
    let whys = |d: &Doc| d.inexact(&[d.body("far").unwrap().shape], &[], &d.load_ctx()).estimated;
    let marked = "(tag \"estimated: feature guessed\" (box 20 20 20))";
    for uses in [
        "(def n (len (range (floor (/ w 3)))))",
        "(def n (if (> w 5) 3 1))",
        "(def q (polygon (vec (vec 0 0) (vec w 0) (vec w w))))",
        "(param n 3 (limits 0 w))",
        "(def n (if (> (nth (get (frame-of p.box1 top) \"origin\") 2) 5) 3 1))",
        "(def none (bounds (max (shape-of p.box1) (slab-x 50 60)) (vec)))",
        "(def n (profile-reach (tag \"estimated: feature guessed\" (circle-2d 5))))",
    ] {
        part(marked);
        write("main.ink", &format!("{head}{uses}\n(assembly root (instance a far))\n"));
        for d in [cold(&main, &[], &[]), load(&main, &[], &[]), load(&main, &[], &[])] {
            let d = d.unwrap_or_else(|e| panic!("{uses}: {}", e.message));
            assert!(whys(&d).iter().any(|w| w.starts_with("the design is built by a number measured on an estimate: ")), "{uses}: {:?}", whys(&d));
            assert!(d.load_warnings.iter().any(|w| w.contains("Every answer about it is an estimate")), "{uses}: {:?}", d.load_warnings);
        }
    }
    // Known for sure, the same design is sure again.
    let counts = format!("{head}(def n (len (range (floor (/ w 3)))))\n(assembly root (instance a far))\n");
    write("main.ink", &counts);
    part("(box 20 20 20)");
    let d = load(&main, &[], &[]).unwrap();
    assert!(whys(&d).is_empty() && d.load_warnings.is_empty(), "{:?} {:?}", whys(&d), d.load_warnings);
    part(marked);
    write("main.ink", &format!("{head}(assembly root (instance a far) (instance b far (at (move (* 2 w) 0 0))))\n"));
    let d = load(&main, &[], &[]).unwrap();
    assert!(whys(&d).is_empty() && d.load_warnings.is_empty(), "it is placed by it: {:?} {:?}", whys(&d), d.load_warnings);
    write("main.ink", &format!("{counts}(def wrong (nth hi 9))\n"));
    assert!(!load(&main, &[], &[]).err().expect("it has another fault").message.contains("estimate"));
}

const PAINTED: &str = r##"(import "std")
(import "part.ink" as p)
(param reach 100 (limits 98 102))
(body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4))
  (attr color "#123456") (attr transmission 0.5) (attr glow 2))
(assembly pair (instance a socket (at (rot-y 90))) (instance b socket (at (rot-y -90) (move reach 0 0)))
  (wiring loom (wire lead a/p b/p (fep-wire 24) (length 130))))
(assembly root (instance pair pair) (instance side p.post (at (move 50 100 0))))
(require length (value reach <= 100))
"##;

fn painted(file: &Path, src: &str, reuse: bool) -> Doc {
    std::fs::write(file, src).unwrap();
    let read = || Doc::load_live_drawing(&CORE, file, &[], &[], None, None).map_err(|(e, _)| e);
    let d = on_disk(read);
    crate::warm::COLD.set(true);
    let cold = read();
    crate::warm::COLD.set(false);
    assert_eq!(made(&d), made(&cold));
    let (d, cold) = (d.unwrap(), cold.unwrap());
    assert_eq!(d.resumed == d.root_forms, reuse, "{src}");
    assert_eq!(d.source.as_ref().unwrap().src, src);
    let look = |d: &Doc| d.bodies.iter().map(|b| crate::look::Look::of(&b.attrs)).collect::<Vec<_>>();
    assert_eq!(look(&d), look(&cold));
    d
}

#[test]
fn a_wired_check_can_share_its_model_but_never_a_skipped_limit() {
    let dir = Scratch::new("warm-check");
    let file = dir.join("machine.ink");
    write(&dir, "part.ink", "(body post (shape 1))");
    let source = PAINTED
        .replace("(assembly pair", "(t-span 0 1s)\n(assembly (pair (u 100))")
        .replace("move reach", "move u")
        .replace("instance pair pair", "instance pair (pair (+ reach (* 7 (/ t 1s))))");
    let check = |text: &str, reuse: bool| {
        std::fs::write(&file, text).unwrap();
        let d = elsewhere(&file).unwrap();
        assert_eq!(d.resumed == d.root_forms, reuse, "{text}");
        let (joints, cold) = on_disk(|| coordinates(&d, "root", false));
        assert_eq!(made_with_coordinates(&joints), made_with_coordinates(&cold));
        let with = joints.unwrap();
        assert!(!with.coords.is_empty());
        assert_eq!(with.resumed == with.root_forms, reuse);
        d
    };
    crate::single_command(true);
    check(&source, false);
    check(&format!("{source}; note\n"), true);
    let red = source.replace("#123456", "#ff0000");
    let d = check(&red, true);
    assert_eq!(d.g.as_const(crate::look::Look::of(&d.body("socket").unwrap().attrs).color.unwrap()[0]), Some(1.));
    let strict = red.replace("<= 100", "<= 99");
    let d = check(&strict, false);
    assert_eq!(d.asserts.iter().find(|a| a.name == "length").unwrap().text, "(value reach <= 99)");
    same_time(&dir.join("part.ink"), || write(&dir, "part.ink", "(body post (shape 2))"));
    check(&strict, false);
    let by_paint = source.replace("reach <=", "(nth (attr-of socket color) 0) <=");
    check(&by_paint, false);
    let changed = by_paint.replace("#123456", "#ff0000");
    check(&changed, false);
    check(&format!("; moved lines\n{changed}"), false);
    crate::warm::ONE_SHOT.set(None);
}

#[test]
fn a_settled_drawing_takes_new_paint_but_the_check_reads_the_new_claim() {
    let dir = Scratch::new("warm-paint");
    let file = dir.join("machine.ink");
    write(&dir, "part.ink", "(body post (shape 1))");
    painted(&file, PAINTED, false);
    let red = PAINTED.replace("#123456", "#ff0000");
    let d = painted(&file, &red, true);
    assert_eq!(d.g.as_const(crate::look::Look::of(&d.body("socket").unwrap().attrs).color.unwrap()[0]), Some(1.0));
    let still = on_disk(|| Doc::load_drawing(&CORE, &file, &[])).unwrap();
    assert_ne!(still.resumed, still.root_forms);
    let edited = red.replace("<= 100", "<= 101") + "; finish\n";
    painted(&file, &edited, true);
    let checked = load(&file, &[], &[]).unwrap();
    assert!(checked.drawing.is_none());
    assert_eq!(checked.asserts.iter().find(|a| a.name == "length").unwrap().text, "(value reach <= 101)");
    painted(&file, PAINTED, true);
    painted(&file, &format!("; line numbers change\n{red}"), false);
}

#[test]
fn a_drawing_does_not_repaint_a_changed_part_or_a_color_that_moves_one() {
    let dir = Scratch::new("warm-paint-read");
    let file = dir.join("machine.ink");
    write(&dir, "part.ink", "(body post (shape 1))");
    painted(&file, PAINTED, false);
    let red = PAINTED.replace("#123456", "#ff0000");
    write(&dir, "part.ink", "(body post (shape 2))");
    painted(&file, &red, false);
    let moved = on_disk(|| Doc::load_live_drawing(&CORE, &file, &[], &[("reach".into(), Given::from(101.))], None, None)).unwrap();
    assert_ne!(moved.resumed, moved.root_forms);
    let claim = PAINTED.replace("reach <=", "(nth (attr-of socket color) 0) <=");
    painted(&file, &claim, false);
    painted(&file, &claim.replace("#123456", "#ff0000"), false);
    let by_color = PAINTED.replace("50 100 0", "50 (select (- (nth (attr-of socket color) 0) 0.5) 100 110) 0");
    painted(&file, &by_color, false);
    // A second viewer may have saved how the new file stands while this one still
    // has the old drawing. The old drawing itself must remember it read the colour.
    let moved = by_color.replace("#123456", "#ffffff");
    std::fs::write(&file, &moved).unwrap();
    crate::warm::COLD.set(true);
    on_disk(|| Doc::load_live_drawing(&CORE, &file, &[], &[], None, None)).unwrap();
    crate::warm::COLD.set(false);
    painted(&file, &moved, false);

    // The pair makes this a placed, settled drawing. Its own paint can change, whereas
    // the chain copies the link's paint when it makes each of its bodies.
    let pair = PAINTED.split_once("(param reach").unwrap().1.split_once("(assembly root").unwrap().0;
    let chain = super::guided::in_chain("(cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180)))", "(instance pair pair (at (move 0 500 0)))")
        .replace("(assembly root", &format!("(param reach{pair}(assembly root"))
        .replace("(body link ", r##"(body link (attr color "#abcdef") "##);
    painted(&file, &chain, false);
    painted(&file, &chain.replace("#123456", "#ffffff"), true);
    painted(&file, &chain.replace("#abcdef", "#ffffff"), false);

    // This drawing had to read a requirement to discover a file.
    write(&dir, "limit.json", r#"{"k": 120}"#);
    let read = PAINTED.to_string() + r#"(require from (value reach <= (get (read-json "limit.json") "k")))"#;
    painted(&file, &read, false);
    painted(&file, &read.replace("#123456", "#ffffff"), true);
    painted(&file, &read.replace("<= 100", "<= 101"), false);
}

#[test]
fn an_unfinished_or_guessed_drawing_cannot_supply_a_later_edit() {
    struct Fails;
    impl Package for Fails {
        fn name(&self) -> &'static str {
            "fails"
        }
        fn forms(&self) -> &'static [&'static str] {
            &[]
        }
        fn read(&self, _: &mut Reader, _: &Sexp, _: &str, _: &[Sexp]) -> R<Arc<dyn Form>> {
            unreachable!()
        }
        fn finish(&self, _: &mut Reader) -> R<()> {
            Err(InkError::msg("did not finish"))
        }
    }
    static WITH: Registry = Registry::new(&[&Fails]);
    let dir = Scratch::new("warm-unfinished");
    write(&dir, "part.ink", "(body post (shape 1))");
    let file = dir.join("machine.ink");
    let text = PAINTED.replace("length 130", &format!("length {}", 130. + super::loose::new_mm()));
    std::fs::write(&file, &text).unwrap();
    let kept = || crate::warm::kept().iter().any(|k| k.path() == file && k.laid());
    let guess = Doc::load_guess(&CORE, &file, &[], &[], None, None, None, false).unwrap();
    assert!(guess.guessed() > 0 && !kept());
    let Err((e, _)) = Doc::load_live_drawing(&WITH, &file, &[], &[], None, None) else { panic!() };
    assert_eq!(e.message, "did not finish");
    assert!(!kept());
    let short = PAINTED.replace("length 130", "length 40");
    let refused = painted(&file, &short, false);
    assert!(!refused.bodies_not_laid().is_empty());
    painted(&file, &short.replace("#123456", "#ffffff"), false);
}
