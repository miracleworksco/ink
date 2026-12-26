use super::*;

#[test]
fn mass_integrates_graded_density() {
    let mut d = doc("(body b (shape (box 10 10 10)) (attr density (* 0.001g/mm3 (+ 1 (/ z 10)))))");
    let (tape, ctx) = clipped(&mut d, "b");
    let it = d.items("b").unwrap().remove(0);
    let ink::lang::Value::Field(g, _) = d.placed_attrs(&it)[0].1 else { panic!() };
    let gt = Tape::new(&d.g, g);
    let r = query::integrate(&tape, &[Some(&gt)], true, &ctx, [-5.0; 3], [5.0; 3], query::Until::Res(0.1)).sums[0];
    assert!((r - 1.0).abs() < 0.001, "{r}");
}

#[test]
fn bounds_are_proven_and_tight() {
    let mut d = doc("(body b (shape (move (box 10 20 30) 100 -50 7)))");
    let (tape, ctx) = clipped(&mut d, "b");
    let (lo, hi) = d.domain();
    let (blo, bhi, h) = query::bounds(&tape, &ctx, lo, hi).unwrap();
    let want = ([95.0, -60.0, -8.0], [105.0, -40.0, 22.0]);
    for k in 0..3 {
        assert!(blo[k] <= want.0[k] && bhi[k] >= want.1[k], "not an outer bound");
        assert!(want.0[k] - blo[k] <= 2.0 * h && bhi[k] - want.1[k] <= 2.0 * h, "not tight");
    }
}

#[test]
fn a_flat_field_inside_is_not_covered_by_its_slope() {
    let (d, t) = tape_of("(max (box 0.22 0.22 0.22) -0.001)");
    let ctx = Ctx::new(0.0, d.params.iter().map(|p| p.default).collect());
    let s = query::prove_empty(&Arc::new(t), &ctx, [-1.0; 3], [1.0; 3], None, 0.025, 0.05);
    assert!(matches!(s.verdict, Verdict::Disproven { .. }), "{:?}", s.verdict);
}

#[test]
fn emptiness_proofs() {
    let mut d = doc("(body a (shape (sphere 10)))
         (body b (shape (move (sphere 10) 25 0 0)))
         (body c (shape (move (sphere 10) 15 0 0)))
         (def ab (max (shape-of a) (shape-of b)))
         (def ac (max (shape-of a) (shape-of c)))");
    let (lo, hi) = d.domain();
    let (t, ctx) = clipped(&mut d, "ab");
    assert!(matches!(query::prove_empty(&t, &ctx, lo, hi, None, f64::INFINITY, 0.0).verdict, Verdict::Proven));
    let (t, ctx) = clipped(&mut d, "ac");
    let Verdict::Disproven { witness, value, .. } = query::prove_empty(&t, &ctx, lo, hi, None, f64::INFINITY, 0.0).verdict else { panic!("overlap not found") };
    assert!(value < 0.0);
    let r1 = (witness[0].powi(2) + witness[1].powi(2) + witness[2].powi(2)).sqrt();
    let r2 = ((witness[0] - 15.0).powi(2) + witness[1].powi(2) + witness[2].powi(2)).sqrt();
    assert!(r1 < 10.0 && r2 < 10.0, "witness {witness:?} is not in both spheres");
}

#[test]
fn named_constructions_are_placed_with_their_instance() {
    let d = ink::load_str(
        "(import \"std\")
         (def peg (cylinder-z 1 4))
         (body part (shape (min (box 10 10 2) (move peg 3 0 3))))
         (assembly root (instance p part (at (rot-z 90) (move 20 0 0))))
         (def peg-world (shape-of root/p peg))",
        "t",
        Path::new(ROOT),
    )
    .unwrap();
    let ink::lang::Value::Field(f, _) = d.def("peg-world").unwrap().clone() else { panic!() };
    let t = Tape::new(&d.g, f);
    let ctx = Ctx::new(0.0, vec![]);
    assert!((eval_point(&t, &ctx, [20.0, 3.0, 3.0]) + 1.0).abs() < 1e-9);
    assert!(eval_point(&t, &ctx, [20.0, 0.0, 0.0]) > 1.0, "the plate is not part of the peg");
    let e = ink::load_str("(import \"std\") (body b (shape (sphere 1))) (def q (shape-of b nope))", "t", Path::new(ROOT)).err().unwrap();
    assert!(e.message.contains("has no piece built as (tag nope ...)"), "{}", e.message);
}

#[test]
fn shape_of_is_kept_by_what_it_reads() {
    let d = ink::load_str(
        "(import \"std\")
         (def peg (cylinder-z 1 4))
         (body part (shape (min (box 10 10 2) (move peg 3 0 3))))
         (assembly root (instance p part (at (move 20 0 0))))
         (def plate-not-peg (max (shape-of root/p) (- (shape-of root/p peg))))",
        "t",
        Path::new(ROOT),
    )
    .unwrap();
    let ink::lang::Value::Field(f, _) = d.def("plate-not-peg").unwrap().clone() else { panic!() };
    let t = Tape::new(&d.g, f);
    let ctx = Ctx::new(0.0, vec![]);
    assert!(eval_point(&t, &ctx, [16.0, -4.0, 0.0]) < 0.0, "the plate away from the peg");
    assert!(eval_point(&t, &ctx, [23.0, 0.0, 3.0]) > 0.0, "the peg is not the plate's");
}

#[test]
fn namespaced_imports_keep_files_apart() {
    let dir = crate::common::Scratch::new("ns");
    std::fs::write(
        dir.join("lib.ink"),
        "(import \"std\") (param size 10) (fn peg (r) (cylinder-z r size))
         (def shape (subtract (box 40 40 4) (peg 3))) (body bracket (shape shape))
         (assembly root (instance bracket bracket (at (move 5 0 0))))
         (fn scaled (s) (let ((size (* s 2)) (k size)) (box k k k)))",
    )
    .unwrap();
    let d = ink::load_str(
        "(import \"std\") (import \"lib.ink\" as a) (import \"lib.ink\" as b)
         (def both (min (shape-of a.root) (shape-of b.bracket))) (def k (a.scaled 3))",
        "t",
        &dir,
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    assert!(d.body("a.bracket").is_some() && d.body("b.bracket").is_some() && d.assembly("a.root").is_some());
    let mut d = d;
    assert_eq!(d.items("a.root/bracket").unwrap().len(), 1);
    assert!(d.params.iter().any(|p| p.name == "a.size") && d.params.iter().any(|p| p.name == "b.size"));
    let ink::lang::Value::Field(k, _) = d.def("k").unwrap().clone() else { panic!() };
    let ctx = Ctx::new(0.0, vec![10.0, 10.0]);
    assert!((eval_point(&Tape::new(&d.g, k), &ctx, [2.9, 0.0, 0.0]) + 0.1).abs() < 1e-9, "the let's own size (6) is used");
}

#[test]
fn namespaced_imports_preserve_language_heads() {
    let dir = crate::common::Scratch::new("ns-syntax");
    std::fs::write(
        dir.join("inner.ink"),
        r#"
        (import "std") (def shift 40)
        (fn shifted (f) (move f shift 0 0))
    "#,
    )
    .unwrap();
    std::fs::write(
        dir.join("family.ink"),
        r#"
        (import "std")
        (fn move (f dx dy dz) (warp f (- x dx) (- y dy) (- z dz)))
        (fn rot-x () 101) (fn rot-y () 102) (fn rot-z () 103) (fn rot () 104)
        (fn shape () 105) (fn instance () 107)
        (fn limits () 108) (fn value () 109) (fn accuracy () 110)
        (fn def () 111) (fn body () 112) (fn assembly () 113) (fn assert () 114)
        (fn frame () 118)
        (fn shifted (f) (move f 4 0 0))
    "#,
    )
    .unwrap();
    std::fs::write(
        dir.join("part.ink"),
        r#"
        (import "family.ink")
        (import "inner.ink" as p)
        (param shift 3)
        (def f (shifted (sphere 1)))
        (def g (p.shifted (sphere 1)))
        (body part (shape f) (attr density 0.001g/mm3)
          (frame seat (at (rot-x 90) (rot-y 90) (rot-z 90) (rot 0 0 1 90)
                          (move shift 0 0)))
          (frame datum (axes (origin shift 0 0) (x 1 0 0) (z 0 0 1))))
        (assembly root (instance p part (at (move shift 0 0))
                          (turn z 20) (limits -30 30)))
        (require ok (value shift > 0) (accuracy 0.1))
        (def datum (frame-of part datum))
    "#,
    )
    .unwrap();
    let mut d = ink::load_str(r#"(import "part.ink" as p)"#, "t", &dir).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(d.body("p.part").is_some() && d.assembly("p.root").is_some());
    let ink::lang::Value::Field(f, _) = d.def("p.f").unwrap() else { panic!() };
    let ctx = Ctx::new(0.0, vec![3.0]);
    assert_eq!(eval_point(&Tape::new(&d.g, *f), &ctx, [4.0, 0.0, 0.0]), -1.0);
    let ink::lang::Value::Field(g, _) = d.def("p.g").unwrap() else { panic!() };
    assert_eq!(eval_point(&Tape::new(&d.g, *g), &ctx, [40.0, 0.0, 0.0]), -1.0);
    assert_eq!(d.items("p.root").unwrap().len(), 1);
    let ink::lang::Value::Frame(frame, _) = d.def("p.datum").unwrap() else { panic!() };
    assert_eq!(frame.t.map(|n| eval_point(&Tape::new(&d.g, n), &ctx, [0.0; 3])), [3.0, 0.0, 0.0]);
    std::fs::write(
        dir.join("missing.ink"),
        r#"
        (import "inner.ink" as p) (fn missing () 99) (def bad (p.missing))
    "#,
    )
    .unwrap();
    let e = ink::load_str(r#"(import "missing.ink" as p)"#, "t", &dir).err().expect("no nested p.missing");
    assert!(e.message.contains("unknown function"), "{e:?}");
}

#[test]
fn a_generated_part_loads_under_a_namespace() {
    let dir = crate::common::Scratch::new("ns-generated");
    std::fs::write(
        dir.join("family.ink"),
        r#"(import "std")
        (fn fam-profile (p) (subtract (polygon (get p "outline")) (if (> (len (get p "islands")) 0) (reduce min (map polygon (get p "islands"))) 1)))
        (fn fam-frame (g)
          (let ((roof (extrude-z (rounded-rect-2d (get g "length") (get g "width") 1) -3 0))
                (pockets (reduce min (map (lambda (p) (extrude-z (fam-profile p) -3.01 (- (get p "depth") 3))) (get g "pockets")))))
            (subtract roof pockets)))"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("part.json"),
        r#"{"geometry": {"length": 30, "width": 20,
        "pockets": [{"outline": [[-5, -5], [5, -5], [5, 5], [-5, 5]], "islands": [[[-1, -1], [1, -1], [1, 1], [-1, 1]]], "depth": 1}]}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("part.ink"),
        r#"(import "family.ink")
        (def spec (read-json "part.json"))
        (def g (get spec "geometry"))
        (def f (fam-frame g))
        (body part (shape f)
          (frame mount (at))
          (frame seat (at (rot-x 180) (move 0 0 -3)))
          (for i (range 2) (frame pilot-$i (at (move (* 8 i) 6 0))))
          (frame left (at (rot-x -90) (move 0 -10 -1.5))))
        (assembly root (instance driver part))
        (require roof-material (subset (probe 10 0 -1) (shape-of part)))"#,
    )
    .unwrap();
    let d = ink::load_str(r#"(import "part.ink" as p)"#, "t", &dir).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(d.body("p.part").is_some());
    assert!(d.assembly("p.root").is_some());
}

#[test]
fn namespaced_parts_keep_their_families() {
    let dir = crate::common::Scratch::new("ns-fam");
    std::fs::create_dir_all(dir.join("a")).unwrap();
    std::fs::create_dir_all(dir.join("b")).unwrap();
    std::fs::write(dir.join("a/fam.ink"), "(import \"std\") (fn paint (r) (min (tag ball (sphere r)) (move (sphere 1) 9 0 0)))").unwrap();
    std::fs::write(dir.join("a/part.ink"), "(import \"std\") (import \"fam.ink\") (body p (shape (paint 2))) (def ball (shape-of p ball))").unwrap();
    std::fs::write(dir.join("b/fam.ink"), "(import \"std\") (fn paint (r) (box r r r))").unwrap();
    std::fs::write(dir.join("b/inner.ink"), "(import \"std\") (def size 3) (fn twice (s) (* 2 s))").unwrap();
    std::fs::write(dir.join("b/part.ink"), "(import \"std\") (import \"fam.ink\") (import \"inner.ink\" as in) (body p (shape (paint (in.twice (* 0.5 in.size)))))").unwrap();
    let d = ink::load_str(
        "(import \"std\") (import \"a/part.ink\" as a) (import \"b/part.ink\" as b) (fn paint (x) x)
         (def both (min (shape-of a.p) (move (shape-of b.p) 10 0 0)))",
        "t",
        &dir,
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    assert!(d.def("b.in.size").is_some(), "nested namespaces nest");
    assert!(d.def("a.ball").is_some(), "a construction tagged in the family resolves from the part");
    let ink::lang::Value::Field(f, _) = d.def("both").unwrap().clone() else { panic!() };
    let ctx = Ctx::new(0.0, vec![]);
    let t = Tape::new(&d.g, f);
    assert!((eval_point(&t, &ctx, [0.0, 0.0, 0.0]) + 2.0).abs() < 1e-9, "a's paint is a sphere");
    assert!((eval_point(&t, &ctx, [10.0, 0.0, 0.0]) + 1.5).abs() < 1e-9, "b's paint is a box of size 3");
}

#[test]
fn a_top_level_for_reads_the_names_before_it() {
    let num = |d: &Doc, name: &str| match d.def(name) {
        Some(ink::lang::Value::Field(f, _)) => d.g.as_const(*f).unwrap_or_else(|| panic!("{name} is no number")),
        _ => panic!("no def {name}"),
    };
    let d = doc("(def n 3) (for i (range n) (def v-$i (* 10 i)))
         (for i (range 2) (def m-$i (+ i 1)) (for j (range m-$i) (def c-$i-$j (+ (* 10 i) j))))
         (body b (shape (sphere 1)) (for i (range n) (attr a-$i i)))
         (assembly root (for i (range n) (instance u-$i b (at (move (* 3 i) 0 0)))))");
    assert_eq!((num(&d, "v-2"), num(&d, "c-1-1")), (20.0, 11.0));
    assert!(d.def("c-0-1").is_none(), "m-0 is 1: one c-0-j");
    assert_eq!((d.body("b").unwrap().attrs.len(), d.assembly("root").unwrap().instances.len()), (3, 3));
    let e = ink::load_str("(for i (range n) (def v-$i i))\n(def n 3)", "t", Path::new(ROOT)).err().unwrap();
    assert!(e.message.contains("unknown name 'n': it is defined at line 2, after this") && e.line == 1, "{e:?}");

    let dir = crate::common::Scratch::new("ns-for");
    std::fs::write(
        dir.join("part.ink"),
        "(import \"std\") (def n 2) (for i (range n) (def w-$i (* 10 i))) (def total (+ w-1 n))
         (body unit (shape (box 1 1 1))) (assembly root (for i (range n) (instance u-$i unit)))",
    )
    .unwrap();
    let d = ink::load_str("(import \"part.ink\" as p) (def n 7) (def w-1 100)", "t", &dir).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!((num(&d, "p.total"), num(&d, "p.w-1"), num(&d, "w-1")), (12.0, 10.0, 100.0));
    assert_eq!(d.assembly("p.root").unwrap().instances.len(), 2);
}

#[test]
fn names_resolve_where_they_are_written() {
    let dir = crate::common::Scratch::new("scope");
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    std::fs::write(dir.join("part.ink"), "(import \"std\") (fn bracket () (box 10 10 10))").unwrap();
    std::fs::write(dir.join("lib/part.ink"), "(fn part-radius () (get (read-json \"data.json\") \"radius\")) (def part-reader (lambda () (part-radius)))").unwrap();
    std::fs::write(dir.join("lib/data.json"), r#"{"radius": 1}"#).unwrap();
    std::fs::write(dir.join("data.json"), r#"{"radius": 100}"#).unwrap();
    std::fs::write(dir.join("a.ink"), "(import \"b.ink\")").unwrap();
    std::fs::write(dir.join("b.ink"), "(import \"a.ink\")").unwrap();
    let at = |src: &str, p: [f64; 3]| {
        let d = ink::load_str(src, "t", &dir).unwrap_or_else(|e| panic!("{e:?}"));
        let ink::lang::Value::Field(f, _) = d.def("v").unwrap().clone() else { panic!() };
        eval_point(&Tape::new(&d.g, f), &Ctx::new(0.0, d.params.iter().map(|p| p.default).collect()), p)
    };
    let corner = "(fn box (w d h) (max (- x w) (neg x) (- y d) (neg y) (- z h) (neg z)))";
    for src in [format!("(import \"std\") (import \"part.ink\" as p) {corner} (def v (p.bracket))"), format!("(import \"std\") {corner} (import \"part.ink\") (def v (bracket))")] {
        assert_eq!(at(&src, [0.0; 3]), -5.0, "{src}");
    }
    std::fs::write(dir.join("left.ink"), r#"(import "std") (fn box () 11) (fn left () (box)) (def left-lambda (lambda () (box)))"#).unwrap();
    std::fs::write(dir.join("right.ink"), r#"(import "std") (param box 22) (fn right () box)"#).unwrap();
    assert_eq!(at("(import \"left.ink\") (import \"right.ink\") (def box 33) (def v (+ (left) (right) (apply left-lambda (vec)) box))", [0.0; 3]), 77.0);
    let e = ink::load_str("(import \"left.ink\") (import \"right.ink\") (def box 33) (def box 44)", "t", &dir).err().unwrap();
    assert!(e.message.contains("already defined"), "{e:?}");
    std::fs::write(dir.join("early.ink"), "(def sphere 1)").unwrap();
    assert_eq!(at(r#"(import "early.ink") (param sphere 2) (def v sphere)"#, [0.0; 3]), 2.0);
    let sq = "(def v (polygon (vec (vec -1 -1) (vec 1 -1) (vec 1 1) (vec -1 1))))";
    assert_eq!(at(&format!("(import \"std\") (param here2 5) {sq}"), [0.0; 3]), -1.0);
    assert_eq!(at("(import \"lib/part.ink\") (def v (apply part-reader (vec)))", [0.0; 3]), 1.0);
    let err = |src: &str| ink::load_str(src, "t", &dir).err().unwrap_or_else(|| panic!("{src} loads"));
    for src in ["(import \"std\") (def sphere 1) (def sphere 2)", "(import \"std\") (param box 1) (def box 2)", "(import \"std\") (fn box (a) 1) (fn box (a) 2)"] {
        assert!(err(src).message.contains("is already defined, at t:1"), "{src}");
    }
    assert_eq!(at("(import \"std\") (fn f () (g)) (fn g () 2) (def v (f))", [0.0; 3]), 2.0);
    for src in ["(import \"std\") (fn f () (g))\n(def v (f))\n(fn g () 1)", &format!("(import \"std\")\n(def v (box 1 1 1))\n{corner}")] {
        let e = err(src);
        assert!(e.message.contains("it is defined at line 3, after this"), "{src}: {e:?}");
    }
    std::fs::write(dir.join("reads-up.ink"), "(fn up () size)").unwrap();
    let e = err("(def size 3) (import \"reads-up.ink\") (def v (up))");
    assert!(e.message.contains("unknown name 'size'") && e.hint.as_deref().unwrap_or("").contains("in a file this one does not import"), "{e:?}");
    let e = err("(import \"a.ink\")");
    assert!(e.message.starts_with("import cycle: ") && e.message.contains("a.ink -> ") && e.message.contains("b.ink -> ") && e.message.ends_with("a.ink"), "{e:?}");
}

#[test]
fn rest_arguments_make_combinators_variadic() {
    let ctx = Ctx::new(0.0, vec![]);
    let slab = |a: f64, b: f64| format!("(max (- {a} x) (- x {b}))");
    let (s0, s1, s2) = (slab(0.0, 10.0), slab(2.0, 3.0), slab(6.0, 7.0));
    for (src, inside, outside) in [
        (format!("(subtract {s0} {s1} {s2})"), vec![1.0, 4.0, 9.0], vec![2.5, 6.5, 11.0]),
        (format!("(min {s1} {s2} {})", slab(20.0, 21.0)), vec![2.5, 6.5, 20.5], vec![1.0, 4.0, 9.0]),
        (format!("(max {s0} {} {})", slab(-5.0, 4.0), slab(3.0, 30.0)), vec![3.5], vec![2.5, 4.5]),
        (format!("(subtract {s0} {s1})"), vec![1.0, 4.0, 6.5], vec![2.5, 11.0]),
    ] {
        let (_d, tape) = tape_of(&src);
        for &px in &inside {
            assert!(eval_point(&tape, &ctx, [px, 0.0, 0.0]) < 0.0, "{src}: {px} should be inside");
        }
        for &px in &outside {
            assert!(eval_point(&tape, &ctx, [px, 0.0, 0.0]) > 0.0, "{src}: {px} should be outside");
        }
    }
    let d = doc("(fn count (a rest ...) (+ a (len rest))) (def n (count 1 2 3 4)) (def m (count 1)) (def k ((lambda (xs ...) (len xs))))");
    for (name, v) in [("n", 4.0), ("m", 1.0), ("k", 0.0)] {
        let ink::lang::Value::Field(f, _) = d.def(name).unwrap().clone() else { panic!() };
        assert_eq!(d.g.as_const(f), Some(v), "{name}");
    }
    let err = |src: &str| ink::load_str(&format!("(import \"std\")\n{src}"), "t", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{src} loads")).message;
    assert!(err("(fn two (a b more ...) a) (def a (two (sphere 1)))").contains("'two' takes 2 or more argument(s) (a b more ...), got 1"));
    assert!(err("(fn f (a ... b) a)").contains("'...' goes only at the end"));
    assert!(err("(fn f (...) 1)").contains("'...' follows the argument"));
}

#[test]
fn a_material_that_is_not_in_the_library_is_warned_about() {
    let d = doc(concat!(
        "(body a (shape (sphere 1)) (attr material \"aluminum-6061\") (attr material-note \"6061-T6, anodised\"))\n",
        "(body b (shape (sphere 1)) (attr material (data (E 1MPa) (nu 0.3))))\n",
        "(body c (shape (sphere 1)) (attr material \"ABS nominal; not characterized\"))"
    ));
    assert_eq!(d.load_warnings.len(), 1, "{:?}", d.load_warnings);
    let w = &d.load_warnings[0];
    assert!(w.starts_with("test:4: body 'c': material 'ABS nominal; not characterized' is not in std/materials.ink"), "{w}");
    assert!(w.contains("did you mean 'abs-tecaran-stock'?") && w.contains("material-note") && w.len() < 400, "the nearest, not the library: {w}");
}

/// The usual ways to write a material's name are that material; the model's own name comes first; and what is only a
/// family's name is chosen for no one.
#[test]
fn a_materials_name_is_read_however_it_is_written() {
    for (said, name) in [
        ("PLA", "pla"),
        ("PETG", "petg"),
        ("Abs", "abs"),
        ("POM", "pom"),
        ("Delrin", "pom"),
        ("6061", "aluminum-6061"),
        ("841-bronze", "bronze-sae841"),
        ("Aluminium 7075", "aluminum-7075"),
        ("316L", "stainless-316l"),
        ("Stainless_304", "stainless-304"),
    ] {
        let d = doc(&format!("(body b (shape (sphere 1)) (attr material \"{said}\"))\n(def m (material \"{said}\"))"));
        assert!(d.load_warnings.is_empty(), "{said}: {:?}", d.load_warnings);
        let attrs = &d.body("b").unwrap().attrs;
        assert!(matches!(&attrs[0].1, ink::lang::Value::Str(s) if s == name), "{said}: {attrs:?}");
        let Some(ink::lang::Value::Data(m)) = d.def("m") else { panic!("{said}") };
        assert_eq!(m.value()["canonical-name"], ink::materials::lookup(name).unwrap()["canonical-name"], "{said}");
    }
    // These stock names must reach the parts list intact and still supply the same material properties.
    for (said, stock) in [("6061-T6", "aluminum-6061"), ("5052 H32", "aluminum-5052"), ("A36", "steel")] {
        let d = doc(&format!("(body b (shape (sphere 1)) (attr material \"{said}\"))\n(def m (material \"{said}\"))"));
        assert!(d.load_warnings.is_empty(), "{said}: {:?}", d.load_warnings);
        let attrs = &d.body("b").unwrap().attrs;
        assert!(matches!(&attrs[0].1, ink::lang::Value::Str(s) if s == said), "{said}: {attrs:?}");
        let reference = ink::materials::lookup(stock).unwrap();
        let Some(ink::lang::Value::Data(m)) = d.def("m") else { panic!("{said}") };
        assert_eq!(m.value()["canonical-name"], reference["canonical-name"]);
        for key in ["density", "yield"] {
            assert_eq!(ink::materials::material_property(attrs, key).unwrap(), reference[key].as_f64().unwrap(), "{said}");
        }
        assert_eq!(ink::lang::brake::shop_alloy(said), stock == "aluminum-5052");
    }
    for own in ["(def m (material 6061))", "(def m (material PLA))", "(def PLA (data name \"mine\" density 0.001))\n(def m (material PLA))"] {
        let d = doc(own);
        let Some(ink::lang::Value::Data(m)) = d.def("m") else { panic!("{own}") };
        assert_eq!(m.value().get("canonical-name").is_none(), own.contains("mine"), "{own}: {}", m.value());
    }
    for bare in ["PLA", "pla", "6061"] {
        let d = doc(&format!("(body b (shape (sphere 1)) (attr material {bare}))"));
        let attrs = &d.body("b").unwrap().attrs;
        assert!(matches!(&attrs[0].1, ink::lang::Value::Str(s) if s == "pla" || s == "aluminum-6061"), "{bare}: {attrs:?}");
    }
    let e = ink::load_str("(import \"std\") (body b (shape (sphere 1)) (attr material nylonn))", "t", Path::new(ROOT)).err().unwrap();
    assert!(e.hint.as_deref().is_some_and(|h| h.contains("nylon")), "{e:?}");
    for family in ["Aluminium", "stainless steel"] {
        let d = doc(&format!("(body b (shape (sphere 1)) (attr material \"{family}\"))"));
        assert!(d.load_warnings.len() == 1 && d.load_warnings[0].contains("did you mean one of"), "{family}: {:?}", d.load_warnings);
    }
}

/// `acrylic` only warned, having no data, where `nylon` stopped the load as a misspelling of PA12, one of
/// three it may mean. Common plastics load by name, and a family's name warns as any unknown one does.
#[test]
fn a_common_plastic_loads_and_a_family_of_them_warns_with_its_members() {
    let body = |name: &str| format!("(body b (shape (box 10 10 10)) (attr material \"{name}\"))");
    for (name, canonical, kg_m3) in [
        ("acrylic", "pmma-plexiglas-gs-cast", 1190.0),
        ("pmma", "pmma-plexiglas-gs-cast", 1190.0),
        ("pa12", "pa12-tecamid12-stock", 1020.0),
        ("pa66", "pa66-tecamid66-stock", 1150.0),
    ] {
        let mut d = doc(&body(name));
        assert!(d.load_warnings.is_empty(), "{name}: {:?}", d.load_warnings);
        assert_eq!(ink::materials::lookup(name).unwrap()["canonical-name"], canonical, "{name}");
        let attrs = d.body("b").unwrap().attrs.clone();
        let (rho, _) = ink::materials::mass_density(&mut d, "b", &attrs, None).unwrap().unwrap();
        assert!((d.g.as_const(rho).unwrap() * 1e6 - kg_m3).abs() < 1e-6, "{name}");
    }
    for (name, near) in [("nylon", &["'nylon-pa12'", "'nylon-pa6'", "'nylon-pa66'"][..]), ("unobtainium", &[])] {
        let d = doc(&body(name));
        let [w] = &d.load_warnings[..] else { panic!("{name}: {:?}", d.load_warnings) };
        assert!(w.starts_with(&format!("test:2: body 'b': material '{name}' is not in std/materials.ink")) && near.iter().all(|n| w.contains(n)), "{w}");
        let e = ink::load_str(&format!("(def m (material {name}))"), "t", Path::new(ROOT)).err().expect("no numbers to give");
        assert!(e.message.contains(&format!("unknown material '{name}'")), "{e:?}");
    }
}

#[test]
fn extrusion_strength_claim_uses_the_specification_minimum() {
    let a = check_doc(
        r#"
        (body coupon (shape (box 1 1 1)) (attr material "aluminum-6061"))
        (require coupon-safe (value (get (material aluminum-6061) "yield") >= 250))
    "#,
    )
    .asserts;
    assert_eq!(a[0].check.status, ink::claims::Status::Fails, "{:?}", a[0]);
}

#[test]
fn looks_are_read_at_load() {
    use ink::lang::look::Look;
    let d = doc("(body a (shape (sphere 1)) (attr color \"#FF8000\") (attr metallic 1) (attr roughness (select z 0 1)))");
    let look = Look::of(&d.body("a").unwrap().attrs);
    let rgb = look.color.unwrap().map(|c| d.g.as_const(c).unwrap());
    assert!(rgb[0] == 1.0 && (rgb[1] - 128.0 / 255.0).abs() < 1e-12 && rgb[2] == 0.0, "{rgb:?}");
    assert_eq!(look.metallic.and_then(|m| d.g.as_const(m)), Some(1.0));
    assert!(look.roughness.is_some_and(|r| d.g.as_const(r).is_none()) && look.transmission.is_none());
    let err = |attr: &str| {
        let e = ink::load_str(&format!("(import \"std\")\n(body a (shape (sphere 1))\n  {attr})"), "t", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{attr} loads"));
        assert_eq!(e.line, 3, "{e:?}");
        e.message
    };
    assert!(err("(attr color \"#12345\")").contains("attr color: color \"#12345\" is not a colour: give \"#RRGGBB\""));
    assert!(err("(attr color (vec 200 30 30))").contains("color's red 200 is outside 0..1"));
    assert!(err("(attr color (vec 1 0))").contains("is not a colour"));
    assert!(err("(attr metallic \"shiny\")").contains("metallic \"shiny\" is not a number or a scalar field in 0..1"));
}

#[test]
fn inputs_are_never_silently_coerced() {
    let err = |src: &str| ink::load_str(&format!("(import \"std\")\n{src}"), "t", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{src} loads")).message;
    for (src, says) in [
        ("(def a (range 1e308))", "range would produce 1e308 elements (limit 1e6)"),
        ("(def a (range 0 1 1e-9))", "range would produce 1000000000 elements"),
        ("(def a (linspace 0 1 1e308))", "limit 1e6"),
        ("(def a (range 0.9 2.9))", "range counts in whole numbers, got 0.9"),
        ("(def a (nth (vec 10 20) 0.9))", "an nth index must be a whole number"),
        ("(def a (slice (vec 10 20) 0.5))", "a slice index must be a whole number"),
        ("(def a \"C:\\part.stl\")", "unknown escape '\\p'"),
        ("(def a 1e999)", "outside the range of a double"),
        ("(def a 1e-400)", "outside the range of a double"),
        ("(def a ((lambda (a a) a) 1 2))", "duplicate argument 'a'"),
        ("(def a (+ (vec) (vec 1 2)))", "on vecs of lengths 0 and 2"),
        ("(def a (select (vec) 1))", "'select' takes 3 argument(s)"),
        ("(def a (- (vec) 1 2))", "'-' takes 2 argument(s)"),
        ("(def a (range (exp 1000) 0))", "range needs finite arguments"),
        ("(def a (sqrt (vec) 2))", "'sqrt' takes 1 argument(s), got 2"),
        ("(def a (grid-bake (sphere 1) (res -1)))", "(res h) expects a cell size above 0 and finite, got -1"),
        ("(def a (grid-bake (* 1e100 (sphere 1)) (res 1)))", "past the range of the grid's numbers"),
        ("(body b (shape (sphere 1))) (def a (+ b 1))", "'b' is a body, not a value"),
    ] {
        let m = err(src);
        assert!(m.contains(says), "{src}: {m}");
    }
    let ok = ink::load_str("(import \"std\") (def a (let ((r 1) (r (+ r 1))) r)) (def s \"a\\\"b\\\\c\") (def k 1e-300)", "t", Path::new(ROOT));
    assert!(ok.is_ok(), "a sequential let rebinds; known escapes and small numbers read: {:?}", ok.err());
    let e = ink::load_str("(fn f (a) (f a)) (def b (f 1))", "t", Path::new(ROOT)).err().unwrap();
    let frames = e.to_json()["called_from"].as_array().unwrap().clone();
    assert!(frames.len() == 2 && frames[0]["times"] == 255, "{frames:?}");
}

#[test]
fn errors_point_at_source_with_hints() {
    let e = ink::load_str("(import \"std\")\n(def a (sphere 1 2))", "t", Path::new(ROOT)).err().unwrap();
    assert!(e.message.contains("takes 1 argument"), "{}", e.message);
    assert_eq!(e.line, 2);
    let e = ink::load_str("(bodyy b (shape x))", "t", Path::new(ROOT)).err().unwrap();
    assert!(e.hint.unwrap().contains("body"));
    let e = ink::load_str("(def a (sphere 1))", "t", Path::new(ROOT)).err().unwrap();
    assert!(e.hint.unwrap().contains("import"));
    let e = ink::load_str("(fn f (a) (f a)) (def b (f 1))", "t", Path::new(ROOT)).err().unwrap();
    assert!(e.message.contains("recursion"));
    let e = ink::load_str("(import \"std\")\n\n(def b (bezier3-points (vec 0 0 0) (vec 1 0 0) (vec 1 1 0) (vec 2 2 0) \"x\"))", "t", Path::new(ROOT)).err().unwrap();
    assert_eq!(e.file, "std");
    let (f, file, line, _) = e.called_from.last().unwrap();
    assert_eq!((f.as_str(), file.as_str(), *line), ("bezier3-points", "t", 3), "{:?}", e.called_from);
}

#[test]
fn a_loop_variable_fills_a_corner_tuple() {
    let a = check_doc("(def f (move (box 2 2 2) 7 5 5)) (for x (vec 5 7) (require in-$x (within f (x 0 0) (10 10 10))))").asserts;
    let status = |n: &str| a.iter().find(|r| r.name == n).unwrap_or_else(|| panic!("no {n}")).check.status;
    assert_eq!((status("in-5"), status("in-7")), (ink::claims::Status::Holds, ink::claims::Status::Fails));
}

#[test]
fn everyday_materials_load_by_their_plain_names() {
    for (name, canonical, lo, hi) in [
        ("17-4ph", "stainless-17-4ph-h1025-bar", 7780.0, 7820.0),
        ("stainless-17-4ph", "stainless-17-4ph-h1025-bar", 7780.0, 7820.0),
        ("walnut", "walnut-black-12pct-mc", 550.0, 650.0),
        ("black-walnut", "walnut-black-12pct-mc", 550.0, 650.0),
        ("silicone", "silicone-vmq-elastosil-r401-60s", 1100.0, 1200.0),
        ("bronze", "bronze-c93200-continuous-cast", 8860.0, 8930.0),
        ("c932", "bronze-c93200-continuous-cast", 8860.0, 8930.0),
        ("bearing-bronze", "bronze-c93200-continuous-cast", 8860.0, 8930.0),
        ("acetal", "pom-c-tecaform-ah-stock", 1400.0, 1420.0),
    ] {
        let mut d = doc(&format!("(body b (shape (box 10 10 10)) (attr material \"{name}\")) (def m (material \"{name}\"))"));
        assert!(d.load_warnings.is_empty(), "{name}: {:?}", d.load_warnings);
        let Some(ink::lang::Value::Data(m)) = d.def("m") else { panic!("{name}") };
        assert_eq!(m.value()["canonical-name"], canonical, "{name}");
        let attrs = d.body("b").unwrap().attrs.clone();
        let (rho, _) = ink::materials::mass_density(&mut d, "b", &attrs, None).unwrap().unwrap();
        let kg_m3 = d.g.as_const(rho).unwrap() * 1e6;
        assert!((lo..=hi).contains(&kg_m3), "{name}: {kg_m3} kg/m3");
        assert!(ink::materials::names().contains(&canonical), "{canonical} is listed");
    }
    assert_eq!(ink::materials::lookup("acetal").unwrap()["canonical-name"], ink::materials::lookup("pom").unwrap()["canonical-name"]);
    for (src, canonical) in [("(def m (material stainless-17-4ph))", "stainless-17-4ph-h1025-bar"), ("(def m (material bronze))", "bronze-c93200-continuous-cast")] {
        let d = doc(src);
        let Some(ink::lang::Value::Data(m)) = d.def("m") else { panic!("{src}") };
        assert_eq!(m.value()["canonical-name"], canonical, "{src}");
    }
    assert_eq!(ink::materials::lookup("17-4ph").unwrap()["yield"].as_f64(), Some(1000.0));
    assert_eq!(ink::materials::instead("17-4-PH"), Some("stainless-17-4ph"));
}

#[test]
fn catalog_engineering_materials_load_with_verified_densities() {
    for (name, canonical, lo, hi) in [
        ("nylon-pa6", "pa6-tecamid6-stock", 1130.0, 1150.0),
        ("pa6", "pa6-tecamid6-stock", 1130.0, 1150.0),
        ("bronze-sae841", "bronze-sae841-sintered", 6400.0, 6800.0),
        ("sae-841-bronze", "bronze-sae841-sintered", 6400.0, 6800.0),
        ("nbr", "nbr-fst-nb704816", 1200.0, 1260.0),
        ("buna-n", "nbr-fst-nb704816", 1200.0, 1260.0),
        ("fkm", "fkm-parker-v0747-75", 1800.0, 1860.0),
        ("viton", "fkm-parker-v0747-75", 1800.0, 1860.0),
        ("stainless-440c", "stainless-440c-bar", 7600.0, 7700.0),
        ("stainless-420", "stainless-420-bar", 7700.0, 7800.0),
        ("uhmw-pe", "uhmw-pe-tecafine-pe1000-stock", 920.0, 940.0),
        ("uhmw", "uhmw-pe-tecafine-pe1000-stock", 920.0, 940.0),
        ("pvc", "pvc-u-gfps-pipe", 1360.0, 1420.0),
        ("rigid-pvc", "pvc-u-gfps-pipe", 1360.0, 1420.0),
        ("aluminum-adc12", "aluminum-adc12-die-cast", 2700.0, 2760.0),
        ("adc12", "aluminum-adc12-die-cast", 2700.0, 2760.0),
        ("g10-fr4", "g10-fr4-atlas-laminate", 1800.0, 1900.0),
        ("fr4", "g10-fr4-atlas-laminate", 1800.0, 1900.0),
    ] {
        let mut d = doc(&format!("(body b (shape (box 10 10 10)) (attr material \"{name}\")) (def m (material \"{name}\"))"));
        assert!(d.load_warnings.is_empty(), "{name}: {:?}", d.load_warnings);
        let Some(ink::lang::Value::Data(m)) = d.def("m") else { panic!("{name}") };
        assert_eq!(m.value()["canonical-name"], canonical, "{name}");
        let attrs = d.body("b").unwrap().attrs.clone();
        let (rho, _) = ink::materials::mass_density(&mut d, "b", &attrs, None).unwrap().unwrap();
        let kg_m3 = d.g.as_const(rho).unwrap() * 1e6;
        assert!((lo..=hi).contains(&kg_m3), "{name}: {kg_m3} kg/m3");
        assert!(ink::materials::names().contains(&canonical), "{canonical} is listed");
    }
    assert_eq!(ink::materials::instead("440c"), Some("stainless-440c"));
    assert_eq!(ink::materials::instead("841-bronze"), Some("bronze-sae841"));
    assert_eq!(ink::materials::instead("nylon-6"), Some("nylon-pa6"));
}
