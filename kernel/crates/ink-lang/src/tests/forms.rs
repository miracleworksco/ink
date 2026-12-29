use super::*;

#[test]
fn a_files_own_def_may_take_a_built_ins_name() {
    let dir = Scratch::new("own-built-in-name");
    let load = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", &dir, &[]);
    let num = |d: &Doc, n: &str| match d.def(n) {
        Some(Value::Field(f, _)) => eval_point(&Tape::new(&d.g, *f), &Ctx::new(0.0, vec![]), [0.0; 3]),
        v => panic!("{n}: {v:?}"),
    };
    let d = load("(fn tag (w h) (box w h 2))\n(body gift (shape (tag 60 30)))\n(def max 4)\n(def c (clamp 9 0 5))\n(def m (+ max 1))").unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!((num(&d, "c"), num(&d, "m")), (5.0, 5.0));
    let gift = d.body("gift").unwrap().shape;
    assert_eq!(eval_point(&Tape::new(&d.g, gift), &Ctx::new(0.0, vec![]), [0.0; 3]), -1.0);
    std::fs::write(dir.join("count.ink"), "(def count len)").unwrap();
    let d = load("(import \"count.ink\" as c)\n(fn len (v) 99)\n(def n (c.count (vec 1 2 3)))\n(def ns (apply + (map c.count (vec (vec 1) (vec 1 2)))))\n(def own (len 0))")
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!((num(&d, "n"), num(&d, "ns"), num(&d, "own")), (3.0, 3.0, 99.0));
    std::fs::write(dir.join("points.ink"), "(def points (vec (vec 1 2) (vec 3 4)))").unwrap();
    let d = load("(import \"points.ink\" as q)\n(fn vec (a) 0)\n(for p q.points (def s-$p (apply + p)))").unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(num(&d, "s-3-4"), 7.0);
    let e = load("(def a (len (vec 1)))\n(fn len (v) 0)").err().unwrap();
    assert!(e.message.contains("the built-in len") && e.message.contains("line 3"), "{e:?}");
    std::fs::write(dir.join("label.ink"), "(fn tag (w) w)").unwrap();
    let e = load("(import \"label.ink\")\n(def a (tag 1))").err().unwrap();
    assert!(e.message.contains("the built-in tag and ") && e.message.contains("label.ink's def at line 1") && e.hint.as_deref().unwrap_or("").contains("namespace"), "{e:?}");
    let d = load("(import \"label.ink\" as g)\n(def a (g.tag 3))").unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(num(&d, "a"), 3.0);
    for src in ["(def tag \"gift\")\n(body b (shape (tag \"lid\" (box 1 1 1))))", "(fn tag (w) (box w w w))\n(def a (tag \"lid\" (box 1 1 1)))"] {
        let e = load(src).err().unwrap();
        assert!(e.hint.as_deref().unwrap_or("").contains("not the built-in tag: rename it"), "{src}: {e:?}");
    }
    assert!(load("(def x 3)").err().unwrap().message.contains("'x' is a built-in name"));
}

#[test]
fn a_malformed_form_says_what_to_write() {
    let dir = Scratch::new("malformed-forms");
    let load = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", &dir, &[]).err().unwrap();
    let said = |e: &InkError| format!("{} | {}", e.message, e.hint.as_deref().unwrap_or(""));
    for (src, says) in [
        ("(param w)", "a param needs a name and a default value: (param w VALUE)"),
        ("(require (value 1 < 2))", "a requirement needs a name before what it asks: (require NAME (value 1 < 2))"),
        (
            "(body b (shape (box 1 1 1)) (material \"steel\"))",
            "'material' is not a body clause: body clauses are (shape expr), (attr key value), (frame name F), (port name F (pins ...)) and its facts, (hold name F (grip MM) ...) or (mark name (vec g r) ...) | an attribute is (attr material \"steel\")",
        ),
        (
            "(body b (shape (box 1 1 1)) (shap (box 1 1 1)))",
            "'shap' is not a body clause: body clauses are (shape expr), (attr key value), (frame name F), (port name F (pins ...)) and its facts, (hold name F (grip MM) ...) or (mark name (vec g r) ...) | did you mean 'shape'?",
        ),
        ("(body b (shape (box 1 1 3mmm)))", "unknown unit 'mmm' in '3mmm': did you mean 'mm'? | "),
    ] {
        let e = load(src);
        assert!(said(&e).starts_with(says), "{src}: {}", said(&e));
    }
    // An agent's common slips: each said in a line at the token, with what to write.
    for (src, col, says, hint) in [
        ("(body b (shape (cylinder-z :radius 2 3)))", 28, "'cylinder-z' takes its arguments by position, not by name: ':radius'", "write (cylinder-z r h), a value in each place"),
        ("(body b (shape (sphere r=10)))", 24, "'sphere' takes its arguments by position, not by name: 'r=10'", "write (sphere r)"),
        ("(def k (+ :a 1))", 11, "unknown name ':a'", "ink takes arguments by position, not by name"),
        ("(body b (shape (move (sphere 1) [1 2 3])))", 38, "'3]' is not a number: ink has no [ ] { } or commas, a list is (vec 1 2 3)", ""),
        ("(body b (shape (move (sphere 1) [x 2 z])))", 33, "unknown name '[x'", "ink has no [ ] { } or commas: a list is (vec 1 2 3)"),
        ("(def v (vec 1, 2))", 13, "'1,' is not a number: ink has no [ ] { } or commas, a list is (vec 1 2 3)", ""),
        ("(param r 10 mm)", 13, "a unit is written onto its number, with no space: 10mm", ""),
        ("(let r 10)", 6, "let bindings must be a list of (name expr)", "a name for the whole file is (def r 10)"),
        ("(fn f x (* x 2))", 7, "fn arguments must be a list of names", "write them in parentheses, even one: (x)"),
        ("(claim b)", 2, "unknown top-level form 'claim'", "a claim is asked by (require NAME CLAIM)"),
        ("# a note", 1, "top-level forms must be lists", "a comment runs from ';' to the line's end"),
        ("(import \"stdd\")", 9, "cannot read ", "did you mean \"std\"?"),
        ("(body b (shape (sphere 3mn)))", 24, "unknown unit 'mn' in '3mn': did you mean 'mm'?", ""),
        ("(body b (shape (sphere 1))) (require ok (< (volume b) 10))", 41, "malformed claim '<'", "the comparison goes inside the claim: (volume b < 10)"),
        ("(body b (shape (sphere 1))) (require ok (> 10 (volume b)))", 41, "malformed claim '>'", "the comparison goes inside the claim: (volume b < 10)"),
        ("(body b (shape (sphere 1))) (require ok (volum b < 10))", 41, "malformed claim 'volum'", "did you mean 'volume'? usage: (volume f <|<=|>|>= v)"),
        ("(fn f [x y] (* x y))", 1, "usage: (fn name (arg ...) body)", "its arguments go in parentheses: (fn f (x y) body), not [x y]"),
        ("(fn f [x] (* x 2))", 7, "fn arguments must be a list of names", "write them in parentheses: (fn f (x y) body), not [x y]"),
        ("(require ok (< (* 2 3) 10))", 13, "malformed claim '<'", "a number's claim is (value EXPR < v): (value (* 2 3) < 10)"),
        (
            "(body strut (shape (sphere 1))) (require ok (< (mass strut) 400g))",
            45,
            "malformed claim '<'",
            "a number's claim is (value EXPR < v), but 'mass' in (mass strut) is no function here. A mass is density's integral, in g: (integral strut (attr density) < 400g)",
        ),
        (
            "(body strut (shape (sphere 1))) (require ok (< 400g (mass strut)))",
            45,
            "malformed claim '<'",
            "a number's claim is (value EXPR > v), but 'mass' in (mass strut) is no function here. A mass is density's integral, in g: (integral strut (attr density) > 400g)",
        ),
        ("(require ok (< (nope 2) 10))", 13, "malformed claim '<'", "a number's claim is (value EXPR < v), but 'nope' in (nope 2) is no function here"),
        ("(body b (shape (sphere 1))) (require ok (volume b 10))", 41, "malformed claim 'volume'", "usage: (volume f <|<=|>|>= v)"),
    ] {
        let e = load(src);
        assert!(
            e.message.starts_with(says)
                && e.hint.as_deref().unwrap_or("").starts_with(hint)
                && (e.line, e.col) == (2, col)
                && e.message.len() + e.hint.as_deref().map_or(0, str::len) < 300,
            "{src}: {}:{} {}",
            e.line,
            e.col,
            said(&e)
        );
    }
    // The claim the mass hint writes loads, and a hint is made without running what the claim reads (a study, a file).
    let with_density = "(body strut (shape (sphere 1)) (attr density 2.7g/cm3)) (require ok (integral strut (attr density) < 400g))";
    assert!(Doc::load_str_in(&CORE, &format!("(import \"std\")\n{with_density}"), "t", Path::new("."), &[]).is_ok(), "{:?}", load(with_density));
    let unread = load("(require ok (< (read-json \"no-such-file.json\") 10))");
    assert!(unread.message == "malformed claim '<'" && unread.hint.as_deref().unwrap().contains("(value (read-json \"no-such-file.json\") < 10)"), "{}", said(&unread));
    assert!(load("(param r 10mm mm)").message.starts_with("a number param takes (tol lo hi)"), "a unit after a number with its own is no space missing");
    for (ext, limit) in [(1.23e-12, 20_000.0), (40.0, 20_000.0), (40.0, (1i64 << 62) as f64)] {
        let e = crate::command::too_fine("--res", 1e-300, ext, limit, "shape").err().unwrap();
        let hint = e.hint.as_deref().unwrap();
        let suggested: f64 = hint.strip_prefix("give --res ").unwrap().strip_suffix(" or coarser").unwrap().parse().unwrap();
        assert!(suggested > 0.0 && crate::command::too_fine("--res", suggested, ext, limit, "shape").is_ok(), "{hint}");
    }
}

#[test]
fn a_built_ins_name_means_one_thing_where_each_read_is_written() {
    let load = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", Path::new("."), &[]);
    for (src, says) in [
        ("(fn count-items (v) (len v))\n(fn len (v) 99)\n(def n (count-items (vec 1 2)))", "the built-in len, but this file defines its own 'len' at line 3"),
        ("(def count-items (lambda (v) (len v)))\n(fn len (v) 99)\n(def n (count-items (vec 1 2)))", "the built-in len, but this file defines its own 'len' at line 3"),
        ("(fn count-items (v) (len v))\n(def before (count-items (vec 1 2)))\n(for k (vec 1) (fn len (v) 99))", "read 'len' as the built-in len at line 2, before its own"),
    ] {
        let e = load(src).err().unwrap_or_else(|| panic!("{src}: loaded"));
        assert!(e.message.contains(says), "{src}: {e:?}");
    }
    let d = load("(fn builtin:len (v) 5)\n(def a (builtin:len 0))").unwrap_or_else(|e| panic!("{e:?}"));
    assert!(matches!(d.def("a"), Some(Value::Field(f, _)) if d.g.as_const(*f) == Some(5.0)));
}

#[test]
fn no_text_spells_the_head_ink_writes_for_a_built_in() {
    let models = [
        "(fn len (v) 99)\n(for k (vec \"built-in;len\") (def a ($k (vec 1 2))))\n(def n (+ (* 100 a) (len 0)))",
        "(for k (vec \"built-in;len\") (def a ($k (vec 1 2))))\n(fn len (v) 99)\n(def n (+ (* 100 a) (len 0)))",
        "(param head \"built-in;len\")\n(fn len (v) 99)\n(for k (vec head) (def a ($k (vec 1 2))))\n(def n (+ (* 100 a) (len 0)))",
        "(param head \"built-in;len\" (cases \"built-in;len\"))\n(for k (vec head) (def a ($k (vec 1 2))))\n(for k (vec 1) (fn len (v) 99))\n(def n (+ a (len 0)))",
    ];
    for src in models {
        let e = Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", Path::new("."), &[]).err().unwrap_or_else(|| panic!("{src}: loaded"));
        assert!(e.message.contains("unknown function 'built-in;len'"), "{src}: {e:?}");
    }
}

#[test]
fn an_instance_clause_for_reads_the_assembly_arguments() {
    let d = Doc::load_str_in(
        &CORE,
        "(import \"std\") (body a (shape (box 1 1 1)))
        (assembly (drive (angle 0) (volts 24))
          (instance r a (at) (turn z angle) (for lo (if (< volts 20) (vec) (vec -5)) (limits lo 5))))
        (assembly root (instance low (drive (* 10 (/ t 1s)) 12)) (instance at (drive (* 10 (/ t 1s)))))",
        "t",
        Path::new("."),
        &[],
    )
    .unwrap();
    let limited = |path: &str| d.assemblies.iter().find(|a| a.name == path).unwrap().instances[0].joint.as_ref().unwrap().limits.is_some();
    assert!(!limited("root/low") && limited("root/at"));
}

#[test]
fn a_package_clause_is_refused_where_no_package_owns_it() {
    let load = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\") (body a (shape (box 1 1 1)))\n{src}"), "t", Path::new("."), &[]);
    for (src, head) in [
        ("(assembly root (instance r a (at) (turn z 0) (effort-limits -5N*mm 5N*mm)))", "'effort-limits'"),
        ("(assembly root (instance r a (at) (slide x 0) (stiffness 10N/mm)))", "'stiffness'"),
        ("(assembly root (instance p a) (instance q a (at (move 9 0 0))) (relate p q (belt-drive 5 5 10N)))", "'couple'"),
    ] {
        let e = load(src).err().unwrap_or_else(|| panic!("{src} loads"));
        assert!(e.message.contains(head) && e.message.contains("a package this ink loads"), "{src}: {}", e.message);
    }
    let d = load(
        "(assembly root (instance p a) (instance q a (at (move 9 0 0)))
           (relate p q (lambda (fa fb sa sb) (relation r (optional (couple (vec) 0)) (data n 1)))))",
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    let k = d.assemblies[0].relations[0].kind.clone().unwrap();
    assert!(k.clauses.is_empty() && k.data.len() == 1);
    let d = load(
        "(assembly root (instance r a (at) (turn z 0) (optional (stiffness 10N*mm))
           (for c (vec 0 1) (optional (effort-limits -5N*mm 5N*mm)))))",
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    let j = d.assemblies[0].instances[0].joint.as_ref().unwrap();
    assert!(j.clauses.is_empty(), "{:?}", j.clauses.len());
    let e = load("(assembly root (instance r a (at) (optional (turn z 0))))").err().unwrap();
    assert!(e.message.contains("for a package's clause"), "{}", e.message);
    for src in [
        "(assembly root (instance r a (at) (turn z 5) (optional (for k (vec 0) (limits -1 1)))))",
        "(assembly root (instance p a) (instance q a (at (move 9 0 0)))
           (relate p q (lambda (fa fb sa sb) (relation r (optional (for k (vec 0) (limits -1 1)))))))",
        "(assembly root (instance p a) (instance q a (at (move 9 0 0)))
           (relate p q (lambda (fa fb sa sb) (relation r (optional (for k (vec 0) (data n 1)))))))",
    ] {
        let e = load(src).err().unwrap_or_else(|| panic!("{src} loads"));
        assert!(e.message.contains("for a package's clause"), "{src}: {}", e.message);
    }
    struct Other(bool);
    impl Package for Other {
        fn name(&self) -> &'static str {
            if self.0 { "joints" } else { "forms-only" }
        }
        fn forms(&self) -> &'static [&'static str] {
            &[]
        }
        fn read(&self, _: &mut Reader, f: &Sexp, _: &str, _: &[Sexp]) -> R<std::sync::Arc<dyn Form>> {
            unreachable!("{f}")
        }
        fn joint_clauses(&self) -> &'static [&'static str] {
            if self.0 { &["stiffness"] } else { &[] }
        }
        fn relation_clauses(&self) -> &'static [&'static str] {
            if self.0 { &["couple"] } else { &[] }
        }
    }
    static OTHER: Registry = Registry::new(&[&Other(true)]);
    static FORMS_ONLY: Registry = Registry::new(&[&Other(false)]);
    let typo = "(import \"std\") (body a (shape (box 1 1 1)))
        (assembly root (instance p a) (instance q a (at (move 9 0 0)) (turn z 0) (optional (stifness 10)))
          (relate p q (lambda (fa fb sa sb) (relation r (optional (cuple (vec) 0))))))";
    let warned = |reg: &'static Registry| Doc::load_str_in(reg, typo, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}")).load_warnings;
    let w = warned(&OTHER);
    assert!(w.iter().any(|w| w.contains("'stifness'")) && w.iter().any(|w| w.contains("'cuple'")), "{w:?}");
    assert!(warned(&CORE).is_empty() && warned(&FORMS_ONLY).is_empty());
}

#[test]
fn errors_say_what_to_write() {
    let e = Doc::load_str_in(&CORE, "(def a (sqr x))", "t", Path::new("."), &[]).err().unwrap();
    assert!(e.message.contains("unknown function 'sqr'"));
    assert!(e.hint.unwrap().contains("sqrt"));
    let load = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", Path::new("."), &[]);
    let hint = |src: &str| load(src).err().unwrap().hint.unwrap_or_default();
    let h = hint("(def a (hole 1 2))");
    assert!(h.contains("'subtract'") && h.contains("'cylinder-z'") && !h.contains("fold"), "{h}");
    assert!(hint("(def a (fillet 1 2))").contains("'fillet-union'"));
    assert!(hint("(def a (extrude 1 2))").contains("'extrude-z'"));
    assert!(hint("(def a (cylnder 1 2))").contains("'cylinder-z'"));
    for motion in ["turn", "slide"] {
        let src = format!("(body b (shape (box 1 1 1))) (assembly root (instance p b ({motion} z 10)))");
        let h = hint(&src);
        assert!(h.contains(&format!("(at) ({motion} ")) && !h.contains("mesh-turn"), "{h}");
        load(&src.replace(&format!("({motion} "), &format!("(at) ({motion} "))).unwrap_or_else(|e| panic!("{e:?}"));
    }
    assert_eq!(hint("(def a (foo 1 2))"), "");
    assert!(hint("(def a (round 1.5))").contains("(floor (+ v 0.5))"));
    let h = hint("(def f (map (fn (a) (* 2 a)) (vec 1 2)))");
    assert!(h.contains("top-level form") && h.contains("(lambda (args) body)") && !h.contains("'ln'"), "{h}");
    assert_eq!(hint("(def (hole z) (move (cylinder-z 3 40) 0 6 z))"), "write (fn hole (z) body)");
    assert_eq!(hint("(def peg (x) (move (sphere 2) x 25 0))"), "write (fn peg (x) body)");
    assert_eq!(hint("(def slot (fn (x d) (move (box d 2 2) x 0 0)))"), "write (fn slot (x d) body)");
    let d = load("(def mark (lambda (z) (move (cylinder-z 1 1) 0 0 z)))\n(def marks (min (mark 10) (mark 20)))").unwrap_or_else(|e| panic!("{e:?}"));
    assert!(matches!(d.def("marks"), Some(Value::Field(..))));
    assert!(load("(def w 5)\n(def a (w 3))").err().unwrap().message.contains("'w' is a def holding a field, not a function"));
    for n in ["t", "x", "pi", "true"] {
        let h = hint(&format!("(param {n} 3)"));
        assert!(h.starts_with("the built-in names: x y z t pi inf true false;") && h.split([' ', ';']).any(|w| w == n), "{n}: {h}");
    }
    for src in ["// a bracket\n(def a 1)", "(def a 1) /* a */", "(def a (+ 1 //2\n 3))", "(def a (sphere 1 // r\n))"] {
        assert_eq!(hint(src), "a comment runs from ';' to the line's end", "{src}");
    }
    load("(def source (data (path //server/share/part.step)))\n(def stls (data (glob /*.stl)))").unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(hint("(body \"pen-cup\" (shape (box 1 1 1)))"), "a name is a bare word: pen-cup");
    assert_eq!(hint("(body \"Pill Box\" (shape (box 1 1 1)))"), "a name is a bare word: Pill-Box");
    assert!(hint("(def a (list 1 2))").contains("'vec'"));
    let h = hint("(def a (min (for i (range 3) (move (sphere 1) i 0 0))))");
    assert!(h.contains("'map'") && h.contains("(reduce min (map (lambda (i)"), "{h}");
    assert_eq!(hint("(body b (shape (box 1 1 1)))\n(assembly root (for i (range 2) (instance (motor-$i) b)))"), "a name is a bare word: motor-0");
    assert!(hint("(def b (rot-y 90 (cylinder-z 8 55)))").contains("(rotate-y f deg)"));
    let plate = "(body plate (shape (box 40 40 5)))\n(fn seat (i) (at (move i 0 5)))\n";
    for (src, says) in [
        ("(body axle (shape (sphere 2)) (frame left-axle (move -24 0 0)))", "(at STEP ...)"),
        ("(assembly root (instance p plate (move 0 0 5)))", "(at STEP ...)"),
        ("(assembly root (instance p plate (at (move 0 0 5) (rotate-z 90))))", "(rot-z deg)"),
        ("(assembly root (instance p plate (at (move 0 0 5) (rotz 90))))", "(rot-z deg)"),
        ("(assembly root (instance p plate (sead 1)))", "'read-json', 'seat'?"),
    ] {
        assert!(hint(&format!("{plate}{src}")).contains(says), "{src}: {}", hint(&format!("{plate}{src}")));
    }
    for src in ["(assembly root (instance p plate (seat)))", "(assembly root (instance p plate (at (seat 2 3))))"] {
        let e = load(&format!("{plate}{src}")).err().unwrap();
        assert!(e.message.starts_with("'seat' takes 1 argument(s) (i)") && e.hint.is_none(), "{src}: {e:?}");
    }
    assert_eq!(hint("(body b (box 1 1 1))"), "write (shape (box ...))");
    assert!(hint("(param a 1)\n(require one (value a == 1))").contains("(value (abs (- a b)) <= tol)"));
    assert!(hint("(def s (reduce union (vec 1 2)))").contains("a union is the min of its shapes"));
    assert!(hint("(def c (or (> 1 0) (< 1 0)))").contains("(max a b) is a or b"));
    assert_eq!(hint("(body plate (shape (box w 40 3)))"), "declare it: (param w VALUE) or (def w EXPR)");
    for src in ["(body b (shape (box root 1 1)))\n(assembly root (instance x b))", "(body p (shape (box 4 4 1)))\n(assembly root (instance a p) (instance b p (at (move a 0 0))))"]
    {
        assert!(!hint(src).contains("declare it"), "{src}: {}", hint(src));
    }
    let e = load(&format!("{plate}(assembly root (instance r plate (at (move 0 0 14 (move 0 0 4) (move 0 0 8)))))")).err().unwrap();
    assert!(e.message == "the step 'move' takes 3 number(s) (dx dy dz), got 5" && e.col == 38, "{e:?}");
}

#[test]
fn a_bend_mark_alone_cannot_identify_the_fold() {
    let src = r#"(import "std")
        (fn blank (a) (sheet (rect-2d 80 40) (vec) 2 0.4 (vec (sheet-bend (vec 0 20) (vec 0 -20) a 3))))
        (def up (blank 60))
        (def down (blank -60))
        (body first (shape (sheet-flat up)) (mark bend (sheet-bend-lines up)))
        (body second (mark bend (sheet-bend-lines down)) (shape (sheet-flat down)))
        (body mixed (shape (sheet-flat up)) (mark bend (sheet-bend-lines down)))"#;
    let doc = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    let first = doc.body("first").unwrap();
    let second = doc.body("second").unwrap();
    assert_eq!(first.marks, second.marks);
    assert_eq!(doc.g.as_const(first.flat_bends[0].angle_deg), Some(60.0));
    assert_eq!(doc.g.as_const(second.flat_bends[0].angle_deg), Some(-60.0));
    assert!(doc.body("mixed").unwrap().flat_bends.is_empty());
}

#[test]
fn sheet_refuses_what_it_cannot_build() {
    let load = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", Path::new("."), &[]);
    let sheet = |th: &str, k: &str, bends: &str| {
        format!("(def S (sheet (polygon (vec (vec 0 0) (vec 60 0) (vec 60 40) (vec 0 40))) (vec) {th} {k} (vec {bends})))\n(def f (sheet-folded S))")
    };
    let says = |src: &str| load(src).err().map(|e| e.message).unwrap_or_default();
    let l = "(sheet-bend (vec 30 40) (vec 30 0) 90 2)";
    assert!(load(&sheet("2", "0.4", l)).is_ok());
    assert!(says(&sheet("0", "0.4", l)).contains("thickness th must be above 0"));
    assert!(says(&sheet("2", "-1.5", l)).contains("K-factor k") && says(&sheet("2", "1.2", l)).contains("0 to 1"));
    assert!(says(&sheet("2", "0.4", "(sheet-bend (vec 30 40) (vec 30 0) 90 0)")).contains("inside radius must be above 0"));
    assert!(says(&sheet("2", "0.4", "(sheet-bend (vec 30 40) (vec 30 0) 190 2)")).contains("at most 180"));
    let cross = format!("{l} (sheet-bend (vec 20 35) (vec 60 35) 90 2)");
    assert!(says(&sheet("2", "0.4", &cross)).contains("crosses another bend's zone"));
    let corner = "(def S (sheet (polygon (vec (vec 0 0) (vec 70 0) (vec 70 45) (vec 45 45) (vec 45 70) (vec 0 70))) (vec) 2 0.4 \
                  (vec (sheet-bend (vec 50 60) (vec 50 -5) 90 2) (sheet-bend (vec -5 50) (vec 60 50) 90 2))))\n(def f (sheet-folded S))";
    assert!(load(corner).is_ok(), "{:?}", load(corner).err());
    let lip = format!("{l} (sheet-bend (vec 50 0) (vec 50 40) 90 2)");
    assert!(says(&sheet("2", "0.4", &lip)).contains("swap a and b"));
    assert!(says(&format!("{}\n(def fr (sheet-frame S 30 20 1))", sheet("2", "0.4", l))).contains("in a bend's zone"));
    assert!(says(&sheet("2", "0.4", "(sheet-bend (vec 30 20) (vec 30 20) 90 2)")).contains("a and b must differ"));
    let two = "(sheet-bend (vec 30 10) (vec 30 0) 90 2) (sheet-bend (vec 30 40) (vec 30 30) 45 2) (sheet-bend (vec 45 40) (vec 45 0) 90 2)";
    assert!(says(&sheet("2", "0.4", two)).contains("a bend's line lies beyond two bends neither of which lies beyond the other"));
}

#[test]
fn by_body_says_the_form_that_works() {
    let load = |k: &str| {
        let src = format!(
            "(import \"std\")\n(body a (shape (box 2 2 2)) (attr material \"petg\"))\n(body c (shape (move (box 2 2 2) 4 0 0)))\n(assembly root (instance a a) (instance c c))\n(def k {k})"
        );
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).err().map(|e| e.message)
    };
    let e = load("(by-body root k)").unwrap();
    assert!(e.ends_with("has no attr 'k', nor a material that gives one: give it one, or by-body a default for such bodies, (by-body root k DEFAULT)"), "{e}");
    let e = load("(by-body root k 0.2W/m/K)").unwrap();
    assert!(e.contains("so its default is bare too, and the field takes its unit whole: (* 1W/m/K (by-body root k 0.2))"), "{e}");
    assert_eq!(load("(* 1W/m/K (by-body root k 0.2))"), None);
}

#[test]
fn short_o_is_out_and_never_a_flags_value() {
    let parse = |w: &[&str]| crate::command::Args::parse(&w.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let a = parse(&["render", "m.ink", "--clean", "-o", "view.png"]);
    assert_eq!((a.file.as_deref(), a.get("clean"), a.get("out"), a.extra.len()), (Some("m.ink"), Some("true"), Some("view.png"), 0));
    let a = parse(&["render", "m.ink", "-o", "view.png", "--clean"]);
    assert_eq!((a.get("clean"), a.get("out")), (Some("true"), Some("view.png")));
    for bare in [&["render", "m.ink", "-o"][..], &["render", "m.ink", "-o", "--clean"], &["render", "m.ink", "--out"]] {
        let a = parse(bare);
        assert_eq!((a.file.as_deref(), a.get("out"), a.extra.len()), (Some("m.ink"), Some(""), 0), "{bare:?}");
    }
    assert_eq!(parse(&["eval", "m.ink", "--t", "-1"]).get("t"), Some("-1"));
}

#[test]
fn a_registry_code_is_the_language_and_each_package_code() {
    struct Coded(&'static str, Option<u128>);
    impl Package for Coded {
        fn name(&self) -> &'static str {
            self.0
        }
        fn forms(&self) -> &'static [&'static str] {
            &[]
        }
        fn code(&self) -> Option<u128> {
            self.1
        }
        fn read(&self, r: &mut Reader, form: &Sexp, _: &str, _: &[Sexp]) -> R<std::sync::Arc<dyn Form>> {
            Err(r.err(form, "no forms"))
        }
    }
    static A: Coded = Coded("a", Some(1));
    static A2: Coded = Coded("a", Some(2));
    static B: Coded = Coded("b", Some(1));
    static UNKNOWN: Coded = Coded("u", None);
    let code = |p: &[&'static dyn Package]| Registry::new(Vec::leak(p.to_vec())).code();
    let empty = code(&[]).unwrap();
    assert_ne!(empty, crate::code());
    let one = code(&[&A]).unwrap();
    assert_ne!(one, empty);
    assert_eq!(one, code(&[&A]).unwrap());
    assert_ne!(one, code(&[&A2]).unwrap(), "a package's code is in it");
    assert_ne!(one, code(&[&B]).unwrap(), "so is its name");
    assert_ne!(code(&[&A, &B]), code(&[&B, &A]), "and their order: the first claims a form");
    assert_eq!(code(&[&A, &UNKNOWN]), None, "a package that does not say its code leaves it unknown");
}

#[test]
fn a_loop_variable_fills_values_not_the_words_that_name() {
    let load = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    let c = |d: &Doc, f: u32| d.g.as_const(f).unwrap();
    let frame = |d: &Doc, name: &str| {
        let xf = d.body("b").unwrap().frames.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no frame {name}")).1;
        (xf.t.map(|f| c(d, f)), [0, 1, 2].map(|i| c(d, xf.r[i][0])), [0, 1, 2].map(|i| c(d, xf.r[i][2])))
    };
    // Inside a loop over z, (z 0 1 0) is still axes's z clause, not the loop's z.
    let d = load("(body b (shape (box 1 1 1)) (for z (vec 0 100) (frame f-$z (axes (origin 0 0 z) (x 1 0 0) (z 0 1 0)))))");
    for z in [0.0, 100.0] {
        assert_eq!(frame(&d, &format!("f-{z}")), ([0.0, 0.0, z], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]));
    }
    let d = load(
        "(body b (shape (box 1 1 1))
           (for x (vec 1 2) (for y (vec 3) (for z (vec 5 6) (frame f-$x-$y-$z (axes (origin x y z) (x 1 0 0) (z 0 0 1))))))
           (for origin (vec 7) (frame o-$origin (axes (origin origin 0 0) (x 0 1 0) (z 1 0 0)))))",
    );
    for (x, z) in [(1.0, 5.0), (1.0, 6.0), (2.0, 5.0), (2.0, 6.0)] {
        assert_eq!(frame(&d, &format!("f-{x}-3-{z}")), ([x, 3.0, z], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]));
    }
    assert_eq!(frame(&d, "o-7"), ([7.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
    // An axis keeps its spelling; the motion's value reads the loop's z.
    let d = load(
        "(body a (shape (box 1 1 1)))
         (assembly root (for z (vec 2 3) (instance r-$z a (at) (turn z (* z 10)))) (for x (vec 4) (instance s-$x a (at) (slide x x))))",
    );
    let joint = |name: &str| {
        let i = d.assemblies.iter().find(|a| a.name == "root").unwrap().instances.iter().find(|i| i.name == name).unwrap();
        let j = i.joint.as_ref().unwrap();
        (j.turn, j.axis, j.text.clone())
    };
    assert_eq!(joint("r-2"), (true, 2, "(* 2 10)".into()));
    assert_eq!(joint("r-3"), (true, 2, "(* 3 10)".into()));
    assert_eq!(joint("s-4"), (false, 0, "4".into()));
    // Names a let, lambda, fn or inner for binds shadow the loop's; diff's variable is a name.
    let d = load(
        "(for k (vec 7)
           (def a-$k (let ((k 10)) k))
           (def b-$k ((lambda (k) k) 3))
           (def c-$k (let ((w k) (k 1)) (+ (* 10 w) k)))
           (fn f-$k (k) (* 2 k))
           (for k (vec 5) (def n-$k k)))
         (for x (vec 7) (def g-$x (diff (* x x) x)))
         (def d (f-7 4))",
    );
    let num = |n: &str| match d.def(n) {
        Some(Value::Field(f, _)) => d.g.as_const(*f).unwrap_or_else(|| panic!("{n} is not constant")),
        v => panic!("{n}: {v:?}"),
    };
    for (n, v) in [("a-7", 10.0), ("b-7", 3.0), ("c-7", 71.0), ("d", 8.0), ("g-7", 0.0), ("n-5", 5.0)] {
        assert_eq!(num(n), v, "{n}");
    }
    // A parametric body argument shadows an outer loop variable even inside a nested for.
    let d = load(
        "(for k (vec 7) (body (part-$k (k 10)) (shape (box 1 1 1)) (for j (vec 2) (frame f-$j (at (move k j 0))))))
         (assembly root (instance p (part-7 20)))",
    );
    let xf = d.body(&d.assemblies.iter().find(|a| a.name == "root").unwrap().instances[0].child).unwrap().frames.iter().find(|(n, _)| n == "f-2").unwrap().1;
    assert_eq!(xf.t.map(|f| c(&d, f)), [20.0, 2.0, 0.0]);
}

#[test]
fn a_let_among_forms_binds_like_a_loop() {
    let load = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", Path::new("."), &[]);
    let ok = |src: &str| load(src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    let at = |d: &Doc, name: &str| {
        let i = d.assembly("root").unwrap().instances.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("no instance {name}"));
        i.at.t.map(|f| d.g.as_const(f).unwrap_or_else(|| panic!("{name} is not constant")))
    };
    // Field report: a let in the clauses a for emits. Bindings are sequential, $name fills names, a let's body may be
    // several clauses and hold a for that sees both the outer loop's variable and the let's, and a frame binds by expression.
    let d = ok("(body a (shape (box 1 1 1)) (frame mount (at (move 0 0 3))))
         (assembly root
           (instance base a)
           (for i (vec 1 2)
             (let ((p (* 10 i)) (q (+ p 1)) (label \"m$i\"))
               (instance $label-$p a (at (move p q 0)))
               (for j (vec 7) (instance n-$i-$p-$j a (at (move p j i))))))
           (let ((f (frame-of base mount)))
             (instance s a (at f))
             (instance w a (at f (move 1 0 0))))
           (for i (vec 4) (let ((i 5)) (instance k-$i a (at (move i 0 0))))))");
    for (n, t) in
        [("m1-10", [10.0, 11.0, 0.0]), ("m2-20", [20.0, 21.0, 0.0]), ("n-2-20-7", [20.0, 7.0, 2.0]), ("s", [0.0, 0.0, 3.0]), ("w", [1.0, 0.0, 3.0]), ("k-5", [5.0, 0.0, 0.0])]
    {
        assert_eq!(at(&d, n), t, "{n}");
    }
    // A param's field binds by expression: the instance follows the param rather than baking its default.
    let d = ok("(param h 5)\n(body a (shape (box 1 1 1)))\n(assembly root (let ((up (* 2 h))) (instance p a (at (move 0 0 up)))))");
    let z = d.assembly("root").unwrap().instances[0].at.t[2];
    assert!(d.g.as_const(z).is_none());
    assert_eq!(eval_point(&Tape::new(&d.g, z), &Ctx::new(0.0, vec![5.0]), [0.0; 3]), 10.0);
    // Among a body's clauses and at top level.
    let d = ok("(let ((w 3)) (def tw (* 2 w)) (body b (shape (box w w w)) (let ((h (/ w 2))) (frame top (at (move 0 0 h))))))");
    assert_eq!(d.def("tw").and_then(|v| if let Value::Field(f, _) = v { d.g.as_const(*f) } else { None }), Some(6.0));
    let top = d.body("b").unwrap().frames.iter().find(|(n, _)| n == "top").unwrap().1;
    assert_eq!(d.g.as_const(top.t[2]), Some(1.5));
    // A let's names never leak to the clauses after it, and a bad one says what to write.
    let said = |src: &str| {
        let e = load(src).err().unwrap_or_else(|| panic!("{src} loaded"));
        format!("{} | {}", e.message, e.hint.unwrap_or_default())
    };
    let asm = |c: &str| format!("(body a (shape (box 1 1 1)))\n(assembly root {c})");
    assert!(said(&asm("(let ((p 1)) (instance a1 a (at (move p 0 0)))) (instance a2 a (at (move p 0 0)))")).contains("unknown name 'p'"));
    assert!(said(&asm("(let ((f (frame-of nowhere))) (instance a1 a (at f)))")).contains("'nowhere'"));
    for (c, says) in [
        ("(let ((5 1)) (instance q a))", "a let name is a bare word"),
        ("(let ((x 1)) (instance q a))", "'x' is a built-in name"),
        ("(let ((p)) (instance q a))", "let binding must be (name expr)"),
        ("(let ((p 1)))", "a let among forms needs bindings and a form"),
        ("(let p (instance q a))", "let bindings must be a list of (name expr)"),
    ] {
        assert!(said(&asm(c)).contains(says), "{c}: {}", said(&asm(c)));
    }
}

#[test]
fn a_rotation_given_its_angle_first_says_so() {
    let load = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", Path::new("."), &[]);
    for rot in ["rotate-x", "rotate-y", "rotate-z"] {
        let e = load(&format!("(body b (shape ({rot} 90 (box 10 10 10))))")).err().unwrap();
        assert!(e.message.contains("did you pass a shape where degrees go?") && e.line == 2, "{e:?}");
        assert!(e.hint.as_deref().unwrap_or("").contains(&format!("({rot} shape deg), not ({rot} deg shape)")), "{e:?}");
    }
    // The right order, a moving angle, a twist (an angle of z for a shape) and a field's own spatial angle all load.
    for src in [
        "(body b (shape (rotate-z (box 10 10 10) 90)))",
        "(body b (shape (rotate-z (box 10 10 10) (* 45 t))))",
        "(body b (shape (rotate-z (box 10 10 10) (* 2 z))))",
        "(body b (shape (let ((sc (sin-cos-deg (* 360 y)))) (- (box 10 10 10) (nth sc 0)))))",
    ] {
        load(src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    }
}

#[test]
fn true_and_false_are_load_time_numbers() {
    let d = Doc::load_str_in(
        &CORE,
        "(import \"std\")\n(def a (if true 10 20))\n(def b (if false 10 20))\n(def c (== true 1))\n(def n (== false 0))\n(body p (shape (sphere 1)) (attr buy true) (attr bom false))",
        "t",
        Path::new("."),
        &[],
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    let num = |v: &Value| match v {
        Value::Field(f, _) => d.g.as_const(*f).unwrap(),
        v => panic!("{v:?}"),
    };
    let defs: Vec<f64> = ["a", "b", "c", "n"].iter().map(|n| num(d.def(n).unwrap())).collect();
    assert_eq!(defs, [10.0, 20.0, 1.0, 1.0]);
    let attrs = &d.body("p").unwrap().attrs;
    let attr = |k: &str| num(&attrs.iter().find(|(n, _)| n == k).unwrap().1);
    assert_eq!((attr("buy"), attr("bom")), (1.0, 0.0));
}

#[test]
fn a_guessed_pattern_helper_names_the_real_ones() {
    let hint = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", Path::new("."), &[]).err().unwrap().hint.unwrap_or_default();
    for (call, names) in [
        ("(repeat (box 1 1 1) 3)", &["'pattern-linear'", "'pattern-polar'", "(for i (range n) ...)", "(bolt-pattern ...)"][..]),
        ("(linear-pattern (box 1 1 1) 3 2 0 0)", &["'pattern-linear'", "'repeat-linear'"]),
        ("(circular-pattern (box 1 1 1) 6)", &["'pattern-polar'", "'repeat-polar'"]),
        ("(grid (box 1 1 1) 3 3)", &["'pattern-linear'", "(pattern-linear (pattern-linear f nx dx 0 0) ny 0 dy 0)"]),
        ("(bolt-circle (cylinder-z 1 5) 6)", &["'pattern-polar'", "(bolt-pattern ...)"]),
    ] {
        let h = hint(&format!("(body b (shape {call}))"));
        assert!(names.iter().all(|n| h.contains(n)), "{call}: {h}");
    }
}

#[test]
fn data_of_named_values_is_a_record_and_other_data_is_kept_as_written() {
    let load = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", Path::new("."), &[]);
    let json = |d: &Doc, n: &str| match d.def(n) {
        Some(Value::Data(x)) => x.value().clone(),
        v => panic!("{n}: {v:?}"),
    };
    let d = load("(def r (data pitch (* 2 1.5) name \"gt\" teeth (vec 1 (vec 2 3)) inner (data k 4)))\n(def k (+ (get (get r \"inner\") \"k\") (nth (nth (get r \"teeth\") 1) 0)))\n(def a (data (name \"x\")))\n(def b (data 1 2))")
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(json(&d, "r"), serde_json::json!({"pitch": 3.0, "name": "gt", "teeth": [1.0, [2.0, 3.0]], "inner": {"k": 4.0}}));
    let Some(Value::Field(k, _)) = d.def("k") else { panic!() };
    assert_eq!(d.g.as_const(*k), Some(6.0));
    assert_eq!((json(&d, "a"), json(&d, "b")), (serde_json::json!(["name", "x"]), serde_json::json!([1.0, 2.0])));
    let e = load("(param w 3)\n(def r (data w w))").err().unwrap();
    assert!(e.message.contains("a record's numbers are constants"), "{e:?}");
}

/// A material or attribute an agent misspells warns with the nearest, not the whole library.
#[test]
fn a_misspelt_material_or_attr_warns_with_the_nearest() {
    let warned = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}")).load_warnings;
    let w = warned("(body b (shape (sphere 1)) (attr material \"stel\"))").join("\n");
    assert!(w.starts_with("t:2: body 'b': material 'stel' is not in std/materials.ink: did you mean 'steel-") && w.len() < 400, "{w}");
    assert_eq!(warned("(body b (shape (sphere 1)) (attr materal \"steel\"))")[0], "t:2: body 'b': ink reads no attr 'materal': did you mean 'material'?");
    assert!(warned("(body b (shape (sphere 1)) (attr grain 2) (attr colour (vec 1 0 0)))").iter().any(|w| w.contains("'colour': did you mean 'color'?")));
    assert!(warned("(body b (shape (sphere 1)) (attr grain 2) (attr material-note \"x\"))").is_empty());
}

/// `(attr threads ...)` reads at load as every tool reads it: several entries run into one string
/// are refused with the vec that writes them, and an entry no tool would read warns.
#[test]
fn attr_threads_are_one_entry_per_string() {
    let plate = |threads: &str| {
        let src = format!("(import \"std\")\n(body plate (shape (box 40 20 10))\n  (attr threads {threads})\n  (frame a-0 (at (move -10 0 0))) (frame b-0 (at (move 10 0 0))))");
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[])
    };
    for ok in ["\"a-*=M3x0.5-6H ↧7\"", "(vec \"a-*=M3x0.5-6H ↧7\" \"b-*=M4x0.7-6H ↧8\")", "\"*-0=1/4-20 UNC\""] {
        let d = plate(ok).unwrap_or_else(|e| panic!("{ok}: {e:?}"));
        assert!(d.load_warnings.is_empty(), "{ok}: {:?}", d.load_warnings);
    }
    let e = plate("\"a-*=M3x0.5-6H ↧7; b-*=M4x0.7-6H ↧8\"").err().expect("two entries in one string load");
    assert!(e.message.contains("body 'plate': multiple thread entries in one string") && e.line == 3, "{e:?}");
    assert_eq!(e.hint.as_deref(), Some(r#"(attr threads (vec "a-*=M3x0.5-6H ↧7" "b-*=M4x0.7-6H ↧8"))"#));
    for bad in ["\"a-*=M3 b-*=M4\"", "(vec \"a-0=M3\" \"b-0=M4=M5\")", "(vec \"a-0=M3\" 4)", "3"] {
        let e = plate(bad).err().unwrap_or_else(|| panic!("{bad} loads"));
        assert!(e.message.contains("body 'plate'") && e.hint.as_deref().is_some_and(|h| h.contains("(vec ")), "{bad}: {e:?}");
    }
    // Refused by each tool that reads it, with the part's path: here a warning in the edit loop.
    for (warned, says) in [("\"c-*=M3\"", "names no frame of body plate"), ("\"a-*=M7\"", "no ISO coarse pitch"), ("\"a-*M3\"", "is not FRAMES=SPEC")] {
        let w = plate(warned).unwrap_or_else(|e| panic!("{warned}: {e:?}")).load_warnings;
        assert!(w.len() == 1 && w[0].starts_with("t:3: (attr threads") && w[0].contains(says), "{warned}: {w:?}");
    }
}

/// A point on a polygon's edge is on neither side of it for sure. Read at (3/16, 1/4), on the edge exactly, the shape gave
/// 1e-17 rather than 0, and what an `if` made by the sign of it was proven.
#[test]
fn nothing_is_proven_of_what_a_point_on_a_polygons_edge_chose_at_load() {
    let why = |number: &str| {
        let src = format!(
            "(import \"std\")\n(def face (polygon (vec (vec 0 0) (vec 3 4) (vec 0 4))))\n(def on (warp face 0.1875 0.25 0))\n(def out (warp face -5.5 2 0))\n\
             (body a (shape (sphere {number})))"
        );
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{number}: {e:?}")).unfounded
    };
    for number in [
        "(if (> on 0) 1 2)",
        "(if (<= on 0) 1 2)",
        "(if (select on 1 0) 1 2)",
        "(if (floor (+ 1 on)) 1 2)",
        "(if (min on 0) 1 2)",
        "(nth (nth (bounds (sphere (select on 10 1))) 1) 0)",
        "(nth (nth (bounds (sphere (warp (select face 10 1) 0 2 0))) 1) 0)",
        "(reduce max (map (lambda (i) 1) (range (if (< on 0) 2 3))))",
    ] {
        assert!(why(number).is_some_and(|w| w.contains("within the 'polygon allowance")), "{number}");
    }
    // Where every value it may have gives the same, it is that number: clear of the edge, or a choice that is made all the same.
    // In a field it is no one number, and what is asked of it is asked over the whole allowance.
    for number in [
        "(if (> out 0) 1 2)",
        "(if (> out 3) 1 2)",
        "(if (+ 1 (select out 1 0.1)) 1 2)",
        "(if (max on 0.1) 1 2)",
        "(if (floor out) 1 2)",
        "(if (select on 1 2) 1 2)",
        "(select on 1 2)",
    ] {
        assert_eq!(why(number), None, "{number}");
    }
    // An attribute chooses nothing until a relation reads it. Two alike are then not told apart by where each stands.
    let asked = |attr: &str| {
        let src = format!(
            "(def face (polygon (vec (vec 0 0) (vec 3 4) (vec 0 4))))\n(body a (shape (- x 1)) (attr width (warp face -5.5 2 0)) (attr bore 4))\n(assembly root (instance p a) (instance q a)\n\
             (relate p q (lambda (fa fb sa sb ma mb) (relation fit (claim match (== (get ma \"{attr}\") (get mb \"{attr}\")) 1 1)))))"
        );
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}")).unfounded
    };
    assert_eq!((asked("bore"), asked("width").is_some()), (None, true));
}
