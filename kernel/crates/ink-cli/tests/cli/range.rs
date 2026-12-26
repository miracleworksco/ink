use crate::common::*;
use crate::mcp::Server;
use serde_json::{Value, json};

const SQUARE: &str = "(def f (polygon (vec (vec 0 0) (vec s 0) (vec s s) (vec 0 s))))
(def p (/ s 2))
(require reported-outside (disjoint (probe p p 0) f))
(require drawn-inside (subset (probe p p 0) (max (- 0 x) (- x s) (- 0 y) (- y s))))
";

fn outside(d: &Value, what: &str) {
    let all = d["requirements"].as_array().unwrap();
    assert!(
        !all.is_empty() && all.iter().all(|a| a["status"] == "unknown" && a["unavailable"].as_str().is_some_and(|u| u.contains(what) && u.contains("outside ink's range"))),
        "{what}: {}",
        pretty(d)
    );
}

#[test]
fn a_number_outside_the_range_is_seen_however_it_is_made() {
    let s = Scratch::new("range-numbers");
    s.model("numbers.json", r#"{"s": 1e-170, "one": 1}"#);
    let square = |name: &str, def: &str| s.model(name, &format!("(import \"std\")\n{def}\n{SQUARE}"));
    for (name, def) in [
        ("literal.ink", "(def s 1e-170)"),
        ("product.ink", "(def s (* 1e-85 1e-85))"),
        ("exp.ink", "(def s (exp -391.4394658089878))"),
        ("json.ink", "(def s (get (read-json \"numbers.json\") \"s\"))"),
    ] {
        outside(&s.ink(["require", &square(name, def)]).any(), "e-17");
    }
    let d = s.ink(["require", &square("one.ink", "(def s (get (read-json \"numbers.json\") \"one\"))")]).any();
    assert!(verdict(&d["requirements"][0]) == "fails" && verdict(&d["requirements"][1]) == "holds", "{}", pretty(&d));
    let param = s.model("param.ink", &format!("(import \"std\")\n(param s 1)\n{SQUARE}"));
    for v in ["s=1e-170", "s=1e-170:1e-170"] {
        outside(&s.ink(["require", &param, "--param", v]).any(), "e-170");
    }
    let scaled = s.model(
        "scaled.ink",
        "(import \"std\")
(def s (* 1e-85 1e-85))
(def tiny (polygon (vec (vec 0 0) (vec s 0) (vec s s) (vec 0 s))))
(def f (max (scale tiny (/ 1 s)) (slab-z -1 1)))
(require outside (disjoint (probe 0.5 0.5 0) f))
(require inside (subset (probe 0.5 0.5 0) f))
(require empty (empty f))",
    );
    outside(&s.ink(["require", &scaled]).any(), "1e-170");
    let band = s.model("band.ink", "(param s 0 (tol (* 1e60 1e60) (* 2 1e60 1e60)))\n(require positive (value s > 0))");
    outside(&s.ink(["require", &band]).any(), "e119");
    let plain = s.model("plain.ink", "(param s 1)\n(require positive (value s > 0))");
    outside(&s.ink(["require", &plain, "--param", "s=1e-170"]).any(), "param 's' is 1e-170");
    outside(&s.ink(["require", &plain, "--param", "s=1e-170:1"]).any(), "param 's' ranges to 1e-170");
    assert!(verdict(&s.ink(["require", &plain, "--param", "s=1e-90:2e-90"]).any()["requirements"][0]) == "holds");
    let norm = s.model("norm.ink", "(import \"std\")\n(require five (value (norm2-up 3 4) >= 5))");
    assert!(verdict(&s.ink(["require", &norm]).any()["requirements"][0]) == "holds");
    let mut srv = Server::start(ROOT, &s, &[]);
    let (err, c) = srv.answer(2, json!({"command": "require", "file": param, "options": {"param": ["s=1e-170"]}}));
    assert!(!err, "{}", pretty(&c));
    outside(&c, "e-170");
}

#[test]
fn a_tiny_or_huge_value_claim_is_decided_in_range_and_says_why_outside() {
    let s = Scratch::new("range-value-claims");
    let ask = |claim: &str| s.ink(["require", &s.model("claim.ink", &format!("(require x (value {claim}))"))]).any();
    for claim in ["1e-100N > -1e9N", "-1e-100N < 1e100N", "1e100N > 1e-100N", "(* 1e-99N 1e-99 1e-99) > 0N", "(* 1e99N 1e99 1e99) > -1e-100N"] {
        let d = ask(claim);
        assert!(verdict(&d["requirements"][0]) == "holds", "{claim}: {}", pretty(&d));
    }
    for (claim, what) in [
        ("1e-200N > -1e9N", "the number 1e-200"),
        ("1e-300N > -1e9N", "the number 1e-300"),
        ("5e-324N > -1e9N", "the number 5e-324"),
        ("1e300N > -1e-9N", "the number 1e300"),
        ("(* 1e-99N 1e-99 1e-99 1e-99) > -1e9N", "an underflow"),
        ("(* 1e99N 1e99 1e99 1e99) > 0N", "an overflow"),
    ] {
        outside(&ask(claim), what);
    }
}

#[test]
fn every_command_that_proves_refuses_outside_the_range() {
    let s = Scratch::new("range-commands");
    let far = |name: &str, at: &str| s.model(name, &format!("(import \"std\")\n(body a (shape (sphere 1)))\n(body b (shape (move (sphere 1) {at} 0 0)))"));
    let (f, near) = (far("far.ink", "1e12"), far("near.ink", "100"));
    for cmd in [vec!["distance", f.as_str(), "--a", "a", "--b", "b"], vec!["bounds", f.as_str()]] {
        let d = s.ink(&cmd).err();
        assert!(d["error"]["message"].as_str().is_some_and(|m| m.contains("a coordinate 1")), "{cmd:?}: {}", pretty(&d));
    }
    let d = s.ink(["distance", &near, "--a", "a", "--b", "b"]).ok();
    let (lo, hi) = (d["distance"]["lower_proven"].as_f64().unwrap(), d["distance"]["upper_witness"].as_f64().unwrap());
    assert!(lo <= 98.0 && 98.0 <= hi, "{}", pretty(&d));
    let b = s.ink(["bounds", &near]).ok();
    let t = b["targets"].as_array().unwrap().iter().find(|t| t["target"] == "b").unwrap();
    assert!(t["min"][0].as_f64().unwrap() <= 99.0 && t["max"][0].as_f64().unwrap() >= 101.0, "{}", pretty(&b));
    let pair = |name: &str, head: &str, at: &str| {
        s.model(
            name,
            &format!(
                "(import \"std\")\n{head}\n(body ball (shape (sphere 1)))\n(assembly root (instance a ball (at (move {at} 0 0))) (instance b ball (at (move (+ {at} 5) 0 0))))"
            ),
        )
    };
    for (m, what) in [(pair("tiny.ink", "(def metadata 1e-200)", "0"), "1e-200"), (pair("far-pair.ink", "", "1e12"), "a coordinate 1")] {
        let d = s.ink(["interfere", &m]).err();
        assert!(d["error"]["message"].as_str().is_some_and(|e| e.contains(what)), "{what}: {}", pretty(&d));
    }
    let apart = pair("apart.ink", "", "0");
    let d = s.ink(["interfere", &apart, "--res", "0.001"]).ok();
    assert!(d["pairs_apart_by_bounding_boxes"] == 1, "{}", pretty(&d));
    let d = s.ink(["interfere", &apart, "--res", "1e-7"]).err();
    assert!(d["error"]["message"].as_str().is_some_and(|e| e.contains("a length of 1e-7")), "{}", pretty(&d));
    let r = s.model("range.ink", "(import \"std\")\n(require r (range x -2 2 (box 2 2 2)))");
    outside(&s.ink(["require", &r, "--res", "1e-7"]).any(), "a length of 1e-7");
}

#[test]
fn a_value_computed_from_params_or_t_is_judged_where_floats_lose_it() {
    let s = Scratch::new("range-computed");
    let ask = |name: &str, src: &str, extra: &[&str]| {
        let m = s.model(name, src);
        s.ink(["require", m.as_str()].into_iter().chain(extra.iter().copied())).any()
    };
    let holds = |d: &Value| d["requirements"].as_array().is_some_and(|a| !a.is_empty() && a.iter().all(|c| verdict(c) == "holds"));
    for head in ["(def p 1e-85)", "(param p 1e-85)", "(param p 1e85)", "(param p 1e-85 (tol 0 1e-86))"] {
        let d = ask("square.ink", &format!("{head}\n(require positive (value (* p p) > 0))"), &[]);
        assert!(holds(&d), "{head}: {}", pretty(&d));
    }
    for head in ["(def p 1e-85)", "(param p 1e-85)"] {
        outside(&ask("fourth.ink", &format!("{head}\n(require positive (value (* p p p p) > 0))"), &[]), "outside ink's range");
    }
    for span in ["1e-85s 2e-85s", "1e85s 2e85s"] {
        let d = ask("t-square.ink", &format!("(t-span {span})\n(require positive (value (* (/ t 1s) (/ t 1s)) > 0))"), &[]);
        assert!(holds(&d), "{span}: {}", pretty(&d));
    }
    outside(&ask("t-tiny.ink", "(t-span 1e-170s 2e-170s)\n(require positive (value t > 0s))", &[]), "1e-170");
    outside(&ask("moment.ink", "(require positive (value t > 0s))", &["--t", "1e-170"]), "the moment 1e-170");
    for p in ["1e85", "p"] {
        let d = ask("std.ink", &format!("(import \"std\")\n(param p 1e85)\n(require positive (value (distance (vec {p} 0) (vec 0 0)) > 0))"), &[]);
        assert!(holds(&d), "{p}: {}", pretty(&d));
    }
    let axis = "(import \"std\")\n(param axis 1e-81)\n(t-span 0 1s)\n(body a (shape (move (sphere 1) 100 0 0)))\n(body b (shape (move (sphere 1) 123.5 0 0)))
(assembly root (instance a a (at (axes (origin 0 0 0) (x (* 1.8 axis axis) 0 0) (z 0 0 1)) (move (* 0.1 (/ t 1s)) 0 0))) (instance b b))
(require apart (disjoint (shape-of root/a) (shape-of root/b)))";
    assert!(holds(&ask("axis.ink", axis, &[])));
}

#[test]
fn a_clearance_checks_what_chose_its_distance_at_one_moment_and_over_motion() {
    let s = Scratch::new("range-clearance");
    let m = s.model(
        "gap.ink",
        r#"(import "std")
(param p 1e-85)
(t-span 0 1s)
(body b (shape (box 1 1 1)))
(assembly root (instance post b) (instance tip b (at (move (+ 5 (/ t 1s)) 0 0))))
(require gap (clearance (shape-of root/post) (shape-of root/tip) (select (neg (* p p p p)) 10 1)))"#,
    );
    // The gap is 4..5 mm. A nonzero p requires 10 mm, even if p^4 rounds to zero.
    for extra in [vec!["--t", "0.5"], vec![]] {
        let ask = |args: &[&str]| s.ink(["require", m.as_str()].into_iter().chain(extra.iter().chain(args).copied())).any();
        outside(&ask(&[]), "an underflow");
        for (p, expected) in [("p=1", "fails"), ("p=0", "holds")] {
            let d = ask(&["--param", p]);
            assert_eq!(verdict(&d["requirements"][0]), expected, "{p}: {}", pretty(&d));
        }
    }
}

#[test]
fn a_witness_shows_its_value_within_what_is_proven_there() {
    let s = Scratch::new("range-witness");
    let ask = |name: &str, claim: &str| {
        let m = s.model(name, &format!("(import \"std\")\n(param p 1.7 (tol -0.125 0.125))\n(require c (value (mod p 0.1) {claim}))\n"));
        s.ink(["require", m.as_str()]).any()
    };
    let d = ask("big.ink", "> 0.2");
    let r = &d["requirements"][0];
    let (v, b) = (r["value"].as_f64().unwrap(), r["value_bounds"].as_array().unwrap());
    let (lo, hi) = (b[0].as_f64().unwrap(), b[1].as_f64().unwrap());
    assert!(
        r["status"] == "fails" && r["params"]["p"] == 1.7 && v == -2.220446049250313e-16 && lo > -1e-15 && hi > 0.0999 && hi <= 0.2 && (lo..=hi).contains(&v),
        "{}",
        pretty(&d)
    );
    let d = ask("neg.ink", "< 0");
    let r = &d["requirements"][0];
    let v = r["value"].as_f64().unwrap();
    assert!(r["status"] == "fails" && r["params"]["p"] != 1.7 && v > 0.0, "{}", pretty(&d));
}

#[test]
fn stds_own_numbers_lend_no_exemption() {
    let s = Scratch::new("range-owned");
    let m = s.model(
        "owned.ink",
        "(import \"std\")
(def s (* (* (norm2-up 0 0) 1e100) 1e54))
(require positive (value s > 0))
(def f (scale (box s s s) (/ 1 s)))
(require inside (subset (probe 0 0 0) f))
(require outside (disjoint (probe 1 0 0) f))
(require empty (empty f))",
    );
    outside(&s.ink(["require", &m]).any(), "outside ink's range");
}

#[test]
fn a_moving_probe_reads_its_fixed_coordinates_as_space() {
    let s = Scratch::new("range-probe");
    let ask = |name: &str, src: &str| statuses(&s.ink(["require", &s.model(name, src)]).any());
    let claims = "(require inside (subset (probe t p 0) f))\n(require outside (disjoint (probe t p 0) f))";
    for (name, outside, src) in [
        ("cancel.ink", true, "(param p 0.5)\n(def f (- (- (+ 1e16 y) 1e16) 0.25))"),
        ("tiny.ink", true, "(param p 2)\n(def s (* 1e-100 1e-100))\n(def f (- (/ (sqrt (square (* s y))) s) 1))"),
        ("cancel-bounded.ink", true, "(t-span 0 1s)\n(param p 0.5)\n(def f (max (- (- (+ 1e16 y) 1e16) 0.25) (box 10 10 10)))"),
        ("tiny-bounded.ink", true, "(t-span 0 1s)\n(param p 2)\n(def s (* 1e-100 1e-100))\n(def f (max (- (/ (sqrt (square (* s y))) s) 1) (box 10 10 10)))"),
        ("huge-bounded.ink", false, "(t-span 0 1s)\n(param p 0.5)\n(def s (* 1e100 1e100))\n(def f (max (- (/ (sqrt (square (* s y))) s) 1) (box 10 10 10)))"),
        ("computed-cancel.ink", true, "(t-span 0 1s)\n(param p 0.5)\n(def s (* 1e100 1e100))\n(def f (max (- (- (+ s y) s) 0.25) (box 10 10 10)))"),
    ] {
        let v = ask(name, &format!("(import \"std\")\n{src}\n{claims}"));
        let (wrong_in, wrong_out) = if outside { ("holds", "fails") } else { ("fails", "holds") };
        assert!(v["inside"] != wrong_in && v["outside"] != wrong_out, "{name}: {v:?}");
    }
    let v = ask("literal-cancel.ink", &format!("(import \"std\")\n(t-span 0 1s)\n(param p 0.5)\n(def f (max (- (- (+ 1e200 y) 1e200) 0.25) (box 10 10 10)))\n{claims}"));
    assert!(v["inside"] == "unknown" && v["outside"] == "unknown", "{v:?}");
    let v = ask("ordinary.ink", &format!("(import \"std\")\n(t-span 0 1s)\n(param p 0.5)\n(def f (max (- y 0.25) (box 10 10 10)))\n{claims}"));
    assert!(v["inside"] == "fails" && v["outside"] == "holds", "{v:?}");
    outside(&s.ink(["require", &s.model("overflow.ink", "(param p 1e100)\n(require positive (value (/ (* p p p p) (* p p p p)) > 0))")]).any(), "outside ink's range");
}

#[test]
fn a_value_floats_cannot_carry_says_why_however_it_is_reached() {
    let s = Scratch::new("range-nonfinite");
    let ask = |name: &str, src: &str, extra: &[&str]| {
        let m = s.model(name, src);
        s.ink(["require", m.as_str()].into_iter().chain(extra.iter().copied())).any()
    };
    let gap = "(value (- (exp (+ 1000 (/ t 1s))) (exp (+ 1001 (/ t 1s)))) > 0)";
    for (name, src, extra, what) in [
        ("moment.ink", format!("(require x {gap})"), vec!["--t", "1"], "an overflow"),
        ("before.ink", format!("(require x {gap})"), vec!["--t", "-2000"], "an underflow"),
        ("span.ink", format!("(t-span 0s 1s)\n(require x {gap})"), vec![], "an overflow"),
        ("band.ink", "(param p 1e-99 (tol -1e-100 1e-100))\n(require x (value (* p p p p) > 0))".into(), vec![], "a step of this value reaches"),
        ("cancel.ink", "(require x (value (- (* 1e99 1e99 1e99) (* 1e99 1e99 1e99)) > -1))".into(), vec![], "floats carry this value only to"),
    ] {
        outside(&ask(name, &src, &extra), what);
    }
    for (name, src, t) in [
        ("fine.ink", "(require x (value (- (exp (* 2 (/ t 1s))) (exp (* 3 (/ t 1s)))) < 0))", "1"),
        // At t = 0 the select takes the second branch: its untaken overflowing branch is no reason to refuse,
        // even when the chosen branch reads a ranged parameter.
        ("dead.ink", "(require x (value (select (/ t 1s) (exp (+ 1000 (/ t 1s))) 1) > 0))", "0"),
        ("dead-ranged.ink", "(param p 1 (tol -0.1 0.1))\n(require x (value (select (/ t 1s) (exp (+ 1000 (/ t 1s))) p) > 0))", "0"),
    ] {
        let d = ask(name, src, &["--t", t]);
        assert!(verdict(&d["requirements"][0]) == "holds", "{name}: {}", pretty(&d));
    }
}

#[test]
fn guaranteed_numbers_are_written_exactly() {
    let s = Scratch::new("range-exact");
    let m = s.model("accuracy.ink", "(require tolerant (value 1.00000000002 <= 0) (accuracy 1.00000000004))");
    let d = s.ink(["require", &m]).any();
    assert!(d["requirements"][0]["accuracy"].as_f64() == Some(1.00000000004), "{}", pretty(&d));
    let m = s.model("sampled.ink", "(import \"std\")\n(def sampled (grid-bake (sphere 1) (res 0.2)))\n(body sample (shape sampled))\n(require a (subset (probe 0 0 0) sampled))");
    let c = s.ink(["check", &m]).ok();
    let found = |v: &Value| -> Vec<f64> {
        let mut out = Vec::new();
        let mut stack = vec![v];
        while let Some(v) = stack.pop() {
            match v {
                Value::Object(o) => o.iter().for_each(|(k, x)| if k == "error_bound" { out.extend(x.as_f64()) } else { stack.push(x) }),
                Value::Array(a) => stack.extend(a),
                _ => {}
            }
        }
        out
    };
    let bounds = found(&c);
    assert!(!bounds.is_empty() && bounds.iter().all(|&b| b > 0.1732051429), "{bounds:?}: {}", pretty(&c));
}

#[test]
fn interfere_judges_the_span_asked_and_its_contact_zones() {
    let s = Scratch::new("range-interfere-guard");
    let slow = s.model(
        "time-range-guard.ink",
        "(import \"std\")\n(body ball (shape (sphere 1)))\n(assembly root (instance a ball) (instance b ball (at (move (+ 5 (* 1e-100mm/s t)) 0 0))))\n",
    );
    let zone = "(import \"std\")\n(param u 1e-100)\n(body block (shape (box 10 10 10)))\n(assembly root (instance a block)";
    let underflow_zone = s.model("underflow-zone.ink", &format!("{zone} (instance b block (at (move 7 0 0))) (contact a b (move (box 40 40 40) (* u u u u) 0 0)))\n"));
    let underflow_body = s.model("underflow-body.ink", &format!("{zone} (instance b block (at (move (+ 7 (* u u u u)) 0 0))) (contact a b (box 40 40 40)))\n"));
    let in_range = s.model("in-range-zone.ink", &format!("{zone} (instance b block (at (move 7 0 0))) (contact a b (move (box 40 40 40) (* u 1e50) 0 0)))\n"));
    let refused: [(&str, Vec<&str>, &str); 5] = [
        ("an end of --t-span above 1e100", vec!["--t-span", "0:1e101"], "the moment 1e101 s is outside ink's range"),
        ("an end of --t-span below 1e-100", vec!["--t-span", "0:1e-170"], "the moment 1e-170 s is outside ink's range"),
        ("--t above 1e100", vec!["--t", "1e101"], "the moment 1e101 s is outside ink's range"),
        ("a zone's underflow", vec![], "an underflow"),
        ("a placement's underflow", vec![], "an underflow"),
    ];
    let files = [&slow, &slow, &slow, &underflow_zone, &underflow_body];
    let mut srv = Server::start(ROOT, &s, &[]);
    for (id, ((what, args, why), file)) in refused.iter().zip(files).enumerate() {
        let mut cli = vec!["interfere", file.as_str()];
        cli.extend(args);
        let e = s.ink(&cli).err();
        assert!(e["error"]["message"].as_str().is_some_and(|m| m.contains(why)), "{what}: {}", pretty(&e));
        let options: serde_json::Map<String, Value> = args.chunks(2).map(|kv| (kv[0].trim_start_matches("--").to_string(), json!(kv[1]))).collect();
        let (err, c) = srv.call(id as u64 + 1, json!({"command": "interfere", "file": file, "options": options}));
        let t = c[0]["text"].as_str().unwrap_or_default();
        assert!(err && t.contains(why), "{what}, over MCP: {t}");
    }
    let d = s.ink(["interfere", &slow, "--t-span", "0:1"]).ok();
    assert!(d["pairs_apart_by_bounding_boxes"] == 1, "{}", pretty(&d));
    let d = s.ink(["interfere", &in_range]).ok();
    assert!(d["overlapping_pairs"] == 0 && d["pairs"][0]["status"] == "holds" && d["pairs"][0]["accuracy"] == 0.001, "{}", pretty(&d));
}

#[test]
fn a_tie_that_is_no_sum_of_its_ranges_is_not_settled_by_floats() {
    let s = Scratch::new("tie-no-sum");
    let f = s.model(
        "tie.ink",
        "(param w 4.9 (tol -1.2 0))\n(param e 0.3)\n(t-span 0 (+ 0.1s 0.2s))\n(require a (value (square (* 0.5 w)) > 3.4225))\n\
         (require b (value e >= 0.3000000000000000000000000000000000000000000001))\n(require c (value (square (/ t 1s)) <= 0.09))",
    );
    let d = s.ink(["require", &f]).any();
    let said: Vec<_> = d["requirements"].as_array().unwrap().iter().map(|r| verdict(r).to_string()).collect();
    assert_eq!(said, ["fails", "fails", "holds"], "{}", pretty(&d));

    assert_eq!(d["requirements"][0]["value"], 3.4225);
    assert!(d["requirements"][1]["claim"].as_str().unwrap().ends_with("0001)"));

    // Different decimals on opposite sides of a limit can round to the same float.
    let below = "0.2999999999999999999999999999999999999999999999";
    let above = "0.3000000000000000000000000000000000000000000001";
    let claims = format!(
        "(param e 0.3)
        (require a (value e > {below})) (require b (value e <= {below}))
        (require c (value e < {above})) (require d (value e >= {above}))
        (require e (value {below} < {above})) (require f (value {above} <= {below}))"
    );
    let file = s.model("long.ink", &claims);
    let d = s.ink(["require", &file]).any();
    assert_eq!(d["requirements"].as_array().unwrap().iter().map(verdict).collect::<Vec<_>>(), ["holds", "fails", "holds", "fails", "holds", "fails"], "{}", pretty(&d));

    let file = s.model(
        "bound.ink",
        &format!(
            "(param limit {above}mm)
        (require a (value 0.3mm >= limit)) (require b (value limit > 0.0003m))"
        ),
    );
    let d = s.ink(["require", &file]).any();
    assert_eq!(d["requirements"].as_array().unwrap().iter().map(verdict).collect::<Vec<_>>(), ["fails", "holds"], "{}", pretty(&d));
    let d = s.ink(["require", &file, "--param", &format!("limit={below}mm")]).any();
    assert_eq!(d["requirements"].as_array().unwrap().iter().map(verdict).collect::<Vec<_>>(), ["holds", "fails"], "{}", pretty(&d));

    let file = s.model("override.ink", "(param p 1) (require c (value p >= 1))");
    let d = s.ink(["require", &file, "--param", "p=0.99999999999999999"]).any();
    assert_eq!(verdict(&d["requirements"][0]), "fails");
    for tol in ["", "(tol 0 1)"] {
        let file = s.model(
            "square.ink",
            &format!(
                "(param p 0.99999999999999999999999999999999999999999999 {tol})
            (require a (value (square p) >= 1)) (require b (value (square p) > 0.99999999999999999999999999999999999999999997))
            (require c (value 0.3 >= (+ {above} 0)))"
            ),
        );
        let d = s.ink(["require", &file]).any();
        assert_eq!(d["requirements"].as_array().unwrap().iter().map(verdict).collect::<Vec<_>>(), ["fails", "holds", "fails"], "{}", pretty(&d));
    }

    let file = s.model(
        "sine.ink",
        "(param a 30deg (tol 0 1deg))
        (require a (value (sin a) > 0.5)) (require b (value (sin a) >= 0.5))
        (require c (value (sin a) > 0.49)) (require d (value (sin a) > 0.51))",
    );
    let d = s.ink(["require", &file]).any();
    assert_eq!(d["requirements"].as_array().unwrap().iter().map(verdict).collect::<Vec<_>>(), ["unknown", "unknown", "holds", "fails"], "{}", pretty(&d));

    for (w, tol, t) in [("4.9mm", "-1.2mm", "(+ 100ms 0.2s)"), ("0.0049m", "-0.0012m", "300ms")] {
        let file = s.model(
            "ends.ink",
            &format!(
                "(param w {w} (tol {tol} 0)) (param h 1 (tol 0 0.1)) (t-span 0 {t})
            (def half (/ w 2mm)) (def area (square half)) (def elapsed (square (/ t 1s)))
            (require a (value area > 3.42249999999999999)) (require b (value area > 3.4225))
            (require c (value area >= 3.4225)) (require d (value area >= 3.42250000000000001))
            (require e (value elapsed <= 0.089999999999999999)) (require f (value elapsed < 0.09))
            (require g (value elapsed <= 0.09)) (require h (value elapsed < 0.090000000000000001))
            (require i (value (* half h) > 1.85)) (require j (value (* half h) >= 1.85))
            (require k (value (square (neg half)) >= 3.4225))
            (require l (value (* half (- 4 half)) > 3))"
            ),
        );
        let d = s.ink(["require", &file]).any();
        let said: Vec<_> = d["requirements"].as_array().unwrap().iter().map(verdict).collect();
        assert_eq!(said, ["holds", "fails", "holds", "fails", "fails", "fails", "holds", "holds", "fails", "holds", "holds", "holds"], "{}", pretty(&d));
    }
}

#[test]
fn a_given_number_is_the_decimal_written_wherever_it_is_given() {
    let s = Scratch::new("equal");
    let ask = |name: &str, model: &str, given: &[&str]| {
        let f = s.model(&format!("{name}.ink"), model);
        let mut args = vec!["require", &f];
        given.iter().for_each(|g| args.extend(["--param", g]));
        let d = s.ink(args).any();
        d["requirements"].as_array().unwrap().iter().map(|r| verdict(r).to_string()).collect::<Vec<_>>()
    };
    // The worst of each is exactly the limit: no more than it, and no less.
    let tie = "(require c (value (- room 2) > 0.1))\n(require d (value (- room 2) >= 0.1))";
    for (name, room, given) in [
        ("default", "2.1", &[][..]),
        ("tolerance", "2.2 (tol -0.1 0.1)", &[]),
        ("one", "2", &["room=2.1"]),
        ("unit", "2", &["room=2.1mm"]),
        ("metre", "2", &["room=0.0021m"]),
        ("range", "2", &["room=2.1:2.3"]),
    ] {
        assert_eq!(ask(name, &format!("(param room {room})\n{tie}"), given), ["fails", "holds"], "{name}");
    }
    assert_eq!(ask("ranged", "(def room (ranged 2.1 2.3))\n(require c (value (- room 2) > 0.1))\n(require d (value (- room 2) >= 0.1))", &[]), ["fails", "holds"]);
    // An end worked out of what no fraction carries is no decimal anyone wrote.
    for end in ["(def b (ranged (cos 60deg) 2 1))\n(require c (value (+ b 0.1) > 0.6))", "(param b 1 (tol (neg (sqrt 0.49)) 1))\n(require c (value (+ b 0.1) > 0.4))"] {
        assert_ne!(ask("worked-end", end, &[]), ["holds"], "{end}");
    }
    // A limit met exactly on paper is met: 100 mm bought where 100 mm is asked, on either side of the claim.
    let shop = "(param bought 100mm)\n(param asked 100mm)\n(param cut 100 (tol 0 0.5))\n(require a (value bought >= asked))\n(require b (value cut >= 100))\n(require c (value (- 100.3 0.3) >= asked))\n(require d (value bought > asked))";
    for given in [&[][..], &["bought=100"], &["bought=100mm"], &["bought=100:101"]] {
        assert_eq!(ask("shop", shop, given), ["holds", "holds", "holds", "fails"], "{given:?}");
    }
    let wall = "(def least 1.2)\n(param wall 1.2)\n(require a (value least > wall))\n(require b (value least >= wall))\n(require c (value 0.527 < 0.527))";
    assert_eq!(ask("wall", wall, &[]), ["fails", "holds", "fails"]);
    // A stack that closes to nothing at its worst.
    let stack = "(param pin 2 (tol 0 0.05)) (param slot 8.55 (tol 0 0.05))\n(def gap (- slot 3.5 pin 1 2))\n(require c (value gap > 0))\n(require d (value gap >= 0))\n(require e (value (min gap (- 9 pin)) > 0))";
    let stack = ask("stack", stack, &[]);
    assert!(stack[0] == "fails" && stack[1] != "fails" && stack[2] == "fails", "{stack:?}");
    // What is no sum of them is bounded wide enough to hold the ends as written.
    let area = ask("area", "(param w 2.2 (tol -0.1 0.1)) (param h 1 (tol 0 0.1))\n(require c (value (* w h) > 2.1))\n(require d (value (* w h) > 2.09))", &[]);
    assert_ne!(area[0], "holds");
    assert_eq!(area[1], "holds");
    let moving = "(t-span 0 1s) (param room 2.2 (tol -0.1 0.1))\n(require c (value (- (+ room (/ t 1s)) 2) > 0.1))\n(require d (value (- (+ room (/ t 1s)) 2) > 0.09))";
    let moving = ask("moving", moving, &[]);
    assert_ne!(moving[0], "holds");
    assert_eq!(moving[1], "holds");
    // Beside t a number written is no float either, nor is the end of the motion.
    let timed = "(t-span 0 0.3s)\n(require a (value (- 0.4 (/ t 1s)) > 0.1))\n(require b (value (- 0.4 (/ t 1s)) >= 0.1))\n(require c (value (- 0.4 (square (/ t 1s))) > 0.31))\n(require d (value (- 0.4 (square (/ t 1s))) > 0.3))";
    let timed = ask("timed", timed, &[]);
    assert!(timed[0] == "fails" && timed[1] == "holds" && timed[2] != "holds" && timed[3] == "holds", "{timed:?}");
    let clean = "(t-span 0 1s)\n(def u (/ t 1s))\n(require a (value (- 0.38 (* 0.83 u)) > -0.45))\n(require b (value (- 8.7 (* 0.8 u)) >= 7.9))";
    let clean = ask("clean", clean, &[]);
    assert_eq!(clean, ["fails", "holds"]);
    // Beside t a number is the one written, whatever else has its float: a sum of three that floats round, a limit with
    // more digits than a float holds, a value that reads t and never changes.
    let beside = "(t-span 0.1s 9.4s)\n(def u (/ t 1s))\n(def low (+ (* 0.3 4.88) (* -2 0.8)))\n(require a (value (+ low u) >= -0.036))\n\
                  (require b (value (+ low u) > -0.036))\n(require c (value (+ 7.9 u) >= 8))\n(require d (value (+ 7.9 u) >= 8.00000000000000008))\n\
                  (require e (value (min (- 20 u) 4.28) >= 4.2800000000000000428))";
    let beside = ask("beside", beside, &[]);
    assert!(beside[..4] == ["holds", "fails", "holds", "fails"] && beside[4] != "holds", "{beside:?}");
    // An end of the motion that is worked out, a derivative's factor, and what stays when t cancels.
    let worked = |end: &str, claims: &str| ask("worked", &format!("(param p 1.1)\n(param d (/ 1s 3))\n(t-span 0 {end})\n(def u (/ t 1s))\n{claims}"), &[]);
    let third = "(require a (value (* 3 u) < 1))\n(require b (value (* 3 u) <= 1))";
    assert_eq!(worked("(/ 1s 3)", third), ["fails", "holds"]);
    assert_eq!(worked("d", third), ["fails", "holds"]);
    assert_eq!(worked("(+ 0.1s 0.2s)", "(require a (value u < 0.3))\n(require b (value u <= 0.3))"), ["fails", "holds"]);
    let factor = "(require a (value (diff (* p 3 u) t) > 3.3))\n(require b (value (diff (* p 3 u) t) >= 3.3))\n(require c (value (+ (* 0.6 6) (* 0 u)) < 3.6))\n(require d (value (select (- u 2) (* 0.6 6) 1) >= 3.6))\n(require e (value (diff (* 1.1 (* 3 u)) t) > 3.3))\n(require f (value (diff (* 1.1 (* 3 u)) t) <= 3.3))";
    assert_eq!(worked("1s", factor), ["fails", "holds", "fails", "holds", "fails", "holds"]);
    // What no fraction carries, at one point: neither proven where it is a tie.
    let point = "(param a 30deg)\n(param b 2)\n(param c 2.7)\n(require a (value (sin a) > 0.5))\n(require b (value (sin a) >= 0.5))\n(require c (value (square (sqrt b)) > 2))\n(require d (value (* 8 (pow c 3)) > 157.464))\n(require e (value (sin a) > 0.49))";
    assert_eq!(ask("point", point, &[]), ["unknown", "unknown", "unknown", "fails", "holds"]);
    // A moment asked is the decimal asked.
    let at = s.model("at.ink", "(t-span 0 1s)\n(require a (value (* 3 (/ t 1s)) > 0.3))\n(require b (value (* 3 (/ t 1s)) >= 0.3))\n(require c (value (square (/ t 1s)) > 0.01))");
    let said = s.ink(["require", &at, "--t", "0.1"]).any();
    assert_eq!(said["requirements"].as_array().unwrap().iter().map(verdict).collect::<Vec<_>>(), ["fails", "holds", "fails"]);
    // A joint that stands exactly at its limit is in its limits.
    let joint = "(import \"std\")\n(param opening 19.3)\n(body b (shape (box 1 1 1)))\n(assembly root (instance p b (at) (slide z (/ opening 2)) (limits 9.65 16.65)))\n(require a (value opening > 19))";
    assert_eq!(ask("joint", joint, &[]), ["holds", "holds"]);
}
