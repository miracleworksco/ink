use super::*;

#[test]
fn static_instance_bounds_cover_the_inverse_transpose_shape() {
    let mut d = ink::load_str(
        "(import \"std\") (body cube (shape (box 10 10 10)))
         (assembly root (instance c cube))",
        "test",
        Path::new(ROOT),
    )
    .unwrap();
    d.assemblies[0].instances[0].at.r[0][0] = d.g.constant(0.75);
    let mut v = default_view(d);
    let it = v.doc.items("root/c").unwrap().remove(0);
    assert!(v.rigid(&it, &[]).is_none() && v.local(&it).is_none());
    let (lo, hi, _) = v.item_bounds(&it).unwrap();
    let world = v.doc.placed_field(&it);
    let tape = Tape::new(&v.doc.g, world);
    for p in [[6.65, 0.0, 0.0], [-6.65, 0.0, 0.0], [0.0, 4.99, 0.0], [0.0, 0.0, -4.99]] {
        assert!(eval_point(&tape, &v.ctx, p) < 0.0);
        assert!((0..3).all(|k| lo[k] <= p[k] && p[k] <= hi[k]), "{p:?} outside {lo:?}..{hi:?}");
    }
    let mut singular = ink::lang::Item { label: it.label.clone(), shape: it.shape, attrs: it.attrs.clone(), instance: it.instance.clone(), links: it.links.clone() };
    singular.instance.as_mut().unwrap().1.r = [[v.doc.g.constant(0.0); 3]; 3];
    assert!(v.local(&singular).is_none());
    singular.instance.as_mut().unwrap().1.r[0][0] = v.doc.g.constant(f64::INFINITY);
    assert!(v.local(&singular).is_none());
    let mut identity = it;
    identity.instance.as_mut().unwrap().1.r = std::array::from_fn(|i| std::array::from_fn(|j| v.doc.g.constant(if i == j { 1.0 } else { 0.0 })));
    let local = v.doc.body("cube").unwrap().shape;
    assert_eq!(v.item_bounds(&identity), v.bounds(local));
    let d = ink::load_str(
        "(import \"std\") (body cube (shape (box 10 10 10)))
        (assembly root (instance c cube (at (rot-z (* 30 (/ t 1s))))) (instance translated cube (at (move (* 1mm/s t) 0 0))))",
        "test",
        Path::new(ROOT),
    )
    .unwrap();
    let ctx = d.ctx(&[], 1.0).unwrap();
    let mut v = ink::view::ModelView::new(d, ctx);
    let it = v.doc.items("root/c").unwrap().remove(0);
    assert!(v.local(&it).is_some());
    let (lo, hi, _) = v.item_bounds(&it).unwrap();
    let (s, c) = 30f64.to_radians().sin_cos();
    for (x, y) in [(5.0, 5.0), (5.0, -5.0), (-5.0, 5.0), (-5.0, -5.0)] {
        let p = [c * x - s * y, s * x + c * y, 5.0];
        assert!((0..3).all(|k| lo[k] <= p[k] && p[k] <= hi[k]), "{p:?} outside {lo:?}..{hi:?}");
    }
    let exact = v.doc.items("root/translated").unwrap().remove(0);
    assert!(v.local(&exact).is_some());
}

#[test]
fn composed_constant_turns_are_exactly_rigid() {
    let d = ink::load_str(
        "(import \"std\") (body cube (shape (box 10 10 10)))
        (assembly arm (instance c cube (at (rot-z 30))))
        (assembly root
          (instance twice cube (at (rot-z 30) (rot-z 30)))
          (instance back cube (at (rot-z 30) (rot-z -30)))
          (instance eighths cube (at (rot-z 45) (rot-z 45) (move 5 0 0)))
          (instance odd cube (at (rot-z 17) (rot-x 23) (rot-y 41)))
          (instance nested arm (at (rot-z 30))))",
        "test",
        Path::new(ROOT),
    )
    .unwrap();
    let mut v = default_view(d);
    for label in ["root/twice", "root/back", "root/eighths", "root/odd", "root/nested/c"] {
        let it = v.doc.items(label).unwrap().remove(0);
        let at = it.instance.as_ref().unwrap().1;
        let b = ink::rigid::turn_bounds(&v.doc.g, &at.r, &v.ctx);
        assert_eq!(b, Some(ink::rigid::TurnBounds { det: ink::interval::I::point(1.0), skew: 0.0 }), "{label}");
        assert!(ink::rigid::Isometry::over(&v.doc.g, &at.r, &at.t, &v.ctx).is_some(), "{label}");
    }
}

#[test]
fn shape_of_except_leaves_out_the_parts_named() {
    let src = "(body cube (shape (box 2 2 2)))
               (assembly pair (instance a cube) (instance b cube (at (move 3 0 0))))
               (assembly root (instance p pair) (instance c cube (at (move 0 3 0))))
               (def rest (shape-of root (except root/p/b)))
               (def none-of-p (shape-of root (except root/p)))";
    let (_, t) = field(src, "rest");
    let at = |t: &Tape, p: [f64; 3]| eval_point(t, &CTX, p);
    assert!(at(&t, [0.0, 0.0, 0.0]) < 0.0, "a is kept");
    assert!(at(&t, [0.0, 3.0, 0.0]) < 0.0, "c is kept");
    assert!((at(&t, [3.0, 0.0, 0.0]) - 2.0).abs() < 1e-9, "b's centre is 2 from a, not inside b");
    let (_, t) = field(src, "none-of-p");
    assert!(at(&t, [0.0, 0.0, 0.0]) > 0.0 && at(&t, [0.0, 3.0, 0.0]) < 0.0, "a path leaves out all under it");
    let (_, t) = field(
        "(body cube (shape (box 2 2 2)))
        (assembly root (for k (vec 1 10 11) (instance k-$k cube (at (move (* 3 k) 0 0)))))
        (def rest (shape-of root (except root/k-1)))",
        "rest",
    );
    assert!(at(&t, [3.0, 0.0, 0.0]) > 0.0 && at(&t, [30.0, 0.0, 0.0]) < 0.0 && at(&t, [33.0, 0.0, 0.0]) < 0.0, "k-1 out, k-10 and k-11 kept");
    let order = "(body cube (shape (box 2 2 2)))
        (assembly root (for k (range 4) (instance p-$k cube (at (move (* 3 k) 0 0)))))
        (def order (vec \"p-0\" \"p-1\" \"p-2\" \"p-3\"))";
    let (_, t) = field(&format!("{order} (def placed (shape-of root (except (for q (slice order 2) root/$q) (for q (vec) root/$q))))"), "placed");
    assert!(at(&t, [0.0, 0.0, 0.0]) < 0.0 && at(&t, [3.0, 0.0, 0.0]) < 0.0, "p-0 and p-1 placed");
    assert!(at(&t, [6.0, 0.0, 0.0]) > 0.0 && at(&t, [9.0, 0.0, 0.0]) > 0.0, "p-2 and p-3 not yet");
    let (_, t) = field(&format!("{order} (fn placed-before (k) (shape-of root (except (for q (slice order k) root/$q)))) (def placed (placed-before 3))"), "placed");
    assert!(at(&t, [6.0, 0.0, 0.0]) < 0.0 && at(&t, [9.0, 0.0, 0.0]) > 0.0, "p-2 placed before step 3, p-3 not");
    let dir = crate::common::Scratch::new("except-for");
    std::fs::write(
        dir.join("m.ink"),
        "(import \"std\") (def q \"unused\") (body cube (shape (box 2 2 2)))
        (assembly s (instance a cube) (instance b cube (at (move 5 0 0))))
        (def left (shape-of s (except (for q (vec \"b\") s/$q))))
        (for p (vec \"moving/b\") (require $p (disjoint (shape-of s/b) (shape-of s/a))))",
    )
    .unwrap();
    let d = ink::load_str("(import \"m.ink\" as m) (require moving/b (value 1 > 0))", "test", &dir).unwrap_or_else(|e| panic!("{e:?}"));
    let Some(Value::Field(f, _)) = d.def("m.left").cloned() else { panic!("m.left is not a field") };
    let t = Tape::new(&d.g, f);
    assert!(at(&t, [0.0, 0.0, 0.0]) < 0.0 && at(&t, [5.0, 0.0, 0.0]) > 0.0, "a kept, b left out");
    let names: Vec<&str> = d.asserts.iter().map(|a| a.name.as_str()).collect();
    assert!(names.contains(&"m.moving/b") && names.contains(&"moving/b"), "{names:?}");
    let e = ink::load_str(&format!("(import \"std\") {order} (def r (shape-of root (except (for q (vec) root/$q))))"), "test", Path::new(ROOT))
        .err()
        .expect("an except naming nothing loads");
    assert!(format!("{e:?}").contains("(except) names no path"), "{e:?}");
    let two = "(body cube (shape (box 2 2 2))) (assembly pair (instance a cube) (instance b cube (at (move 3 0 0))))
               (assembly root (instance p pair) (instance c cube (at (move 0 3 0))))";
    for (bad, says) in [
        ("(shape-of root (except root/q))", "'root/q' names no part of 'root'"),
        ("(shape-of root (except))", "(except) names no path"),
        ("(shape-of root (except root/c root/c))", "'root/c' is named twice"),
        ("(shape-of root (except root/p root/p/b))", "'root/p/b' is under 'root/p', already left out"),
        ("(shape-of root (except root/p/b root/p))", "'root/p' holds 'root/p/b', named too"),
        ("(shape-of root (except root))", "leaves no part of 'root'"),
        ("(shape-of root (except root/p root/c))", "leaves no part of 'root'"),
        ("(shape-of root/p (except root))", "leaves no part of 'root/p'"),
        ("(shape-of cube (except cube))", "leaves no part of 'cube'"),
    ] {
        let e = ink::load_str(&format!("(import \"std\")\n{two} (def r {bad})"), "test", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{bad} loads"));
        assert!(format!("{e:?}").contains(says), "{bad}: {e:?}");
    }
}

#[test]
fn attr_of_reads_the_placed_bodys_attribute() {
    let src = "(import \"std\") (body nut (shape (box 1 1 1)) (attr spec (read-json \"tests/fixtures/cap-screw.json\")) (attr note \"m5\"))
               (body key (shape (box 1 1 1)))
               (assembly root (instance n nut) (instance k key (at (move 3 0 0))))
               (def size (get (get (attr-of root/n spec) \"drive\") \"size\")) (def note (attr-of nut note)) (param p 3)";
    let d = ink::load_str(src, "test", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}"));
    let Some(Value::Field(f, _)) = d.def("size").cloned() else { panic!("size is not a number") };
    assert_eq!(d.g.as_const(f), Some(2.5));
    assert!(matches!(d.def("note"), Some(Value::Str(s)) if s.as_str() == "m5"));
    let d = ink::load_str("(import \"tests/fixtures/cap-screw.ink\" as m3) (def k (get (get (attr-of m3.part spec) \"drive\") \"kind\"))", "test", Path::new(ROOT))
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert!(matches!(d.def("k"), Some(Value::Str(s)) if s.as_str() == "hex-socket"));
    let d = ink::load_str(
        "(import \"std\") (body k (shape (box 1 1 1)) (attr heat (- x 0)))
        (assembly root (instance k k (at (move 30 0 0)))) (def heat (attr-of root/k heat))",
        "test",
        Path::new(ROOT),
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    let Some(Value::Field(f, _)) = d.def("heat").cloned() else { panic!("heat is not a field") };
    assert!(eval_point(&Tape::new(&d.g, f), &CTX, [30.0, 0.0, 0.0]).abs() < 1e-12, "the part's own x = 0 where it lies");
    for (bad, says) in [
        ("(attr-of root/k spec)", "body 'key' (at 'root/k') has no attribute 'spec'"),
        ("(attr-of root spec)", "'root' places 2 bodies"),
        ("(met-by root/k)", "'root/k' is placed by no frame of its own (no CFRAME)"),
        ("(met-by root/nope)", "assembly 'root' has no instance 'nope'"),
        ("(error \"p=\" p \" sum=\" (+ p 1) \" v=\" (vec 1 2.5) \" \" (get (attr-of root/n spec) \"family\"))", "p=3 sum=4 v=[1, 2.5] ISO4762"),
    ] {
        let e = ink::load_str(&format!("{src} (def bad {bad})"), "test", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{bad} loads"));
        assert!(format!("{e:?}").contains(says), "{bad}: {e:?}");
    }
}

#[test]
fn met_by_names_the_frame_a_part_is_placed_by() {
    for end in ["engage", "engage-large"] {
        let d = ink::load_str(
            &format!(
                "(import \"std\")
            (body nut (shape (cylinder-z 5 5)) (frame drive (at (move 0 0 2.5))))
            (body spanner (shape (move (box 120 12 4) 60 0 -2)) (frame engage (at)) (frame engage-large (at (move 120 0 0))))
            (assembly root (instance n nut) (instance w spanner (frame-of n drive) {end}))
            (def end (met-by root/w))"
            ),
            "met",
            Path::new(ROOT),
        )
        .unwrap_or_else(|e| panic!("{end}: {e:?}"));
        assert!(matches!(d.def("end"), Some(Value::Str(s)) if s.as_str() == end), "{end}: {:?}", d.def("end"));
    }
    let d = ink::load_str("(def nut24 (read-json \"tests/fixtures/drive-24.json\")) (def same (== (get (get nut24 \"drive\") \"size\") 24))", "met", Path::new(ROOT)).unwrap();
    let Some(Value::Field(f, _)) = d.def("same").cloned() else { panic!("same is not a number") };
    assert_eq!(d.g.as_const(f), Some(1.0));
    let e = ink::load_str("(def text (read-json \"tests/fixtures/drive-text.json\")) (def off (- (get (get text \"drive\") \"size\") 2.5))", "met", Path::new(ROOT))
        .err()
        .expect("a string is no number");
    assert!(format!("{e:?}").contains("'-' expects numbers or vecs, got the string \\\"2.50"), "{e:?}");
}

#[test]
fn items_place_no_copy_of_a_body() {
    let balls: String = (0..150).map(|i| format!(" (move (sphere 0.4) {i} 0 0)")).collect();
    let copies: String = (0..64).map(|i| format!(" (instance u{i} pair (at (move 0 0 {})))", 10 * i)).collect();
    let src = format!(
        "(import \"std\") (body b (shape (min{balls})))
         (assembly pair (instance p b) (instance q b (at (rot-z 30) (move 0 50 0))))
         (assembly root{copies})"
    );
    let mut v = view(&src);
    let body = v.doc.g.reachable(&[v.doc.body("b").unwrap().shape]).len();
    let before = v.doc.g.nodes.len();
    let items = v.doc.items("root").unwrap();
    let boxes: Vec<(_, _, _)> = items.iter().map(|it| v.item_bounds(it).unwrap()).collect();
    let grown = v.doc.g.nodes.len() - before;
    assert!(items.len() == 128 && body > 1000 && grown < 16 * items.len(), "{} items of a {body}-node body grew the graph by {grown} nodes", items.len());
    assert!((boxes[2].0[2] - boxes[0].0[2] - 10.0).abs() < 1e-6, "{boxes:?}");
    let f = v.doc.placed_field(&items[3]);
    assert!(v.doc.placed_field(&items[3]) == f && f != items[3].shape);
}

fn nums(d: &Doc, name: &str) -> Vec<f64> {
    let v = |f: ink::graph::NodeId| eval_point(&Tape::new(&d.g, f), &Ctx::new(0.0, d.params.iter().map(|p| p.default).collect()), [0.0; 3]);
    match d.def(name).unwrap_or_else(|| panic!("no def {name}")) {
        Value::Field(f, _) => vec![v(*f)],
        Value::Vec(items) => items.iter().map(|i| if let Value::Field(f, _) = i { v(*f) } else { panic!("{name}: not fields") }).collect(),
        _ => panic!("{name}: not a field or vec"),
    }
}

fn near(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
}

#[test]
fn frames_compose_through_assemblies() {
    let src = "(body plate (shape (box 10 10 2)) (frame top (at (move 0 0 1))))
(fn put (d) (let ((h (* 2 d))) (at (rot-z 90) (move h 0 0))))
(assembly a (instance p plate (put 2.5)) (frame t (frame-of p top)))
(assembly root (instance q a (at (move 0 0 10))))
(def o (get (frame-of root/q t) \"origin\"))
(def xa (get (frame-of root/q t) \"x\"))
(def own (get (at (move 1 0 0) (frame-of root/q t)) \"origin\"))
(def outer (get (at (frame-of root/q t) (move 1 0 0)) \"origin\"))
(def local (get (frame-of plate top) \"origin\"))
(def placed (place (box 2 2 2) (frame-of root/q t)))";
    let (d, t) = field(src, "placed");
    assert!(near(&nums(&d, "o"), &[5.0, 0.0, 11.0]), "{:?}", nums(&d, "o"));
    assert!(near(&nums(&d, "xa"), &[0.0, 1.0, 0.0]), "{:?}", nums(&d, "xa"));
    assert!(near(&nums(&d, "own"), &[5.0, 1.0, 11.0]), "{:?}", nums(&d, "own"));
    assert!(near(&nums(&d, "outer"), &[6.0, 0.0, 11.0]), "{:?}", nums(&d, "outer"));
    assert!(near(&nums(&d, "local"), &[0.0, 0.0, 1.0]));
    assert!(eval_point(&t, &CTX, [5.0, 0.9, 11.0]) < 0.0 && eval_point(&t, &CTX, [5.0, 1.1, 11.0]) > 0.0);
    for (bad, msg) in [
        ("(def f (frame-of root/q nope))", "'a' has no frame 'nope'. Its frames: t"),
        ("(def f (frame-of root/q/p/x top))", "'plate' is a body; 'root/q/p/x' goes through it"),
        ("(def f (get (frame-of plate top) \"w\"))", "a frame has no 'w'"),
        ("(body b (shape (box 1 1 1)) (frame f (box 1 1 1)))", "F must be a frame, not a field"),
        ("(body b (shape (box 1 1 1)) (frame f (at)) (frame f (at)))", "duplicate frame 'f'"),
        ("(body b (shape (box 1 1 1)) (frame f (at (move x 0 0))))", "placements cannot depend on x, y or z"),
        ("(assembly c (instance a plate (frame-of b top)) (instance b plate))", "'b' is placed later in 'c': move its clause above this one"),
    ] {
        let e = ink::load_str(&format!("(import \"std\")\n{src}\n{bad}"), "test", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{bad} loads"));
        assert!(e.message.contains(msg), "{bad}: {e:?}");
    }
}

#[test]
fn select_chooses_between_frames() {
    let src = "(body plate (shape (box 80 60 6)) (frame seat (at (rot-z 90) (move 0 0 3))))
(body marker (shape (sphere 3)))
(assembly root
  (instance plate plate)
  (instance mark marker (select (- (/ t 1s) 1) (at (move 40 0 20)) (frame-of plate seat))))
(def o (get (frame-of root/mark) \"origin\"))
(def xa (get (frame-of root/mark) \"x\"))";
    let d = doc(src);
    let at = |name: &str, t: f64| -> Vec<f64> {
        let Some(Value::Vec(items)) = d.def(name) else { panic!("{name}: not a vec") };
        items.iter().map(|i| if let Value::Field(f, _) = i { eval_point(&Tape::new(&d.g, *f), &Ctx::new(t, Vec::new()), [0.0; 3]) } else { panic!() }).collect()
    };
    assert!(near(&at("o", 0.5), &[40.0, 0.0, 20.0]) && near(&at("xa", 0.5), &[1.0, 0.0, 0.0]), "{:?} {:?}", at("o", 0.5), at("xa", 0.5));
    assert!(near(&at("o", 1.5), &[0.0, 0.0, 3.0]) && near(&at("xa", 1.5), &[0.0, 1.0, 0.0]), "{:?} {:?}", at("o", 1.5), at("xa", 1.5));
    let e = ink::load_str("(import \"std\")\n(def f (select 1 (at) (vec 1 2 3)))", "test", Path::new(ROOT)).err().unwrap();
    assert!(e.message.contains("'select' expects numbers or vecs, or a number and two frames, got a frame"), "{e:?}");
    let e = ink::load_str(&format!("(import \"std\")\n{src}\n(assembly two (instance a marker (select (- x 1) (at) (at (move 5 0 0)))))"), "test", Path::new(ROOT)).err().unwrap();
    assert!(e.message.contains("placements cannot depend on x, y or z") && e.line == 9, "{e:?}");
}

#[test]
fn a_top_level_form_inside_another_says_where_it_goes() {
    for (src, inside) in [
        ("(body b (shape (box 1 1 1)))\n(assembly root (t-span 0 2s) (instance a b))", "an assembly"),
        ("(body b (shape (box 1 1 1)) (param w 3))", "a body"),
        ("(def t-span (t-span 0 2s))", "an expression"),
    ] {
        let e = ink::load_str(&format!("(import \"std\")\n{src}"), "test", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{src} loads"));
        let head = if src.contains("param") { "param" } else { "t-span" };
        let want = format!("({head} ...) is a top-level form. Write it at the file's top level, not inside {inside}");
        assert!(e.hint.as_deref().is_some_and(|h| h.starts_with(&want)), "{src}: {e:?}");
    }
}

#[test]
fn axes_writes_a_frame_as_ink_prints_one() {
    let src = "(param tilt 65)
(def a (axes (origin 0 6 20) (x 1 0 0) (z 0 1 0)))
(def b (at (rot-x -90) (move 0 6 20)))
(def flip (at (rot-x 180)))
(def skew (axes (z 0 0 2) (origin 1 2 3) (x 1 0 1)))
(def tilted (axes (origin 0 0 0) (x 1 0 0) (z 0 (neg (sin (deg->rad tilt))) (cos (deg->rad tilt)))))
(def turned (at (rot-x tilt)))";
    let d = doc(src);
    let ctx = Ctx::new(0.0, d.params.iter().map(|p| p.default).collect());
    let frame = |name: &str| -> Vec<f64> {
        let Some(Value::Frame(xf, _)) = d.def(name) else { panic!("{name}: not a frame") };
        xf.r.iter().flatten().chain(&xf.t).map(|&e| eval_point(&Tape::new(&d.g, e), &ctx, [0.0; 3])).collect()
    };
    let bits = |v: Vec<f64>| v.into_iter().map(f64::to_bits).collect::<Vec<_>>();
    assert_eq!(bits(frame("a")), bits(frame("b")));
    assert!(frame("flip").iter().all(|v| [0.0, 1.0, -1.0].contains(v)), "{:?}", frame("flip"));
    assert_eq!(frame("skew"), [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 2.0, 3.0]);
    assert!(near(&frame("tilted"), &frame("turned")), "{:?} {:?}", frame("tilted"), frame("turned"));
    for (bad, msg) in [
        ("(def f (axes (origin 0 0 0) (x 0 0 1) (z 0 0 -3)))", "square to its z, has zero length"),
        ("(def f (axes (origin 0 0 0) (x 1 0 0) (z 0 0 0)))", "has zero length"),
        ("(def f (axes (origin 0 0 0) (x 1 0 0) (y 0 1 0) (z 0 0 1)))", "takes no y"),
        ("(def f (axes (origin 0 0 0) (z 0 0 1)))", "needs origin, x and z"),
        ("(def f (axes (origin 0 0) (x 1 0 0) (z 0 0 1)))", "(origin ...) takes 3 numbers"),
        ("(def f (axes (origin 0 0 0) (x 1 0 0) (x 1 0 0) (z 0 0 1)))", "(x ...) is given twice"),
        ("(def f (place (sphere 1) (axes (origin x 0 0) (x 1 0 0) (z 0 0 1))))", "placements cannot depend on x, y or z"),
    ] {
        let e = ink::load_str(&format!("(import \"std\")\n{bad}"), "test", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{bad} loads"));
        assert!(e.message.contains(msg), "{bad}: {e:?}");
    }
}

#[test]
fn frame_of_reads_local_instance_names_in_a_namespace() {
    let dir = crate::common::Scratch::new("frames-ns");
    for (f, h) in [("a.ink", 2.0), ("b.ink", 7.0)] {
        let src = format!(
            "(import \"std\")
(body bracket (shape (box 10 10 {h})) (frame top (at (move 0 0 {}))))
(body base (shape (box 1 1 1)))
(assembly arm (instance base bracket (at (move 0 0 1))) (frame tip (frame-of base top)))
(def lift 3)
(assembly arm2 (instance lift bracket (at (move 0 0 lift))) (frame tip (frame-of lift top)))
(assembly row (for i (vec 1) (for lift (vec 2) (instance bracket bracket (at (move 0 0 (* i lift)))))) (frame tip (frame-of bracket top)))
(def w 5)
(body (rod (w 1)) (shape (box w w w)) (frame top (at (move 0 0 w))))
(assembly rods (instance r (rod 3)) (frame tip (frame-of r top)))",
            h / 2.0
        );
        std::fs::write(dir.join(f), src).unwrap();
    }
    std::fs::write(
        dir.join("top.ink"),
        "(import \"a.ink\" as a) (import \"b.ink\" as b)
(def ta (get (frame-of a.arm tip) \"origin\"))
(def tb (get (frame-of b.arm tip) \"origin\"))
(def tl (get (frame-of b.arm2 tip) \"origin\"))
(def tr (get (frame-of a.row tip) \"origin\"))
(def tp (get (frame-of b.row/bracket top) \"origin\"))
(def tw (get (frame-of a.rods tip) \"origin\"))
(def tv (get (frame-of a.rod top) \"origin\"))",
    )
    .unwrap();
    let d = ink::load_file_with(&dir.join("top.ink"), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(near(&nums(&d, "ta"), &[0.0, 0.0, 2.0]), "{:?}", nums(&d, "ta"));
    assert!(near(&nums(&d, "tb"), &[0.0, 0.0, 4.5]), "{:?}", nums(&d, "tb"));
    assert!(near(&nums(&d, "tl"), &[0.0, 0.0, 6.5]), "{:?}", nums(&d, "tl"));
    assert!(near(&nums(&d, "tr"), &[0.0, 0.0, 3.0]), "{:?}", nums(&d, "tr"));
    assert!(near(&nums(&d, "tp"), &[0.0, 0.0, 5.5]), "{:?}", nums(&d, "tp"));
    assert!(near(&nums(&d, "tw"), &[0.0, 0.0, 3.0]), "{:?}", nums(&d, "tw"));
    assert!(near(&nums(&d, "tv"), &[0.0, 0.0, 1.0]), "{:?}", nums(&d, "tv"));
}

fn nums_at(d: &Doc, name: &str, set: &[(&str, f64)]) -> Vec<f64> {
    let mut params: Vec<f64> = d.params.iter().map(|p| p.default).collect();
    for (n, x) in set {
        params[d.param_index(n).unwrap()] = *x;
    }
    let v = |f: ink::graph::NodeId| eval_point(&Tape::new(&d.g, f), &Ctx::new(0.0, params.clone()), [0.0; 3]);
    match d.def(name).unwrap_or_else(|| panic!("no def {name}")) {
        Value::Field(f, _) => vec![v(*f)],
        Value::Vec(items) => items.iter().map(|i| if let Value::Field(f, _) = i { v(*f) } else { panic!() }).collect(),
        _ => panic!("{name}: not a field or vec"),
    }
}

#[test]
fn frames_place_parts() {
    let src = "(param T 5)
(body bracket (shape (subtract (box 60 60 T) (cylinder-z 11.5 (+ T 2))))
  (frame under (at (rot-x 180) (move 0 0 (* -0.5 T)))))
(body motor (shape (min (min (move (box 42 42 40) 0 0 -20) (cylinder-z 2.5 40)) (move (box 4 4 5) 23 0 -7.5)))
  (frame mount (at)) (frame shaft (at (move 0 0 20))))
(assembly drive
  (instance b bracket (at (rot-z 30) (move 40 10 0)))
  (instance m motor (frame-of b under) mount (turn z 45)))
(assembly root (instance d drive))
(def o (get (frame-of root/d/m shaft) \"origin\"))
(def xa (get (frame-of root/d/m shaft) \"x\"))
(def za (get (frame-of root/d/m shaft) \"z\"))
(def all (shape-of root))";
    let (d, t) = field(src, "all");
    let r = (-15f64).to_radians();
    assert!(near(&nums(&d, "o"), &[40.0, 10.0, 17.5]), "{:?}", nums(&d, "o"));
    assert!(near(&nums(&d, "xa"), &[r.cos(), r.sin(), 0.0]), "{:?}", nums(&d, "xa"));
    assert!(near(&nums(&d, "za"), &[0.0, 0.0, 1.0]), "{:?}", nums(&d, "za"));
    let at = |p: [f64; 3]| eval_point(&t, &Ctx::new(0.0, vec![5.0]), p);
    assert!(at([40.0, 10.0, 16.5]) < 0.0 && at([40.0, 10.0, 18.5]) > 0.0, "shaft tip");
    let probe = |deg: f64| [40.0 + 23.0 * deg.to_radians().cos(), 10.0 + 23.0 * deg.to_radians().sin(), -10.0];
    assert!(at(probe(-15.0)) < 0.0 && at(probe(75.0)) > 0.0, "connector");
    assert!(at([40.0 + 15.0, 10.0, -2.6]) < 0.0 && at([40.0 + 15.0, 10.0, -2.4]) < 0.0 && at([40.0 + 15.0, 10.0, 2.6]) > 0.0);
}

#[test]
fn a_seat_meets_rotated_and_translated_frames() {
    let src = "(body c (shape (box 1 1 1)) (frame f (at (rot-x 90) (move 1 2 3))))
(def w (at (rot-y 90) (rot-z 90) (move 10 20 30)))
(assembly seat (instance i c w f))
(assembly turned (instance i c w f (turn z 90)))
(assembly slid (instance i c w f (slide x 4)))
(def p (get (at (move 5 6 7) (frame-of seat/i)) \"origin\"))
(def cx (get (frame-of turned/i f) \"x\"))
(def wy (get w \"y\"))
(def cz (get (frame-of seat/i f) \"z\"))
(def wz (get w \"z\"))
(def so (get (frame-of slid/i f) \"origin\"))
(def all (shape-of seat))";
    let (d, _) = field(src, "all");
    assert!(near(&nums(&d, "p"), &[14.0, 24.0, 26.0]), "{:?}", nums(&d, "p"));
    assert!(near(&nums(&d, "cx"), &nums(&d, "wy")), "{:?}", nums(&d, "cx"));
    assert!(near(&nums(&d, "cz"), &nums(&d, "wz").iter().map(|v| -v).collect::<Vec<_>>()));
    assert!(near(&nums(&d, "so"), &[10.0, 20.0, 26.0]), "{:?}", nums(&d, "so"));
}

#[test]
fn a_reused_sub_assembly_exports_its_tool_frame() {
    let src = "(body beam (shape (move (box 116 16 6) 50 0 0))
  (frame hub (at (rot-x 180) (move 0 0 -3))) (frame tip (at (move 100 0 3))))
(body post (shape (cylinder-z 10 40)) (frame top (at (move 0 0 20))))
(body pin (shape (cylinder-z 4 6)) (frame seat (at (rot-x 180) (move 0 0 -3))) (frame top (at (move 0 0 3))))
(assembly segment
  (instance b beam)
  (instance pin pin (frame-of b tip) seat)
  (frame base (frame-of b hub))
  (frame tip (frame-of pin top)))
(param shoulder 30)
(assembly arm
  (instance p post)
  (instance s1 segment (frame-of p top) base (turn z shoulder) (limits -120 120))
  (instance s2 segment (frame-of s1 tip) base (turn z (* -40deg/s t)) (limits -150 150))
  (frame tool (frame-of s2 tip)))
(assembly root (instance a arm))
(def o (get (frame-of root/a tool) \"origin\"))
(def xa (get (frame-of root/a tool) \"x\"))
(def all (shape-of root))";
    let (d, t) = field(src, "all");
    for s in [0.0f64, 90.0] {
        let (c, sn) = (f64::cos(s.to_radians()), f64::sin(s.to_radians()));
        assert!(near(&nums_at(&d, "o", &[("shoulder", s)]), &[200.0 * c, 200.0 * sn, 44.0]), "{s}: {:?}", nums_at(&d, "o", &[("shoulder", s)]));
        assert!(near(&nums_at(&d, "xa", &[("shoulder", s)]), &[c, sn, 0.0]));
    }
    let r = 30f64.to_radians();
    let (c, s) = (r.cos(), r.sin());
    assert!(eval_point(&t, &Ctx::new(0.0, vec![30.0]), [200.0 * c, 200.0 * s, 43.9]) < 0.0);
    assert!(eval_point(&t, &Ctx::new(0.0, vec![30.0]), [200.0 * c, 200.0 * s, 44.1]) > 0.0);
}

#[test]
fn joint_limits_are_claims() {
    use ink::claims::{ClaimOptions, Status::*, run_asserts};
    let src = "(param s 100 (tol -0.5 0.5))
(body rail (shape (move (box 270 12 8) 135 0 4)) (frame top (at (move 0 0 8))))
(body car (shape (move (box 45 27 10) 0 0 5)) (frame base (at (rot-x 180))))
(assembly axis (instance r rail) (instance c car (frame-of r top) base (slide x s) (limits 25 245)))
(assembly moving (instance r rail) (instance c car (frame-of r top) base (slide x (* 300mm/s t)) (limits 25 245)))
(assembly root (instance a axis))
(def o (get (frame-of root/a/c base) \"origin\"))
(def all (shape-of root))";
    let (d, t) = field(src, "all");
    assert!(near(&nums(&d, "o"), &[100.0, 0.0, 8.0]), "{:?}", nums(&d, "o"));
    assert!(eval_point(&t, &Ctx::new(0.0, vec![100.0]), [100.0 + 20.0, 0.0, 12.0]) < 0.0);
    assert!(eval_point(&t, &Ctx::new(0.0, vec![100.0]), [100.0 + 24.0, 0.0, 12.0]) > 0.0);
    let run = |set: f64, span: Option<(f64, f64)>, ranged: bool, name: &str| {
        let d = doc(src);
        let mut ctx = d.ctx(&[("s".into(), set.into())], 0.0).unwrap();
        if ranged {
            ctx.p_spans = ink::eval::ParamSpans::new([(d.param_index("s").unwrap() as u32, (set - 0.5, set + 0.5))]);
        }
        let mut v = ink::view::ModelView::new(d, ctx.into_scope());
        v.set_motion(span).unwrap();
        run_asserts(&mut v, Some(name), false, ClaimOptions::default()).unwrap().asserts.remove(0).check
    };
    assert_eq!(run(100.0, None, true, "limits:axis/c").status, Holds);
    let c = run(260.0, None, false, "limits:axis/c");
    assert!(c.status == Fails && matches!(c.evidence, ink::claims::Evidence::Value(v) if (v + 15.0).abs() < 1e-9), "{c:?}");
    let c = run(100.0, Some((0.0, 1.0)), false, "limits:moving/c");
    let v = match &c.evidence {
        ink::claims::Evidence::Value(v) => *v,
        ink::claims::Evidence::ValueSpan(s) => s.witness.as_ref().unwrap().1,
        _ => panic!("{c:?}"),
    };
    let t = c.motion.as_ref().and_then(|m| m.motion.t).unwrap();
    assert!(c.status == Fails && v < 0.0 && !(25.0 / 300.0..=245.0 / 300.0).contains(&t), "{c:?}");
    for (bad, msg) in [
        ("(assembly e (instance r rail) (instance c car (frame-of r top) bse))", "'car' has no frame 'bse'. Its frames: base"),
        ("(body plain (shape (box 1 1 1))) (assembly e (instance r rail) (instance c plain (frame-of r top) bse))", "Add (frame bse F) to it"),
        ("(assembly e (instance r rail) (instance c car (frame-of r top) base (turn z 1) (slide x 2)))", "one motion per instance"),
        ("(assembly e (instance r rail) (instance c car (frame-of r top) base (limits 0 1)))", "(limits LO HI) bounds a motion"),
        ("(assembly e (instance r rail) (instance c car (frame-of r top) base (slide x s) (limits 5 1)))", "limits 5 > 1"),
        ("(assembly e (instance r rail) (instance c car (frame-of r top) base (slide w s)))", "must be x, y or z"),
        ("(assembly e (instance r rail) (instance c car (frame-of r top) base (spin z s)))", "bad instance clause"),
    ] {
        let e = ink::load_str(&format!("(import \"std\")\n{src}\n{bad}"), "test", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{bad} loads"));
        assert!(e.message.contains(msg), "{bad}: {e:?}");
    }
}

#[test]
fn assemblies_take_arguments() {
    use ink::claims::{ClaimOptions, Status::*, run_asserts};
    let src = "(body housing (shape (cylinder-z 10 20)) (frame axis (at (move 0 0 10))))
(body rotor (shape (move (box 2 8 4) 0 0 2)) (frame base (at (rot-x 180))) (frame tip (at (move 6 0 4))))
(def top 6000)
(assembly (motor (angle 0) (n 1))
  (instance h housing)
  (for i (range n) (instance r$i rotor (at (move 0 0 (* 4 i)) (frame-of h axis)) base (turn z angle) (speed-limits 0 (* top 1rpm))))
  (frame tip (frame-of r0 tip)))
(assembly (pair (a 0)) (instance m (motor a)) (instance g (motor (* -2 a) 2) (at (move 40 0 0))))
(param top-rpm 9000)
(def angle 7)
(def spin (* 0.5 (* top-rpm 1rpm) t (/ t 1s)))
(assembly root
  (instance still motor)
  (instance zero (motor 0))
  (instance m (motor spin))
  (instance q (pair 30) (at (move 0 50 0))))
(def m-tip (get (frame-of root/m tip) \"origin\"))
(def q-tip (get (frame-of root/q/g tip) \"origin\"))
(def still-tip (get (frame-of root/still tip) \"origin\"))
(def all (shape-of root))";
    let (d, _) = field(src, "all");
    let child = |a: &str, i: &str| d.assembly(a).unwrap().instances.iter().find(|x| x.name == i).unwrap().child.clone();
    assert_eq!((child("root", "still"), child("root", "zero")), ("motor".into(), "motor".into()));
    assert_eq!((child("root", "m"), child("root", "q"), child("root/q", "g")), ("root/m".into(), "root/q".into(), "root/q/g".into()));
    assert_eq!(d.assembly("root/q/g").unwrap().instances.len(), 3, "n = 2: the housing and two rotors");
    assert_eq!(d.assembly("root/q").unwrap().params, vec![("a".to_string(), "30".to_string())]);
    let at = |name: &str, t: f64| {
        let Some(Value::Vec(v)) = d.def(name) else { panic!() };
        v.iter().map(|f| if let Value::Field(f, _) = f { eval_point(&Tape::new(&d.g, *f), &Ctx::new(t, vec![9000.0]), [0.0; 3]) } else { panic!() }).collect::<Vec<_>>()
    };
    assert!(near(&at("still-tip", 0.3), &[6.0, 0.0, 14.0]), "{:?}", at("still-tip", 0.3));
    let deg = 0.5f64 * 54000.0 * 0.01;
    let r = deg.to_radians();
    assert!(near(&at("m-tip", 0.1), &[6.0 * r.cos(), 6.0 * r.sin(), 14.0]), "{:?}", at("m-tip", 0.1));
    let r = (-60f64).to_radians();
    assert!(near(&at("q-tip", 0.0), &[40.0 + 6.0 * r.cos(), 50.0 + 6.0 * r.sin(), 14.0]), "{:?}", at("q-tip", 0.0));
    let run = |top: f64, name: &str| {
        let d = doc(src);
        let ctx = d.ctx(&[("top-rpm".into(), top.into())], 0.0).unwrap();
        let mut v = ink::view::ModelView::new(d, ctx.into_scope());
        v.set_motion(Some((0.0, 1.0))).unwrap();
        run_asserts(&mut v, Some(name), false, ClaimOptions::default()).unwrap().asserts.remove(0).check
    };
    assert_eq!(run(5000.0, "speed-limits:root/m/r0").status, Holds);
    assert_eq!(run(5000.0, "speed-limits:motor/r0").status, Holds);
    let c = run(9000.0, "speed-limits:root/m/r0");
    let t = c.motion.as_ref().and_then(|m| m.motion.t).unwrap();
    assert!(c.status == Fails && (2.0 / 3.0..=1.0).contains(&t), "{c:?}");
    assert_eq!(run(5000.0, "speed-limits:root/q/g/r0").status, Holds, "a fixed angle does not move");
    for (bad, msg) in [
        ("(assembly e (instance m (motor 1 2 3)))", "'motor' takes 2 argument(s) (angle n), got 3"),
        ("(assembly e (instance h (housing 1)))", "'housing' is a body without arguments"),
        ("(assembly e (instance h (root 1)))", "'root' is an assembly without arguments"),
        ("(assembly (e angle) (instance h housing))", "an argument is (name default)"),
        ("(assembly e (instance m (motor x)))", "not fields of x y z"),
        ("(assembly e (instance h housing) (instance r rotor (frame-of h axis) base (speed-limits 0 1)))", "(speed-limits LO HI) bounds a motion"),
        ("(assembly e (instance h housing) (instance r rotor (frame-of h axis) base (turn z (* 1deg/s t)) (speed-limits 2deg/s 1deg/s)))", "speed-limits 2 > 1"),
    ] {
        let e = ink::load_str(&format!("(import \"std\")\n{src}\n{bad}"), "test", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{bad} loads"));
        assert!(e.message.contains(msg), "{bad}: {e:?}");
    }
}

#[test]
fn bodies_take_arguments() {
    let src = "(body (rod (h 10) (w 2))
  (shape (move (box w w h) 0 0 (* 0.5 h)))
  (attr reach h)
  (frame top (at (move 0 0 h))))
(assembly (slider (s 0)) (instance r (rod (+ 20 s))) (frame tip (frame-of r top)))
(def h 99)
(assembly root
  (instance a (slider (* 10 (/ t 1s))))
  (instance plain rod (at (move 10 0 0)))
  (instance ten (rod 10) (at (move 20 0 0)))
  (instance c (rod 30) (at (move 30 0 0)))
  (instance d (rod 30) (at (move 40 0 0))))
(def tip (get (frame-of root/a tip) \"origin\"))
(def all (shape-of root))";
    let (d, all) = field(src, "all");
    let child = |a: &str, i: &str| d.assembly(a).unwrap().instances.iter().find(|x| x.name == i).unwrap().child.clone();
    assert_eq!((child("root", "plain"), child("root", "ten")), ("rod".into(), "rod".into()));
    assert_eq!((child("root", "c"), child("root", "d"), child("root/a", "r")), ("root/c".into(), "root/c".into(), "root/a/r".into()));
    let b = d.body("root/c").unwrap();
    assert_eq!((b.of.as_deref(), b.params.clone()), (Some("rod"), vec![("h".to_string(), "30".to_string()), ("w".to_string(), "2".to_string())]));
    let reads_t = |n: &str| d.g.depends_on(d.body(n).unwrap().shape, |v| matches!(v, ink::graph::Var::T));
    assert!(reads_t("root/a/r") && !reads_t("rod") && !reads_t("root/c"));
    let inside = |t: f64, p: [f64; 3]| eval_point(&all, &Ctx::new(t, vec![]), p) < 0.0;
    assert!(!inside(0.0, [0.0, 0.0, 25.0]) && inside(1.0, [0.0, 0.0, 25.0]) && inside(0.0, [30.0, 0.0, 25.0]));
    let Some(Value::Vec(v)) = d.def("tip") else { panic!() };
    let z = |t: f64| if let Value::Field(f, _) = v[2] { eval_point(&Tape::new(&d.g, f), &Ctx::new(t, vec![]), [0.0; 3]) } else { panic!() };
    assert!((z(0.0) - 20.0).abs() < 1e-12 && (z(1.0) - 30.0).abs() < 1e-12);
    for (bad, msg) in [
        ("(assembly e (instance r (rod 1 2 3)))", "'rod' takes 2 argument(s) (h w), got 3"),
        ("(assembly e (instance r (rod x)))", "not fields of x y z"),
        ("(body (bad (h 1) h) (shape (box 1 1 1)))", "an argument is (name default)"),
        ("(body (bad (a 1) (a 2)) (shape (box a a a)))", "duplicate argument 'a'"),
    ] {
        let e = ink::load_str(&format!("(import \"std\")\n{src}\n{bad}"), "test", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{bad} loads"));
        assert!(e.message.contains(msg), "{bad}: {e:?}");
    }
}

#[test]
fn a_contact_over_a_motion_steps_by_how_its_parts_move_relative_to_each_other() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let slide = "(import \"std\")
(t-span 0 1s)
(body block (shape (box 2 2 2)))
(body wall (shape (move (box 40 2 4) 5 2 0)))
(assembly root (instance block block (at (move 0 0 0)) (slide x (* 10mm/s t))) (instance wall wall))
(require along (disjoint (shape-of root/block) (shape-of root/wall)))";
    let table = "(import \"std\")
(t-span 0 1s)
(body table (shape (cylinder-z 10 2)))
(body block (shape (move (box 2 2 2) 8 0 2)))";
    let turn = format!(
        "{table}
(assembly root (instance t table) (instance b block (at (move 0 0 0)) (turn z (* 90deg/s t))))
(require seated (disjoint (shape-of root/t) (shape-of root/b)))"
    );
    let together = format!(
        "{table}
(assembly top (instance table table) (instance block block))
(assembly root (instance t top (at (move 0 0 0)) (turn z (* 90deg/s t))))
(require seated (disjoint (shape-of root/t/table) (shape-of root/t/block)))"
    );
    let steps = |src: &str, tol: Option<f64>| {
        let mut v = view(src);
        v.set_motion(v.doc.t_span).unwrap();
        let r = run_asserts(&mut v, None, false, ClaimOptions { accuracy: tol, ..ClaimOptions::default() }).unwrap();
        let c = &r.asserts[0].check;
        assert!(c.status == Status::Holds && c.accuracy == Some(tol.unwrap_or(0.05)), "{c:?}");
        c.motion.as_ref().unwrap().motion.steps
    };
    assert_eq!((steps(slide, Some(0.5)), steps(slide, None)), (0, 0));
    assert_eq!((steps(&turn, Some(0.5)), steps(&turn, None)), (0, 0));
    assert_eq!((steps(&together, Some(0.5)), steps(&together, None)), (0, 0));
}

#[test]
fn closing_slits_fail_only_while_the_plates_form_one_slab() {
    use ink::claims::{ClaimOptions, Evidence, Status, run_asserts};
    use ink::query::Verdict;

    let mut v = ink::view::ModelView::load_in(ink::registry(), &Path::new(ROOT).join("tests/motion/closing-slits.ink"), &[], 0.0).unwrap();
    v.set_motion(v.doc.t_span).unwrap();
    let r = run_asserts(&mut v, Some("slits"), false, ClaimOptions::default()).unwrap();
    let c = &r.asserts[0].check;
    assert_eq!((c.status, c.accuracy), (Status::Fails, Some(0.05)), "{c:?}");
    let Evidence::Empty(p) = &c.evidence else { panic!("{c:?}") };
    let Verdict::Disproven { witness: [x, y, z], .. } = p.verdict else { panic!("{p:?}") };
    let t = c.motion.as_ref().unwrap().motion.t.unwrap();
    let pitch = 0.059 + 0.004 * t;
    // The entire accuracy ball must fit in the connected intersection.
    assert!((0.0..0.25).contains(&t) && x.abs() + 0.05 < pitch + 0.03 && y.abs().max(z.abs()) + 0.05 < 0.5, "{c:?}");

    v.set_motion(Some((0.5, 1.0))).unwrap();
    let open = run_asserts(&mut v, Some("slits"), false, ClaimOptions::default()).unwrap();
    assert!(open.asserts[0].check.holds_guaranteed(), "{open:?}");
}

fn load_motion(f: &Path) -> Result<ink::view::ModelView, ink::InkError> {
    let mut v = ink::view::ModelView::load_in(ink::registry(), f, &[], 0.0)?;
    v.set_param_spans(&v.declared_spans()?)?;
    v.set_motion(v.doc.t_span)?;
    Ok(v)
}

fn motion_problems(f: &Path, text: &str) -> Vec<String> {
    use ink::claims::{ClaimOptions, Evidence, Status, run_asserts};
    let mut v = match load_motion(f) {
        Ok(v) => v,
        Err(e) if e.message.ends_with("not in this build") => return vec![],
        Err(e) => return vec![format!("{f:?}: {e:?}")],
    };
    if v.motion.is_none() {
        return vec![format!("{f:?} declares no motion")];
    }
    let r = match run_asserts(&mut v, None, false, ClaimOptions::default()) {
        Ok(r) => r,
        Err(e) => return vec![format!("{f:?}: {e:?}")],
    };
    let mut problems = Vec::new();
    for a in &r.asserts {
        let prefix = format!("; expect-status: {} ", a.name);
        let want = text.lines().find_map(|l| l.strip_prefix(&prefix)).map_or("holds", str::trim);
        let c = &a.check;
        let estimate = c.status != Status::Unknown && c.accuracy.is_none();
        let got = format!("{}{}", c.status.as_str(), if estimate { " estimate" } else { "" });
        if got != want {
            problems.push(format!("{f:?} {}: {got}, expected {want}: {c:?}", a.name));
        }
        if matches!(c.evidence, Evidence::Outside(_)) {
            continue;
        }
        match &c.motion {
            None => problems.push(format!("{f:?} {} was not stepped", a.name)),
            Some(m) if estimate && m.bound && !c.inexact.any() => problems.push(format!("{f:?} {}: unexpected bound on estimate: {c:?}", a.name)),
            _ => {}
        }
    }
    problems
}

#[test]
fn belt_speed_evidence_encloses_the_drive_and_proves_its_limit() {
    use ink::claims::{ClaimOptions, Evidence, run_asserts};
    let mut v = load_motion(&Path::new(ROOT).join("tests/motion/drive-jumps.ink")).unwrap();
    let r = run_asserts(&mut v, Some("belt-speed"), false, ClaimOptions::default()).unwrap();
    let c = &r.asserts[0].check;
    assert!(c.holds_guaranteed(), "{c:?}");
    let Evidence::ValueSpan(span) = &c.evidence else { panic!("{c:?}") };
    let (lo, hi) = span.range;
    assert!(lo <= 0.0 && (500.0..510.0).contains(&hi), "{span:?}");
}

#[test]
fn motion_diagnostics_name_every_mismatch() {
    let f = Path::new(ROOT).join("tests/motion/drive-jumps.ink");
    let text = std::fs::read_to_string(&f).unwrap();
    let problems = motion_problems(&f, &format!("{text}\n; expect-status: belt-speed unknown\n; expect-status: amplified fails"));
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems[0].contains("belt-speed: holds, expected unknown"));
    assert!(problems[1].contains("amplified: holds, expected fails"));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to motion: frames, rates, ranged params over t (tests/motion)")]
fn motion_models_hold_or_fail_as_declared() {
    use ink::claims::{ClaimOptions, Evidence, run_asserts};
    let dir = Path::new(ROOT).join("tests/motion");
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "ink")).collect();
    files.sort();
    assert!(files.len() >= 5);
    use rayon::prelude::*;
    let problems: Vec<_> = files
        .par_iter()
        .flat_map_iter(|f| match std::fs::read_to_string(f) {
            Ok(text) => motion_problems(f, &text),
            Err(e) => vec![format!("{f:?}: {e}")],
        })
        .collect();
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    let mut v = load_motion(&dir.join("spin-arm.ink")).unwrap();
    let r = run_asserts(&mut v, Some("sweeps-post"), false, ClaimOptions::default()).unwrap();
    let t = r.asserts[0].check.motion.as_ref().unwrap().motion.t.unwrap();
    assert!((t - 0.5).abs() > 0.48, "{t}");
    let mut v = load_motion(&dir.join("jump-across-t-and-p.ink")).unwrap();
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let (clear, ramp) = (&r.asserts[0].check, &r.asserts[1].check);
    assert!(clear.status == ink::claims::Status::Unknown, "{clear:?}");
    assert!(matches!(&clear.evidence, Evidence::NotCovered(why) if why.contains("joint 'root/arm' jumps")), "{clear:?}");
    let motion = &clear.motion.as_ref().unwrap().motion;
    assert!(motion.undecided.iter().any(|&(lo, hi)| (lo..=hi).contains(&0.45)), "{motion:?}");
    assert!(ramp.holds_guaranteed(), "{ramp:?}");
    let mut v = load_motion(&dir.join("shared-drive.ink")).unwrap();
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let (clear, hits) = (&r.asserts[0].check, &r.asserts[1].check);
    assert!(clear.status == ink::claims::Status::Holds, "{clear:?}");
    let t = hits.motion.as_ref().unwrap().motion.t.unwrap();
    assert!(hits.status == ink::claims::Status::Fails && (0.0..=1.0).contains(&t) && ((3600.0 * t) % 360.0 - 90.0).abs() < 3.0, "{hits:?}");
    let mut v = load_motion(&dir.join("train-rates.ink")).unwrap();
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let (meets, misses) = (&r.asserts[0].check, &r.asserts[1].check);
    let t = meets.motion.as_ref().unwrap().motion.t.unwrap();
    assert!(meets.status == ink::claims::Status::Fails && (0.638..0.712).contains(&(t % 1.0)), "{meets:?}");
    assert!(misses.status == ink::claims::Status::Holds, "{misses:?}");
    let mut v = load_motion(&dir.join("speed-step.ink")).unwrap();
    let r = run_asserts(&mut v, Some("speed-limits:root/pulse"), false, ClaimOptions::default()).unwrap();
    let t = r.asserts[0].check.motion.as_ref().unwrap().motion.t.unwrap();
    assert!((0.53..=0.54).contains(&t), "{t}");
    let jump = |file: &str, name: &str, start: f64, at: f64| {
        let mut v = load_motion(&dir.join(file)).unwrap();
        v.set_motion(Some((start, v.motion.unwrap().1))).unwrap();
        let r = run_asserts(&mut v, Some(name), false, ClaimOptions::default()).unwrap();
        let c = r.asserts[0].check.clone();
        let t = c.motion.as_ref().unwrap().motion.t.unwrap();
        assert!((t - at).abs() < 1e-3 && c.status == ink::claims::Status::Unknown, "{c:?}");
    };
    jump("speed-step.ink", "speed-limits:root/jump", 0.0, 0.5);
    jump("turn-wraps.ink", "speed-limits:root/flipped", 0.0, 0.0);
    jump("turn-wraps.ink", "speed-limits:root/flipped", 0.125, 0.5);
}
