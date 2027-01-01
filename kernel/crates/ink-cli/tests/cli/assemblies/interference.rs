use super::*;
use serde_json::json;

fn pairs(d: &Value) -> BTreeMap<String, String> {
    d["pairs"].as_array().unwrap().iter().map(|p| (strs(&p["pair"]).iter().map(|q| q.rsplit('/').next().unwrap().to_string()).collect::<Vec<_>>().join("~"), verdict(p))).collect()
}

fn full_pairs(d: &Value) -> BTreeMap<String, String> {
    d["pairs"].as_array().unwrap().iter().map(|p| (strs(&p["pair"]).join("~"), verdict(p))).collect()
}

#[test]
fn a_contact_zone_excuses_the_thread_not_the_head() {
    let s = sc("contact");
    let parts = "(import \"std\")\n(body screw (shape (min (tag thread (move (cylinder-z 5 30) 0 0 15)) (move (cylinder-z 8 5) 0 0 -2.5))))\n\
        (body nut (shape (subtract (box 16 16 8) (cylinder-z 4.2 20))))\n(body plate (shape (subtract (box 40 40 10) (cylinder-z 5.5 20))))\n\
        (assembly root (instance s screw) (instance n nut (at (move 0 0 20))) (instance p plate)";
    let d = run(&s, &["interfere", &s.model("contact-none.ink", &format!("{parts})\n"))]);
    assert_eq!(pairs(&d), map([("s~n", "fails"), ("s~p", "fails")]));
    let d = run(&s, &["interfere", &s.model("contact.ink", &format!("{parts} (contact s n (shape-of screw thread)))\n"))]);
    let st = pairs(&d);
    assert!(st["s~n"] != "fails" && st["s~p"] == "fails" && d["overlapping_pairs"] == 1, "{st:?}");
}

pub const ANCESTOR_CONTACT: &str = "(import \"std\")\n(body block (shape (box 10 10 10)))\n\
    (assembly pair (instance a block) (instance b block (at (move 7 0 0))))\n\
    (assembly mid (instance p pair (at (rot-x 10))) (instance q pair (at (move 0 50 0))) (contact p/a p/b (box 20 20 20)))\n\
    (assembly root (instance carried pair (at (rot-z 23) (move 100 200 0))) (instance m mid (at (rot-y 15) (move -300 0 0)))\n\
    \x20 (contact carried/a carried/b (move (box 8 20 20) 3.5 0 0)) (contact m/q/a m/q/b (move (box 8 20 20) 3.5 0 0)))\n";

#[test]
fn a_contact_declared_above_a_target_holds_for_it() {
    let s = sc("ancestor-contact");
    let w = s.model("ancestor-contact.ink", ANCESTOR_CONTACT);
    let whole = run(&s, &["interfere", &w]);
    let zoned = |d: &Value| d["pairs"].as_array().unwrap().iter().all(|p| verdict(p) == "holds" && p["contact_zones"].as_array().is_some_and(|z| z.len() == 1));
    assert!(whole["overlapping_pairs"] == 0 && whole["pairs"].as_array().unwrap().len() == 3 && zoned(&whole), "{}", pretty(&whole));
    for (target, n) in [("root/carried", 1), ("root/m", 2), ("root/m/p", 1), ("root/m/q", 1), ("root/carried/a,root/carried/b", 1), ("root/m/q,root/m/p/a", 1)] {
        let d = run(&s, &["interfere", &w, "--target", target]);
        assert!(d["overlapping_pairs"] == 0 && d["pairs"].as_array().unwrap().len() == n && zoned(&d), "{target}: {}", pretty(&d));
        for (k, v) in full_pairs(&d) {
            assert_eq!(full_pairs(&whole).get(&k), Some(&v), "{target}: {k}");
        }
    }
    let d = run(&s, &["interfere", &w, "--target", "pair"]);
    assert!(d["overlapping_pairs"] == 1, "{}", pretty(&d));
    assert!(msg(&refused(&s, &["interfere", &w, "--target", "pair,root/m"])).contains("placed in no one assembly"));
}

#[test]
fn interfere_without_a_root_is_refused_once_an_assembly_places_a_body() {
    let s = sc("no-root");
    let bodies = "(import \"std\")\n(body a (shape (box 1 1 1)))\n(body b (shape (move (box 1 1 1) 5 0 0)))\n";
    let pair = s.model("pair.ink", &format!("{bodies}(assembly pair (instance a a) (instance b b))\n"));
    for m in [pair, s.model("uses.ink", "(import \"pair.ink\" as p)\n")] {
        assert!(msg(&refused(&s, &["interfere", &m])).contains("--target NAME"), "{m}");
    }
    s.model("lib.ink", "(import \"std\")\n(assembly datum (frame top (at (move 0 0 10))))\n");
    for m in [s.model("bodies.ink", bodies), s.model("frames.ink", &format!("{bodies}(import \"lib.ink\" as lib)\n"))] {
        let d = run(&s, &["interfere", &m]);
        assert!(d["overlapping_pairs"] == 0 && d["pairs_apart_by_bounding_boxes"] == 1, "{m}: {}", pretty(&d));
    }
}

#[test]
fn checks_survey_plans_only_what_interfere_would_check() {
    let s = sc("no-root-survey");
    let bodies = "(import \"std\")\n(body a (shape (box 1 1 1)))\n(body b (shape (move (box 1 1 1) (/ t 1s) 0 0)))\n";
    for (asm, said) in [
        ("(assembly pair (instance a a) (instance b b (at (move 5 0 0))))", "(instance pair/b)"),
        ("(assembly (unit (d 0)) (instance a a) (instance b b (at (move d 0 0))))\n(assembly fit (instance u (unit 5)))", "(instance fit/u/b)"),
    ] {
        let d = run(&s, &["check", &s.model("survey.ink", &format!("{bodies}{asm}\n"))]);
        assert!(d["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains(&format!("t = 0 {said}"))), "{asm}: {}", pretty(&d));
    }
}

#[test]
fn a_contact_zone_not_proven_bounded_is_an_error() {
    let s = sc("contact-open");
    let parts = "(import \"std\")\n(body b (shape (box 1 1 1)))\n(assembly root (instance a b) (instance b b) (contact a b ";
    for (i, zone) in ["-1", "(- z 2)"].into_iter().enumerate() {
        let e = refused(&s, &["interfere", &s.model(&format!("open-{i}.ink"), &format!("{parts}{zone}))\n"))]);
        assert!(msg(&e).contains("not proven bounded"), "{zone}: {}", pretty(&e));
    }
    let two = "(import \"std\")\n(param p 1 (tol -1 0))\n(body b (shape (box 1 1 1)))\n(assembly root (instance a b) (instance b b) (contact a b ";
    let cases: [(&str, &str, &[&str]); 4] = [
        ("param", "(select (- p .5) -1 (box 2 2 2))", &[][..]),
        ("param-warp", "(warp (box 2 2 2) (* p x) y z)", &[]),
        ("time", "(select (- .5 (/ t 1s)) -1 (box 2 2 2))", &["--t-span", "0:1"]),
        ("time-warp", "(warp (box 2 2 2) (* (- 1 (/ t 1s)) x) y z)", &["--t-span", "0:1"]),
    ];
    for (name, zone, scope) in cases {
        let m = s.model(&format!("contact-{name}.ink"), &format!("{two}{zone}))\n"));
        let mut a = vec!["interfere", m.as_str()];
        a.extend_from_slice(scope);
        let e = refused(&s, &a);
        assert!(msg(&e).contains("not proven bounded over the motion and param ranges"), "{name}: {}", pretty(&e));
    }
}

#[test]
fn a_zone_equal_to_another_items_field_leaves_that_items_pair_alone() {
    let s = sc("zone-alias");
    let d = run(
        &s,
        &[
            "interfere",
            &s.model(
                "zone-alias.ink",
                "(import \"std\")\n(t-span 0 1s)\n(body unit (shape (box 2 2 2)))\n(body far (shape (move (sphere 1) 100 0 0)))\n\
        (assembly root (instance a unit (at (move 10 0 0))) (instance b far) (instance c unit (at) (slide x (+ 9 (/ t 1s))))\n\
        \x20 (relate b c (lambda (fa fb sa sb) (relation unrelated (zone \"b/c only\" (place (shape-of unit) (at (move 10 0 0))))))))\n",
            ),
        ],
    );
    assert!(d["overlapping_pairs"] == 1 && verdict(&d["pairs"][0]) == "fails", "{}", pretty(&d["pairs"]));
}

const FAR: &str = "(import \"std\")\n(body a (shape (min (sphere 1) (move (sphere 1) 1000 0 0))))\n\
    (body b (shape (min (move (sphere 1) 10 0 0) (move (sphere 1) 1003 0 0))))\n\
    (body unit (shape (sphere 1)))\n(assembly root (instance far unit (at (move 1000 0 0))))\n\
    (require gone (empty (shape-of root)))\n(require near (empty (sphere 1)))\n";

#[test]
fn distance_finds_pieces_far_outside_the_window_and_a_press_fit_overlaps() {
    let s = sc("distance");
    let far = s.model("beyond.ink", FAR);
    let d = &run(&s, &["distance", &far, "--a", "a", "--b", "b", "--res", "0.1"])["distance"];
    assert!(0.85 < f(&d["lower_proven"]) && f(&d["lower_proven"]) <= 1.0 + 1e-9 && f(&d["upper_witness"]) >= 1.0 - 1e-6, "gap 1: {}", pretty(d));
    let press = s.model(
        "press.ink",
        "(import \"std\")\n(body a (shape (box 2 2 2)))\n(body b (shape (move (box 2 2 2) 1.96 0 0)))\n\
        (body c (shape (move (box 2 2 2) 2 0 0)))\n(assembly root (instance a a) (instance b b) (instance c c))\n",
    );
    let o: Vec<Value> = ["root/b", "root/c"].iter().map(|x| run(&s, &["distance", &press, "--a", "root/a", "--b", x])["overlapping"].clone()).collect();
    assert_eq!(o, [Value::Bool(true), Value::Bool(false)]);
}

/// Two targets are named after the file as well as by `--a` and `--b`, and `--min-clearance` asks what `(require (clearance ...))`
/// asks: past the gap fails, short of it holds, and at it, which no search settles, stays unknown.
#[test]
fn distance_takes_two_names_an_accuracy_and_a_least_gap() {
    let s = sc("distance-asked");
    let at = |z: f64| format!("(import \"std\")\n(body block (shape (box 20 20 10)))\n(assembly root (instance a block) (instance b block (at (move 0 0 {z}))))\n");
    let (gap, pressed) = (s.model("gap.ink", &at(10.3)), s.model("pressed.ink", &at(9.992)));
    let same = |mut v: Value| {
        v.as_object_mut().unwrap().remove("ms");
        v
    };
    let named = same(run(&s, &["distance", &gap, "root/a", "root/b"]));
    assert_eq!(named, same(run(&s, &["distance", &gap, "--a", "root/a", "--b", "root/b"])));
    for args in [&["root/a"][..], &["root/a", "root/b", "root/a"], &["root/a", "root/b", "--a", "root/a", "--b", "root/b"]] {
        assert!(!s.ink([&["distance", gap.as_str()], args].concat()).err()["error"]["message"].is_null());
    }
    let width = |d: &Value| f(&d["distance"]["upper_witness"]) - f(&d["distance"]["lower_proven"]);
    let finer = run(&s, &["distance", &gap, "root/a", "root/b", "--accuracy", "0.01"]);
    assert!(width(&named) > 0.02 && width(&finer) <= 0.01 + 1e-9, "{}{}", pretty(&named), pretty(&finer));

    let asked = |m: &str, more: &[&str]| run(&s, &[&["distance", m, "root/a", "root/b"], more].concat())["clearance"].clone();
    assert_eq!(asked(&gap, &["--min-clearance", "200um"])["required"], 0.2);
    for (least, status) in [("0.2", "holds"), ("0.31", "fails"), ("0.3", "unknown")] {
        let c = asked(&gap, &["--min-clearance", least]);
        assert_eq!((c["status"].as_str(), f(&c["required"])), (Some(status), least.parse().unwrap()), "{}", pretty(&c));
    }
    // Samples prove no gap, however wide.
    let baked = s.model(
        "baked.ink",
        "(import \"std\")\n(body a (shape (grid-bake (box 10 10 10) (res 0.5))))\n(body b (shape (box 10 10 10)))\n(assembly root (instance a a) (instance b b (at (move 50 0 0))))\n",
    );
    let c = asked(&baked, &["--min-clearance", "0.5"]);
    assert!(c["status"] == "unknown" && c["accuracy"].is_null() && c["note"].as_str().unwrap_or_default().contains("samples"), "{}", pretty(&c));
    // 8 um into each other: passes at the default accuracy, and says so; a stricter one fails it.
    let c = asked(&pressed, &["--min-clearance", "0"]);
    let note = c["note"].as_str().unwrap_or_default();
    assert!(c["status"] == "holds" && note.starts_with("They overlap, by at least 0.00") && note.contains("0.05 mm") && note.contains("--accuracy"), "{}", pretty(&c));
    let c = asked(&pressed, &["--min-clearance", "0", "--accuracy", "0.001"]);
    assert!(c["status"] == "fails" && c["note"].is_null(), "{}", pretty(&c));
}

/// A block sliding 0.3 mm over another, and a third far above. `--min-clearance` is asked of the whole motion: held at 0.2,
/// failed at 0.31 with the moment's own gap, and at the gap itself, which no search settles, counted apart and never clear.
#[test]
fn interfere_asks_for_a_gap_over_the_motion() {
    let s = sc("spacing");
    let slide = s.model(
        "slide.ink",
        "(import \"std\")\n(t-span 0 1s)\n(body block (shape (box 20 20 10)))\n(assembly root (instance a block)\n\
         (instance b block (at (move (* 60 (- (/ t 1s) 0.5)) 0 10.3))) (instance c block (at (move 0 0 40))))\n",
    );
    let ask = |least: &str| run(&s, &["interfere", &slide, "--min-clearance", least]);
    for (least, close, level) in [("0.2", 0, 0), ("0.31", 1, 0), ("0.3", 0, 1)] {
        let d = ask(least);
        let m = &d["min_clearance"];
        assert_eq!(
            (&m["too_close"], &m["undecided"], m["on_limit"].as_u64().unwrap_or(0), &d["overlapping_pairs"]),
            (&json!(close), &json!(0), level, &json!(0)),
            "{least}: {}",
            pretty(&d)
        );
        let clear = close + level == 0;
        assert_eq!((&m["all_pairs_proven"], &d["all_pairs_proven_clear"]), (&json!(clear), &json!(clear)), "{least}: {}", pretty(&d));
        assert_eq!(
            d["verdict"],
            if clear {
                "passed"
            } else if close > 0 {
                "failed"
            } else {
                "incomplete"
            },
            "{least}: {}",
            pretty(&d)
        );
    }
    for least in ["0.31", "310um"] {
        let d = ask(least);
        assert_eq!(d["min_clearance"]["required"], 0.31);
        let row = &d["pairs"][0]["clearance"];
        assert!(d["pairs"][0]["pair"] == json!(["root/a", "root/b"]) && row["status"] == "fails" && (0.29..0.31).contains(&f(&row["gap"])), "{}", pretty(&d));
        let said = d["blockers"][0]["detail"].as_str().unwrap();
        assert!(said.contains("root/a and root/b come within 0.3") && said.contains("(contact A B ZONE)"), "{said}");
    }
    for bad in ["0", "-1", "wide", "310s"] {
        s.ink(["interfere", &slide, "--min-clearance", bad]).err();
    }
}

/// A block that slides on a rail with bolt holes, drawn 0.2 mm clear of it, and a pin in a bore cut 0.1 past its face. Asked
/// for what it was drawn with, the block's answer is the gap itself, the least that is proven and where it was seen. Nothing
/// here is near: a hair less is proven over the whole slide, and a hair nearer fails.
#[test]
fn a_gap_drawn_as_asked_is_said_to_be_that() {
    let s = sc("as-drawn");
    let ask = |gap: f64, least: &str| {
        let m = s.model(
            &format!("drawn-{gap}.ink"),
            &format!(
                "(import \"std\")\n(t-span 0 1s)\n\
                 (body rail (shape (max (box 120 8 6) (reduce max (map (lambda (i) (- 1.8 (len2 (- x (- (* i 9) 54)) y))) (range 13))))))\n\
                 (body block (shape (max (box 20 14 10) (neg (box 30 (+ 8 (* 2 {gap})) (+ 6 (* 2 {gap})))))))\n\
                 (assembly root (instance rail rail) (instance block block (at (move (* 30 (- (/ t 1s) 0.5)) 0 0))))\n"
            ),
        );
        let d = run(&s, &["interfere", &m, "--min-clearance", least]);
        let row = d["pairs"][0]["clearance"].clone();
        if row["status"] == "unknown" {
            // Not a pass, and the reason stands where the verdict is read.
            assert!(d["verdict"] == "incomplete" && d["blockers"][0]["detail"].as_str().unwrap().contains(row["hint"].as_str().unwrap()), "{}", pretty(&d["blockers"]));
        }
        (row, d["min_clearance"].clone())
    };
    let (row, sum) = ask(0.2, "0.2");
    let hint = row["hint"].as_str().unwrap_or_default();
    assert!(
        row["status"] == "unknown"
            && (f(&row["on_limit"]["proven"]) - 0.199).abs() < 1e-9
            && (0.2..0.2001).contains(&f(&row["on_limit"]["gap"]))
            && row["on_limit"].get("t").is_some(),
        "{}",
        pretty(&row)
    );
    assert!(
        hint.contains("exactly at the 0.2 mm asked") && hint.contains("never under 0.199, and 0.2000") && hint.contains(" found at t = ") && hint.contains("Ask 0.199"),
        "{hint}"
    );
    assert!(sum["on_limit"] == 1 && sum["undecided"] == 0 && sum["all_pairs_proven"] == false, "{}", pretty(&sum));
    assert_eq!(ask(0.2, "0.199").0["status"], "holds");
    assert_eq!(ask(0.1999, "0.2").0["status"], "fails");

    let bore = s.model(
        "bore.ink",
        "(import \"std\")\n(body nose (shape (max (extrude-z (circle-2d 9) -35 0) (neg (extrude-z (circle-2d 3.5) -35.1 -9)))))\n\
         (body pin (shape (extrude-z (circle-2d 3) -60 -15)))\n(assembly root (instance nose nose) (instance pin pin))\n",
    );
    for (least, status) in [("0.2", "holds"), ("0.45", "holds"), ("0.51", "fails")] {
        assert_eq!(run(&s, &["interfere", &bore, "--min-clearance", least])["pairs"][0]["clearance"]["status"], status, "{least}");
    }
}

/// A row that says a gap is proven is asked for that gap, and holds. Where the claim at it would not hold, nothing is said to
/// be proven: with a contact, where one of its two sides comes nearer at one value of a tolerance, and for an offset known
/// only roughly. The number is the one to ask for, not rounded, and what was found says at which value of a tolerance.
#[test]
fn a_gap_said_to_be_proven_holds_when_asked_for() {
    let s = sc("said-proven");
    let two = |name: &str, src: &str| s.model(name, &format!("(import \"std\")\n{src}"));
    let ask = |m: &str, least: &str| run(&s, &["interfere", m, "--min-clearance", least])["pairs"][0]["clearance"].clone();
    let apart = "(body a (shape (box 1 1 1)))\n(body b (shape (box 1 1 1)))\n(assembly root (instance a a) (instance b b (at (move AT 0 0))))\n";
    let left = two(
        "left.ink",
        "(param k 0 (tol -1 1))\n(def x0 (select (- (abs (- k 0.72815)) 0.001) 0.8 0.56))\n(body a (shape (move (box 5 1 1) -2 0 0)))\n\
         (body b (shape (min (move (box 0.05 1 1) x0 0 0) (move (box 1 1 1) -5.5 0 0))))\n\
         (assembly root (instance a a) (instance b b) (contact a b (move (box 2 2 2) -1.4 0 0)))\n",
    );
    let rough =
        two("rough.ink", "(body a (shape (offset-shape (* 2 (box 2 2 2)) 1)))\n(body b (shape (box 1 1 1)))\n(assembly root (instance a a) (instance b b (at (move 2.5 0 0))))\n");
    for m in [&left, &rough] {
        let row = ask(m, "0.5");
        assert!(
            row["status"] == "unknown" && row.get("on_limit").is_none() && row.get("accuracy_attained").is_none() && !row["hint"].as_str().unwrap().contains("never under"),
            "{}",
            pretty(&row)
        );
    }
    let fine = two("fine.ink", &apart.replace("AT", "13.347"));
    let loose = two("loose.ink", &format!("(param extra 0 (tol -0.125 0.125))\n{}", apart.replace("AT", "(+ 1.625 extra)")));
    for (m, asked, least, at) in [(&fine, "12.347", "12.346", " found. Ask"), (&loose, "0.5", "0.499", " found at extra = -0.125. Ask")] {
        let row = ask(m, asked);
        let hint = row["hint"].as_str().unwrap();
        assert!(hint.contains(&format!("never under {least}, ")) && hint.contains(at) && hint.contains(&format!("Ask {least} to")), "{hint}");
        assert_eq!(ask(m, least)["status"], "holds", "{}", pretty(&row));
    }
    assert_eq!(ask(&loose, "0.5")["on_limit"]["params"]["extra"], -0.125);
}

/// Where the file says two parts meet, they may. Two that touch and say nothing are too close, and so are two that meet
/// in one place and come close in another, or that are related with no place said.
#[test]
fn a_stated_contact_is_not_too_close() {
    let s = sc("spacing-contact");
    let at = |said: &str| {
        s.model("stack.ink", &format!("(import \"std\")\n(body block (shape (box 20 20 10)))\n(assembly root (instance a block) (instance b block (at (move 0 0 10))){said})\n"))
    };
    let ask = |file: &str| run(&s, &["interfere", file, "--min-clearance", "0.5"])["min_clearance"].clone();
    let touching = ask(&at(""));
    assert!(touching["too_close"] == 1 && touching["note"].as_str().unwrap().contains("(contact A B ZONE)"), "{touching}");
    let stated = ask(&at("\n(contact a b (box-bounds -11 11 -11 11 4 6))"));
    assert!(stated["too_close"] == 0 && stated["meet_by_design"] == 1 && stated["all_pairs_proven"] == true, "{stated}");
    // A zone that ends with the face is the gap away from the part beside it, exactly.
    let plate = |zone: &str| {
        let file = format!(
            "(import \"std\")\n(body block (shape (box 20 20 10)))\n(body plate (shape (box 60 60 10)))\n(assembly root (instance a plate) (instance b block (at (move 0 0 10)))\n(contact a b {zone}))\n"
        );
        ask(&s.model("plate.ink", &file))
    };
    let d = plate("(box-bounds -10 10 -10 10 5 5.001)");
    assert!(d["too_close"] == 0 && d["all_pairs_proven"] == true, "{d}");
    let d = plate("(box-bounds -10 5 -10 10 4 6)");
    assert!(d["too_close"] == 1 && d["all_pairs_proven"] == false, "half a face outside the zone: {d}");
    // They meet at x = 0, where the file says, and their flanges at x = 50 come within 0.05 mm.
    // However slowly the zone's own field climbs: scaled flat, or no distance at all.
    for zone in ["(box-bounds -6 6 -6 6 4 6)", "(* 0.01 (box-bounds -6 6 -6 6 4 6))", "(let ((far (box-bounds -6 6 -6 6 4 6))) (* 0.0001 far (abs far)))"] {
        let flanges = s.model(
            "flanges.ink",
            &format!(
                "(import \"std\")\n(body a (shape (min (box 10 10 10) (move (box 10 10 10) 50 0 0) (move (box 60 10 2) 25 0 -4))))\n\
                 (body b (shape (min (move (box 10 10 10) 0 0 10) (move (box 10 10 10) 50 0 10.05) (move (box 60 10 2) 25 0 14))))\n\
                 (assembly root (instance a a) (instance b b) (contact a b {zone}))\n"
            ),
        );
        let d = run(&s, &["interfere", &flanges, "--min-clearance", "0.5"]);
        assert!(d["verdict"] == "failed" && d["min_clearance"]["too_close"] == 1 && d["min_clearance"]["meet_by_design"] == 1, "{zone}: {}", pretty(&d));
        assert!(f(&d["pairs"][0]["clearance"]["witness"][0]) > 40.0, "{zone}, at the flanges: {}", pretty(&d["pairs"]));
    }
    let pulleys = s.model(
        "pulleys.ink",
        "(import \"std\")\n(body pulley (shape (cylinder-z 10 10)))\n(assembly root (instance p pulley) (instance q pulley (at (move 20.05 0 0)))\n\
         (relate p q (lambda (fa fb sa sb) (relation span (data kind \"belt-span\")))))\n",
    );
    let d = ask(&pulleys);
    assert!(d["too_close"] == 1 && d["meet_by_design"] == 0, "a belt says no place they meet: {d}");
}

/// Keep-outs are asked of every part over the motion, each to its own distance.
#[test]
fn interfere_keeps_parts_out_of_a_named_volume() {
    let s = sc("keep-out");
    let slide = s.model(
        "slide.ink",
        "(import \"std\")\n(t-span 0 1s)\n(body block (shape (box 10 10 10)))\n(assembly root (instance still block (at (move 0 50 0)))\n\
         (instance mover block (at (move (* 40 (/ t 1s)) 0 0))))\n",
    );
    let ask = |more: &[&str]| run(&s, &[&["interfere", slide.as_str()], more].concat());
    // The mover's face ends at x = 45, 5 mm short of the box and 2 mm short of the rod.
    let d = ask(&["--keepout-box", "hand:50,-5,-5:60,5,5:4", "--keepout-cyl", "rod:48,0,-20:0,0,1:1:40"]);
    assert_eq!(
        (&d["keepouts"][0]["status"], &d["keepouts"][1]["status"], &d["all_pairs_proven_clear"], &d["verdict"]),
        (&json!("holds"), &json!("holds"), &json!(true), &json!("passed")),
        "{}",
        pretty(&d)
    );
    for (option, given) in [("--keepout-box", "hand:50,-5,-5:60,5,5:6"), ("--keepout-box", "hand:40,-5,-5:60,5,5"), ("--keepout-cyl", "hand:46,0,-20:0,0,1:2:40")] {
        let d = ask(&[option, given]);
        let k = &d["keepouts"][0];
        assert_eq!((&k["status"], &k["parts"][0]["part"], &d["verdict"]), (&json!("fails"), &json!("root/mover"), &json!("failed")), "{given}: {}", pretty(&d));
        assert!(d["blockers"][0]["detail"].as_str().unwrap().contains("root/mover is in the keep-out hand"), "{}", pretty(&d["blockers"]));
        assert_eq!(d["all_pairs_proven_clear"], false, "a part in a keep-out is not clear: {}", pretty(&d));
    }
    // In it by less than the accuracy: it passes, and says so.
    let near = s.model("near.ink", "(import \"std\")\n(body block (shape (box 10 10 10)))\n(assembly root (instance a block) (instance b block (at (move 0 50 0))))\n");
    let d = run(&s, &["interfere", &near, "--accuracy", "0.05", "--keepout-box", "hand:4.97,-5,-5:20,5,5"]);
    let k = &d["keepouts"][0];
    assert_eq!((&k["status"], &k["parts"][0]["part"], &k["parts"][1]), (&json!("holds"), &json!("root/a"), &Value::Null), "{}", pretty(&d));
    assert!(k["parts"][0]["near"]["depth"].as_f64().unwrap() > 0.0 && d["near_note"].as_str().unwrap().starts_with("Parts enter a keep-out"), "{}", pretty(&d));
    let alone = s.model("alone.ink", "(import \"std\")\n(body root (shape (box 10 10 10)))\n");
    for (given, verdict) in [("hand:6,-5,-5:9,5,5", "passed"), ("hand:4,-5,-5:9,5,5", "failed")] {
        let d = run(&s, &["interfere", &alone, "--keepout-box", given]);
        assert_eq!((&d["verdict"], &d["all_pairs_proven_clear"]), (&json!(verdict), &json!(verdict == "passed")), "one part alone, {given}: {}", pretty(&d));
    }
    for bad in ["hand", "hand:0,0,0", "hand:0,0,0:0,0,0", "hand:0,0,0:1,1,x", "hand:0,0,0:1,1,1:-2", ":0,0,0:1,1,1"] {
        s.ink(["interfere", &slide, "--keepout-box", bad]).err();
    }
}

/// An overlap within the accuracy passes, and the answer says that it does and why.
#[test]
fn interfere_says_when_an_overlap_passes_by_its_accuracy() {
    let s = sc("near-note");
    let m = s.model("pressed.ink", "(import \"std\")\n(body block (shape (box 20 20 10)))\n(assembly root (instance a block) (instance b block (at (move 0 0 9.992))))\n");
    let d = run(&s, &["interfere", &m, "--accuracy", "0.05"]);
    let note = d["near_note"].as_str().unwrap_or_default();
    assert!(d["all_pairs_proven_clear"] == true && note.contains("0.05 mm") && note.contains("0.1 mm") && note.contains("smaller --accuracy is stricter"), "{}", pretty(&d));
    assert_eq!(d["overlap_passed"], 0.1, "flat faces pass twice as far: {}", pretty(&d));
    // A micron where none is given.
    let strict = run(&s, &["interfere", &m]);
    assert_eq!((&strict["accuracy"], &strict["overlap_passed"]), (&json!(0.001), &json!(0.002)), "{}", pretty(&strict));
    assert!(strict["overlapping_pairs"] == 1 && strict["near_note"].is_null(), "{}", pretty(&strict));
    let gap = run(&s, &["interfere", &m, "--min-clearance", "0.5"]);
    assert!(gap["overlapping_pairs"] == 1 && gap["min_clearance"]["all_pairs_proven"] == false, "{}", pretty(&gap));
}

const STUCK: &str = r#"(import "std")
(body fork (shape (min (move (extrude-z (rounded-rect-2d 45 10 2) -38 -35.2) 22.5 0 0) (emax (slab-x 33 45) (slab-y -5 5) (slab-z -38 9.2)))))
(body wall (shape (move (box 6 150 52) 0 0 26)))
(def keys-t (vec 0 1.4 2.2 3.4 6.4 7.8 8.6 9.8 12))
(fn track (ks)
  (+ (nth ks 0) (fold + 0 (map (lambda (i) (* (- (nth ks (+ i 1)) (nth ks i))
    (let ((u (clamp (/ (- (/ t 1s) (nth keys-t i)) (- (nth keys-t (+ i 1)) (nth keys-t i))) 0 1))) (* u u (- 3 (* 2 u))))))
    (range 0 8)))))
(def shoulder (track (vec 92 70 70 98 98 74 74 98 92)))
(def elbow (track (vec -88 -80 -80 -92 -92 -82 -82 -92 -88)))
(assembly s6 (instance fork fork (at (rot-z -45) (rot-y 90))))
(assembly s5 (instance s6 s6 (at (move 70 0 6)) (turn x (track (vec 0 0 0 0 90 0 0 0 0)))))
(assembly s4 (instance s5 s5 (at (move 120 0 6)) (turn z (+ 90 shoulder elbow))))
(assembly s3 (instance s4 s4 (at (move 130 0 6)) (turn z (neg elbow))))
(assembly s2 (instance s3 s3 (at (rot-x -90) (move 0 22 45)) (turn z (neg shoulder))))
(assembly s1 (instance s2 s2 (at (move 0 0 41.45)) (turn z (track (vec -40 -40 -40 -40 62 62 62 62 -40)))))
(assembly root (instance s1 s1) (instance wall wall (at (rot-z -80) (move 167.4 29.5 0))))
"#;

#[test]
fn distance_past_a_stuck_box_a_witness_ended_answers_with_it_undecided() {
    let s = sc("stuck");
    let m = s.model("stuck.ink", STUCK);
    let d = &run(&s, &["distance", &m, "--t", "4.3125", "--a", "root/s1/s2/s3/s4/s5/s6/fork", "--b", "root/wall"])["distance"];
    let (lo, at, hi) = (f(&d["lower_proven"]), f(&d["undecided_at"]), f(&d["upper_witness"]));
    assert!(100.0 < lo && lo <= at && at < hi && hi < 110.0, "{}", pretty(d));
}

#[test]
fn shapes_far_outside_the_window_have_bounds_volume_and_claims() {
    let s = sc("far");
    let far = s.model("beyond.ink", FAR);
    let d = &run(&s, &["bounds", &far, "--target", "a"])["targets"][0];
    let (mn, mx, cell) = (nums(&d["min"]), nums(&d["max"]), f(&d["cell"]));
    assert!(d.get("unbounded").is_none() && 1001.0 <= mx[0] && mx[0] <= 1001.0 + 2.0 * cell && mn[0] <= -1.0, "{}", pretty(d));
    let v = &run(&s, &["mass", &far, "--target", "root"])["targets"][0]["volume"];
    let ball = 4.0 * std::f64::consts::PI / 3.0;
    assert!((f(&v["estimate"]) / ball - 1.0).abs() < 0.02, "an instance placed far out: {}", pretty(v));
    assert_eq!(short(&s, &[&far]), map([("gone", "fails"), ("near", "fails")]));
    let clipped = s.model(
        "clipped.ink",
        "(import \"std\")\n(body far (shape (move (sphere 2) 1000 0 0)))\n\
        (require volume-positive (volume (shape-of far) > 32))\n(require self-overlap (overlaps (shape-of far) (shape-of far)))\n",
    );
    assert_eq!(short(&s, &[&clipped]), map([("self-overlap", "holds"), ("volume-positive", "holds")]));
    assert_eq!(short(&s, &[&clipped, "--res", "8"]), map([("self-overlap", "holds"), ("volume-positive", "unknown")]), "at --res 8");
    let d = &run(&s, &["bounds", &clipped])["targets"][0];
    assert!((f(&d["min"][0]) - 998.0).abs() < 0.2 && (f(&d["max"][0]) - 1002.0).abs() < 0.2, "were empty: {}", pretty(d));
    let wit = s.model("witness.ink", "(import \"std\")\n(def f (min (sphere 1) (move (sphere 1) 1000 0 0)))\n(require self (overlaps f f))\n(require lower (volume f > 0.01))\n");
    assert_eq!(short(&s, &[&wit, "--res", "0.5"]), map([("lower", "holds"), ("self", "holds")]));
}

#[test]
fn a_part_moving_out_of_the_window_still_overlaps_itself() {
    let s = sc("moving");
    let m = s.model(
        "time.ink",
        "(import \"std\")\n(body root (shape (move (sphere 1) (* 1000 (/ t 1s)) 0 0)))\n\
        (require missing (empty (shape-of root)))\n(require self (overlaps (shape-of root) (shape-of root)))\n",
    );
    let r = short(&s, &[&m, "--res", "0.5", "--t-span", "0:1"]);
    assert!(r["missing"] == "fails" && r["self"] != "fails", "{r:?}");
}

#[test]
fn interferes_boxes_hold_pieces_far_outside_the_window() {
    let s = sc("broad");
    let m = s.model(
        "broad.ink",
        "(import \"std\")\n(body a (shape (min (sphere 1) (move (sphere 1) 1000 0 0))))\n\
        (body b (shape (min (move (sphere 1) 10 0 0) (move (sphere 1) 1000 0 0))))\n(assembly root (instance a a) (instance b b))\n",
    );
    let d = run(&s, &["interfere", &m, "--res", "2"]);
    assert!(d["overlapping_pairs"] == 1 && d["pairs_apart_by_bounding_boxes"] == 0, "{}", pretty(&d));
}

#[test]
fn an_overlaps_depth_is_its_middles() {
    let s = sc("overlap-depth");
    let d = run(&s, &["interfere", &fixture("overlap-depth.ink")]);
    let pair = d["pairs"].as_array().unwrap().iter().find(|p| p["status"] == "fails").unwrap_or_else(|| panic!("{}", pretty(&d)));
    let depth = f(&pair["depth"]);
    assert!(depth <= 1.25 && depth > 1.249, "{}", pretty(pair));
}

/// A ball that comes within 0.3 mm of another for a few thousandths of the motion, and two that ride one arm 0.3 mm
/// apart: too close at 0.5 mm, with the moment, and held at 0.2 mm.
#[test]
fn a_gap_kept_but_for_a_moment_is_not_kept() {
    let s = sc("near-miss");
    let m = s.model(
        "near-miss.ink",
        "(import \"std\")\n(t-span 0 1s)\n(body ball (shape (sphere 2)))\n(assembly arm (instance c ball) (instance d ball (at (move 0 0 4.3))))\n\
         (assembly root (instance a ball) (instance b ball (at (move (+ 4.3 (* 9 (- 1 (exp (neg (square (/ (- (/ t 1s) 0.531) 0.004))))))) 0 0)))\n\
           (instance arm arm (at (move 60 0 0) (rot-z (* 200 (/ t 1s))))))\n",
    );
    for (least, status) in [("0.5", "fails"), ("0.2", "holds")] {
        let d = run(&s, &["interfere", &m, "--min-clearance", least]);
        let kept = |a: &str| d["pairs"].as_array().unwrap().iter().find(|p| p["pair"][0] == a).map(|p| &p["clearance"]).unwrap_or_else(|| panic!("no row for {a}: {}", pretty(&d)));
        let (near, ride) = (kept("root/a"), kept("root/arm/c"));
        assert!(near["status"] == status && ride["status"] == status && near["ms"].is_number(), "{least}: {}", pretty(&d));
        if status == "fails" {
            assert!((near["t"].as_f64().unwrap() - 0.531).abs() < 0.004 && (near["gap"].as_f64().unwrap() - 0.3).abs() < 0.2, "{}", pretty(near));
        }
    }
}

/// A gap rests on everything its proof reads. An arc of a hair's sagitta is drawn as its chord, give or take an allowance
/// that leaves less than the gap; an offset of a scaled box is a contact zone whose size is only roughly known.
#[test]
fn a_gap_is_not_proven_past_an_allowance_or_a_contact_zone_known_only_roughly() {
    let s = sc("gap-context");
    let plate = "(body plate (shape (max (polygon (vec (vec 0 0) (vec 100 0 4.5e-9) (vec 100 40) (vec 1 40))) (- (abs z) 1))))\n";
    let arc = |head: &str, at: &str| {
        format!("(import \"std\")\n{head}{plate}(body block (shape (move (box 5 0.01 0.01) 102.60000004 20 0)))\n(assembly root (instance a plate) (instance b block{at}))\n")
    };
    let zone = |head: &str, x: f64, z: &str, by: f64| {
        format!(
            "(import \"std\")\n{head}(body part (shape (move (box 0.5 0.5 0.5) {x} 0 0)))\n\
             (assembly root (instance a part) (instance b part (at (move 0 0 {z}))) (contact a b (offset-shape (* {by} (box 2 2 2)) 1)))\n"
        )
    };
    let (moving, near) = ("(t-span 0 1s)\n", "(+ 0.75 (square (- (/ t 1s) 0.5)))");
    let gap = |least| ["--min-clearance", least];
    let stop = ["--keepout-box", "stop:100.10000004,19.995,-0.005:105,20.005,0.005:0.1"];
    let cases = [
        ("arc", arc("", ""), gap("0.1"), "unknown"),
        ("moving-arc", arc(moving, " (at (move (* 0.1 (square (- (/ t 1s) 0.5))) 0 0))"), gap("0.1"), "unknown"),
        ("keepout", format!("(import \"std\")\n{plate}"), stop, "unknown"),
        ("outside-the-zone", zone(moving, 5.0, near, 0.2), gap("0.5"), "unknown"),
        // Too close by an estimate, which has no accuracy.
        ("inside-the-zone", zone("", 1.6, "0.75", 10.0), gap("0.5"), "fails"),
        ("inside-the-moving-zone", zone(moving, 1.6, near, 10.0), gap("0.5"), "fails"),
    ];
    for (name, src, ask, status) in cases {
        let d = run(&s, &["interfere", &s.model(&format!("{name}.ink"), &src), ask[0], ask[1]]);
        let row = if name == "keepout" { &d["keepouts"][0] } else { &d["pairs"][0]["clearance"] };
        assert!(row["status"] == status && row["accuracy"].is_null(), "{name}: {}", pretty(&d));
    }
}

/// A motion only one value of an allowance has: the arc's chord passes through (100, 20), and the arc, a hair past it,
/// sets the part moving. What rides together or stands still does at every value, or is asked over the motion. Written
/// as the motion itself, each fails.
#[test]
fn a_motion_an_allowance_sets_going_is_not_missed() {
    let s = sc("allowed-motion");
    let gap = ["--min-clearance", "0.5"];
    let stop = ["--keepout-box", "stop:-0.5,-0.5,-0.5:0.5,0.5,0.5:0.5"];
    let away = "(assembly pair (instance a part) (instance b part (at (move (+ 1.55 travel) 0 0))))\n(assembly root (instance c pair (at (move 0 (* 10 (/ t 1s)) 0))))";
    let cases: [(&str, f64, f64, &str, &[&str]); 4] = [
        ("ride", 1.0, -0.09, away, &gap),
        ("keepout", 1.0, -0.09, "(assembly root (instance b part (at (move (+ 1.55 travel) 0 0))))", &stop),
        ("zone", 0.5, -4.5, "(assembly root (instance a part) (instance b part (at (move 0 0 0.75))) (contact a b (move (box 3 3 3) travel 0 0)))", &gap),
        ("overlap", 1.0, -0.4, "(assembly root (instance a part) (instance b part (at (move (+ 1.06 travel) 0 0))))", &[]),
    ];
    for (name, side, by, root, ask) in cases {
        for (travels, status) in [(format!("(select (warp p 100 20 0) {by} 0)"), "unknown"), (by.to_string(), "fails")] {
            let src = format!(
                "(import \"std\")\n(t-span 0 1s)\n(def p (polygon (vec (vec 0 0) (vec 100 0 4.5e-9) (vec 100 40) (vec 1 40))))\n\
                 (def travel (* {travels} (/ t 1s)))\n(body part (shape (box {side} {side} {side})))\n{root}\n"
            );
            let m = s.model(&format!("{name}-{status}.ink"), &src);
            let d = run(&s, &[&["interfere", &m], ask].concat());
            let row = if name == "keepout" { &d["keepouts"][0] } else { &d["pairs"][0] };
            let row = if row["clearance"].is_object() { &row["clearance"] } else { row };
            assert!(row["status"] == status, "{name}: {}", pretty(&d));
        }
    }
}

/// Two spheres 0.0495 and 0.055 mm into each other at the start, where the accuracy (0.05 mm) lets no search call it, and
/// one inside the other at the end: the clash is found, and nothing is said of the depth where none was shown.
#[test]
fn a_start_too_close_to_call_leaves_the_clash_at_the_end_to_be_found() {
    let s = sc("open-pose");
    let near = s.model(
        "near.ink",
        "(import \"std\")\n(t-span 0 1s)\n(body a (shape (sphere 1)))\n(body b (shape (move (sphere 1) (min 1.901 (* 1000 (- 1 (/ t 1s)))) 0 0)))\n\
         (assembly root (instance a a) (instance b b))\n",
    );
    let turned = |end: &str| {
        format!(
            "(import \"std\")\n(t-span 0 1s)\n(def dis (min 3.89 (* 5000 (- {end} (/ t 1s)))))\n(body a (shape (sphere 2)))\n\
             (body b (shape (move (sphere 2) (* 0.9780309147241483 dis) (* 0.20845989984609956 dis) 0)))\n(assembly root (instance a a) (instance b b))\n"
        )
    };
    for file in [near, s.model("turned.ink", &turned("1"))] {
        let d = run(&s, &["interfere", &file, "--accuracy", "0.05"]);
        let p = &d["pairs"][0];
        assert!(p["status"] == "fails" && p["t"].as_f64().unwrap() > 0.99, "{}", pretty(&d));
    }
    // Left open, 0.055 mm deep throughout.
    let d = run(&s, &["interfere", &s.model("open.ink", &turned("2"))]);
    let p = &d["pairs"][0];
    assert!(p["status"] == "fails" || p["status"] == "unknown" && !p["hint"].as_str().unwrap().contains("no deeper"), "{}", pretty(&d));
}

#[test]
fn a_motion_past_the_range_of_numbers_is_refused_by_name() {
    let s = sc("endless");
    let m =
        s.model("endless.ink", "(import \"std\")\n(t-span -1e308s 1e308s)\n(body a (shape (sphere 1)))\n(assembly root (instance a a) (instance b a (at (move (/ t 1s) 0 0))))\n");
    let d = s.ink(["interfere", &m]).any();
    assert!(d["error"]["message"].as_str().is_some_and(|e| e.contains("outside ink's range")), "{}", pretty(&d));
}

#[test]
fn interfere_checks_an_unbounded_body_against_every_other() {
    let s = sc("half-pair");
    let m = s.model(
        "half-pair.ink",
        "(import \"std\")\n(body floor (shape z))\n(body ball (shape (move (sphere 1) 1000 0 5)))\n(body hit (shape (move (sphere 1) 1000 0 0)))\n\
        (assembly root (instance floor floor) (instance ball ball) (instance hit hit))\n",
    );
    let d = run(&s, &["interfere", &m]);
    let st = full_pairs(&d);
    assert!(
        st.get("root/floor~root/ball").is_some_and(|v| v == "holds")
            && st.get("root/floor~root/hit").is_some_and(|v| v == "fails")
            && strs(&d["unbounded_items"]) == ["root/floor"],
        "{}",
        pretty(&d)
    );
    let halves = s.model("halves.ink", "(body half (shape x))\n(assembly root (instance a half) (instance b half))\n");
    let p = &run(&s, &["interfere", &halves, "--res", "1"])["pairs"][0];
    assert!(verdict(p) == "fails" && p["overlap_volume"]["estimate"].is_null(), "{}", pretty(p));
    let apart = s.model("apart.ink", "(body a (shape (+ x 1)))\n(body b (shape (- 1 x)))\n(assembly root (instance a a) (instance b b))\n");
    let capped = s.model(
        "capped.ink",
        "(body rod (shape (max (- 1000 x) (- (abs y) 1) (- (abs z) 1))))\n\
        (body cap (shape (- x 1002)))\n(assembly root (instance rod rod) (instance cap cap))\n",
    );
    let mut st = full_pairs(&run(&s, &["interfere", &apart, "--res", "0.5"]));
    st.extend(full_pairs(&run(&s, &["interfere", &capped, "--res", "0.5"])));
    assert!(st.get("root/a~root/b").is_some_and(|v| v == "holds") && st.get("root/rod~root/cap").is_some_and(|v| v == "fails"), "{st:?}");
}

#[test]
fn interfere_asks_to_a_claims_accuracy_and_samples_overlap_volume_every_accuracy() {
    let s = sc("interfere-accuracy");
    let pressed = s.model("interfere-accuracy.ink", "(import \"std\")\n(body b (shape (box 1 1 1)))\n(assembly root (instance a b) (instance c b (at (move 0.95 0 0))))\n");
    let d = run(&s, &["interfere", &pressed]);
    assert!(d["accuracy"] == 0.001 && verdict(&d["pairs"][0]) == "fails", "{}", pretty(&d));
    let d = run(&s, &["interfere", &pressed, "--accuracy", "0.05"]);
    assert!(d["accuracy"] == 0.05 && verdict(&d["pairs"][0]) == "holds", "{}", pretty(&d));
    let p = run(
        &s,
        &[
            "interfere",
            &s.model(
                "overlap-thin.ink",
                "(import \"std\")\n(body plate (shape (box 50 50 5)))\n\
        (assembly root (instance a plate (at (rot-x 30))) (instance b plate (at (move 0 0 4.7) (rot-x 30))))\n",
            ),
        ],
    )["pairs"][0]
        .clone();
    let v = &p["overlap_volume"];
    assert!(verdict(&p) == "fails" && (f(&v["estimate"]) - 750.0).abs() <= 15.0, "{}", pretty(&p));
    let p = run(
        &s,
        &[
            "interfere",
            &s.model(
                "overlap-framed.ink",
                "(import \"std\")\n(body p (shape (box 50 50 5)))\n(body q (shape (box 40 40 5)))\n\
        (assembly root (instance a p (at (rot-x 30))) (instance b q (at (rot-x 30) (move 0 0 4.7))))\n",
            ),
        ],
    )["pairs"][0]
        .clone();
    let v = &p["overlap_volume"];
    let truth = 1600.0 * (5.0 - 4.7 * 30f64.to_radians().cos());
    assert!(verdict(&p) == "fails" && (f(&v["estimate"]) - truth).abs() <= 0.02 * truth, "{}", pretty(&p));
}

#[test]
fn an_ends_frame_is_in_its_parts_own_coordinates() {
    let s = sc("end-frame");
    let d = run(
        &s,
        &[
            "interfere",
            &s.model(
                "zone-framed.ink",
                "(import \"std\")\n(body cube (shape (box 10 10 10)))\n(body block (shape (box 2 2 2)))\n\
        (assembly root (instance a cube) (instance b block (at (move 5 0 0)))\n\
        \x20 (relate (a (at (move 5 0 0))) b (lambda (fa fb sa sb) (relation corner (zone \"the corner\" (sphere 2))))))\n",
            ),
        ],
    );
    assert!(d["overlapping_pairs"] == 0 && verdict(&d["pairs"][0]) == "holds", "{}", pretty(&d["pairs"]));
    let named = "(import \"std\")\n(body cube (shape (box 10 10 10)) (frame hub (at (move 5 0 0))))\n(body block (shape (box 2 2 2)))\n\
        (assembly root (instance a cube (at (move 100 0 0))) (instance b block (at (move 200 0 0)))\n\
        \x20 (relate (a END) b (lambda (fa fb sa sb) (relation at (claim x (nth (get fa \"origin\") 0) 105 105)))))\n";
    assert_eq!(short(&s, &[&s.model("end-named.ink", &named.replace("END", "hub"))]), map([("x", "holds")]));
    let e = refused(&s, &["check", &s.model("end-frame-of.ink", &named.replace("END", "(frame-of a hub)"))]);
    assert!(msg(&e).contains("(PART NAME)"), "{}", pretty(&e));
}

/// An offset of a scaled box is a shape known only roughly. It stays so wherever it is put: as a contact zone moved with
/// its assembly, still and moving, where the exact offset shows the parts too close; and as a part moved each way one is.
#[test]
fn an_offset_known_only_roughly_stays_so_wherever_it_is_put() {
    let s = sc("moved-offset");
    let std = "(import \"std\")\n(t-span 0 1s)\n";
    let rough = "(offset-shape (* 0.2 (box 2 2 2)) 1)";
    for (name, zone, exact) in [("rough", rough, false), ("exact", "(offset-shape (box 2 2 2) 1)", true)] {
        for (how, z, at, ask) in [("moving", "(+ 0.75 (square (- (/ t 1s) 0.5)))", "(* 10 (/ t 1s))", vec!["--min-clearance", "0.5"]), ("still", "0.1", "10", vec![])] {
            let src = format!(
                "{std}(body part (shape (move (box 0.5 0.5 0.5) 5 0 0)))\n\
                 (assembly pair (instance a part) (instance b part (at (move 0 0 {z}))) (contact a b {zone}))\n\
                 (assembly root (instance unit pair (at (move {at} 0 0))))\n"
            );
            let m = s.model(&format!("{name}-{how}.ink"), &src);
            let d = run(&s, &[vec!["interfere", &m], ask].concat());
            assert_eq!(d["verdict"], if exact { "failed" } else { "incomplete" }, "{name} {how}: {}", pretty(&d));
        }
    }
    let part = |shape: &str| {
        format!(
            "{std}(body a (shape {shape}))\n(body b (shape (box 0.5 0.5 0.5)))\n(assembly in (instance a a) (instance b b (at (move 5 0 3))))\n\
             (assembly mid (instance in in (at (mirror-y) (rot-x 20))))\n(assembly root (instance mid mid (at (rot-z (* 40 (/ t 1s))))))\n"
        )
    };
    s.model("moved.ink", &part(&format!("(move {rough} 5 0 0)")));
    let imported = format!("{std}(import \"moved.ink\" as m)\n(assembly root (instance o m.mid (at (move 0 0 (* 3 (/ t 1s))))))\n");
    let ways = [
        part(&format!("(place {rough} (at (move 5 0 0) (rot-z 30)))")),
        part(&format!("(scale (move {rough} 5 0 0) 1.1)")),
        part(&format!("(mirror-x (move {rough} -5 0 0))")),
        // Read at another time, when alone it is rough.
        part("(warp (offset-shape (* (select (- t 5s) 1 0.2) (box 2 2 2)) 1) (- x 5) y z (+ t 10s))"),
        imported,
    ];
    for (k, src) in ways.iter().enumerate() {
        let d = run(&s, &["interfere", &s.model(&format!("way-{k}.ink"), src)]);
        let p = &d["pairs"][0];
        assert!(p["status"] == "fails" && p["accuracy"].is_null() && p["offsets"].is_array(), "{src}{}", pretty(&d));
    }
}

#[test]
fn a_contact_zone_read_as_0_excuses_no_overlap() {
    let s = sc("zone-0");
    for at in ["", " (slide x (* 1mm/s t))"] {
        let m = s.model(
            "zone.ink",
            &format!(
                "(import \"std\")\n(param zone 0)\n(body b (shape (box 2 2 2)))\n(assembly root (instance a b (at){at}) (instance b b (at){at}) (contact a b zone))\n(t-span 0 1s)\n"
            ),
        );
        let d = run(&s, &["interfere", &m]);
        assert!(d["pairs"][0]["status"] == "fails", "{at}: {}", pretty(&d));
    }
}

#[test]
fn mirrored_assembly_preserves_mass_contacts_and_watertight_mesh() {
    let s = sc("mirrored-assy");
    let m = s.model(
        "mirror.ink",
        r#"(import "std")
(body bracket (shape (angle-at (vec 10 0 0) (vec 1 0 0) (vec 0 1 0) 12 10 2 8)) (attr material "aluminum-6061"))
(body pin (shape (rod-z 2 -2 10 16 1)) (attr material "steel"))
(assembly side
  (instance b bracket)
  (instance p pin)
  (contact p b (rod-z 2.5 -3 11 16 1)))
(assembly root
  (instance right side)
  (instance left side (at (mirror-x))))"#,
    );
    let chk = run(&s, &["check", &m]);
    assert_eq!(chk["warnings"].as_array().unwrap().len(), 0, "{}", pretty(&chk));
    let inf = run(&s, &["interfere", &m]);
    assert_eq!(inf["overlapping_pairs"], 0, "{}", pretty(&inf));
    let mr = run(&s, &["mass", &m, "--target", "root/right"])["total"]["mass"].as_f64().unwrap();
    let ml = run(&s, &["mass", &m, "--target", "root/left"])["total"]["mass"].as_f64().unwrap();
    assert!(mr > 0.0 && (mr - ml).abs() < 1e-4 * mr, "mirrored mass mismatch: right={mr}, left={ml}");
    let stl = s.path("left.stl");
    let mesh = run(&s, &["mesh", &m, "--target", "root/left", "--out", &stl]);
    for t in mesh["objects"].as_array().unwrap() {
        assert!(t["watertight"] == true && t["mesh_volume"].as_f64().unwrap() > 0.0, "mirrored mesh should be watertight with positive volume: {}", pretty(t));
    }
}

#[test]
fn frc_gusseted_2x1_elevator_joint_passes_check_mass_and_interfere() {
    let s = sc("frc-elevator-joint");
    let m = s.model(
        "elevator-joint.ink",
        r#"(import "std")
(def gusset-th 0.125in)
(def bolt-grip (+ 1in gusset-th))
(def pitch (/ 1in 32))
(def joint-stack
  (fastener-stack
    (map (lambda (p) (hole-frame +z (nth p 0) (nth p 1) gusset-th))
         (vec (vec -0.5in -0.5in) (vec 0.5in -0.5in)
              (vec -0.5in 0.5in)  (vec 0.5in 0.5in)
              (vec 1.5in -0.5in)  (vec 1.5in 0.5in)))
    bolt-grip 0.1005in pitch))

(body upright
  (shape (box-tube-2x1 12in 0.125in "grid"))
  (attr material "aluminum-6061")
  (frame end-0 (tube-face-frame 2in 1in 12in "end-0"))
  (frame end-1 (tube-face-frame 2in 1in 12in "end-1"))
  (frame +x (tube-face-frame 2in 1in 12in "+x"))
  (frame front (tube-face-frame 2in 1in 12in "front")))
(body crossbar
  (shape (box-tube-2x1 6in 0.125in "grid"))
  (attr material "aluminum-6061")
  (frame end-0 (tube-face-frame 2in 1in 6in "end-0"))
  (frame end-1 (tube-face-frame 2in 1in 6in "end-1")))
(body gusset
  (shape (stack-drill (gusset-z (vec (vec -1in -1in) (vec 2in -1in) (vec 2in 1in) (vec -1in 1in)) 0 gusset-th) joint-stack))
  (attr material "aluminum-6061")
  (frame back (flip-z)))
(body bolt
  (shape (schematic-bolt 0.190in 1.5in 0.156in 0.12in))
  (attr material "steel")
  (frame seat (flip-z)))
(body nylock
  (shape (min
    (schematic-nut 0.375in 0.187in 0.098in)
    (tag nylon-insert (extrude-z (ring-2d 0.088in 0.12in) 0.12in 0.187in))))
  (attr material "steel")
  (frame seat (flip-z)))

(assembly root
  (instance u upright)
  (instance c crossbar (mate-face (tube-hole-frame (frame-of u) 2in 1in "+x" 9)) end-0)
  (instance g gusset (mate-face (tube-hole-frame (frame-of u) 2in 1in "front" 9)) back)
  (bolt-pattern j (stack-at joint-stack (frame-of g))
    (bolt bolt)
    (nut nylock)))"#,
    );
    let chk = run(&s, &["check", &m]);
    assert_eq!(chk["warnings"].as_array().unwrap().len(), 0, "{}", pretty(&chk));
    let inf = run(&s, &["interfere", &m]);
    assert_eq!(inf["overlapping_pairs"], 0, "{}", pretty(&inf));

    // Verify real WCP-1025 2x1 (47in = 1193.8mm, 1/8" wall, grid) and WCP-1023 1x1 (47in, 1/8" wall, grid) masses.
    let spec_model = s.model(
        "wcp-tubes.ink",
        r#"(import "std")
(body wcp1025 (shape (box-tube-2x1 47in 0.125in "grid")) (attr material "aluminum-6061"))
(body wcp1023 (shape (box-tube-1x1 47in 0.125in "grid")) (attr material "aluminum-6061"))"#,
    );
    // WCP-1025 published mass: 1305.44 g (6061-T6 aluminum @ 2.70 g/cm^3).
    let m2x1 = run(&s, &["mass", &spec_model, "--target", "wcp1025"])["total"]["mass"].as_f64().unwrap();
    assert!((m2x1 - 1305.44).abs() < 10.0, "47in 2x1x0.125 grid tube mass={m2x1}g, expected ~1305.44g");
    // 1x1x0.125 grid: section (25.4^2 - 19.05^2)*1193.8 = 336960.5 mm^3 minus 93*4*pi*(4.9784/2)^2*3.175 = 22990.7 mm^3 -> ~847.7 g.
    let m1x1 = run(&s, &["mass", &spec_model, "--target", "wcp1023"])["total"]["mass"].as_f64().unwrap();
    assert!((m1x1 - 847.7).abs() < 8.0, "47in 1x1x0.125 grid tube mass={m1x1}g, expected ~847.7g");
}

#[test]
fn cable_clearance_reports_a_world_witness_for_a_routed_wire() {
    let s = sc("cable-gap");
    let file = s.model(
        "cable-gap.ink",
        r#"(import "std")
        (def loom (wire-bundle (cable-port (vec 0 0 -20) (vec 0 0 1) 2 (vec 1 0 0))
                               (cable-port (vec 0 0 20) (vec 0 0 -1) 2 (vec 1 0 0))
                               inf 3 1 0.2 6 (vec "blue")))
        (body jacket (shape (cable-shape loom)))
        (body band (shape (box 2 8 6)))
        (body former (shape (subtract (box 6 6 6) (cable-shape loom))))
        (assembly root (instance former former) (instance motor-a jacket (at (move 10 20 30)))
          (instance belt band (at (move 14 20 30)) (slide y 0)))"#,
    );
    let result = s.ink(["check", &file, "--cable-clearance", "4"]).any();
    assert_eq!(result["verdict"], "failed", "{result}");
    assert_eq!(result["cable_clearance"]["cables"].as_array().unwrap().len(), 1);
    let f = &result["cable_clearance"]["findings"][0];
    assert_eq!(f["cable"], "root/motor-a");
    assert_eq!(f["hazard"], "root/belt");
    assert_eq!(f["required_mm"], 4.);
    assert!((f["clearance_mm"].as_f64().unwrap() - 2.).abs() < 0.001);
    let p = nums(&f["hazard_point_mm"]);
    assert!((p[0] - 13.).abs() < 0.001 && (p[1] - 20.).abs() < 0.05 && (27.0..=33.0).contains(&p[2]), "{result}");
    assert_eq!(s.ink(["check", &file, "--cable-clearance", "1.9"]).any()["verdict"], "passed");
}

#[test]
fn bought_cables_keep_their_length_and_clear_as_the_far_board_moves() {
    // The far board slides 45 mm closer (near), and rises, shifts and turns
    // about all three axes (turn). A 150 mm jumper and a 150 mm ribbon must
    // keep their lengths and be proved clear of the base and each other.
    let s = sc("bought-cable");
    let m = s.model(
        "bought.ink",
        r##"(import "std")
(param near 0)
(param turn 0)
(def far (at (rot-z 90) (rot-y -90) (rot-x (* 40 turn)) (rot-y (* 15 turn)) (rot-z (* 25 turn))
             (move (- 110 (* 45 near)) (* 18 turn) (* 12 turn))))
(def plate (move (box 170 90 4) 50 0 -12))
(def jumper (wire-bundle (cable-port (vec 0 -10 0) (vec 1 0 0) 4 (vec 0 1 0)) (port-at (offset-frame far -10 0 0) 4)
              plate 1.25 .43 .2 10 (vec "#C82D26" "#1E2024" "#1E2024" "#F5F2EA") (length 150)))
(def flex (ribbon-cable (cable-port (vec 0 12 0) (vec 1 0 0) 4 (vec 0 1 0)) (port-at (offset-frame far 12 0 0) 4)
            (min plate (cable-shape jumper)) 12 .2 .5 10 "#DFD6C7" (length 150mm)))
(def cuts (concat (cut-lengths jumper) (cut-lengths flex)))
(def rise (nth (path-point (nth (cable-paths flex) 0) 75) 2))
(body base (shape plate))
(body ribbon (shape (cable-shape flex)))
(for i (range 4) (body wire-$i (shape (nth (cable-shapes jumper) i))))
(assembly root (instance base base) (instance ribbon ribbon) (for i (range 4) (instance wire-$i wire-$i)))
(require cut (value (reduce max (map (lambda (c) (abs (- c 150))) cuts)) < 0.05))
(require above-base (disjoint (shape-of root/ribbon) (shape-of root/base)))
"##,
    );
    for pose in ["0", "0.25", "0.5", "0.75", "1"] {
        let (near, turn) = (format!("near={pose}"), format!("turn={pose}"));
        let at = |command: &'static str| [command, m.as_str(), "--param", near.as_str(), "--param", turn.as_str()];
        let cuts = nums(&run(&s, &[&at("check")[..], &["--name", "cuts"]].concat())["value"]);
        assert_eq!(cuts.len(), 5);
        assert!(cuts.iter().all(|c| (c - 150.).abs() < 1e-6), "pose {pose}: {cuts:?}");
        let proof = s.ink([&at("interfere")[..], &["--require-proven"]].concat()).run();
        let d = proof.json();
        assert!(proof.code == Some(0) && d["all_pairs_proven_clear"] == true && d["undecided_pairs"] == 0, "pose {pose}: {}", pretty(&d));
        let claims = s.ink([&at("require")[..], &["--require-proven"]].concat()).run();
        assert_eq!(claims.code, Some(0), "pose {pose}: {}", pretty(&claims.json()));
    }
    // Slid closer, the same length has more slack to bow out.
    let rises: Vec<f64> = ["0", "0.5", "1"].iter().map(|n| f(&run(&s, &["check", &m, "--name", "rise", "--param", &format!("near={n}")])["value"])).collect();
    assert!(rises.windows(2).all(|w| w[1] > w[0]), "{rises:?}");
    let short = s.model("short.ink", &std::fs::read_to_string(&m).unwrap().replace("(length 150mm)", "(length 60)"));
    let d = refused(&s, &["check", &short, "--name", "cuts"]);
    assert!(msg(&d).starts_with("cable length 60.0 mm is too short: the shortest clear route found needs "), "{}", pretty(&d));
}

/// Which side of a polygon's edge a point on it lies chose the design as it loaded. Neither a part kept out of a volume nor a gap
/// is shown by the one it was drawn at, and the other of the two is in the way of both.
#[test]
fn a_design_drawn_by_one_side_of_an_edge_clears_nothing() {
    let s = sc("edge-drawn");
    let model = |name: &str, on: &str, root: &str| {
        let src = format!("(import \"std\")\n(def face (polygon (vec (vec 0 0) (vec 3 4) (vec 0 4))))\n(def on (warp face {on} 0))\n{root}\n");
        s.model(&format!("{name}.ink"), &src)
    };
    let alone = "(body root (shape (sphere (if (> on 0) 1 6))))";
    let two = "(body ball (shape (sphere 1)))\n(assembly root (instance a ball) (instance b ball (at (move (if (> on 0) 6 1) 0 0))))";
    let kept = |m: &str| run(&s, &["interfere", m, "--keepout-box", "hand:3,-1,-1:4,1,1"]);
    let apart = |m: &str| run(&s, &["distance", m, "root/a", "root/b", "--min-clearance", "1"]);
    // Well outside, it is the one drawn.
    let (k, d) = (kept(&model("alone-out", "-5 2", alone)), apart(&model("two-out", "-5 2", two)));
    assert!(k["all_pairs_proven_clear"] == true && d["clearance"]["status"] == "holds" && d["distance"]["lower_proven"].as_f64() > Some(3.9), "{} {}", pretty(&k), pretty(&d));
    let on = model("alone-on", "0.1875 0.25", alone);
    let e = refused(&s, &["interfere", &on, "--keepout-box", "hand:3,-1,-1:4,1,1"]);
    let why = msg(&e);
    assert!(why.contains("may go either way, at") && why.contains("alone-on.ink:4"), "{why}");
    let d = apart(&model("two-on", "0.1875 0.25", two));
    assert!(d["clearance"]["status"] == "unknown" && d["distance"]["lower_proven"] == 0.0 && d["overlapping"].is_null(), "{}", pretty(&d));
}
