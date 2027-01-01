//! What a stranger's model may do: which files it reads, and how much it may ask of the machine.

use super::*;

fn write(at: &Path, text: &str) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
}

/// Loads `src` as `file`, both ways a file is loaded: whole, and to be drawn.
fn load(file: &Path, src: &str, dirs: &[PathBuf]) -> Result<Doc, String> {
    write(file, src);
    let drawn = Doc::load_drawing(&CORE, file, dirs).map_err(|e| e.message);
    let whole = Doc::load_file_importing(&CORE, file, &[], dirs).map_err(|e| e.message);
    assert_eq!(drawn.as_ref().err(), whole.as_ref().err(), "{src}");
    whole
}

/// A form that reads `path`, of each kind there is, and two imports side by side.
fn readers(path: &str) -> [String; 5] {
    [
        format!("(import \"{path}.ink\")"),
        format!("(import \"{path}.ink\" as a) (import \"{path}.ink\" as b)"),
        format!("(def d (read-json \"{path}.json\"))"),
        format!("(def f (font \"{path}.ttf\"))"),
        format!("(def s (import-stl \"{path}.stl\"))"),
    ]
}

#[cfg(unix)]
#[test]
fn only_a_regular_file_of_a_sensible_size_is_read() {
    let dir = Scratch::new("regular-files");
    let model = dir.join("model.ink");
    for ext in ["ink", "json", "ttf", "stl"] {
        std::fs::create_dir(dir.join(format!("folder.{ext}"))).unwrap();
        std::os::unix::fs::symlink("/dev/zero", dir.join(format!("device.{ext}"))).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(dir.join(format!("pipe.{ext}"))).status().unwrap().success());
        // Sparse: it takes no room on the disk.
        std::fs::File::create(dir.join(format!("huge.{ext}"))).unwrap().set_len(1 << 40).unwrap();
    }
    for (name, why) in [
        ("folder", "it is a directory, not a file"),
        ("device", "it is a device or a pipe, not a file"),
        ("pipe", "it is a device or a pipe, not a file"),
        ("huge", "the most Ink reads"),
    ] {
        for src in readers(name) {
            let e = load(&model, &src, &[]).err().unwrap_or_else(|| panic!("{src} loaded"));
            assert!(e.contains(why), "{src}: {e}");
        }
    }
    // A family's table is read for an import that never names it.
    std::os::unix::fs::symlink("/dev/zero", dir.join("sub-table")).unwrap();
    std::fs::create_dir(dir.join("sub")).unwrap();
    std::fs::rename(dir.join("sub-table"), dir.join("sub/families.json")).unwrap();
    assert!(load(&model, "(import \"sub/part.ink\")", &[]).is_err());
}

#[test]
fn a_published_project_reads_only_its_folder_and_the_catalog() {
    let dir = Scratch::new("published");
    let (project, catalog) = (dir.join("project"), dir.join("catalog"));
    for (at, text) in [
        ("secret.ink", "(def secret 1)"),
        ("secret.json", "{\"a\": 1}"),
        ("catalog/parts/m/part.ink", "(import \"../common.ink\")"),
        ("catalog/parts/common.ink", "(def common 2)"),
    ] {
        write(&dir.join(at), text);
    }
    for (at, text) in [("lib/a.ink", "(import \"../b.ink\") (def d (read-json \"../data.json\"))"), ("b.ink", "(def b 1)"), ("data.json", "{\"a\": 1}")] {
        write(&project.join(at), text);
    }
    let model = project.join("models/m.ink");
    let inside = "(import \"../lib/a.ink\") (import \"../models/../b.ink\" as b) (import \"parts/m/part.ink\")";
    let secret = dir.join("secret").to_string_lossy().replace('\\', "\\\\");
    let outside = ["../../secret", "../lib/../../secret", &secret, "//host/share/x", "\\\\\\\\host\\\\share\\\\x", "C:/x"];

    // Not a published project: all of it as ever, the reads outside it too.
    load(&model, inside, std::slice::from_ref(&catalog)).unwrap();
    load(&model, "(import \"../../secret.ink\") (def d (read-json \"../../secret.json\"))", &[]).unwrap();

    write(&project.join(".ink/origin.json"), "{}");
    load(&model, inside, std::slice::from_ref(&catalog)).unwrap();
    for path in outside {
        for src in readers(path) {
            let e = load(&model, &src, std::slice::from_ref(&catalog)).err().unwrap_or_else(|| panic!("{src} loaded"));
            assert!(e.contains("a published project (.ink/origin.json) reads only"), "{src}: {e}");
        }
    }
    // Nor by way of the catalog, or of a folder above that is taken for one as it has a parts/.
    std::fs::create_dir(dir.join("parts")).unwrap();
    for (src, dirs) in [("(import \"parts/../../secret.ink\")", &catalog), ("(import \"secret.ink\")", &dir.join("."))] {
        assert!(load(&model, src, std::slice::from_ref(dirs)).is_err(), "{src}");
    }
    // Source given as text, for a file of the project.
    assert!(Doc::load_str_in(&CORE, "(import \"../../secret.ink\")", "m", &project.join("models"), &[]).is_err());
}

#[test]
fn any_file_a_model_names_is_found_as_an_import_is() {
    let dir = Scratch::new("found-as-imports");
    let (catalog, design) = (dir.join("catalog"), dir.join("elsewhere/design"));
    let table = "{\"fam\": {\"members\": {\"one\": {\"size\": 4}}}}";
    let mesh = "solid s\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid s\n";
    for (at, text) in [("record.json", "{\"size\": 3}"), ("families.json", table), ("face.ttf", "no font"), ("mesh.stl", mesh)] {
        write(&catalog.join("parts/m").join(at), text);
    }
    let (model, dirs) = (design.join("m.ink"), std::slice::from_ref(&catalog));
    let size = |record: &str| {
        let src = format!("(def size (get (read-json \"parts/m/{record}.json\") \"size\"))");
        let d = load(&model, &src, dirs).unwrap_or_else(|e| panic!("{src}: {e}"));
        let Some((_, Value::Field(f, _))) = d.defs.iter().find(|(n, _)| n == "size") else { panic!("no size") };
        d.load_eval(*f)
    };
    // Published or not: a design that reads a catalog part's data opens anywhere.
    for published in [false, true] {
        if published {
            write(&design.join(".ink/origin.json"), "{}");
        }
        assert_eq!(size("record"), 3.0);
        // A part of a family has its record in the family's table alone.
        assert_eq!(size("one"), 4.0);
        load(&model, "(def s (import-stl \"parts/m/mesh.stl\"))", dirs).unwrap();
        let e = load(&model, "(def f (font \"parts/m/face.ttf\"))", dirs).err().unwrap();
        assert!(e.ends_with("is not a font ink reads"), "found, and read: {e}");
    }
    // Beside the file first, as soon as there is one there.
    write(&design.join("parts/m/record.json"), "{\"size\": 5}");
    assert_eq!(size("record"), 5.0);
}

#[cfg(unix)]
#[test]
fn a_published_projects_links_lead_nowhere_outside_it() {
    use std::os::unix::fs::symlink;
    let dir = Scratch::new("published-links");
    let project = dir.join("project");
    write(&project.join(".ink/origin.json"), "{}");
    write(&project.join("real/part.ink"), "(def part 1)");
    write(&dir.join("secret/part.ink"), "(def part 2)");
    write(&dir.join("secret/families.json"), "{\"fam\": {\"members\": {\"one\": {}}}}");
    symlink("real", project.join("within")).unwrap();
    symlink(project.canonicalize().unwrap().join("real"), project.join("within-absolute")).unwrap();
    symlink("../secret", project.join("out")).unwrap();
    symlink(dir.join("secret/part.ink"), project.join("out.ink")).unwrap();
    symlink("loop", project.join("loop")).unwrap();
    std::fs::create_dir(project.join("table")).unwrap();
    symlink("../../secret/families.json", project.join("table/families.json")).unwrap();
    let model = project.join("m.ink");
    for path in ["within/part.ink", "within-absolute/part.ink", "within/../real/part.ink"] {
        load(&model, &format!("(import \"{path}\")"), &[]).unwrap();
    }
    for path in ["out/part.ink", "out.ink", "within/../out/part.ink", "loop/part.ink", "table/one.ink"] {
        let e = load(&model, &format!("(import \"{path}\")"), &[]).err().unwrap_or_else(|| panic!("{path} loaded"));
        assert!(e.contains("goes through the link"), "{path}: {e}");
    }
    // The model itself.
    assert!(Doc::load_file_in(&CORE, &project.join("out.ink"), &[]).is_err());
}

/// Doubles its work at each of 200 levels.
const RUNAWAY: &str = "(fn twice (n) (if (< n 1) 1 (+ (twice (- n 1)) (twice (- n 1))))) (def a (twice 200))";

#[test]
fn a_load_nobody_waits_for_any_more_stops() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = Scratch::new("cancelled-load");
    write(&dir.join("runaway.ink"), RUNAWAY);
    // On this thread, and on those of imports side by side.
    for src in [RUNAWAY, "(import \"runaway.ink\" as a) (import \"runaway.ink\" as b)"] {
        let (model, cancel) = (dir.join("m.ink"), Arc::new(AtomicBool::new(false)));
        write(&model, src);
        let (done, ended) = std::sync::mpsc::channel();
        let given_up = cancel.clone();
        std::thread::spawn(move || _ = done.send(Doc::load_drawing_swept(&CORE, &model, &[], true, &[], None, Some(&given_up)).map_err(|(e, _)| e.message).err()));
        assert!(ended.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "it ended by itself");
        cancel.store(true, Ordering::Relaxed);
        let e = ended.recv_timeout(std::time::Duration::from_secs(20)).expect("still running after it was cancelled");
        assert_eq!(e.as_deref(), Some("cancelled"));
    }
}

#[test]
fn a_list_or_text_that_doubles_is_refused_before_it_fills_memory() {
    for (from, doubled) in [("(vec 1 2)", "(concat a a)"), ("(vec 1 2)", "(flatten (vec a a))"), ("\"ab\"", "(concat a a)")] {
        let src = format!("(def l (fold (lambda (a i) {doubled}) {from} (range 24)))");
        let e = Doc::load_str_in(&CORE, &src, "m", Path::new("."), &[]).err().unwrap_or_else(|| panic!("{src} loaded"));
        assert!(e.message.contains("(limit 1e6)"), "{e:?}");
    }
}

fn refused(src: &str, says: &str) {
    let e = Doc::load_str_in(&CORE, src, "m", Path::new("."), &[]).err().unwrap_or_else(|| panic!("{src} loaded"));
    assert!(e.message.contains(says), "{src}: {e:?}");
}

/// Each level a list of the last twice: 60 lists held, 2^60 values written out.
const SHARED: &str = "(fold (lambda (a i) (vec a a)) 1 (range 60))";

#[test]
fn a_model_that_keeps_more_values_than_a_load_may_hold_is_refused_before_it_fills_memory() {
    let some = "(def some (range 2e5))";
    for src in [
        // List after list, each within the limit for one: in a list being made, in defs, down a recursion.
        "(def big (range 5e5)) (def l (map (lambda (i) (concat big big)) (range 1e5)))".to_string(),
        "(def few (range 5e3)) (def l (map (lambda (i) (concat few few)) (range 1e5)))".into(),
        format!("{some} (for i (range 1e5) (def l-$i (concat some some)))"),
        format!("{some} (fn r (n) (let ((l (concat some some))) (if (< n 1) 0 (+ (len l) (r (- n 1)))))) (def a (r 250))"),
        // Lists not yet whole, each waiting for its last value.
        "(fn r (n) (map (lambda (i) (if (< i 99999) i (r (- n 1)))) (range 1e5))) (def a (r 23))".into(),
        // However a list is made of another.
        format!("{some} (for i (range 25) (def l-$i (warp some x y z)))"),
        format!("{some} (for i (range 25) (def l-$i (place (vec some) (at (move 1 0 0)))))"),
        format!("{some} (for i (range 25) (def l-$i (+ some 1)))"),
        format!("{some} (for i (range 25) (def l-$i (slice some 1)))"),
        format!("{some} (for i (range 25) (def l-$i (flatten (vec some))))"),
    ] {
        refused(&src, "values at once (limit 2250000)");
    }
}

#[test]
fn a_list_small_until_it_is_written_out_or_too_deep_to_walk_is_refused() {
    for src in [
        format!("(def v {SHARED}) (for i v (def q-$i 1))"),
        format!("(let ((v {SHARED})) (def q (len v)))"),
        "(def f (fold (lambda (f i) (let ((g f)) (lambda (x) (g (f x))))) (lambda (x) x) (range 60)))".into(),
    ] {
        refused(&src, "written out (limit 2250000)");
    }
    // On a worker's stack, where 700,000 lists in lists overflow it.
    let run = || {
        for made in ["(vec a)", "(lambda () a)", "(data a a)"] {
            let from = if made.starts_with("(data") { "(data a 1)" } else { "1" };
            refused(&format!("(def v (fold (lambda (a i) {made}) {from} (range 700000))) (let ((a v)) (def q 1))"), "nests more than 512 deep");
        }
        Doc::load_str_in(&CORE, "(def v (fold (lambda (a i) (vec a)) 1 (range 400))) (let ((a v)) (def q a))", "m", Path::new("."), &[]).unwrap();
    };
    std::thread::Builder::new().stack_size(2 << 20).spawn(run).unwrap().join().unwrap();
}

#[test]
fn no_list_is_longer_than_one_may_be_however_it_is_made() {
    let text = "(def s (fold (lambda (a i) (concat a a)) \"ab\" (range 18)))";
    for src in [format!("{text} (for t (vec s) (def c (char-codes \"$t$t\")))"), format!("(def v (vec{}))", " 1".repeat(1_000_001))] {
        refused(&src, "(limit 1e6)");
    }
}

#[test]
fn text_and_records_kept_over_and_over_are_refused_before_they_fill_memory() {
    let dir = Scratch::new("text-kept");
    let long = "ab".repeat(1 << 17);
    write(&dir.join("texts.json"), &format!("[\"{long}\"]"));
    write(&dir.join("part.json"), &format!("{{\"q\": [{{\"key\": \"{long}\"}}]}}"));
    // A quarter of a megabyte, 1,000 times.
    let text = "(def s (fold (lambda (a i) (concat a a)) \"ab\" (range 17))) (def ss (map (lambda (i) s) (range 100)))";
    for kept in [
        "(def l (map (lambda (i) s) (range 1000)))",
        "(def l (map (lambda (i) (vec s)) (range 1000)))",
        "(def l (map (lambda (i) (concat ss)) (range 10)))",
        "(def l (map (lambda (i) (slice ss 0)) (range 10)))",
        "(def l (flatten (map (lambda (i) ss) (range 10))))",
        "(def l (map (lambda (i) (warp ss x y z)) (range 10)))",
        "(def l (let ((w s)) (map (lambda (i) (lambda () w)) (range 1000))))",
        "(def l (map (lambda (i) (data a s)) (range 1000)))",
        "(def l (map (lambda (i) (data a ss)) (range 10)))",
        "(def r (fold (lambda (r i) (data a r b r)) (data a 1) (range 60)))",
        "(let ((w s)) (def l (map (lambda (i) (lambda () w)) (range 1000))))",
        "(def d (read-json \"part.json\")) (def l (map (lambda (i) (get d \"q\")) (range 1000)))",
        "(body p (shape x) (attr note (map (lambda (i) ss) (range 10)))) (assembly root (instance a p) (instance b p) (relate a b (lambda (f g u v m n) (relation ok))))",
        "(body p (shape x)) (assembly root (instance a p) (instance b p) (for i (range 1000) (relate a b (lambda (f g u v) (relation ok (data k s))))))",
        "(def r (map (lambda (i) ss) (range 10))) (body (root (note r)) (shape x))",
        "(let ((w s)) (for i (range 1000) (fn f-$i () w)))",
        "(def l (map (lambda (i) (read-json \"texts.json\")) (range 1000)))",
        "(let ((w s)) (for i (range 1000) (def q-$i w)))",
        "(for w (vec s) (for i (range 1000) (def q-$i \"$w\")))",
        "(def l (map (lambda (i) (relation r (zone s (- x 1)))) (range 1000)))",
        "(def l (map (lambda (i) (relation r (data note s))) (range 1000)))",
        "(for i (range 1000) (body b-$i (shape (- x 1)) (attr note s)))",
        "(for i (range 1000) (body (b-$i (note s)) (shape (- x 1))))",
    ] {
        let e = Doc::load_str_in(&CORE, &format!("{text} {kept}"), "m", &dir, &[]).err().unwrap_or_else(|| panic!("{kept} loaded"));
        assert!(e.message.contains("bytes of text"), "{kept}: {e:?}");
    }
}

#[test]
fn what_a_model_drops_or_holds_of_another_kind_refuses_nothing() {
    let full = "(def a (range 1e6)) (def b (range 1e6))";
    let text = "(def s (fold (lambda (a i) (concat a a)) \"ab\" (range 17)))";
    for src in [
        // What was dropped is not counted, even where all made since the last count would be too much.
        format!("{full} (def n (len (range 140000))) (def m (len (range 140000)))"),
        // Text is no list.
        format!("{full} (def s (fold (lambda (a i) (concat a a)) \"ab\" (range 18)))"),
        // Text read again and again, and kept once.
        "(def s (fold (lambda (a i) (concat a a)) \"ab\" (range 17))) (def n (fold (lambda (a i) (+ a (if (== s \"\") 1 0))) 0 (range 1000)))".into(),
        "(def s (fold (lambda (a i) (concat a \"x\")) \"\" (range 12000)))".into(),
        format!("{text} (for i (range 200) (body b-$i (shape (+ x (== s \"\")))))"),
        format!("{text} (def n (len (vec (reduce (lambda (a b) (if (== a b) a b)) (map (lambda (i) s) (range 150))))))"),
        format!("{text} (let ((w s)) (for i (range 200) (def q-$i (== w \"\"))))"),
        format!("{text} (for i (range 200) (let ((w s)) (body b-$i (shape (+ x (== \"$w\" \"\"))))))"),
        format!("{text} (for i (range 200) (let ((w (data a s b (error \"no\")))) (def q-$i 1)))"),
    ] {
        Doc::load_str_in(&CORE, &src, "m", Path::new("."), &[]).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    }
}

#[test]
fn a_place_in_a_file_is_held_once_however_often_it_is_asked_for() {
    let long = "ab".repeat(1 << 13);
    let file = crate::Data::from_json_bytes(format!("{{\"a\": {{\"b\": {{\"c\": \"{long}\"}}}}}}").into_bytes().into()).unwrap();
    // Through a place let go in between, too.
    let place = || file.get("a").unwrap().get("b").unwrap();
    let (one, two) = (place(), place());
    assert!(one.same_place(&two) && !one.same_place(&file.get("a").unwrap()));
    // Let go of altogether, what it was read through for stays.
    let index = one.index_at().unwrap();
    drop((one, two));
    assert_eq!(place().index_at(), Some(index));
}

#[test]
fn an_error_says_no_more_of_a_value_than_anyone_reads() {
    // A quarter of a megabyte 2^20 times: 275 GB written out.
    let src = "(def s (fold (lambda (a i) (concat a a)) \"ab\" (range 17))) (def r (fold (lambda (a i) (vec a a)) s (range 20))) (def a (error \"no: \" r))";
    let e = Doc::load_str_in(&CORE, src, "m", Path::new("."), &[]).err().unwrap();
    assert!(e.message.starts_with("no: [[") && e.message.ends_with(" ...") && e.message.len() < 11_000, "{} bytes", e.message.len());
}

#[test]
fn a_load_may_make_more_than_it_holds() {
    // 6 million values made, 300 thousand held at once.
    let src = "(def n (fold (lambda (a i) (+ a (len (range 3e5)))) 0 (range 20)))";
    let d = Doc::load_str_in(&CORE, src, "m", Path::new("."), &[]).unwrap();
    assert_eq!(d.scalar(d.def("n").and_then(|v| if let Value::Field(f, _) = v { Some(*f) } else { None }).unwrap(), &d.load_ctx()), 6e6);
}

#[test]
fn every_long_step_of_a_load_stops_once_nobody_waits_for_it() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = Scratch::new("cancelled-step");
    let (model, cancel) = (dir.join("m.ink"), Arc::new(AtomicBool::new(false)));
    write(&model, "(def v (fold (lambda (a i) (vec a a)) 1 (range 16))) (def l (range 1e5)) (def s (fold (lambda (a i) (concat a a)) \"ab\" (range 17))) (def ss (vec s s s s))");
    let mut d = Doc::load_drawing_swept(&CORE, &model, &[], true, &[], None, Some(&cancel)).map_err(|(e, _)| e).unwrap();
    let (v, at) = (d.def("v").unwrap().clone(), parse("v").unwrap().remove(0));
    assert!(d.load_literal(&v, &at).unwrap());
    cancel.store(true, Ordering::Relaxed);
    assert_eq!(d.load_literal(&v, &at).unwrap_err().message, "cancelled");
    for step in
        ["(range 1e6)", "(map (lambda (i) i) l)", "(map sin l)", "(+ l 1)", "(concat l l)", "(flatten (vec l l))", "(slice l 1)", "(warp l x y z)", "(data a l)", "(data a ss)"]
    {
        let (e, nodes) = (parse(step).unwrap().remove(0), d.g.nodes.len());
        d.until_asked = load::ASK_EVERY;
        assert_eq!(d.eval(&e, &mut Vec::new()).map(|v| v.kind()).unwrap_err().message, "cancelled", "{step}");
        assert!(d.g.nodes.len() - nodes <= 2 * load::ASK_EVERY, "{step} went on");
    }
    // What writes a value out: an error, a part's arguments, a body's attributes as a relation reads them.
    let long = d.def("ss").unwrap().clone();
    assert_eq!(d.said_text(&long, &at).unwrap_err().message, "cancelled");
    assert_eq!(d.env_key(&vec![("a".into(), long.clone())], &[None], &at).unwrap_err().message, "cancelled");
    assert_eq!(d.form_text(&at).unwrap_err().message, "cancelled");
    let related = "(body p (shape x) (attr note v)) (assembly root (instance a p) (instance b p) (relate a b (lambda (f g u v m n) (relation ok))))";
    // A let reads past an error in a name nothing uses, but not past this one.
    for form in [related, "(let ((v (map (lambda (i) i) (range 1e6)))) (def q 1))", "(for i v (def r-$i 1))", "(let ((w v)) (def u w))"] {
        d.until_asked = load::ASK_EVERY;
        assert_eq!(d.run_forms(&parse(form).unwrap(), Path::new(".")).unwrap_err().message, "cancelled", "{form}");
    }
}

#[test]
fn project_imports_check_the_snapshot_before_confining_it() {
    let dir = Scratch::new("project-imports");
    let root = dir.join("design");
    write(&dir.join("outside.ink"), "(def x 1)");
    write(&root.join("lib/model.ink"), "(def x 2)");
    write(&root.join("lib/sub/part.ink"), "(import \"../model.ink\")");
    write(&root.join("data.json"), "{}");
    write(&root.join("parts/custom.ink"), "(def p 1)");
    write(&root.join("lib/families.json"), r#"{"pin":{"members":{"M5":{}}}}"#);
    write(&root.join("lib/pin.ink"), "(members m)");
    let mut files = std::collections::BTreeMap::from([
        (PathBuf::from("main.ink"), "(import \"std\") (import \"lib/model.ink\") (import \"parts/bolt.ink\") (def x (font \"sans\"))".to_string()),
        (PathBuf::from("data.json"), "{}".to_string()),
    ]);
    let model = PathBuf::from("lib/model.ink");
    let mut check = |src: &str| {
        files.insert(model.clone(), src.into());
        project_import_problem(&root, &files)
    };
    assert_eq!(check("; (import \"../../outside.ink\")\n(def d (read-json \"../data.json\")) (import \"draft.ink\") (def"), None);
    for (input, path) in [
        ("(import ; note\n \"../../outside.ink\") (def", "../../outside.ink"),
        ("(import \"../../design/data.json\")", "../../design/data.json"),
        ("(import \"//host/share.ink\")", "//host/share.ink"),
        ("(import \"../parts/custom.ink\")", "parts/custom.ink"),
        ("(import \"M5.ink\")", "families.json"),
        ("(def d (read-json \"M5.json\"))", "families.json"),
    ] {
        let problem = check(input).unwrap();
        assert!(problem.contains("model.ink") && problem.contains(path), "{problem}");
    }
    for (src, ext) in readers("omitted").iter().zip(["ink", "ink", "json", "ttf", "stl"]) {
        let name = format!("omitted.{ext}");
        write(&root.join("lib").join(&name), "excluded");
        assert!(check(src).unwrap().contains(&name));
    }
    files.insert(model, "(def x 2)".into());
    let nested = PathBuf::from("lib/sub/part.ink");
    files.insert(nested.clone(), "(import \"../model.ink\")".into());
    assert_eq!(project_import_problem(&root, &files), None);
    files.insert(nested, "(import \"../../parts/custom.ink\")".into());
    assert!(project_import_problem(&root, &files).unwrap().contains("parts/custom.ink"));
    assert!(!root.join(".ink").exists());
}
