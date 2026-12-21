use super::*;

fn load(src: &str) -> R<Doc> {
    Doc::load_str_in(&CORE, src, "hardening.ink", Path::new("."), &[])
}

#[test]
fn parser_rejects_malformed_and_deeply_nested_inputs() {
    for src in
        ["(def a (+ 1 2)", "(def a (+ 1 2)))", "(def a \"unterminated", "(def a \"bad\\qescape\")", "(def a 1e)", "(def a 1.2.3)", "(def a 1e999)", "(def a 1e999mm)", "(def a ())"]
    {
        assert!(load(src).is_err(), "expected error for {src:?}");
    }
    let too_deep = format!("(def a {}1{})", "(+ 0 ".repeat(sexp::MAX_NESTING + 5), ")".repeat(sexp::MAX_NESTING + 5));
    let err = load(&too_deep).err().expect("excess nesting should fail");
    assert!(err.message.contains("nest more than"), "{err:?}");
}

#[test]
fn rejects_non_finite_param_defaults_and_import_overrides() {
    for src in [
        "(param p inf)",
        "(param p (- inf))",
        "(param p (exp 1000))",
        "(param p (/ 1 0))",
        "(param p (/ 0 0))",
        "(def r (ranged 0 inf))",
        "(def r (ranged (- inf) 1))",
        "(t-span 0 inf)",
        "(t-span 5 1)",
    ] {
        assert!(load(src).is_err(), "expected error for {src:?}");
    }

    let dir = Scratch::new("non-finite-import");
    std::fs::write(dir.join("sub.ink"), "(param p 1)\n(body b (shape (- x p)))\n").unwrap();
    let err = Doc::load_str_in(&CORE, "(import \"sub.ink\" (p inf))", "main.ink", &dir, &[]).err().expect("non-finite import param should fail");
    assert!(err.message.contains("finite"), "{err:?}");
}

#[test]
fn rejects_huge_repeat_counts_and_exponential_for_let_blowup() {
    for src in ["(def r (range 1e9))", "(def r (range 0 10 0))", "(def r (range 0 inf 1))", "(def r (range 0 10 (/ 0 0)))"] {
        assert!(load(src).is_err(), "expected error for {src:?}");
    }

    // Nested `for` exceeding the total expansion budget must error cleanly rather than OOM/hang.
    let nested_for = "(for i (range 500) (for j (range 500) (def v-$i-$j 1)))";
    let err = load(nested_for).err().expect("huge nested for should fail");
    assert!(err.message.contains("for/let expansion exceeded"), "{err:?}");

    // Structural `let` that doubles a non-constant AST at every binding (2^24 nodes without a budget).
    let mut binds = String::from("(x0 (+ x 1))");
    for i in 1..25 {
        binds.push_str(&format!(" (x{i} (+ x{} x{}))", i - 1, i - 1));
    }
    let exp_let = format!("(let ({binds}) (body b (shape x24)))");
    let err = load(&exp_let).err().expect("exponential structural let should fail");
    assert!(err.message.contains("for/let expansion exceeded") || err.message.contains("nested more than"), "{err:?}");
}

#[test]
fn deep_graphs_do_not_overflow_stack_in_revolve_or_radians() {
    // Run on a 2 MiB stack (matching spawned worker threads) to verify iterative traversal.
    let handle = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let revolve_src = r#"
                (def f (fold (lambda (a i) (max a (- x (+ 1 (* 0.001 i))))) (- x 1) (range 2500)))
                (body b (shape (revolve-z f)))
            "#;
            let doc = load(revolve_src).expect("deep revolve-z should succeed");
            let shape = doc.body("b").unwrap().shape;
            let tape = Tape::new(&doc.g, shape);
            let ctx = doc.load_ctx();
            assert!(eval_point(&tape, &ctx, [5.0, 0.0, 0.0]).is_finite());

            let rad_src = r#"
                (def a (fold (lambda (acc i) (* 1.0001 acc)) (* x 1deg) (range 2500)))
                (body b (shape (sin a)))
            "#;
            let doc = load(rad_src).expect("deep angle chain should succeed");
            let shape = doc.body("b").unwrap().shape;
            let tape = Tape::new(&doc.g, shape);
            let ctx = doc.load_ctx();
            assert!(eval_point(&tape, &ctx, [1.0, 0.0, 0.0]).is_finite());
        })
        .unwrap();
    handle.join().unwrap();
}

#[test]
fn zero_length_vectors_and_degenerate_frames_error_cleanly() {
    for src in [
        "(def u (unit (vec)))",
        "(def u (unit (vec 0 0 0)))",
        "(def u (unit (vec 1e200 1e200 1e200)))",
        "(def f (at (rot 0 0 0 90)))",
        "(def f (axes (origin 0 0 0) (x 0 0 0) (z 0 0 1)))",
        "(def f (axes (origin 0 0 0) (x 1 0 0) (z 0 0 0)))",
        "(def f (axes (origin 0 0 0) (x 0 0 1) (z 0 0 1)))",
        "(def f (axes (origin 0 0 0) (x 0 0 -5) (z 0 0 2)))",
    ] {
        assert!(load(src).is_err(), "expected error for {src:?}");
    }
}

#[test]
fn malformed_polygons_and_extreme_grid_resolutions_error_cleanly() {
    for src in [
        "(def p (polygon (vec)))",
        "(def p (polygon (vec (vec 0 0) (vec 10 0))))",
        "(def p (polygon (vec (vec 0 0) (vec inf 0) (vec 0 10))))",
        "(def p (polygon (vec (vec 0 0 inf) (vec 10 0) (vec 0 10))))",
        "(def p (polygon (vec (vec 0 0 0 -1) (vec 10 0) (vec 0 10))))",
        "(def p (polygon (vec (vec 0 0 0 inf) (vec 10 0) (vec 0 10))))",
        "(import \"std\") (def g (grid-bake (box 10 10 10) (res 0)))",
        "(import \"std\") (def g (grid-bake (box 10 10 10) (res -1)))",
        "(import \"std\") (def g (grid-bake (box 10 10 10) (res inf)))",
        "(import \"std\") (def g (grid-bake (box 10 10 10) (res 1e-30)))",
    ] {
        assert!(load(src).is_err(), "expected error for {src:?}");
    }
    // Huge finite bulge must not panic on b*b overflow.
    let _ = load("(def p (polygon (vec (vec 0 0 1e200) (vec 10 0) (vec 0 10))))");
}

#[test]
fn partial_ops_and_division_by_zero_never_panic_in_tape_eval() {
    let src = r#"
        (body b (shape (max
            (/ 1 0)
            (/ 0 0)
            (/ x 0)
            (sqrt -1)
            (ln -1)
            (ln 0)
            (pow -1 0.5)
            (atan2 0 0)
            (select (/ 0 0) (- x 1) (+ x 1)))))
    "#;
    let doc = load(src).expect("partial ops in fields should load cleanly");
    let shape = doc.body("b").unwrap().shape;
    let tape = Tape::new(&doc.g, shape);
    let ctx = doc.load_ctx();
    let v = eval_point(&tape, &ctx, [0.0, 0.0, 0.0]);
    assert!(!v.is_nan(), "point eval must stay defined, got {v}");
    let iv = eval::eval_interval(&tape, &ctx, [ink_core::interval::I::new(-1.0, 1.0); 3], None);
    assert!(!iv.lo.is_nan() && !iv.hi.is_nan(), "interval eval must not produce NaN: {iv:?}");
}

#[test]
fn degenerate_routing_inputs_error_without_panicking() {
    for src in [
        // Coincident ports
        "(import \"std\") (def p (cable-port (vec 0 0 0) (vec 1 0 0) 5 (vec 0 1 0))) (def r (routed-paths p p (box 1 1 1) 1 0.5 5 1 3 (vec 0 0 1)))",
        // Zero exit vector
        "(import \"std\") (def a (cable-port (vec 0 0 0) (vec 0 0 0) 5 (vec 0 1 0))) (def b (cable-port (vec 50 0 0) (vec -1 0 0) 5 (vec 0 1 0))) (def r (routed-paths a b (box 1 1 1) 1 0.5 5 1 3 (vec 0 0 1)))",
        // Non-perpendicular exit and row
        "(import \"std\") (def a (cable-port (vec 0 0 0) (vec 1 0 0) 5 (vec 1 0 0))) (def b (cable-port (vec 50 0 0) (vec -1 0 0) 5 (vec 0 1 0))) (def r (routed-paths a b (box 1 1 1) 1 0.5 5 1 3 (vec 0 0 1)))",
        // Zero bias
        "(import \"std\") (def a (cable-port (vec 0 0 0) (vec 1 0 0) 5 (vec 0 1 0))) (def b (cable-port (vec 50 0 0) (vec -1 0 0) 5 (vec 0 1 0))) (def r (routed-paths a b (box 1 1 1) 1 0.5 5 1 3 (vec 0 0 0)))",
        // Excessive pin count
        "(import \"std\") (def a (cable-port (vec 0 0 0) (vec 1 0 0) 5 (vec 0 1 0))) (def b (cable-port (vec 50 0 0) (vec -1 0 0) 5 (vec 0 1 0))) (def r (routed-paths a b (box 1 1 1) 1 0.5 5 1000 3 (vec 0 0 1)))",
        // Non-finite radius
        "(import \"std\") (def a (cable-port (vec 0 0 0) (vec 1 0 0) 5 (vec 0 1 0))) (def b (cable-port (vec 50 0 0) (vec -1 0 0) 5 (vec 0 1 0))) (def r (routed-paths a b (box 1 1 1) inf 0.5 5 1 3 (vec 0 0 1)))",
    ] {
        assert!(load(src).is_err(), "expected error for {src:?}");
    }
}

#[test]
fn cyclic_imports_in_single_and_parallel_batches_report_cycle() {
    let dir = Scratch::new("import-cycles");
    std::fs::write(dir.join("self.ink"), "(import \"self.ink\" as s)\n").unwrap();
    let err = Doc::load_file_in(&CORE, &dir.join("self.ink"), &[]).err().expect("self-import should fail");
    assert!(err.message.contains("import cycle"), "{err:?}");

    // Contiguous multi-import batch where one branch cycles back to root (exercises `par_import_run` fallback).
    std::fs::write(dir.join("leaf.ink"), "(import \"std\")\n(body b (shape (box 5 5 5)))\n").unwrap();
    std::fs::write(dir.join("back.ink"), "(import \"main.ink\" as m)\n").unwrap();
    std::fs::write(dir.join("main.ink"), "(import \"std\")\n(import \"leaf.ink\" as l)\n(import \"back.ink\" as b)\n").unwrap();
    let err = Doc::load_file_in(&CORE, &dir.join("main.ink"), &[]).err().expect("mutual cycle in par batch should fail");
    assert!(err.message.contains("import cycle"), "{err:?}");
}

#[test]
fn lazy_json_matches_serde_json_on_edge_cases() {
    // Construct a > 10 KB JSON object with nested lazy object, duplicate keys, unicode/surrogate escapes, and key order.
    let mut big_inner = String::from("{");
    for i in 0..250 {
        if i > 0 {
            big_inner.push(',');
        }
        big_inner.push_str(&format!("\"k{i}\":{{\"v\":{i},\"pad\":\"abcdefghij\"}}"));
    }
    big_inner.push('}');
    let raw = format!("{{\"z_first\":1,\"dup\":10,\"nested\":{big_inner},\"uni\":\"\\uD83D\\uDE00\",\"dup\":42,\"a_last\":2}}");
    assert!(raw.len() > 8 * 1024);
    let data = Data::from_json_bytes(Arc::from(raw.as_bytes())).expect("valid large JSON");
    assert!(data.is_object());
    // Insertion order preserved (first position for duplicate key `dup`).
    assert_eq!(data.keys(), vec!["z_first", "dup", "nested", "uni", "a_last"]);
    // Duplicate key uses last value (matches serde_json).
    assert_eq!(data.get("dup").unwrap().value(), &serde_json::json!(42));
    assert_eq!(data.get("uni").unwrap().value(), &serde_json::json!("😀"));
    let nested = data.get("nested").unwrap();
    assert!(nested.is_object());
    assert_eq!(nested.get("k123").unwrap().get("v").unwrap().value(), &serde_json::json!(123));

    // Escaped key in > 8 KB object falls back cleanly and keeps exact value.
    let pad = "x".repeat(9000);
    let escaped = format!("{{\"a\\nb\":7,\"pad\":\"{pad}\"}}");
    let d_esc = Data::from_json_bytes(Arc::from(escaped.as_bytes())).unwrap();
    assert_eq!(d_esc.get("a\nb").unwrap().value(), &serde_json::json!(7));

    // Invalid > 8 KB JSON produces the same error as serde_json.
    let broken = format!("{{\"pad\":\"{pad}\",\"bad\": [1, 2,]}}");
    assert!(Data::from_json_bytes(Arc::from(broken.as_bytes())).is_err());

    // Deeply nested > 128 levels falls back cleanly without stack overflow.
    let deep = format!("{{\"pad\":\"{pad}\",\"d\":{}1{}}}", "[".repeat(130), "]".repeat(130));
    assert!(Data::from_json_bytes(Arc::from(deep.as_bytes())).is_err());
}

#[test]
fn normal_mode_parallel_imports_preserve_requires_and_published_mass() {
    let dir = Scratch::new("par-normal-mode");
    std::fs::write(
        dir.join("part_a.ink"),
        r#"(import "std")
(body core (shape (box 10 10 10)) (attr mass 10g))
(assembly root (instance core core))
(require core-ok (volume (shape-of core) > 500))
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("part_b.ink"),
        r#"(import "std")
(body shell (shape (box 20 20 20)))
(body insert (shape (move (box 4 4 4) 0 0 12)) (attr density 8g/cm3))
(assembly root
  (instance shell shell)
  (instance insert insert)
  (attr mass 50g))
(require shell-ok (volume (shape-of shell) > 1000))
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("main.ink"),
        r#"(import "std")
(import "part_a.ink" as a)
(import "part_b.ink" as b)
(assembly root
  (instance a a.root (at (move 0 0 0)))
  (instance b b.root (at (move 50 0 0))))
"#,
    )
    .unwrap();
    let mut doc = Doc::load_file_in(&CORE, &dir.join("main.ink"), &[]).expect("normal mode par_import should succeed");
    assert_eq!(doc.requires.len(), 2);
    assert!(doc.requires.iter().any(|r| r.name == "a.core-ok"));
    assert!(doc.requires.iter().any(|r| r.name == "b.shell-ok"));
    assert_eq!(doc.published.len(), 2);
    assert_eq!(doc.solves.len(), 2);
    assert_eq!(doc.items("root").unwrap().len(), 3);
}
