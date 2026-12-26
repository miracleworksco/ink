use super::*;

#[test]
fn a_hold_over_subdivided_time_reports_the_intervals_that_decided_it() {
    let s = Scratch::new("motion-subdivided");
    // The absolute value changes slope at the endpoint. Only the last
    // interval needs splitting, so 18 attempts give 17 holding intervals.
    let model = "(t-span 0 1s)\n(def q (/ t 1s))\n(def a (+ q (* 0.25 (abs (- q 1)))))";
    let m = s.model("end.ink", &format!("{model}\n(require end (value a <= 1) (accuracy 1e-12))"));
    let d = s.ink(["require", &m]).ok();
    let a = &rows(&d)[0];
    assert_eq!(a["accuracy"], 1e-12, "{}", pretty(a));
    assert_eq!(a["strength"], "proven to its accuracy");
    assert_eq!(a["covers"]["t"], "every value");
    assert_eq!(a["param_spans"]["t"], json!([0.0, 1.0]));
    assert_eq!(a["motion"], json!({"span": [0.0, 1.0], "how": "t ranged", "intervals": 17}));
    assert!(!has(a, "hint") && !has(a, "value") && d["all_proven"] == true, "{}", pretty(&d));

    let m = s.model(
        "controls.ink",
        &format!("{model}\n(require gap (value a <= 1))\n(require estimated (value (+ (estimate-when 1 (> q -1) \"q above -1\") a) <= 2) (accuracy 1e-12))"),
    );
    let d = s.ink(["require", &m]).any();
    let (gap, estimated) = (&rows(&d)[0], &rows(&d)[1]);
    assert!(verdict(gap) == "unknown" && gap["accuracy"].is_null() && has(&gap["motion"], "loose"), "{}", pretty(gap));
    assert_eq!(estimated["motion"], a["motion"]);
    assert!(verdict(estimated) == "holds estimate" && estimated["strength"] == "estimated" && d["all_proven"] == false, "{}", pretty(estimated));
}

#[test]
fn how_a_claim_held_over_a_motion_is_said_with_its_moment() {
    let s = Scratch::new("motion-held");
    let m = s.model(
        "slide.ink",
        "(import \"std\")\n(t-span 0 1s)\n(body wall (shape (move (box 10 10 10) 55 0 0)))\n(body block (shape (box 10 10 10)))\n\
         (assembly root (instance w wall) (instance b block (at) (slide x (* 45.03mm/s t))))\n\
         (require clear (disjoint (shape-of root/w) (shape-of root/b)) (accuracy 0.1))\n",
    );
    let d = s.ink(["require", &m]).ok();
    let a = &d["requirements"][0];
    let (t, x) = (num(&a["near"]["params"]["t"]), num(&a["near"]["at"][0]));
    assert!(verdict(a) == "holds" && a["held"] == "to the accuracy" && num(&a["near"]["depth"]) > 0.0 && 50.0 < x && x < 5.0 + 45.03 * t, "{}", pretty(&d));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to claims over a motion (t ranged or estimated)")]
fn claims_over_a_motion_are_proven_t_ranged_and_those_no_range_decides_are_estimates() {
    let s = Scratch::new("motion-measured");
    let sub = s.model(
        "subset-span.ink",
        r#"(import "std")
(body ball (shape (move (sphere 4) (* 12 (/ t 1s)) 0 0)))
(require inside (subset (shape-of ball) (- (move (sphere 4) (* 12 (/ t 1s)) 0 0) 0.01)))
"#,
    );
    let a = row(s.ink(["require", &sub, "--res", "0.05", "--t-span", "0:1"]));
    assert!(verdict(&a) == "holds", "{}", pretty(&a));
    let thick = s.model(
        "thick-span.ink",
        r#"(import "std")
(t-span 0 1s)
(body ball (shape (move (sphere 4) (* 12 (/ t 1s)) 0 0)))
(require thick (min-thickness (shape-of ball) > 1) (res 0.25))
(body growing (shape (sphere (+ 4 (/ t 1s)))))
(require growing-thick (min-thickness (shape-of growing) > 1) (res 0.25))
"#,
    );
    let d = s.ink(["require", &thick]).ok();
    let moved = rows(&d).iter().find(|a| a["name"] == "thick").unwrap();
    assert!(moved["status"] == "holds" && moved["accuracy"].is_null() && moved["motion"]["how"] == "rigid", "{}", pretty(moved));
    let grown = rows(&d).iter().find(|a| a["name"] == "growing-thick").unwrap();
    assert!(d["all_yes"] == false && d["all_proven"] == false && grown["status"] == "unknown", "{}", pretty(&d));
    assert!(pretty(grown).contains("not settled between the moments read"), "{}", pretty(grown));
    let ov = s.model(
        "overlaps-span.ink",
        r#"(import "std")
(body a (shape (box 10 10 10)))
(body b (shape (move (box 10 10 10) (* 40 (/ t 1s)) 0 0)))
(body c (shape (move (box 10 10 10) (* (estimate-when 40 (>= t 0s) "nonnegative time") (/ t 1s)) 0 0)))
(require meet (overlaps (shape-of a) (shape-of b)))
(require estimated (overlaps (shape-of a) (shape-of c)))
"#,
    );
    let d = s.ink(["require", &ov, "--t-span", "0:0.2"]).ok();
    let (meet, estimated) = (&rows(&d)[0], &rows(&d)[1]);
    assert!(verdict(meet) == "holds" && meet["accuracy"] == 0.05 && meet["covers"]["t"] == "every value", "{}", pretty(meet));
    assert!(verdict(estimated) == "holds estimate" && estimated["covers"]["t"] == "every value", "{}", pretty(estimated));
    let out = s.model(
        "slide-out.ink",
        r#"(import "std")
(body box (shape (box 10 10 10)))
(body ball (shape (sphere 1)))
(assembly root (instance c box (at (move 0 0 0))) (instance s ball (at (move 0 0 0)) (slide x (* 8mm/s t))))
(require inside (subset (shape-of root/s) (shape-of root/c)))
"#,
    );
    let a = row(s.ink(["require", &out, "--t-span", "0:1"]));
    assert!(a["status"] == "fails" && a["accuracy"] == 0.05 && num(&a["t"]) > 0.5 && num(&a["t"]) <= 1.0, "{}", pretty(&a));
    let a = row(s.ink(["require", &out, "--t-span", "0:0.3"]));
    assert!(a["status"] == "holds" && a["accuracy"] == 0.05, "{}", pretty(&a));
}

#[test]
fn value_claims_speed_limits_and_relation_claims_hold_to_their_accuracy_and_are_unknown_without() {
    let s = Scratch::new("motion-value-accuracy");
    let wave = "(* 10 (sin (* 6.283185307179586 (/ t 1s))))";
    let turn = "(turn z (* 10 (* 0.15915494309189535 (- 1 (cos (* 6.283185307179586 (/ t 1s)))))))";
    let tv = s.model(
        "value-accuracy.ink",
        &format!(
            r#"(import "std")
(t-span 0 1s)
(param p 1 (tol 0 1))
(body ball (shape (sphere 1)))
(assembly exact (instance w ball (at (move 0 0 0)) {turn} (speed-limits -10deg/s 10deg/s)))
(assembly tolerant (instance w ball (at (move 0 0 0)) {turn} (speed-limits -10deg/s 10deg/s (accuracy 0.01deg/s))))
(assembly related (instance a ball (at (move 0 0 0))) (instance b ball (at (move 5 0 0)))
  (relate a b (lambda (fa fb sa sb) (relation demo (claim swing {wave} -10 10) (claim swing-to {wave} -10 10 (accuracy 0.01))))))
(require exact (value {wave} < 10))
(require to-0.01 (value {wave} < 10) (accuracy 0.01))
(require past-0.01 (value {wave} < 9.95) (accuracy 0.01))
(require ranged-exact (value (* p (- 2 p)) <= 1))
(require ranged (value (* p (- 2 p)) <= 1) (accuracy 0.001))
"#
        ),
    );
    let d = s.ink(["require", &tv]).ok();
    let opt = |v: &Value| v.as_f64().map_or("-".to_string(), |x| x.to_string());
    let got: std::collections::BTreeMap<String, String> = rows(&d)
        .iter()
        .map(|a| (a["name"].as_str().unwrap().to_string(), format!("{} {} {}", a["status"].as_str().unwrap(), opt(&a["accuracy"]), opt(&a["accuracy_asked"]))))
        .collect();
    let want: std::collections::BTreeMap<String, String> = [
        ("speed-limits:exact/w", "unknown - -"),
        ("speed-limits:tolerant/w", "holds 0.01 -"),
        ("relate:related/a~b/swing", "unknown - -"),
        ("relate:related/a~b/swing-to", "holds 0.01 -"),
        ("exact", "unknown - -"),
        ("to-0.01", "holds 0.01 -"),
        ("past-0.01", "fails 0.01 -"),
        ("ranged-exact", "unknown - 0"),
        ("ranged", "holds 0.001 -"),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .into();
    assert_eq!(got, want, "{}", pretty(&d));
    let past = rows(&d).iter().find(|a| a["name"] == "past-0.01").unwrap();
    assert!(num(&past["value"]) >= 9.96 && num(&past["t"]) > 0.2 && num(&past["t"]) < 0.3, "{}", pretty(past));
    assert!(d["all_yes"] == false && d["all_proven"] == false && d["counts"] == json!({"yes": 4, "no": 1, "not settled": 4}), "{}", pretty(&d["counts"]));
}

#[test]
fn a_values_accuracy_is_the_models_own_and_a_volumes_its_bounds() {
    let s = Scratch::new("motion-accuracy");
    let vu = s.model(
        "volume-accuracy.ink",
        r#"(import "std")
(body b (shape (box 10 10 10)))
(require vol (volume (shape-of b) > 999) (accuracy 1mm3))
(require v (value 2 < 3) (accuracy 0.1))
"#,
    );
    let a: std::collections::BTreeMap<String, Value> = rows(&s.ink(["require", &vu]).ok()).iter().map(|x| (x["name"].as_str().unwrap().to_string(), x.clone())).collect();
    assert!(a["v"]["accuracy"] == 0.1 && a["vol"]["accuracy"] == 1.0 && a["vol"]["status"] == "holds", "{}\n{}", pretty(&a["v"]), pretty(&a["vol"]));
}

#[test]
fn interfere_counts_the_pairs_holding_as_estimates() {
    let s = Scratch::new("motion-swing-bob");
    let swing = s.model(
        "swing-bob.ink",
        r#"(import "std")
(t-span 0 1s)
(body bob (shape (move (box 4 4 4) (+ 300 (* 0.5 (sin (* 720 (/ t 1s))))) 0 0)))
(body post (shape (move (cylinder-z 1 20) 0 300 0)))
(assembly root (instance arm bob (at (rot-z (* 130 (/ t 1s))))) (instance post post))
"#,
    );
    let d = s.ink(["interfere", &swing]).ok();
    assert!(d["overlapping_pairs"] == 1 && d.get("holding_pairs_estimated").is_none() && verdicts(&d) == ["fails"], "{}", pretty(&d));
    assert!((0.66..0.72).contains(&num(&rows(&d)[0]["t"])), "{}", pretty(&d));
}

#[test]
fn a_ball_whose_field_reads_t_is_checked_against_a_clearance_t_ranged() {
    let s = Scratch::new("motion-sweep");
    for (gap, want) in [(4, "fails"), (6, "holds")] {
        let sw = s.model(
            &format!("sweep-{gap}.ink"),
            &format!(
                r#"(import "std")
(body ball (shape (move (sphere 2) (* 100 (- (/ t 1s) 0.5)) 0 0)))
(body post (shape (move (cylinder-z 1 10) 23 {gap} 0)))
(assembly root (instance ball ball) (instance post post))
(require clear (clearance (shape-of root/ball) (shape-of root/post) 2))
"#
            ),
        );
        let a = row(s.ink(["require", &sw, "--t-span", "0:1", "--res", "0.05"]));
        let at = if want == "fails" { a["t"].as_f64().unwrap_or(0.73) } else { 0.73 };
        assert!(verdict(&a) == want && (at - 0.73).abs() < 0.05, "gap {gap}: {}", pretty(&a));
    }
}

#[test]
fn an_answer_over_a_motion_is_the_same_on_any_threads() {
    let s = Scratch::new("motion-discs");
    // The vertical overlap grows from 0.2 / sqrt(2) - 0.05 to 0.15 mm.
    // A 0.1 mm diameter witness cannot fit at the first moment.
    let discs = s.model(
        "discs.ink",
        r#"(import "std")
(t-span 0.125s 0.25s)
(body off (shape (move (cylinder-z 10 4) 0.2 0 0)))
(body bump (shape (move (box 2 0.2 4) 0 10.15 0)))
(assembly root (instance f off (at (rot-z (* 360 (/ t 1s))))) (instance b bump))
(require off (disjoint (shape-of root/f) (shape-of root/b)))
"#,
    );
    let answer = |threads: &str| {
        let a = row(s.ink(["require", &discs]).env("INK_NO_CACHE", "1").env("RAYON_NUM_THREADS", threads));
        assert!(a["status"] == "fails" && a["motion"]["steps"].as_u64().unwrap() > 1, "{threads} threads: {}", pretty(&a));
        json!([a["status"], a["t"], a["motion"]["steps"], a["witness"], a["value"]])
    };
    let one = answer("1");
    for threads in ["16", "16"] {
        assert_eq!(answer(threads), one, "{threads} threads against 1");
    }
}

#[test]
fn moving_pairs_are_searched_side_by_side_each_row_its_own() {
    let s = Scratch::new("motion-side-by-side");
    let side = s.model(
        "side.ink",
        r#"(import "std")
(t-span 0 1s)
(body arm (shape (min (move (box 50 2 2) 25 0 0) (move (box 2 2 12) 49 0 5))))
(body post (shape (move (cylinder-z 0.5 4) 0 0 6)))
(body pin (shape (cylinder-z 0.5 4)))
(assembly root (instance arm arm (at) (turn z (* 360deg/s t))) (instance in post (at (move 47.3 0 0))) (instance on pin (at (move 40 0 0))))
"#,
    );
    let log = s.path("side.progress");
    let d = s.ink(["interfere", &side]).env("RAYON_NUM_THREADS", "2").env("INK_PROGRESS", &log).env("XDG_CACHE_HOME", s.path("cache")).env_remove("INK_NO_CACHE").ok();
    let lines: Vec<Value> = std::fs::read_to_string(&log).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let line = |key: &str, p: &str| lines.iter().any(|l| l[key] == json!(["root/arm", p]));
    let (inside, on) = (pair(&d, "root/arm", "root/in"), pair(&d, "root/arm", "root/on"));
    assert!(["root/in", "root/on"].iter().all(|p| line("running", p) && line("done", p)), "{lines:?}");
    assert!(verdict(inside) == "holds" && verdict(on) == "fails" && (0.0..0.01).contains(&num(&on["t"])), "{}", pretty(&d));
}

#[test]
fn copies_of_a_sub_assembly_searched_side_by_side_ask_one_question() {
    let s = Scratch::new("motion-copies");
    let copies = s.model(
        "copies.ink",
        &format!(
            r#"(import "std")
(t-span 0 1s)
(body arm (shape (min (move (box 50 2 2) 25 0 0) (move (box 2 2 12) 49 0 5))))
(body post (shape (move (cylinder-z 0.5 4) 0 0 6)))
(assembly unit (instance arm arm (at) (turn z (* 360deg/s t))) (instance in post (at (move 47.25 0 0))))
(assembly root{})
"#,
            (0..4).map(|k| format!(" (instance u{k} unit (at (move {} 0 0)))", 200 * k)).collect::<String>()
        ),
    );
    let run = || s.ink(["interfere", &copies, "--accuracy", "0.05"]).env("RAYON_NUM_THREADS", "2").env("XDG_CACHE_HOME", s.path("cache")).env_remove("INK_NO_CACHE").ok();
    let (first, again) = (run(), run());
    let moving = |d: &Value| -> Vec<Value> { rows(d).iter().filter(|p| has(p, "motion")).cloned().collect() };
    assert!(moving(&first).len() == 4 && moving(&first).iter().all(|p| verdict(p) == "holds" && p["motion"]["how"] == "t ranged"), "{}", pretty(&first));
    assert!(moving(&again).iter().all(|p| p["cached"] == true && verdict(p) == "holds"), "{}", pretty(&again));
}

#[test]
fn a_value_meeting_its_bound_at_every_moment_is_not_failed_and_ends_in_few_steps() {
    let s = Scratch::new("motion-pyth");
    let py = s.model("pyth.ink", "(require one (value (+ (square (cos (* 1rad/s t))) (square (sin (* 1rad/s t)))) <= 1))\n");
    let a = row(s.ink(["require", &py, "--t-span", "0:1"]));
    assert!(matches!(verdict(&a).as_str(), "unknown" | "holds" | "holds estimate") && a["motion"]["steps"].as_u64().unwrap() < 1000, "{}", pretty(&a));
}

#[test]
fn a_claim_measured_over_a_motion_says_what_would_decide_it() {
    let s = Scratch::new("motion-measured-hint");
    let m = s.model(
        "belt.ink",
        r#"(import "std")
(t-span 0 10s)
; The narrow belt traverses the plate repeatedly. No fixed pair stays in contact.
(body belt (shape (move (box 1 6 1.4) (* 20 (sin (* 32rad/s t))) 0 0)))
(body plate (shape (move (box 50 50 4) 0 0 -2.7)))
(require on (touches (shape-of belt) (shape-of plate)))
"#,
    );
    let a = row(s.ink(["require", &m]));
    let hint = a["hint"].as_str().unwrap_or("");
    assert!(
        verdict(&a) == "unknown"
            && a["motion"]["how"] == "measured"
            && has(&a["motion"]["t_ranged"], "param_spans")
            && hint.contains("not settled between the moments read")
            && hint.contains("at one moment says nothing")
            && hint.contains("claim what can hold at every moment")
            && !hint.contains("ranged params"),
        "{}",
        pretty(&a)
    );
}

#[test]
fn a_value_on_its_bound_at_every_moment_holds() {
    let s = Scratch::new("motion-on-bound");
    let m = s.model("on-bound.ink", "(t-span 0.5s 1s)\n(require on-bound (value (- (+ 1e16 (/ t 1s)) (+ 1e16 (max (/ t 1s) 0))) >= 0))\n");
    let a = row(s.ink(["require", &m]));
    assert!(verdict(&a) == "holds", "{}", pretty(&a));
}

#[test]
fn an_estimates_condition_on_t_is_shown_over_the_tolerances_too() {
    let s = Scratch::new("estimate-moving-range");
    let f = s.model(
        "ranged.ink",
        r#"(t-span 0 1s)
(param q 1 (tol -.1 .1))
(require both (value (estimate-when 10 (> (+ q (/ t 1s)) 0) "needs positive input") > 0))
(require inner (value (estimate-when 10 (> (+ q (/ t 1s)) 0.895) "needs input above 0.895") > 0))
(require corner (value (estimate-when 10 (> (+ q (/ t 1s)) 0.905) "needs input above 0.905") > 0))"#,
    );
    let d = s.ink(["require", &f]).any();
    let answers = rows(&d);
    for r in &answers[..2] {
        assert!(verdict(r) == "holds estimate" && r["motion"]["how"] == "t ranged", "{}", pretty(r));
    }
    let corner = &answers[2];
    assert!(verdict(corner) == "unknown" && pretty(corner).contains("needs input above 0.905"), "{}", pretty(corner));
    let volume = |w: &str| {
        let f = s.model(
            "volume.ink",
            &format!(
                r#"(import "std") (t-span 0 1s) {w}
(def side (estimate-when 2 (> (+ 0.5 (/ t 1s)) 0) "needs positive"))
(body b (shape (box side side side)))
(assembly root (instance a b))
(require small (volume (shape-of root/a) < 100))"#
            ),
        );
        let d = s.ink(["require", &f]).any();
        let mut r = rows(&d)[0].clone();
        r.as_object_mut().unwrap().retain(|k, _| ["status", "hint", "unavailable", "motion"].contains(&k.as_str()));
        r
    };
    let plain = volume("");
    assert!(!pretty(&plain).contains("not solved again"), "{}", pretty(&plain));
    assert_eq!(volume("(param w 5 (tol -.1 .1))"), plain);
}

#[test]
fn what_lies_between_the_moments_read_is_asked_too() {
    let s = Scratch::new("motion-between");
    let spike = s.model(
        "spike.ink",
        r#"(import "std")
(t-span 0 1s)
(body b (shape (box 1 1 1)))
(assembly root
  (instance a b (at) (slide x (* 4mm (max 0 (- 1 (* 1024 (abs (- (/ t 1s) 0.3681640625))))))))
  (instance stop b (at (move 4 0 0))))
(require clear (disjoint (shape-of root/a) (shape-of root/stop)))
"#,
    );
    let a = row(s.ink(["require", &spike]));
    assert!(verdict(&a) == "fails" && a["motion"]["how"] == "t ranged", "{}", pretty(&a));
    let p = row(s.ink(["interfere", &spike]));
    assert!(verdict(&p) == "fails" && (num(&p["t"]) - 0.368).abs() < 0.002 && p["motion"]["span"] == json!([0.0, 1.0]), "{}", pretty(&p));
    let guard = s.model(
        "guard.ink",
        r#"(import "std")
(t-span 0 1s)
(require gap (value (estimate-when 10 (> (abs (- (/ t 1s) .1234567)) .000001) "unsupported here") > 0))
(require whole (value (estimate-when (+ 10 (/ t 1s)) (> (+ 0.5 (/ t 1s)) 0) "needs positive") > 0))
"#,
    );
    let d = s.ink(["require", &guard]).ok();
    let (gap, whole) = (&rows(&d)[0], &rows(&d)[1]);
    let hint = gap["hint"].as_str().unwrap_or("");
    assert!(verdict(gap) == "unknown" && hint.contains("not settled between the moments read") && hint.contains("0.12345") && hint.contains("unsupported here"), "{}", pretty(gap));
    assert!(verdict(whole) == "holds estimate" && whole["motion"]["how"] == "t ranged", "{}", pretty(whole));
    assert!(d["all_yes"] == false, "{}", pretty(&d));
}

#[test]
fn an_overlap_over_a_motion_is_shown_by_a_point_that_stays_in_both() {
    let s = Scratch::new("motion-overlap-stays");
    let src = r#"(import "std")
(t-span 0 1s)
(body pin (shape (cylinder-z 2 10)))
(body hole (shape (min (cylinder-z 2.2 4) (move (box 3 1 4) 3 0 0))))
(assembly root (instance p pin) (instance h hole (at) MOTION))
(require engaged (overlaps (shape-of root/p) (shape-of root/h)))
"#;
    let turning = row(s.ink(["require", &s.model("turning.ink", &src.replace("MOTION", "(turn z (* 90deg/s t))"))]));
    assert!(verdict(&turning) == "holds" && turning["motion"]["how"] == "t ranged", "{}", pretty(&turning));
    let leaving = row(s.ink(["require", &s.model("leaving.ink", &src.replace("MOTION", "(slide x (* 20mm/s t))"))]));
    assert!(verdict(&leaving).starts_with("fails") && num(&leaving["t"]) >= 0.2, "{}", pretty(&leaving));
}

/// A value's proof over a span is kept by what it was asked of (three velocity
/// claims were searched again, 11.65 s of 11.83 s, on a model nobody had touched): asked again unchanged it is read back, and a change to its bound, its
/// span or its motion is another question, searched again and answered on its own.
#[test]
fn a_value_proof_over_a_span_is_kept_until_what_it_was_asked_of_changes() {
    if no_cache() {
        return;
    }
    let s = Scratch::new("motion-kept-proof");
    let cache = s.path("cache");
    // sin w cos w is sin 2w / 2: no term of one cancels a term of the other, so the span is searched in pieces.
    let model = |span: &str, twice: &str, bound: &str| {
        format!("(import \"std\")\n(t-span 0 {span}s)\n(def w (/ t 1s))\n(require trig (value (abs (- (* (sin w) (cos w)) (* 0.5 (sin (* {twice} w))))) < {bound}))")
    };
    let ask = |name: &str, text: String| {
        let m = s.model(name, &text);
        let d = s.ink(["require", &m]).env("XDG_CACHE_HOME", &cache).env_remove("INK_NO_CACHE").any();
        rows(&d)[0].clone()
    };
    let first = ask("m.ink", model("3", "2", "1e-6"));
    assert!(verdict(&first) == "holds" && first["cached"] == false && first["pieces"].as_u64().unwrap() > 1, "{}", pretty(&first));
    let again = ask("m.ink", model("3", "2", "1e-6"));
    assert!(again["cached"] == true, "{}", pretty(&again));
    for k in ["status", "strength", "pieces", "bounds_over_scope", "motion", "param_spans", "accuracy"] {
        assert_eq!(again[k], first[k], "{k}: {}", pretty(&again));
    }
    // Under another name, in another file: the same question.
    let moved = ask("copy.ink", model("3", "2", "1e-6").replace("require trig", "require same"));
    assert!(moved["cached"] == true && verdict(&moved) == "holds", "{}", pretty(&moved));
    // A tighter bound, a longer span: each proved again, by more pieces or over more of t.
    let tighter = ask("m.ink", model("3", "2", "1e-7"));
    assert!(verdict(&tighter) == "holds" && tighter["cached"] == false && tighter["pieces"].as_u64() > first["pieces"].as_u64(), "{}", pretty(&tighter));
    let longer = ask("m.ink", model("4", "2", "1e-6"));
    assert!(verdict(&longer) == "holds" && longer["cached"] == false && longer["param_spans"]["t"] == json!([0.0, 4.0]), "{}", pretty(&longer));
    // The motion changed so the claim is false: the kept proof is not its answer.
    let slipped = ask("m.ink", model("3", "2.001", "1e-6"));
    assert!(verdict(&slipped) == "fails" && slipped["cached"] == false, "{}", pretty(&slipped));
    // A failure is never kept: found again, not read back.
    let slipped = ask("m.ink", model("3", "2.001", "1e-6"));
    assert!(verdict(&slipped) == "fails" && slipped["cached"] == false, "{}", pretty(&slipped));
}

/// A sweep proved clear and kept stands for that model alone: with its answers still in
/// the cache, each change that makes material meet outside the declared contact is found
/// (the contact removed, a tooth shifted, the band's mask altered, the
/// stroke changed, a tighter accuracy, a clash introduced), whichever way the wheel's turn
/// is written.
#[test]
fn a_kept_sweep_gives_way_to_each_change_that_brings_a_clash() {
    if no_cache() {
        return;
    }
    let s = Scratch::new("motion-kept-sweep");
    let stage = |turned: bool, tip: &str, flanges: &str, contact: &str, lift: &str| {
        let wheel = format!("(min (extrude-z (rim {tip}) -3.5 3.5) {flanges})");
        let (shape, placed) = if turned { (format!("(rotate-z {wheel} spin)"), "(at (move 30 0 0))") } else { (wheel, "(at (move 30 0 0)) (turn z spin)") };
        format!(
            "(import \"std\")\n(t-span 0 1s)\n(def u (/ t 1s))\n(def spin (* -360 u))\n(def pitch-r (sync-pitch-r 2 24))\n\
             (def route (vec (vec 0 0 pitch-r 1) (vec 30 0 pitch-r 1)))\n\
             (body belt (shape (sync-belt-around gt2-2mm route 54 6 (* 48 u))))\n\
             (fn rim (tip) (polygon (map (lambda (i) (let ((a (* i (/ pi 24))) (r (if (> (mod i 2) 0.5) 6.9 (if (> i 0.5) 7.3 tip)))) (vec (* r (cos a)) (* r (sin a))))) (range 48))))\n\
             (fn band (inner outer half) (extrude-z (ring-2d inner outer) (neg half) half))\n\
             (body wheel (shape {shape}))\n\
             (assembly root (instance belt belt (at (move 0 0 (* {lift} (sin (* pi u)))))) (instance wheel wheel {placed}) {contact})"
        )
    };
    let (flange, band) = ("(move (cylinder-z 10 1) 0 0 4)", "(contact belt wheel (move (band 6.5 7.8 3.5) 30 0 0))");
    for turned in [false, true] {
        let cache = s.path(if turned { "cache-shape" } else { "cache-joint" });
        let sweep = |text: String, more: &[&str]| {
            let m = s.model("m.ink", &text);
            let args: Vec<&str> = ["interfere", &m].into_iter().chain(more.iter().copied()).collect();
            s.ink(args).env("XDG_CACHE_HOME", &cache).env_remove("INK_NO_CACHE").ok()
        };
        let clear = sweep(stage(turned, "7.3", flange, band, "0"), &[]);
        let pair = &rows(&clear)[0];
        assert!(clear["all_pairs_proven_clear"] == true && has(pair, "note") && note(pair).contains("contact band"), "{}", pretty(&clear));
        for (what, text) in [
            ("the contact removed", stage(turned, "7.3", flange, "", "0")),
            ("a tooth shifted past the band", stage(turned, "8.6", flange, band, "0")),
            ("a band that stops above the tooth tips", stage(turned, "7.3", flange, "(contact belt wheel (move (band 7.0 7.8 3.5) 30 0 0))", "0")),
            ("a band narrower than the belt", stage(turned, "7.3", flange, "(contact belt wheel (move (band 6.5 7.8 2) 30 0 0))", "0")),
            ("a stroke that lifts the belt into the flange", stage(turned, "7.3", flange, band, "2")),
            ("a flange in the belt's width", stage(turned, "7.3", &format!("{flange} (move (cylinder-z 10 1) 0 0 2)"), band, "0")),
        ] {
            let d = sweep(text, &[]);
            assert!(d["all_pairs_proven_clear"] == false && d["overlapping_pairs"] == 1, "{what} (turned in its shape: {turned}):\n{}", pretty(&d));
        }
        // A tooth 0.02 mm past the band is clear to an accuracy of 0.5 mm and not to one of 0.005 mm.
        if !turned {
            let proud = stage(turned, "7.82", flange, band, "0");
            let (loose, tight) = (sweep(proud.clone(), &["--accuracy", "0.5"]), sweep(proud, &["--accuracy", "0.005"]));
            assert!(loose["overlapping_pairs"] == 0 && loose["undecided_pairs"] == 0, "{}", pretty(&loose));
            assert!(tight["overlapping_pairs"] == 1 && rows(&tight)[0]["cached"] != true, "{}", pretty(&tight));
        }
        // And the model as it was is still clear, read back.
        let back = sweep(stage(turned, "7.3", flange, band, "0"), &[]);
        assert!(back["all_pairs_proven_clear"] == true, "{}", pretty(&back));
    }
}

/// A search asked in the frame of the part that moves stops at a cell of that frame. Shown beside the answer
/// (`motion.t_ranged`), the cell is a box of the world like the answer's own: the slider sits 52.5 up and
/// slides 6 either way, so the box is at the same height and as long as the slide, not 52.5 lower.
#[test]
fn an_undecided_cell_of_a_moving_frame_is_given_in_the_world() {
    let s = Scratch::new("motion-undecided-cell");
    let m = s.model(
        "slider.ink",
        "(import \"std\")\n(t-span 0 1s)\n(body wall (shape (box-bounds -20 20 23.0 25.5 50.0 58.0)))\n\
         (def base (extrude-z (move (rounded-rect-2d 30.5 20.0 2.5) 6.75 12.5 0) 0 6.0))\n\
         (def riser (extrude-z (move (rounded-rect-2d 12.2 18.4 2.0) 15.1 12.5 0) 6.0 14.0))\n\
         (body slider (shape (fillet-union base riser 2.0 90)))\n\
         (assembly root (instance w wall) (instance s slider (at (move 0 0 52.5)) (slide x (* 6 (sin (* 2 pi (/ t 1s)))))))\n\
         (require clears (clearance (shape-of root/s) (shape-of root/w) 0.3))\n",
    );
    let d = s.ink(["require", &m]).any();
    let a = &rows(&d)[0];
    let (own, ranged) = (&a["undecided_cell"], &a["motion"]["t_ranged"]["undecided_cell"]);
    assert!(verdict(a) == "unknown" && has(own, "centre") && has(ranged, "centre"), "{}", pretty(a));
    let (at, c, size) = (nums(&own["centre"]), nums(&ranged["centre"]), nums(&ranged["size"]));
    assert!((57.5..58.5).contains(&at[2]), "the answer's own cell is where the riser passes the wall's top: {}", pretty(a));
    assert!((0..3).all(|i| (c[i] - at[i]).abs() < 0.1), "the two cells are one place in the world: {}", pretty(a));
    assert!((12.0..12.1).contains(&size[0]) && size[1] < 0.1 && size[2] < 0.1, "carried the length of the slide: {}", pretty(a));
}
