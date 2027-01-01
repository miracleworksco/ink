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
fn a_checkout_supplies_only_catalog_imports_to_an_unconfigured_local_load() {
    let dir = Scratch::new("checkout-imports");
    let root = catalog(&dir, "checkout", 3.0);
    let model = away(&root);
    let load = || Doc::load_file_in(&CORE, &model, &[]);
    assert!(load().is_err(), "a project's own parts directory is not a catalog");
    std::fs::write(root.join("parts").join(crate::old_names::NOTICE), "a catalog").unwrap();
    if installed_import_dirs().is_empty() {
        assert_eq!(size(&load().unwrap()), 3.0);
    } else {
        assert!(load().is_err(), "a part missing from an installed catalog stays missing");
    }
    assert!(Doc::load_file_importing(&CORE, &model, &[], &[dir.join("other")]).is_err());
    assert!(Doc::load_saved_drawing(&CORE, &model, &[], &Default::default()).is_err());
    std::fs::write(root.join("other.ink"), "(def value 1)").unwrap();
    let other = root.join("away/other-model.ink");
    std::fs::write(&other, "(import \"other.ink\")").unwrap();
    assert!(Doc::load_file_in(&CORE, &other, &[]).is_err());
    std::fs::create_dir(root.join("away/.ink")).unwrap();
    std::fs::write(root.join("away/.ink/origin.json"), "{}").unwrap();
    assert!(load().is_err(), "a published project needs an explicitly provided catalog");
    assert_eq!(size(&Doc::load_file_importing(&CORE, &model, &[], &[root]).unwrap()), 3.0);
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
    assert!(all.iter().all(|x| x.same_backing(&all[0])));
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
        (body plug (shape (- x 1)))
        (body ball (shape (- x radius)) (attr label label) (port socket (at) (mates plug)))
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
    assert_eq!(doc.body("b.ball").unwrap().ports.ports[0].mates.as_ref().unwrap().part, "b.plug");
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
fn a_part_whose_argument_a_param_chose_is_its_own_only_where_that_param_is_overridden() {
    let source = "(param n 3) (body (part (r 1)) (shape (- x r)))
        (assembly root (instance a part) (instance b (part (if (> n 2) 1 2))) (instance c (part 1)))";
    let children = |overrides: &[(String, Given)]| {
        let d = Doc::load_str_in(&CORE, source, "main", Path::new("."), overrides).unwrap();
        d.assembly("root").unwrap().instances.iter().map(|i| i.child.clone()).collect::<Vec<_>>()
    };
    assert_eq!(children(&[]), ["part"; 3]);
    assert_eq!(children(&[("n".into(), Given::from(4.0))]), ["part", "root/b", "part"]);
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

#[test]
fn a_file_that_places_by_a_catalog_parts_frame_is_still_evaluated_once() {
    let dir = Scratch::new("once-frame");
    std::fs::create_dir(dir.join("parts")).unwrap();
    std::fs::write(dir.join("parts/part.ink"), "(import \"std\")\n(body part (shape (box 5 6 7)) (frame top (at (move 0 0 3.5))))\n").unwrap();
    std::fs::write(
        dir.join("sub.ink"),
        "(import \"std\")\n(import \"parts/part.ink\" as p)\n(def size 5.25)\n(assembly root (instance a p.part) (instance b p.part (at (frame-of a top))))\n",
    )
    .unwrap();
    for name in ["left", "right"] {
        std::fs::write(dir.join(format!("{name}.ink")), format!("(import \"std\")\n(import \"sub.ink\" as s)\n(assembly root (instance {name} s.root))\n")).unwrap();
    }
    let main = "(import \"std\")\n(import \"left.ink\" as l)\n(import \"right.ink\" as r)\n(assembly root (instance a l.root) (instance b r.root (at (move 20 0 0))))\n";
    std::fs::write(dir.join("main.ink"), main).unwrap();
    let d = Doc::load_drawing(&CORE, &dir.join("main.ink"), &[]).unwrap();
    assert_eq!(d.defs.iter().filter(|(n, _)| n.ends_with(".size")).count(), 1, "its forms ran more than once");
}

/// A file imported by several is evaluated once for a drawing, however deep its importers: its bodies are each
/// importer's under its own name, at the same field.
#[test]
fn a_drawing_evaluates_a_file_once_for_all_its_importers() {
    let dir = Scratch::new("once");
    std::fs::write(dir.join("part.ink"), "(import \"std\")\n(def size 5.25)\n(body part (shape (box size 6 7)))\n(assembly root (instance part part))\n").unwrap();
    for name in ["left", "right"] {
        std::fs::write(dir.join(format!("{name}.ink")), format!("(import \"std\")\n(import \"part.ink\" as p)\n(assembly root (instance {name} p.root))\n")).unwrap();
    }
    let main = "(import \"std\")\n(import \"left.ink\" as l)\n(import \"right.ink\" as r)\n(assembly root (instance a l.root) (instance b r.root (at (move 20 0 0))))\n";
    std::fs::write(dir.join("main.ink"), main).unwrap();
    let mut d = Doc::load_drawing(&CORE, &dir.join("main.ink"), &[]).unwrap();
    let mut names: Vec<_> = d.bodies.iter().map(|b| b.name.clone()).collect();
    names.sort();
    assert_eq!(names, ["l.p.part", "r.p.part"]);
    assert_eq!(d.defs.iter().filter(|(n, _)| n.ends_with(".size")).count(), 1, "its forms ran more than once");
    let whole = Doc::load_file_in(&CORE, &dir.join("main.ink"), &[]).unwrap();
    assert_eq!((d.sources(), d.files_read()), (whole.sources(), whole.files_read()));
    assert_eq!(d.items("root").unwrap().iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["root/a/left/part", "root/b/right/part"]);
}

/// A drawing makes a file imported twice once, but where one copy's param is given a value or swept: that copy moves
/// and the other stays, as in a load that shares nothing.
#[test]
fn a_value_given_one_import_of_a_file_moves_that_one_alone() {
    let dir = Scratch::new("one-copy");
    std::fs::write(dir.join("part.ink"), "(import \"std\")\n(param d 5)\n(body part (shape (box d 60 70)))\n(assembly root (instance part part))\n").unwrap();
    std::fs::write(dir.join("side.ink"), "(import \"std\")\n(import \"part.ink\" as p)\n(assembly root (instance p p.root))\n").unwrap();
    let main = "(import \"std\")\n(import \"side.ink\" as a)\n(import \"side.ink\" as b)\n(assembly root (instance a a.root) (instance b b.root (at (move 90 0 0))))\n";
    std::fs::write(dir.join("main.ink"), main).unwrap();
    // How far inside each part's middle is: half its d.
    let deep = |given: &[(String, Given)], drawn: bool| -> Vec<f64> {
        let path = dir.join("main.ink");
        let mut d = if drawn {
            Doc::load_drawing_reads_given(&CORE, &path, &[], true, given).unwrap_or_else(|(e, _)| panic!("{e:?}"))
        } else {
            Doc::load_file_in(&CORE, &path, given).unwrap()
        };
        let ctx = d.ctx(given, 0.0).unwrap();
        d.items("root").unwrap().iter().map(|i| eval_point(&Tape::new(&d.g, i.shape), &ctx, [0.0; 3])).collect()
    };
    for (given, want) in [(vec![], [-2.5, -2.5]), (vec![("b.p.d".to_string(), Given::from(9.0))], [-2.5, -4.5]), (vec![("a.p.d".to_string(), Given::from(9.0))], [-4.5, -2.5])] {
        assert_eq!(deep(&given, false), want);
        assert_eq!(deep(&given, true), want, "drawn, {:?}", given.first().map(|g| &g.0));
    }
}

/// What an import may be found in counts before any file there does: who keeps what a load came to asks this too.
#[test]
fn where_imports_are_found_is_told_apart_by_its_folders_and_its_project() {
    let dir = Scratch::new("imports-rest");
    std::fs::create_dir_all(dir.join("design/deep")).unwrap();
    let file = dir.join("design/deep/model.ink");
    let bare = crate::imports_rest_on(&file);
    assert_eq!(bare, crate::imports_rest_on(&file));
    std::fs::create_dir(dir.join("design/parts")).unwrap();
    let with_parts = crate::imports_rest_on(&file);
    assert_ne!(with_parts, bare);
    std::fs::create_dir(dir.join("design/.ink")).unwrap();
    std::fs::write(dir.join("design/.ink/origin.json"), "{}").unwrap();
    assert_ne!(crate::imports_rest_on(&file), with_parts);
}

/// A direct family import (`(members ...)`) reads `families.json` on every import, even when an
/// earlier `read-json` already cached `families.json` in `self.json`.
#[test]
fn direct_family_imports_after_reading_families_json_match_full_reads() {
    let dir = Scratch::new("direct-family-after-read-json");
    std::fs::create_dir_all(dir.join("fam")).unwrap();
    for (rel, body) in [
        ("fam/families.json", r#"{"bolt":{"members":{"M3":{"r":1.5}}}}"#),
        ("fam/peek.ink", r#"(def raw (read-json "families.json"))"#),
        ("fam/bolt.ink", r#"(members spec) (def r (get spec "r"))"#),
        ("main.ink", "(import \"fam/peek.ink\" as pk)\n(import \"fam/bolt.ink\" as b1)\n(import \"fam/bolt.ink\" as b2)\n"),
    ] {
        std::fs::write(dir.join(rel), body).unwrap();
    }
    let expected: Vec<_> = ["main.ink", "fam/peek.ink", "fam/families.json", "fam/bolt.ink", "fam/families.json", "fam/bolt.ink", "fam/families.json"]
        .into_iter()
        .map(|rel| {
            let p = dir.join(rel);
            let h = Doc::content_key(&std::fs::read(&p).unwrap());
            (p, Some(h))
        })
        .collect();
    let main = dir.join("main.ink");
    let draw = Doc::load_drawing(&CORE, &main, &[]).unwrap();
    let full = Doc::load_file_in(&CORE, &main, &[]).unwrap();
    assert!(draw.drawing.is_some());
    assert_eq!(full.files_read(), expected.as_slice());
    assert_eq!(draw.files_read(), expected.as_slice());
    assert_eq!(draw.sources(), full.sources());
}
