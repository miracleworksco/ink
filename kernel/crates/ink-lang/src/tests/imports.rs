use super::*;

#[test]
fn package_queries_report_a_target_outside_the_readers_scope() {
    let dir = Scratch::new("package-query-scope");
    std::fs::write(dir.join("part.ink"), "(body b (shape 1))").unwrap();
    let mut doc = Doc::load_str_in(&CORE, r#"(assembly root) (import "part.ink" as part)"#, "main", &dir, &[]).unwrap();
    doc.scope = Scope { file: doc.files.iter().position(|f| f.ns.as_deref() == Some("part")).unwrap() as u32 };
    let mut reader = Reader::new(&mut doc);
    assert!(reader.clauses_under("b", "gauge").unwrap().is_empty());
    assert!(reader.relations_under("b").unwrap().is_empty());
    assert!(reader.clauses_under("root", "gauge").err().unwrap().contains("outside this file's scope"));
    assert!(reader.relations_under("root").err().unwrap().contains("outside this file's scope"));
}

fn catalog(dir: &Path, name: &str, size: f64) -> std::path::PathBuf {
    let root = dir.join(name);
    std::fs::create_dir_all(root.join("parts/m")).unwrap();
    std::fs::write(root.join("parts/m/shared.ink"), format!("(def size {size})")).unwrap();
    std::fs::write(root.join("parts/m/block.ink"), "(import \"parts/m/shared.ink\" as s) (def size s.size)").unwrap();
    root
}

fn away(dir: &Path) -> std::path::PathBuf {
    std::fs::create_dir_all(dir.join("away")).unwrap();
    let model = dir.join("away/model.ink");
    std::fs::write(&model, "(import \"parts/m/block.ink\" as b) (def size b.size)").unwrap();
    model
}

fn size(d: &Doc) -> f64 {
    let Some((_, Value::Field(f, _))) = d.defs.iter().find(|(n, _)| n == "size") else { panic!("no size") };
    d.load_eval(*f)
}

#[test]
fn a_load_given_import_dirs_finds_imports_there_alone() {
    let dir = Scratch::new("import-dirs");
    let (one, two, model) = (catalog(&dir, "one", 1.0), catalog(&dir, "two", 2.0), away(&dir));
    let d = Doc::load_file_importing(&CORE, &model, &[], std::slice::from_ref(&one)).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(size(&d), 1.0);
    let names: Vec<&str> = d.files.iter().skip(1).map(|f| &*f.name).collect();
    assert!(names.ends_with(&["parts/m/block.ink", "parts/m/shared.ink"]), "a file in a given directory is named by its path there: {names:?}");
    assert_eq!(d.given_import_dirs(), std::slice::from_ref(&one));
    for (dirs, is) in [(vec![two.clone()], Some(2.0)), (vec![one.clone(), two.clone()], Some(1.0)), (vec![two.clone(), one.clone()], Some(2.0)), (vec![], None)] {
        let got = Doc::load_file_importing(&CORE, &model, &[], &dirs);
        assert_eq!(got.as_ref().ok().map(size), is, "{dirs:?}: {:?}", got.err());
    }
    let e = Doc::load_file_in(&CORE, &model, &[]).err().expect("the catalog is given to no plain load");
    assert!(e.message.starts_with("cannot read") && !import_dirs().contains(&one.canonicalize().unwrap()), "{}", e.message);
    let broken = dir.join("away/broken.ink");
    std::fs::write(&broken, "(import \"parts/m/none.ink\")").unwrap();
    let e = Doc::load_file_importing(&CORE, &broken, &[], std::slice::from_ref(&one)).err().unwrap();
    assert!(e.hint.as_deref().unwrap_or("").contains("the directories given its load, then INK_PATH's"), "{e:?}");
    assert!(!import_dirs().contains(&one.canonicalize().unwrap()));
    let sizes: Vec<f64> = std::thread::scope(|s| {
        let runs: Vec<_> = (0..8)
            .map(|k| {
                let (dirs, model) = (if k % 2 == 0 { one.clone() } else { two.clone() }, &model);
                s.spawn(move || (0..4).map(|_| size(&Doc::load_file_importing(&CORE, model, &[], std::slice::from_ref(&dirs)).unwrap())).sum::<f64>())
            })
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    assert_eq!(sizes, [4.0, 8.0, 4.0, 8.0, 4.0, 8.0, 4.0, 8.0]);
    let v = crate::view::ModelView::load_importing(&CORE, &model, &[], 0.0, std::slice::from_ref(&two)).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(size(&v.reload(&[]).unwrap_or_else(|e| panic!("{e:?}")).doc), 2.0);
}

#[test]
fn a_json_file_is_read_once_and_shared() {
    let dir = Scratch::new("json-shared");
    std::fs::write(dir.join("table.json"), r#"{"sizes": {"a/b": {"d": 3, "tags": [{"k": 1}]}}}"#).unwrap();
    let reader = r#"(def table (read-json "table.json")) (def row (get (get table "sizes") "a/b")) (def d (get row "d")) (def first (nth (get row "tags") 0))"#;
    std::fs::write(dir.join("a.ink"), reader).unwrap();
    std::fs::write(dir.join("b.ink"), reader).unwrap();
    let d = Doc::load_str_in(&CORE, r#"(import "a.ink" as p) (import "b.ink" as q)"#, "t", &dir, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let data = |n: &str| match d.def(n) {
        Some(Value::Data(x)) => x.clone(),
        v => panic!("{n}: {v:?}"),
    };
    let all = [data("p.table"), data("q.table"), data("p.row"), data("q.row"), data("q.first")];
    assert!(all.iter().all(|x| Arc::ptr_eq(&x.root, &all[0].root)));
    assert_eq!(all[3].value()["d"], 3);
    assert_eq!(all[4].value()["k"], 1);
    assert!(matches!(d.def("q.d"), Some(Value::Field(f, _)) if d.g.as_const(*f) == Some(3.0)));
}

#[test]
fn get_takes_a_default_where_the_key_is_missing() {
    let dir = Scratch::new("json-default");
    std::fs::write(dir.join("belt.json"), r#"{"whole": 600, "at": "x"}"#).unwrap();
    let d = Doc::load_str_in(&CORE, r#"(def b (read-json "belt.json")) (def w (get b "whole" (get b "per-mm"))) (def p (get b "per-mm" 7))"#, "t", &dir, &[])
        .unwrap_or_else(|e| panic!("{e:?}"));
    let num = |n: &str| match d.def(n) {
        Some(Value::Field(f, _)) => d.g.as_const(*f),
        v => panic!("{n}: {v:?}"),
    };
    assert_eq!((num("w"), num("p")), (Some(600.0), Some(7.0)));
    let e = Doc::load_str_in(&CORE, r#"(def w (get (read-json "belt.json") "per-mm"))"#, "t", &dir, &[]).err().expect("a missing key");
    assert!(e.message == "no key 'per-mm'" && e.hint.as_deref() == Some("its keys: whole, at"), "{e:?}");
}

#[test]
fn a_function_reads_paths_beside_its_own_file() {
    let dir = Scratch::new("fn-path");
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    std::fs::write(dir.join("lib/lookup.ink"), r#"(fn lookup (k) (get (read-json "table.json") k))"#).unwrap();
    std::fs::write(dir.join("lib/table.json"), r#"{"member": 7}"#).unwrap();
    std::fs::write(dir.join("table.json"), r#"{"member": 99}"#).unwrap();
    let d = Doc::load_str_in(&CORE, r#"(import "lib/lookup.ink" as l) (def v (l.lookup "member"))"#, "t", &dir, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(matches!(d.def("v"), Some(Value::Field(f, _)) if d.g.as_const(*f) == Some(7.0)));
}

#[test]
fn family_functions_share_syntax_and_keep_each_parts_scope() {
    let dir = Scratch::new("family-once");
    std::fs::write(dir.join("family.ink"), "(fn twice (v) (* 2 v)) (def k (twice 4))").unwrap();
    std::fs::write(dir.join("sized.ink"), "(param size 3) (fn sized () size)").unwrap();
    for (i, n) in [(1, 1), (2, 5)] {
        std::fs::write(dir.join(format!("part{i}.ink")), format!("(import \"family.ink\") (import \"sized.ink\") (def v (+ (twice {n}) (sized) k))")).unwrap();
    }
    let d = Doc::load_str_in(&CORE, r#"(import "part1.ink" as p) (import "part2.ink" as q)"#, "t", &dir, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let v = |n: &str| match d.def(n) {
        Some(Value::Field(f, _)) => d.g.as_const(*f),
        v => panic!("{n}: {v:?}"),
    };
    assert_eq!((v("p.v"), v("q.v"), v("q.k")), (None, None, Some(8.0)));
    let (p, q) = (d.function("p.twice").unwrap(), d.function("q.twice").unwrap());
    assert_ne!(p.scope, q.scope);
    assert!(std::ptr::eq(p.body.list().unwrap(), q.body.list().unwrap()));
    let names: Vec<&str> = d.params.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["p.size", "q.size"]);
    let ctx = |q: f64| Ctx::new(0.0, vec![3.0, q]);
    let at = |n: &str, c: &Ctx| match d.def(n) {
        Some(Value::Field(f, _)) => ink_core::eval::eval_point(&ink_core::tape::Tape::new(&d.g, *f), c, [0.0; 3]),
        v => panic!("{n}: {v:?}"),
    };
    assert_eq!((at("p.v", &ctx(3.0)), at("q.v", &ctx(4.0))), (13.0, 22.0));
    std::fs::write(dir.join("part3.ink"), "(import \"family.ink\") (def k 1)").unwrap();
    let e = Doc::load_str_in(&CORE, r#"(import "part1.ink" as p) (import "part3.ink" as r)"#, "t", &dir, &[]).err().expect("k defined twice");
    assert!(e.message.contains("already defined"), "{e:?}");
}

#[test]
fn a_family_shape_is_named_under_each_part_that_imports_it() {
    let dir = Scratch::new("family-names");
    std::fs::write(dir.join("family.ink"), "(def orb (- x 2)) (fn make () orb)").unwrap();
    for p in ["a", "b"] {
        std::fs::write(dir.join(format!("{p}.ink")), "(import \"family.ink\") (def part (make))").unwrap();
    }
    let d = Doc::load_str_in(&CORE, r#"(import "a.ink" as a) (import "b.ink" as b)"#, "t", &dir, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let named = |n: &str| {
        let Some(&Value::Field(mut f, _)) = d.def(n) else { panic!("{n}") };
        let mut out = Vec::new();
        while let ink_core::graph::Node::Tag(t, a) = d.g.nodes[f as usize] {
            out.push(d.g.tag_names[t as usize].as_str());
            f = a;
        }
        out
    };
    assert_eq!((named("a.part"), named("b.part")), (vec!["a.part", "a.orb"], vec!["b.part", "b.orb"]));
}

#[test]
fn a_root_defined_in_an_import_is_loaded_with_its_coordinates() {
    let dir = Scratch::new("imported-root-coords");
    std::fs::write(dir.join("slide.ink"), "(body weight (shape (- x 1)))\n(assembly (lift (height 0)) (instance weight weight (at) (slide z height)))\n").unwrap();
    let root = "(assembly root (instance mount (mount 0)) (instance held s.lift))\n";
    std::fs::write(dir.join("mount.ink"), format!("(import \"slide.ink\" as s)\n(assembly (mount (pos 0)) (instance lift (s.lift pos)))\n{root}")).unwrap();
    std::fs::write(dir.join("again.ink"), "(import \"mount.ink\")\n").unwrap();
    let cases = [
        ("own", "(import \"mount.ink\" as m)\n(assembly root (instance mount (m.mount 0)) (instance held m.s.lift))\n", "root"),
        ("inherited", "(import \"mount.ink\")\n", "root"),
        ("inherited-twice", "(import \"again.ink\")\n", "root"),
        ("namespaced", "(import \"mount.ink\" as m)\n", "m.root"),
        ("both", "(import \"mount.ink\" as m)\n(import \"again.ink\")\n", "root"),
    ];
    for (tag, src, target) in cases {
        let f = dir.join(format!("{tag}.ink"));
        std::fs::write(&f, src).unwrap();
        let d = Doc::load_file_in(&CORE, &f, &[]).unwrap_or_else(|e| panic!("{tag}: {e:?}"));
        assert!(d.coords.is_empty(), "{tag}: a load as written builds no coordinates");
        let c = d.with_coordinates(target).unwrap_or_else(|e| panic!("{tag}: {e:?}"));
        let names: Vec<&str> = c.coords.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["mount.pos", "held.height"], "{tag}");
        let ks: Vec<usize> = c.coords.iter().map(|c| c.param).collect();
        assert_eq!(ks, [d.params.len(), d.params.len() + 1], "{tag}: a param each, at 0");
        for (k, path) in ks.iter().zip([format!("{target}/mount/lift"), format!("{target}/held")]) {
            let lift = c.assembly(&path).unwrap_or_else(|| panic!("{tag}: no {path}"));
            let drive = lift.instances[0].joint.as_ref().unwrap().drive;
            assert!(c.g.depends_on(drive, |v| v == Var::Param(*k as u32)), "{tag}: {path} reads its coordinate");
        }
    }
}

#[test]
fn drawing_shares_matching_imports_but_checking_keeps_independent_parameters_and_claims() {
    let dir = Scratch::new("drawing-imports");
    let path = dir.join("model.ink");
    std::fs::write(dir.join("data.json"), r#"{"offset":1}"#).unwrap();
    std::fs::write(dir.join("lib.ink"), r#"(def offset (get (read-json "data.json") "offset"))"#).unwrap();
    std::fs::write(
        dir.join("part.ink"),
        r#"
        (import "lib.ink")
        (param size 2)
        (param label "part")
        (def radius (+ size offset))
        (body ball (shape (- x radius)) (attr label label))
        (assembly pair (instance a ball) (instance b ball))
        (require limit (within-ratings pair))
    "#,
    )
    .unwrap();
    std::fs::write(
        &path,
        r#"
        (import "part.ink" as a (label "red") (size 5))
        (import "part.ink" as b (size 5) (label "red"))
        (import "part.ink" as c (size 7) (label "red"))
        (import "part.ink" as d (size 5) (label "blue"))
        (assembly root (instance x1 a.pair) (instance x2 b.pair) (instance x3 c.pair) (instance x4 d.pair))
    "#,
    )
    .unwrap();
    let draw = || Doc::load_drawing(&CORE, &path, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let mut doc = draw();
    assert!(doc.requires.is_empty());
    let shape = |ns: &str| doc.body(&format!("{ns}.ball")).unwrap().shape;
    assert_eq!(shape("a"), shape("b"));
    assert_ne!(shape("a"), shape("c"));
    assert_ne!(shape("a"), shape("d"));
    assert_eq!(doc.assembly("b.pair").unwrap().instances[0].child, "b.ball");
    assert_eq!(doc.def_index_of("a.radius"), doc.def_index_of("b.radius"));
    let mut checked = Doc::load_file_in(&CORE, &path, &[]).unwrap();
    assert_eq!(doc.sources(), checked.sources());
    assert_eq!(doc.files_read(), checked.files_read());
    assert_eq!(checked.requires.len(), 4);
    assert_ne!(checked.param_index("a.size"), checked.param_index("b.size"));
    assert!(doc.g.nodes.len() < checked.g.nodes.len());
    let values = |d: &mut Doc| d.items("root").unwrap().into_iter().map(|i| (i.label, d.load_eval(i.shape))).collect::<Vec<_>>();
    assert_eq!(values(&mut doc), values(&mut checked));
    assert!(draw().requires.is_empty());
}

#[test]
fn drawing_omits_unused_defaults_and_loads_a_referenced_default() {
    let dir = Scratch::new("drawing-default");
    let path = dir.join("main.ink");
    std::fs::write(
        dir.join("part.ink"),
        r#"
        (body (ball (r 1)) (shape (- x r)))
        (assembly (unit (r 3)) (instance b (ball r)))
        (assembly root (instance u (unit 4)))
    "#,
    )
    .unwrap();
    let open = |child| {
        std::fs::write(&path, format!(r#"(import "part.ink" as p) (assembly root (instance part {child}))"#)).unwrap();
        Doc::load_drawing(&CORE, &path, &[]).unwrap_or_else(|e| panic!("{e:?}"))
    };
    let mut d = open("(p.unit 9)");
    assert!(d.assembly("p.root").is_none() && d.assembly("p.unit").is_none());
    let shape = d.items("root").unwrap()[0].shape;
    assert_eq!(d.load_eval(shape), -9.);
    for (child, expected) in [("p.unit", -3.), ("p.root", -4.)] {
        let mut d = open(child);
        let shape = d.items("root").unwrap()[0].shape;
        assert_eq!(d.load_eval(shape), expected);
    }
}

#[test]
fn failed_drawing_keeps_the_files_it_reached_even_when_checking_stops_earlier() {
    let dir = Scratch::new("drawing-reads");
    let file = dir.join("pins.ink");
    std::fs::write(dir.join("families.json"), r#"{"pins":{"members":{"short":{}}}}"#).unwrap();
    std::fs::write(dir.join("short.ink"), "(def other 1)").unwrap();
    // The drawing skips the invalid claim and reads the first record directly.
    std::fs::write(&file, r#"(require bad (value missing < 3)) (members row) (import "helper.ink")"#).unwrap();
    let Err((_, reads)) = Doc::load_drawing_reads(&CORE, &file, &[], true) else { panic!("missing import") };
    assert!(reads.contains(&(dir.join("helper.ink"), None)));
    assert!(!reads.iter().any(|(path, _)| path.ends_with("short.ink") || path.ends_with("short.json")));
}

#[test]
fn drawing_keeps_reads_reached_only_through_an_imported_default() {
    let dir = Scratch::new("drawing-default-read");
    let path = dir.join("main.ink");
    std::fs::write(dir.join("data.json"), r#"{"offset":1}"#).unwrap();
    std::fs::write(dir.join("lib.ink"), r#"(fn lookup (key) (get (read-json "data.json") key))"#).unwrap();
    std::fs::write(
        dir.join("part.ink"),
        r#"
        (import "lib.ink" as lib)
        (body (ball (r 0)) (shape (- x (if r (lib.lookup "offset") 3))))
        (assembly root (instance b (ball 1)))
    "#,
    )
    .unwrap();
    std::fs::write(&path, r#"(import "part.ink" as p) (assembly root (instance b (p.ball 0)))"#).unwrap();
    let doc = Doc::load_drawing(&CORE, &path, &[]).unwrap();
    let checked = Doc::load_file_in(&CORE, &path, &[]).unwrap();
    assert!(checked.files_read().iter().any(|(p, _)| p.ends_with("data.json")));
    assert_eq!(doc.files_read(), checked.files_read());
    assert_eq!(doc.sources(), checked.sources());
}

#[test]
fn drawing_aliases_share_a_body_between_bare_references_and_calls_with_defaults() {
    let dir = Scratch::new("drawing-default-call");
    let path = dir.join("main.ink");
    std::fs::write(dir.join("part.ink"), "(body (ball (r 1)) (shape (- x r)))").unwrap();
    std::fs::write(
        &path,
        r#"
        (import "part.ink" as a)
        (import "part.ink" as b)
        (assembly root (instance first b.ball) (instance second (b.ball)))
    "#,
    )
    .unwrap();
    for d in [Doc::load_drawing(&CORE, &path, &[]).unwrap(), Doc::load_file_in(&CORE, &path, &[]).unwrap()] {
        let instances = &d.assembly("root").unwrap().instances;
        assert_eq!(instances[0].child, "b.ball");
        assert_eq!(instances[1].child, "b.ball");
    }
}

#[test]
fn a_drawing_swaps_an_imported_assemblys_instance_as_a_load_does() {
    let dir = Scratch::new("drawing-swap");
    let path = dir.join("main.ink");
    std::fs::write(
        dir.join("servo.ink"),
        "(body case (shape (- x 1)) (frame mount (at (move 0 0 1))))\n(body arm (shape (- y 1)))\n\
         (assembly (drive (a 0)) (instance case case) (instance out arm (at (move 0 0 2) (frame-of case mount)) (turn z a)))",
    )
    .unwrap();
    std::fs::write(
        &path,
        "(import \"servo.ink\" as sv)\n(body cut (shape (- x 2)) (frame mount (at (move 0 0 3))))\n(assembly root (instance s (sv.drive 5) (at) (swap case cut)))",
    )
    .unwrap();
    for d in [Doc::load_drawing(&CORE, &path, &[]).unwrap(), Doc::load_file_in(&CORE, &path, &[]).unwrap()] {
        let s = d.assembly("root/s").unwrap();
        assert_eq!(s.instances.iter().map(|i| i.child.as_str()).collect::<Vec<_>>(), ["cut", "sv.arm"]);
        assert!(s.instances[1].joint.is_some(), "its output still turns");
    }
}

#[test]
fn swap_builds_keep_distinct_children_even_with_dotted_instance_names() {
    let source = "(body (part (r 1)) (shape (- x r))) (assembly unit (instance arm part))
        (assembly root
          (instance a unit (at) (swap arm (part 2)))
          (instance a.arm (part 3))
          (instance b unit (at) (swap arm (part 4)))
          (instance plain unit)
          (instance again unit (at) (swap arm (part 2))))";
    let d = Doc::load_str_in(&CORE, source, "main", Path::new("."), &[]).unwrap();
    let items = &d.assembly("root").unwrap().instances;
    let arm = |i: usize| &d.assembly(&items[i].child).unwrap().instances[0].child;
    assert_ne!(arm(0), &items[1].child);
    assert_ne!(arm(0), arm(2));
    assert_eq!(arm(3), "part");
    assert_eq!(arm(4), arm(0));
}

#[test]
fn drawing_imports_keep_swaps_separate_from_the_default_build() {
    let dir = Scratch::new("swap-imports");
    std::fs::write(dir.join("other.ink"), "(body other (shape x))").unwrap();
    std::fs::write(
        dir.join("unit.ink"),
        "(body a (shape x)) (body b (shape y)) (body c (shape z))
         (assembly (unit (n 0)) (instance arm a (at (move n 0 0))))
         (assembly pair (instance left (unit 0) (at) (swap arm b)) (instance right (unit 0) (at) (swap arm c)))",
    )
    .unwrap();
    let path = dir.join("main.ink");
    std::fs::write(&path, r#"(import "other.ink" as o) (import "unit.ink" as u) (import "unit.ink" as v) (assembly root (instance p v.pair))"#).unwrap();
    let d = Doc::load_drawing(&CORE, &path, &[]).unwrap();
    for ns in ["u", "v"] {
        let name = format!("{ns}.unit");
        let mut children: Vec<_> = d.built.iter().filter(|(key, _)| key.0 == name).map(|(_, made)| d.assembly(made).unwrap().instances[0].child.clone()).collect();
        children.sort();
        assert_eq!(children, ["a", "b", "c"].map(|s| format!("{ns}.{s}")));
    }
}
