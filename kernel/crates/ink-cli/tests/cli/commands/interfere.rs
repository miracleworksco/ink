use super::*;
use serde_json::json;

fn pairs(d: &Value) -> &Vec<Value> {
    d["pairs"].as_array().unwrap()
}

fn uncached(rows: &[Value]) -> usize {
    rows.iter().filter(|p| p.get("cached") != Some(&Value::Bool(true))).count()
}

fn summary(rows: &[Value]) -> Vec<(String, String, bool)> {
    rows.iter().map(|p| (p["pair"].to_string(), verdict(p), p["cached"] == true)).collect()
}

#[test]
fn seated_screws_hold_to_the_accuracy_and_threads_are_excused_by_their_zones() {
    let shelf = shelf();
    let d = ink(["interfere", &shelf, "--target", "bracket-set"]);
    assert_eq!(d["all_pairs_proven_clear"], true);
    let rows = pairs(&d);
    assert!(
        d["overlapping_pairs"] == 0 && !rows.is_empty() && rows.iter().all(|p| verdict(p) == "holds" && p["accuracy"] == 0.001),
        "screw heads seated on the brackets hold to the accuracy: {:?}",
        summary(rows)
    );
    assert!(d["accuracy"] == 0.001, "{}", pretty(&d));
    let d = ink(["interfere", &shelf]);
    let zoned: Vec<&Value> = pairs(&d).iter().filter(|p| p.get("contact_zones").is_some_and(|z| !z.is_null() && z.as_array().is_none_or(|a| !a.is_empty()))).collect();
    assert!(
        d["overlapping_pairs"] == 0 && zoned.len() == 4 && zoned.iter().all(|p| verdict(p) != "fails"),
        "the shelf's screws thread into the board inside their contact zones: {}",
        pretty(&Value::Array(zoned.iter().map(|p| (*p).clone()).collect()))
    );
}

fn threads(place: &str) -> String {
    format!(
        "(import \"std\")\n(body insert (shape (subtract (cylinder-z 3 4) (- (thread-iso 3 .5) .05))))\n\
(body screw (shape (max (thread-iso 2.9 .5) (cylinder-z 2 8))))\n(assembly root (instance insert insert) (instance screw screw (at {place})))\n"
    )
}

#[test]
fn threads_in_phase_hold_outright_and_out_of_phase_fail() {
    let s = Scratch::new("threads");
    let pair = |place: &str| {
        let d = s.ink(["interfere", &s.model(&format!("threads-{}.ink", place.len()), &threads(place)), "--accuracy", "0.02575"]).ok();
        pairs(&d)[0].clone()
    };
    let seated = pair("(move 0 0 1.5)");
    assert!(verdict(&seated) == "holds" && seated["held"] == "outright", "{}", pretty(&seated));
    let turned = pair("(rot-z 180) (move 0 0 1.5)");
    assert!(verdict(&turned) == "fails", "{}", pretty(&turned));
}

/// A clash in motion says when it first happens, up to when the two are proven clear, how deep it gets and when, and what
/// parts them there: in JSON, and in the line `check` gives. One that clashes from the start says so.
#[test]
fn a_clash_in_motion_says_when_it_first_happens_and_how_deep_it_gets() {
    let s = Scratch::new("clash-times");
    let model = |name: &str, drive: &str| {
        s.model(
            name,
            &format!(
                "(import \"std\")\n(t-span 0 1s)\n(body slab (shape (box 10 10 10)))\n\
                 (assembly root (instance a slab) (instance b slab (at (move 20 0 0)) (slide x {drive})))"
            ),
        )
    };
    let near = |x: &Value, want: f64, by: f64| x.as_f64().is_some_and(|x| (x - want).abs() < by);
    // Out to 2 mm into it at half a second, and back: they touch where 12 sin (180 t) is 10.
    let m = model("reach.ink", "(* -12 (sin (* 180deg/s t)))");
    let row = pairs(&s.ink(["interfere", &m]).ok())[0].clone();
    let (first, touch) = (&row["first_clash"], (10.0f64 / 12.0).asin() / std::f64::consts::PI);
    assert!(near(&first["t"], touch, 1e-3) && near(&first["proven_clear_until"], touch, 1e-3) && near(&first["depth"], 0.0, 0.01), "{}", pretty(&row));
    assert!(near(&row["t"], 0.5, 0.02) && near(&row["depth"], 1.0, 0.01), "{}", pretty(&row));
    assert!(near(&row["parted_by"]["by"], 2.0, 0.02) && row["parted_by"]["move"] == "root/b", "{}", pretty(&row));
    let said = pretty(&s.ink(["check", &m, "--stage", "proof"]).any());
    assert!(said.contains("root/a and root/b overlap by at least 0.9999 mm at t = 0.5 s (first at t = 0.31") && said.contains("s, proven clear until 0.31"), "{said}");
    let m = model("from-start.ink", "(+ -11 (* 5mm/s t))");
    let row = pairs(&s.ink(["interfere", &m]).ok())[0].clone();
    assert!(near(&row["first_clash"]["t"], 0.0, 1e-12) && row["first_clash"]["proven_clear_until"].is_null() && near(&row["depth"], 0.5, 0.01), "{}", pretty(&row));
}

/// How far clashes in motion are looked into is counted, so a busy machine says what an idle one does, and what was not
/// looked into says so: no row is left without a word.
#[test]
fn clashes_past_what_one_call_looks_into_say_so() {
    let s = Scratch::new("many-clashes");
    let m = s.model(
        "many.ink",
        "(import \"std\")\n(t-span 0 1s)\n(body slab (shape (box 10 10 10)))\n\
         (assembly root (for i (range 40) (instance a-$i slab (at (move 0 (* 30 i) 0))) (instance b-$i slab (at (move 20 (* 30 i) 0)) (slide x (* -12 (sin (* 180deg/s t)))))))\n",
    );
    let rows = pairs(&s.ink(["interfere", &m]).ok()).to_vec();
    let clashes: Vec<&Value> = rows.iter().filter(|p| verdict(p) == "fails").map(|p| &p["first_clash"]).collect();
    let (told, left): (Vec<&Value>, Vec<&Value>) = clashes.iter().partition(|c| c["t"].is_number());
    assert!(clashes.len() == 40 && told.len() >= 11 && !left.is_empty() && left.iter().all(|c| c["not_looked_for"].as_str().unwrap().contains("--target root/a-")), "{clashes:?}");
}

/// The depth said is no more than the one found, in words and to an agent, and says so wherever it stands.
#[test]
fn a_depth_is_never_said_to_be_more_than_was_found() {
    let s = Scratch::new("depth-down");
    let cubes = |more: &str| {
        s.model("cubes.ink", &format!("(import \"std\")\n(body slab (shape (box 10 10 10)))\n(assembly root (instance a slab) (instance b slab (at (move 9.7482 0 0))) {more})"))
    };
    let m = cubes("");
    let row = pairs(&s.ink(["interfere", &m]).ok())[0].clone();
    assert!((row["depth"].as_f64().unwrap() - 0.1259).abs() < 1e-6 && row["depth_is"] == "at least", "{}", pretty(&row));
    let said = pretty(&s.ink(["check", &m, "--stage", "proof"]).any());
    assert!(said.contains("overlap by at least 0.1258 mm"), "{said}");
    let held = pairs(&s.ink(["interfere", &cubes("(contact a b (box 100 100 100))")]).ok())[0].clone();
    assert!(held["allowed_overlap"]["depth_is"] == "at least", "{}", pretty(&held));
}

/// What a contact hides and how deep, a contact that hides nothing, an overlap as deep as the accuracy, and a move that
/// parts two solids: what a row says besides its verdict.
#[test]
fn a_row_says_how_deep_a_contact_hides_an_overlap_and_what_parts_one() {
    let s = Scratch::new("overlaps-told");
    let run = |name: &str, body: &str, more: &[&str]| {
        let f = s.model(&format!("{name}.ink"), &format!("(import \"std\")\n(body slab (shape (box 10 10 10)))\n(body boss (shape (subtract (box 16 16 6) (cylinder-z 2.3 8))))\n(body plug (shape (cylinder-z 2.5 4)))\n(assembly root {body})"));
        s.ink([&["interfere", &f as &str], more].concat()).ok()
    };
    let near = |x: &Value, want: f64| (x.as_f64().unwrap() - want).abs() < 0.01;
    let held =
        run("held", "(instance a slab) (instance b slab (at (move 0 0 5))) (instance c slab (at (move 90 0 0))) (contact a b (box 100 100 100)) (contact a c (box 1 1 1))", &[]);
    assert!(near(&pairs(&held)[0]["allowed_overlap"]["depth"], 2.5), "{}", pretty(&held));
    assert_eq!(held["contacts_holding_nothing"], json!([["root/a", "root/c"]]), "{}", pretty(&held));
    // The bare overlap also reads the solved input when a contact permits it.
    let solved = run("solved", r#"(instance a slab) (instance b slab (at (move 0 0 (estimate-when 5 1 "offset")))) (contact a b (box 100 100 100))"#, &[]);
    assert!(near(&pairs(&solved)[0]["allowed_overlap"]["depth"], 2.5), "{}", pretty(&solved));
    let fit = "(relate a b (lambda (fa fb sa sb) (relation press (zone \"all\" (box 100 100 100)))))";
    let fits = run("fits", &format!("(instance a slab) (instance b slab (at (move 0 0 10))) (instance c slab (at (move 90 0 0))) {fit} {}", fit.replace("a b", "a c")), &[]);
    assert_eq!(fits["contacts_holding_nothing"], json!([["root/a", "root/c"]]), "a stated fit whose parts meet is not idle: {}", pretty(&fits));
    let sunk = pairs(&run("sunk", "(instance a slab) (instance b slab (at (move 0 0 9.5)))", &[]))[0].clone();
    assert!(near(&sunk["depth"], 0.25) && near(&sunk["parted_by"]["by"], 0.5) && sunk["parted_by"]["along"] == json!([0.0, 0.0, 1.0]), "{}", pretty(&sunk));
    let tie = pairs(&run("tie", "(instance a boss) (instance b plug)", &["--accuracy", "0.1"]))[0].clone();
    let hint = tie["hint"].as_str().unwrap();
    assert!(verdict(&tie) == "unknown" && near(&tie["overlap"]["depth"], 0.1) && hint.contains("overlap by at least 0.09999 mm"), "{}", pretty(&tie));
    assert!(hint.contains("0.1 mm was inconclusive") && hint.contains("half that setting") && !hint.contains("the pair fails"), "{hint}");
    let pin = pairs(&run("pin", "(instance a boss) (instance b plug)", &["--accuracy", "0.05"]))[0].clone();
    assert!(verdict(&pin) == "fails" && pin["parted_by"].is_null(), "no side step clears a plug from its hole: {}", pretty(&pin));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to threads or interfere over tolerances")]
fn a_seated_thread_moved_over_a_tolerance_holds_only_where_every_value_is_clear() {
    let s = Scratch::new("threads-ranged");
    let pair = |tol: f64| {
        let text = format!("(param lift 0 (tol 0 {tol}))\n{}", threads("(move 0 0 (+ 1.5 lift))"));
        let d = s.ink(["interfere", &s.model(&format!("lift-{tol}.ink"), &text), "--accuracy", "0.02575"]).ok();
        pairs(&d)[0].clone()
    };
    let wide = pair(0.25);
    assert!(verdict(&wide) != "holds", "{}", pretty(&wide));
    let narrow = pair(0.005);
    assert!(verdict(&narrow) == "holds" && narrow["held"] == "outright", "{}", pretty(&narrow));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to interfere's t-ranged proof of parts on a path (a chain's links)")]
fn a_chain_of_links_is_proven_clear_over_its_run_with_no_pair_left_to_its_moments() {
    let d = ink(["interfere", &root("examples/chain-drive.ink")]);
    assert!(d["all_pairs_proven_clear"] == true && d["undecided_pairs"] == 0 && d["overlapping_pairs"] == 0, "{}", pretty(&d));
    // Two sprockets and 32 links: each link against its neighbours' neighbours and the wheels it passes.
    assert!(pairs(&d).len() >= 100, "{} pairs asked", pairs(&d).len());
    for p in pairs(&d) {
        assert!(verdict(p) == "holds" && p["motion"]["how"] == "t ranged" && p["motion"]["span"] == json!([0.0, 2.0]), "{}", pretty(p));
    }
}

#[test]
fn parts_seated_by_frames_hold_guaranteed() {
    let d = ink(["interfere", &fixture("frames.ink")]);
    assert!(!pairs(&d).is_empty() && pairs(&d).iter().all(|p| verdict(p) == "holds"), "{}", pretty(&d));
}

const UNIT: &str = "(import \"std\")\n(body plate (shape (box 20 20 2)))\n(body pin (shape (move (cylinder-z 2 10) 3 0 4)))\n\
(body cap (shape (move (box 6 6 2) -6 0 2)))\n(assembly unit (instance plate plate) (instance pin pin) (instance cap cap))\n";
const PLACES: [&str; 5] = ["(move 100 0 0)", "(move 0 250.3 7)", "(rot-z 30) (move -400 10 0)", "(rot-x 90) (move 1e5 -3e4 12.25)", "(rot-y 90) (move 3 -700 1)"];

#[test]
fn copies_of_a_subassembly_ask_its_pairs_once_each_witness_where_its_copy_lies() {
    let s = Scratch::new("copies");
    let copies = |n: usize| {
        let body: String = PLACES[..n].iter().enumerate().map(|(k, w)| format!(" (instance c{k} unit (at {w}))")).collect();
        s.model(&format!("copies-{n}.ink"), &format!("{UNIT}(assembly root{body})\n"))
    };
    let mut stored = vec![];
    let mut d = Value::Null;
    let five = copies(5);
    for m in [copies(1), five.clone()] {
        let cache = s.path(&format!("cache-{}", stored.len()));
        d = s.ink(["interfere", &m]).env("XDG_CACHE_HOME", &cache).ok();
        stored.push(files_under(&std::path::Path::new(&cache).join("ink/answers")));
    }
    let rows = pairs(&d);
    assert!(
        rows.len() == 10 && d["overlapping_pairs"] == 5 && uncached(rows) == 2,
        "five copies' pairs are two questions: each copy's rows but the first's cached: {:?}",
        summary(rows)
    );
    if !no_cache() {
        assert!(stored[0] == stored[1] && stored[0] > 0, "five copies store the kernel answers one copy does: {stored:?}");
    }
    let mut inside = vec![];
    for p in rows.iter().filter(|p| p.get("witness").is_some()) {
        let deepest = p["pair"].as_array().unwrap().iter().map(|t| value_at(&five, t.as_str().unwrap(), &p["witness"], &[])).fold(f64::MIN, f64::max);
        inside.push((p["pair"][0].as_str().unwrap().split('/').nth(1).unwrap().to_string(), deepest));
    }
    let mut copies_seen: Vec<&str> = inside.iter().map(|(c, _)| c.as_str()).collect();
    copies_seen.sort();
    assert!(
        copies_seen == ["c0", "c1", "c2", "c3", "c4"] && inside.iter().all(|(_, v)| *v < -0.05),
        "each copy's witness lies deeper than the accuracy inside both of its parts, where that copy is: {inside:?}"
    );
}

#[test]
fn a_witness_cube_lies_inside_both_parts_in_a_copy_turned_45_degrees() {
    let s = Scratch::new("slab");
    let slab = s.model(
        "slab.ink",
        "(import \"std\")\n(body block (shape (box 10 10 10)))\n(body plate (shape (move (box 4 4 4) 6.7 0 0)))\n\
(assembly unit (instance block block) (instance plate plate))\n\
(assembly root (instance c0 unit (at (rot-z 45) (move 100 0 0))) (instance c1 unit (at (rot-z 45) (move 0 100 0))))\n",
    );
    let d = ink(["interfere", &slab, "--accuracy", "0.1"]);
    let mut corners = vec![];
    for p in pairs(&d).iter().filter(|p| p.get("witness").is_some()) {
        let h = num(&p["accuracy"]);
        let w: Vec<f64> = p["witness"].as_array().unwrap().iter().map(num).collect();
        let pts: Vec<Value> = (0..8).map(|k| json!([0, 1, 2].map(|a| w[a] + if k >> a & 1 == 0 { -h } else { h }))).collect();
        for t in p["pair"].as_array().unwrap() {
            corners.push(max_value_at(&slab, t.as_str().unwrap(), &pts));
        }
    }
    assert!(corners.len() == 4 && corners.iter().all(|&v| v <= 0.0), "both copies' pairs fail with a witness whose cube is inside both parts: {corners:?}");
}

fn nuts(r: f64) -> String {
    let inst: String = (0..4)
        .map(|k| {
            format!(
                " (instance n{k} nut (at (rot-z {}) (rot-x {}) (move {} {} 8))) (instance s{k} screw (at (move 0 0 0.35) (frame-of n{k})))",
                37 * k,
                11 * k,
                10.3 + 25.1 * k as f64,
                3.7 * k as f64
            )
        })
        .collect();
    format!(
        "(import \"std\")\n(body nut (shape (subtract (box 8 8 4) (cylinder-z 1.6 10))))\n(body screw (shape (min (cylinder-z {r} 12) (move (cylinder-z 2.75 3) 0 0 4))))\n(assembly root{inst})\n"
    )
}

#[test]
fn pairs_placed_alike_are_one_question_wherever_each_lies() {
    let s = Scratch::new("nuts");
    let fresh = |m: &str| s.ink(["interfere", m]).env("INK_NO_CACHE", "1").ok();
    let d = fresh(&s.model("nuts.ink", &nuts(1.5)));
    let rows = pairs(&d);
    assert!(rows.len() == 4 && rows.iter().all(|p| verdict(p) == "holds") && uncached(rows) == 1, "{:?}", summary(rows));
    let fat = s.model("nuts-fat.ink", &nuts(2.4));
    let d = fresh(&fat);
    let rows = pairs(&d);
    let inside: Vec<f64> = rows
        .iter()
        .filter(|p| p.get("witness").is_some())
        .map(|p| p["pair"].as_array().unwrap().iter().map(|t| value_at(&fat, t.as_str().unwrap(), &p["witness"], &[])).fold(f64::MIN, f64::max))
        .collect();
    assert!(rows.len() == 4 && uncached(rows) == 1 && inside.len() == 4 && inside.iter().all(|&v| v < -0.05), "{:?} {inside:?}", summary(rows));
}

#[test]
fn a_nut_seated_a_third_of_a_turn_round_its_screw_is_one_question() {
    let s = Scratch::new("nut-thirds");
    for h in ["37.5", "5.2"] {
        let m = s.model(
            &format!("thirds-{h}.ink"),
            &format!(
                "(import \"std\")\n(body nut (shape (subtract (cylinder-z 2.5 2) (- (thread-iso 2.5 .45) .05))))\n\
                 (body screw (shape (max (thread-iso 2.45 .45) (move (cylinder-z 1.3 40) 0 0 20))))\n\
                 (assembly joint (instance screw screw) (instance nut nut (at (along-thread {h} .45))))\n\
                 (assembly root (instance c0 joint (at (rot-y 30) (move 10 0 0))) (instance c1 joint (at (rot-x 50) (rot-z 10) (move -40 7 3))))\n"
            ),
        );
        let d = s.ink(["interfere", &m]).env("INK_NO_CACHE", "1").ok();
        let rows = pairs(&d);
        assert!(rows.len() == 2 && rows.iter().all(|p| verdict(p) == "holds") && uncached(rows) == 1, "{h}: {:?}", summary(rows));
    }
}

#[test]
fn interfere_asks_to_a_micron_or_the_accuracy_given() {
    let s = Scratch::new("press-fit");
    let help = s.ink(["help", "interfere"]).text();
    let accuracy = help.lines().find(|line| line.trim_start().starts_with("--accuracy")).unwrap();
    assert!(accuracy.contains("0.001 mm") && accuracy.contains("twice"), "{accuracy}");
    let m = s.model(
        "fit.ink",
        "(import \"std\")\n(param shaft-d 10.4)\n(body bush (shape (subtract (cylinder-z 10 12) (cylinder-z 5 20))))\n\
        (body shaft (shape (cylinder-z (/ shaft-d 2) 12)))\n(assembly fit (instance b bush) (instance s shaft))\n\
        (require pressed (disjoint (shape-of bush) (shape-of shaft)))\n",
    );
    let (d, claim) = (ink(["interfere", &m, "--target", "fit"]), &ink(["require", &m])["requirements"][0]);
    assert!(d["accuracy"] == 0.001 && d["overlapping_pairs"] == 1 && verdict(&d["pairs"][0]) == "fails" && verdict(claim) == "fails", "{}", pretty(&d));
    assert_eq!(d["all_pairs_proven_clear"], false);
    let d = ink(["interfere", &m, "--target", "fit", "--accuracy", "0.25"]);
    assert_eq!(d["all_pairs_proven_clear"], true);
    let p = &d["pairs"][0];
    assert!(d["accuracy"] == 0.25 && p["accuracy"] == 0.25 && verdict(p) == "holds" && p["held"] == "to the accuracy", "{}", pretty(&d));
    assert!(p["near"]["depth"].as_f64().is_some_and(|x| (x - 0.1).abs() <= 0.01) && d["near_pairs"] == 1, "{}", pretty(p));
    let edit = ink(["check", &m, "--stage", "edit", "--param", "shaft-d=10.003"]);
    let clear = &edit["checks"]["clearance"];
    assert_eq!(clear["verdict"], "passed", "{edit}");
    assert_eq!(clear["near_pairs"], 1);
    assert_eq!(clear["pairs"][0]["pair"], p["pair"]);
    assert_eq!(clear["pairs"][0]["accuracy"], clear["accuracy"]);
    let bad = ink_err(["interfere", &m, "--target", "fit", "--accuracy", "0"]);
    assert!(bad["error"]["message"].as_str().is_some_and(|m| m.contains("--accuracy expects a depth above 0")), "{bad}");
    let far = ink_err(["interfere", &m, "--target", "fit", "--accuracy", "1e101"]);
    assert!(far["error"]["message"].as_str().is_some_and(|m| m.contains("outside ink's range")), "{far}");
}

#[test]
fn pairs_that_fail_come_first() {
    let s = Scratch::new("pairs-order");
    let m = s.model(
        "rows.ink",
        "(import \"std\")\n(body ring (shape (subtract (cylinder-z 10 4) (cylinder-z 5 6))))\n(body pin (shape (cylinder-z 4 4)))\n(body block (shape (box 4 4 4)))\n\
        (assembly root (instance r1 ring) (instance p1 pin) (instance r2 ring (at (move 40 0 0))) (instance p2 pin (at (move 40 0 0)))\n\
          (instance x block (at (move 80 0 0))) (instance y block (at (move 82 0 0))))\n",
    );
    let d = ink(["interfere", &m]);
    let v: Vec<String> = pairs(&d).iter().map(verdict).collect();
    assert!(d["overlapping_pairs"] == 1 && v.len() == 3 && v[0] == "fails" && v[1..].iter().all(|x| x == "holds"), "{v:?}: {}", pretty(&d));
}

#[test]
fn moving_pairs_answer_alike_on_one_thread_and_four() {
    let s = Scratch::new("moving-threads");
    let m = s.model(
        "moving.ink",
        "(import \"std\")\n(t-span 0 1s)\n(param w 2 (tol -.05 .05))\n(def side (estimate-when 2 (> (+ 0.5 (/ t 1s)) 0) \"needs positive\"))\n\
         (body cube (shape (box w w w)))\n(body grown (shape (box side side side)))\n\
         (assembly root (instance a cube) (instance b cube (at (move (- 10 (* 9mm/s t)) 0 0)))\n\
           (instance c grown (at (move 0 (- 6 (* 3mm/s t)) 0))) (instance d cube (at (move 0 0 (- 5 (* 2mm/s t))))))\n",
    );
    let rows = |threads: &str| -> Vec<Value> {
        let d = s.ink(["interfere", &m]).env("RAYON_NUM_THREADS", threads).env("INK_NO_CACHE", "1").ok();
        pairs(&d).iter().map(|p| p.as_object().unwrap().iter().filter(|(k, _)| !["ms", "cached"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()).collect()
    };
    let one = rows("1");
    assert_eq!(one, rows("4"));
    let ab = one.iter().find(|p| p["pair"] == json!(["root/a", "root/b"])).expect("a and b");
    assert!(verdict(ab) == "fails" && ab["motion"]["how"] == "measured", "{}", pretty(ab));
    // At its deepest, at the end; and when the largest cubes, 2.05 mm, met: 10 - 9 t = 2.05.
    assert!(ab["t"] == 1.0 && (num(&ab["first_clash"]["t"]) - 7.95 / 9.0).abs() < 0.001, "{}", pretty(ab));
    assert!(one.iter().filter(|p| pretty(&p["pair"]).contains("root/c")).all(|p| verdict(p) == "holds estimate"), "{one:?}");
}

#[test]
fn a_pair_is_checked_to_the_finer_of_its_parts_tolerances_unless_an_accuracy_is_given() {
    let s = Scratch::new("tolerances");
    let parts = "(import \"std\")\n(body a (shape (box 10 10 10)) (attr tolerance 0.2mm))\n(body b (shape (box 10 10 10)) (attr tolerance 0.2mm))\n\
        (body pin (shape (box 2 2 10)) (attr tolerance 0.01mm))\n(body plain (shape (box 10 10 10)))\n\
        (assembly root (instance a a) (instance b b (at (move 9.7 0 0))) (instance pin pin (at (move 9.7 5.94 0))) (instance plain plain (at (move 0 -9.7 0))))\n\
        (require printed (disjoint (shape-of root/a) (shape-of root/b)))\n(require machined (disjoint (shape-of root/pin) (shape-of root/b)))\n\
        (require mixed (disjoint (shape-of root/a) (shape-of root/plain)))\n(require stated (disjoint (shape-of root/a) (shape-of root/b)) (accuracy 0.05))\n";
    let m = s.model("parts.ink", parts);
    let d = ink(["require", &m]);
    let row = |n: &str| d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == n).unwrap().clone();
    let (printed, machined, mixed, stated) = (row("printed"), row("machined"), row("mixed"), row("stated"));
    assert!(verdict(&printed) == "holds" && printed["accuracy"] == 0.2 && printed["accuracy_given_by"] == "tolerance", "{}", pretty(&printed));
    assert!(printed["tolerances"] == json!({"a": 0.2, "b": 0.2}), "{}", pretty(&printed));
    assert!(verdict(&machined) == "fails" && machined["accuracy"] == 0.01 && machined["tolerances"] == json!({"pin": 0.01, "b": 0.2}), "{}", pretty(&machined));
    assert!(verdict(&stated) == "fails" && stated["accuracy"] == 0.05 && stated["accuracy_given_by"] == "require", "{}", pretty(&stated));
    let bare = ink(["require", &s.model("bare.ink", &parts.replace(" (attr tolerance 0.2mm)", "").replace(" (attr tolerance 0.01mm)", ""))]);
    let bare_row = |n: &str| bare["requirements"].as_array().unwrap().iter().find(|r| r["name"] == n).unwrap().clone();
    assert!(verdict(&bare_row("printed")) == "fails" && verdict(&bare_row("machined")) == "holds", "{}", pretty(&bare));
    for r in [&mixed, &bare_row("mixed"), &bare_row("printed")] {
        assert!(r["accuracy"] == 0.05 && r.get("accuracy_given_by").is_none() && r.get("tolerances").is_none(), "{}", pretty(r));
    }
    let d = ink(["interfere", &m]);
    let pair = |d: &Value, a: &str, b: &str| pairs(d).iter().find(|p| p["pair"] == json!([a, b])).unwrap().clone();
    let (ab, bp, ap) = (pair(&d, "root/a", "root/b"), pair(&d, "root/b", "root/pin"), pair(&d, "root/a", "root/plain"));
    assert!(verdict(&ab) == "holds" && ab["accuracy"] == 0.2 && ab["tolerances"] == json!({"a": 0.2, "b": 0.2}), "{}", pretty(&ab));
    let note = d["near_note"].as_str().unwrap_or_default();
    assert!(note.contains("0.2 mm") && note.contains("0.4 mm") && !note.contains("0.001 mm"), "{note}");
    assert!(verdict(&bp) == "fails" && bp["accuracy"] == 0.01 && bp["accuracy_given_by"] == "tolerance", "{}", pretty(&bp));
    assert!(verdict(&ap) == "fails" && ap["accuracy"] == 0.001 && ap.get("accuracy_given_by").is_none(), "{}", pretty(&ap));
    let mixed = ink(["interfere", &s.model("near.ink", &parts.replace("5.94", "5.99"))]);
    let note = mixed["near_note"].as_str().unwrap();
    assert!(note.contains("Allowances vary") && note.contains("full report"), "{note}");
    let d = ink(["interfere", &m, "--accuracy", "0.05"]);
    let (ab, bp) = (pair(&d, "root/a", "root/b"), pair(&d, "root/b", "root/pin"));
    assert!(
        verdict(&ab) == "fails"
            && verdict(&bp) == "holds"
            && pairs(&d).iter().all(|p| p["accuracy"] == 0.05 && p["accuracy_given_by"] == "--accuracy" && p.get("tolerances").is_none()),
        "{}",
        pretty(&d)
    );
    for bad in ["(attr tolerance 0)", "(attr tolerance 2g)", "(attr tolerance x)"] {
        let e = ink_err(["check", &s.model("bad.ink", &format!("(import \"std\")\n(body p (shape (box 1 1 1)) {bad})\n"))]);
        assert!(e["error"]["message"].as_str().is_some_and(|m| m.contains("tolerance")), "{bad}: {e}");
    }
}

#[test]
fn a_shape_is_checked_to_every_part_it_is_made_of_grouped_moved_or_a_piece() {
    let s = Scratch::new("tolerance-operands");
    let m = s.model(
        "operands.ink",
        "(import \"std\")\n(body fine (shape (min (tag tip (box 10 10 10)) (move (box 1 1 1) 0 30 0))) (attr tolerance 0.01mm))\n\
        (body other (shape (box 2 2 2)) (attr tolerance 0.01mm))\n(body obstacle (shape (box 4 4 4)))\n\
        (assembly sub (instance a fine) (instance b other (at (move 0 20 0))))\n\
        (assembly root (instance group sub (at (move 1 0 0))) (instance wall obstacle (at (move 7.94 0 0))))\n\
        (require leaf (disjoint (shape-of root/group/a) (shape-of root/wall)))\n(require group (disjoint (shape-of root/group) (shape-of root/wall)))\n\
        (require moved (disjoint (move (shape-of fine) 1 0 0) (move (shape-of obstacle) 7.94 0 0)))\n\
        (require piece (disjoint (shape-of root/group/a tip) (shape-of root/wall)))\n",
    );
    let d = ink(["require", &m]);
    for r in d["requirements"].as_array().unwrap() {
        assert!(verdict(r) == "fails" && r["accuracy"] == 0.01 && r["accuracy_given_by"] == "tolerance" && r["tolerances"]["fine"] == 0.01, "{}", pretty(r));
    }
    assert!(d["requirements"].as_array().unwrap().len() == 4, "{}", pretty(&d));
}

#[test]
fn a_part_inside_another_parts_shape_or_a_tag_still_counts() {
    let s = Scratch::new("tolerance-nested");
    let m = s.model(
        "nested.ink",
        "(import \"std\")\n(body fine (shape (box 2 2 2)) (attr tolerance 0.01))\n\
        (body coarse (shape (move (box 1 1 1) 0 20 0)) (attr tolerance 0.2))\n(body wall (shape (move (box 2 2 2) 1.94 0 0)) (attr tolerance 0.05))\n\
        (body wrapper (shape (shape-of fine)) (attr tolerance 0.2))\n\
        (require direct (disjoint (shape-of fine) (shape-of wall)))\n(require wrapped (disjoint (shape-of wrapper) (shape-of wall)))\n\
        (require spoof (disjoint (tag coarse (shape-of fine)) (shape-of wall)))\n\
        (assembly root (instance wrapped wrapper) (instance wall wall))\n",
    );
    let d = ink(["require", &m]);
    for r in d["requirements"].as_array().unwrap() {
        assert!(verdict(r) == "fails" && r["accuracy"] == 0.01 && r["tolerances"]["fine"] == 0.01, "{}", pretty(r));
    }
    let d = ink(["interfere", &m, "--target", "root"]);
    let p = &pairs(&d)[0];
    assert!(verdict(p) == "fails" && p["accuracy"] == 0.01 && p["tolerances"] == json!({"wrapper": 0.2, "fine": 0.01, "wall": 0.05}), "{}", pretty(&d));
}

#[test]
fn an_undecided_pair_is_counted_and_its_hint_names_what_interfere_takes() {
    let s = Scratch::new("undecided-pair");
    let m = s.model(
        "fit.ink",
        "(import \"std\")\n(param shaft-d 10.4)\n(body bush (shape (subtract (cylinder-z 10 12) (cylinder-z 5 20))))\n\
        (body shaft (shape (min (cylinder-z (/ shaft-d 2) 12) (move (cylinder-z 8 2) 0 0 12))))\n(assembly fit (instance b bush) (instance s shaft))\n",
    );
    let d = ink(["interfere", &m, "--target", "fit", "--accuracy", "0.1"]);
    let rows: Vec<&Value> = pairs(&d).iter().filter(|p| verdict(p) == "unknown").collect();
    assert!(d["undecided_pairs"] == rows.len() && !rows.is_empty(), "{}", pretty(&d));
    assert_eq!(d["all_pairs_proven_clear"], false);
    assert!(rows.iter().all(|p| p["hint"].as_str().is_some_and(|h| !h.contains("(accuracy x)") && h.contains("A smaller --accuracy looks finer"))), "{}", pretty(&d));
}

#[test]
fn a_pair_held_only_to_the_accuracy_says_how_deep_it_was_found_and_seated_faces_read_0() {
    let s = Scratch::new("near-pairs");
    for (shaft_d, held, near) in [(10.2, "to the accuracy", 1), (10.0, "outright", 0), (9.0, "outright", 0)] {
        let m = s.model(
            &format!("fit-{shaft_d}.ink"),
            &format!(
                "(import \"std\")\n(body bush (shape (subtract (cylinder-z 10 12) (cylinder-z 5 20))))\n\
                 (body shaft (shape (cylinder-z {} 12)))\n(assembly fit (instance b bush) (instance s shaft))\n\
                 (require fit (disjoint (shape-of bush) (shape-of shaft)) (accuracy 0.1))\n",
                shaft_d / 2.0
            ),
        );
        for (d, row) in [(ink(["interfere", &m, "--target", "fit", "--accuracy", "0.1"]), "pairs"), (ink(["require", &m]), "requirements")] {
            let p = &d[row][0];
            assert!(verdict(p) == "holds" && p["held"] == held, "{shaft_d}: {}", pretty(&d));
            let depth = p["near"]["depth"].as_f64();
            match near {
                1 => {
                    let r = p["near"]["at"].as_array().map(|a| a[0].as_f64().unwrap().hypot(a[1].as_f64().unwrap()));
                    assert!(depth.is_some_and(|x| (x - 0.05).abs() <= 0.005) && r.is_some_and(|r| (5.0..=5.1).contains(&r)), "{shaft_d}: {}", pretty(p));
                }
                _ => assert!(depth == (held != "outright").then_some(0.0) && p["near"].get("at").is_none(), "{shaft_d}: {}", pretty(p)),
            }
            if row == "pairs" {
                assert!(d["near_pairs"] == near, "{shaft_d}: {}", pretty(&d));
            }
        }
    }
}

#[test]
fn a_near_point_is_confirmed_by_its_bounds_not_a_float_that_rounds_t_away() {
    let s = Scratch::new("near-confirmed");
    let m = s.model(
        "time.ink",
        "(import \"std\")\n(def d (- (+ 9007199254740992 (/ t 1s)) 9007199254740992))\n(def f (move (sphere 0.05) d 0 0))\n(require no-ball (empty f) (accuracy 0.1))\n",
    );
    let p = &ink(["require", &m, "--t", "0.2"])["requirements"][0];
    let inside = |a: &Vec<Value>| (a[0].as_f64().unwrap() - 0.2).hypot(a[1].as_f64().unwrap().hypot(a[2].as_f64().unwrap())) <= 0.05;
    assert!(verdict(p) == "holds" && p["near"].get("at").and_then(Value::as_array).is_none_or(inside), "{}", pretty(p));
}

#[test]
fn a_pair_in_a_frame_that_reads_back_inexactly_never_held_outright() {
    let s = Scratch::new("frame-not-outright");
    let m = s.model(
        "boxes.ink",
        "(import \"std\")\n(body block (shape (box 10 10 10)))\n(body plate (shape (box 3.999999999 4 4)))\n\
         (assembly root (instance block block (at (move 100 0 0))) (instance plate plate (at (move 106.9999999994 0 0))))\n",
    );
    let d = ink(["interfere", &m]);
    assert!(verdict(&pairs(&d)[0]) == "holds" && pairs(&d)[0]["held"] == "to the accuracy", "{}", pretty(&d));
}

const FIT: &str = "(import \"std\")\n(body bush (shape (subtract (cylinder-z 10 12) (cylinder-z 5 20))))\n(body shaft (shape (cylinder-z r 12)))\n(assembly fit (instance b bush) (instance s shaft))\n";

fn held_near(d: &Value, (x, y): (f64, f64)) {
    let p = &pairs(d)[0];
    let at = p["near"]["at"].as_array().map_or(0.0, |a| (a[0].as_f64().unwrap() - x).hypot(a[1].as_f64().unwrap() - y));
    assert!(
        verdict(p) == "holds" && p["held"] == "to the accuracy" && p["near"]["depth"].as_f64().unwrap_or(0.0) > 0.0 && 5.0 < at && at < 5.06 && d["near_pairs"] == 1,
        "{}",
        pretty(d)
    );
}

#[test]
fn how_a_claim_held_over_ranged_params_is_said_with_where_in_the_band() {
    let s = Scratch::new("held-over-ranged-params");
    let m = s.model("ranged.ink", &format!("(param r 5.05 (tol -0.01 0.01))\n{FIT}(require fit (disjoint (shape-of bush) (shape-of shaft)) (accuracy 0.1))\n"));
    let d = ink(["require", &m]);
    let a = &d["requirements"][0];
    let (depth, r) = (a["near"]["depth"].as_f64().unwrap_or(0.0), a["near"]["params"]["r"].as_f64().unwrap_or(0.0));
    let at = a["near"]["at"].as_array().map_or(0.0, |p| p[0].as_f64().unwrap().hypot(p[1].as_f64().unwrap()));
    assert!(
        verdict(a) == "holds"
            && a["held"] == "to the accuracy"
            && depth > 0.0
            && (a["param_spans"]["r"][0].as_f64().unwrap()..=a["param_spans"]["r"][1].as_f64().unwrap()).contains(&r)
            && 5.0 < at
            && at < r,
        "{}",
        pretty(&d)
    );
    let d = ink(["interfere", &m, "--target", "fit", "--accuracy", "0.1"]);
    held_near(&d, (0.0, 0.0));
    let r = pairs(&d)[0]["near"]["params"]["r"].as_f64().unwrap_or(0.0);
    assert!((d["param_spans"]["r"][0].as_f64().unwrap()..=d["param_spans"]["r"][1].as_f64().unwrap()).contains(&r), "{}", pretty(&d));
}

#[test]
fn how_a_turning_pair_held_over_the_motion_is_said_with_its_moment() {
    let s = Scratch::new("held-turning");
    let tabbed = "(body tabbed (shape (min (cylinder-z r 12) (move (box 1 1 1) 0 8 20))))\n\
                  (body tab-bush (shape (min (subtract (cylinder-z 10 12) (cylinder-z 5 20)) (move (box 1 1 1) 0 12 0))))\n";
    let m = s.model("turning.ink", &format!("(t-span 0 1s)\n(param r 5.05)\n{FIT}{tabbed}(assembly root (instance b tab-bush) (instance s tabbed (at) (turn z (* 90deg/s t))))\n"));
    let d = ink(["interfere", &m, "--accuracy", "0.1"]);
    held_near(&d, (0.0, 0.0));
    let t = pairs(&d)[0]["near"]["params"]["t"].as_f64().unwrap_or(-1.0);
    assert!(pairs(&d)[0]["motion"]["how"] == "t ranged" && (0.0..=1.0).contains(&t), "{}", pretty(&d));
}

#[test]
fn how_a_pair_riding_a_moving_frame_held_is_said() {
    let s = Scratch::new("held-riding");
    let m = s.model("moving.ink", &format!("(t-span 0 1s)\n(param r 5.05)\n{FIT}(assembly root (instance unit fit (at) (slide x (* 10mm/s t))))\n"));
    held_near(&ink(["interfere", &m, "--accuracy", "0.1"]), (0.0, 0.0));
}

#[test]
fn every_near_point_of_a_pair_in_a_shared_frame_is_inside_both_shapes_as_placed() {
    let s = Scratch::new("near-framed");
    let wavy = s.model(
        "wavy.ink",
        "(import \"std\")\n(body bush (shape (max (subtract (cylinder-z 10 12) (cylinder-z 5 20)) (* 0.1 (sin (* 10000000000 x))))))\n\
         (body shaft (shape (cylinder-z 5.05 12)))\n(assembly root (instance b bush (at (move 100 0 0))) (instance s shaft (at (move 100.000000001 0 0))))\n",
    );
    let copies = s.model(
        "copies.ink",
        &format!("(param r 5.05)\n{FIT}(assembly root (instance c0 fit (at (move 100 0 0))) (instance c1 fit (at (rot-z 30) (move -400 10 0))) (instance c2 fit (at (rot-x 90) (move 1e5 -3e4 12.25))))\n"),
    );
    for (m, near) in [(&wavy, None), (&copies, Some(3))] {
        let d = ink(["interfere", m, "--accuracy", "0.1"]);
        assert!(near.is_none_or(|n| d["near_pairs"] == n), "{}", pretty(&d));
        let src = std::fs::read_to_string(m).unwrap();
        for p in pairs(&d).iter().filter(|p| p["near"].get("at").is_some()) {
            let at = &p["near"]["at"];
            let probe = format!("(probe {} {} {})", at[0], at[1], at[2]);
            let both: String =
                p["pair"].as_array().unwrap().iter().enumerate().map(|(k, x)| format!("(require in-{k} (subset {probe} (shape-of {})))\n", x.as_str().unwrap())).collect();
            let check = s.model("check.ink", &format!("{src}{both}"));
            let a = ink(["require", &check]);
            assert!(a["requirements"].as_array().is_some_and(|r| r.len() == 2 && r.iter().all(|r| verdict(r) == "holds")), "{probe} of {}: {}", p["pair"], pretty(&a));
        }
    }
}

#[test]
fn how_a_pair_in_a_shared_frame_held_is_said_where_its_placement_reads_a_ranged_param() {
    let s = Scratch::new("held-framed-ranged");
    let m = s.model("ranged.ink", &format!("(param dx 100 (tol -1e-09 1e-09))\n(param r 5.05)\n{FIT}(assembly root (instance unit fit (at (move dx 0 0))))\n"));
    held_near(&ink(["interfere", &m, "--accuracy", "0.1"]), (100.0, 0.0));
}

#[test]
fn no_reported_clashes_still_needs_proof_for_every_pair() {
    let s = Scratch::new("pair-coverage");
    let model = |name: &str, shape: &str, x: i32| {
        s.model(
            name,
            &format!(
                r#"(import "std")
(body ball (shape (sphere 2)))
(body other (shape {shape}))
(assembly root (instance a ball) (instance b other (at (move {x} 3 0))))"#
            ),
        )
    };
    let sampled = "(grid-bake (sphere 2) (res 0.25))";
    let estimates = ink(["interfere", &model("estimates.ink", sampled, 3)]);
    assert_eq!(estimates["holding_pairs_estimated"], 1, "{estimates}");
    let boxed = ink(["interfere", &model("boxed.ink", sampled, 10)]);
    assert_eq!(boxed["pairs_apart_by_estimated_boxes"], 1, "{boxed}");
    let empty = ink(["interfere", &model("empty.ink", "(max (sphere 2) 1)", 10)]);
    assert!(pairs(&empty).is_empty() && empty["pairs_apart_by_bounding_boxes"] == 0, "{empty}");
    for d in [estimates, boxed, empty] {
        assert!(d["ok"] == true && d["overlapping_pairs"] == 0 && d["undecided_pairs"] == 0, "{d}");
        assert_eq!(d["all_pairs_proven_clear"], false, "{d}");
    }
}

/// Audit P1-4: an arm turned by its joint, clear of a post at every angle, so only a jump leaves the pair unsettled.
/// A floor stepping several whole numbers within each of the search's finest pieces, a pulse out and back within
/// one, a jump at 0.9 s after many moments where the drive's sides meet, and two switches flipping together all used
/// to pass. A wave that switches on t without jumping still does.
#[test]
fn a_joint_that_jumps_between_the_moments_searched_is_not_passed() {
    let s = Scratch::new("interfere-jumps");
    let pair = |drive: &str| {
        let m = s.model(
            "arm.ink",
            &format!(
                r#"(import "std")
(t-span 0 1s)
(body arm (shape (move (box 40 2 2) 25 0 0)))
(body post (shape (cylinder-z 1.5 10)))
(assembly root (instance post post (at (move 38 38 0))) (instance a arm (at) (turn z {drive})))"#
            ),
        );
        let d = Ink::new(["interfere", &m]).any();
        let p = &pairs(&d)[0];
        (p["status"].as_str().unwrap().to_string(), p["note"].as_str().unwrap_or_default().to_string())
    };
    let wave = "(sin (* 200 pi (/ t 1s)))";
    let meets = format!("(select (- 0 {wave}) (* 50 (sqrt (abs {wave}))) (* -50 (sqrt (abs {wave}))))");
    for (drive, said) in [
        ("(* 90 (floor (* 10000 (/ t 1s))))".to_string(), "joint 'root/a' jumps by 180 degrees at t = 0 (from 0 to 180)"),
        ("(select (- (* (- (/ t 1s) 0.3) (- (/ t 1s) 0.3)) 1e-10) 90 0)".into(), "joint 'root/a' is not shown not to jump between t = 0.2998 and 0.3"),
        (format!("(+ 50 {meets} (select (- t 0.9s) 0 90))"), "joint 'root/a' jumps by 117.5 degrees at t = 0.9 (from 37.62 to 155.2)"),
        ("(- (select (- t 0.5s) 0 45) (select (- t 0.5s) 45 0))".into(), "joint 'root/a' jumps by 90 degrees at t = 0.5"),
    ] {
        let (status, note) = pair(&drive);
        assert!(status == "unknown" && note.contains(said), "{drive}: {status}: {note}");
    }
    assert_eq!(pair(&format!("(+ 50 {meets})")).0, "holds");
    assert_eq!(pair("(* 100 (abs (- (* 2 (- (* 300 (/ t 1s)) (floor (* 300 (/ t 1s))))) 1)))").0, "holds");
}

/// A clash a few microns deep is told in microns, not as 0.00 mm.
#[test]
fn a_clash_of_microns_says_how_deep() {
    let s = Scratch::new("interfere-microns");
    let m = s.model("press.ink", "(import \"std\")\n(body cube (shape (box 10 10 10)))\n(assembly root (instance a cube) (instance b cube (at (move 9.992 0 0))))\n");
    let d = ink(["interfere", &m]);
    let said = d["blockers"][0]["detail"].as_str().unwrap();
    assert!(
        d["verdict"] == "failed" && (said.contains("overlap by at least 0.004 mm") || said.contains("overlap by at least 0.003999 mm")) && said.contains("0.008 mm along"),
        "{said}"
    );
}

/// Told to stop, a long run answers with what it has, as one out of time does: here the clash that it named first.
#[cfg(unix)]
#[test]
fn a_run_told_to_stop_gives_what_it_has() {
    let s = Scratch::new("stopped-by-signal");
    let m = s.model(
        "slow.ink",
        "(import \"std\")\n(t-span 0 1s)\n(body ball (shape (sphere 5)))\n\
         (def wave (+ (* (sin (* x 30deg)) (cos (* y 30deg))) (* (sin (* y 30deg)) (cos (* z 30deg))) (* (sin (* z 30deg)) (cos (* x 30deg)))))\n\
         (for i (range 12) (body in-$i (shape (max (sphere (+ 30 i)) (- wave 0.0001)))) (body out-$i (shape (max (sphere (+ 30 i)) (- 0.0004 wave)))))\n\
         (assembly root (instance c ball (at (move 0 0 1000))) (instance d ball (at (move 4 0 1000)))\n\
           (for i (range 12) (instance in-$i in-$i (at (rot-x (* 20deg (/ t 1s))) (move (* 100 i) 0 0)))\n\
             (instance out-$i out-$i (at (rot-x (* 20deg (/ (+ t 0.000001s) 1s))) (move (* 100 i) 0 0)))))\n",
    );
    let mut run = std::process::Command::new(crate::INK);
    run.args(["interfere", &m]).env("TMPDIR", s.as_os_str()).env("INK_NO_CACHE", "1").env("INK_NO_PLUGINS", "1");
    let mut child = run.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(child.try_wait().unwrap().is_none(), "it runs long enough to be stopped");
    // SAFETY: a signal to a child that this test started and has not waited for.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let out = child.wait_with_output().unwrap();
    let d: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"));
    assert!(out.status.code() == Some(3) && d["stopped"] == true && d["stopped_why"].as_str().is_some_and(|w| w.contains("told to stop")), "{:?} {}", out.status, pretty(&d));
    assert!(d["overlapping_pairs"] == 1 && pairs(&d)[0]["pair"] == json!(["root/c", "root/d"]), "{}", pretty(&d));
}

/// What an estimate alone answers is summed up in one line, apart from what is undecided, and is never proven.
#[test]
fn pairs_that_an_estimate_answers_are_summed_up() {
    let s = Scratch::new("by-estimate");
    let m = s.model(
        "wired.ink",
        "(import \"std\")\n(body deck (shape (box-bounds -80 80 -50 50 -3 0)))\n\
         (body unit (shape (box-bounds -8 8 -10 10 0 20)) (port q (at (rot-x 90) (move 0 -10 16)) (pins a b) (pitch 6) (lead 3)))\n\
         (assembly root (instance deck deck) (instance a unit (at (move -50 30 0))) (instance b unit (at (move 50 30 0)))\n\
           (wiring loom (wire one a/q/a b/q/a (fep-wire 24)) (wire two a/q/b b/q/b (fep-wire 24))))\n",
    );
    let d = ink(["interfere", &m]);
    let sum = &d["by_estimate"];
    let all = sum["pairs"].as_u64().unwrap() + sum["apart_by_boxes"].as_u64().unwrap();
    assert!(all == 7 && sum["overlapping"] == 0 && d["undecided_pairs"] == 0 && d["all_pairs_proven_clear"] == false && d["verdict"] == "incomplete", "{}", pretty(&d));
    let note = sum["note"].as_str().unwrap();
    assert!(note.contains("none of them is proven") && note.contains("By it none overlaps"), "{note}");
    // Two parts beside the wires, one placed by an estimate: the line never says of all what it saw of some.
    let text = std::fs::read_to_string(&m).unwrap();
    let beside = |shape: &str, x: &str| {
        let two = format!("(body bit (shape {shape}))\n(assembly root (instance c bit (at (move 0 0 300))) (instance e bit (at (move (estimate-when {x} 1 \"ok\") 0 300)))");
        ink(["interfere", &s.model("beside.ink", &text.replace("(assembly root", &two))])["by_estimate"].clone()
    };
    let count = |sum: &Value| ["apart_by_boxes", "overlapping", "meet_by_design", "touching", "seen_apart", "not_measured"].map(|k| sum[k].as_u64().unwrap());
    let alone = count(sum);
    for (shape, x, kind) in [("(box 10 10 10)", "5", 1), ("(box 10 10 10)", "10", 3), ("(box 10 10 10)", "10.01", 0), ("(sphere 5)", "10.04", 0)] {
        let sum = beside(shape, x);
        let now = count(&sum);
        assert!(now[kind] > alone[kind] && now.iter().sum::<u64>() == sum["pairs"].as_u64().unwrap() + now[0], "{shape} {x}: {sum}");
    }
    // A part that is an estimate for what the design leaves out names it.
    let sum = beside("(tag \"estimated: feature the jack's rear: the panel's thickness is not stated\" (box 10 10 10))", "10");
    assert!(sum["note"].as_str().unwrap().contains("What is estimated: the jack's rear: the panel's thickness is not stated"), "{sum}");
    let proof = ink(["check", &m, "--stage", "proof"]);
    let blocker = proof["blockers"].as_array().unwrap().iter().find(|b| b["check"] == "clearance").unwrap();
    assert!(blocker["reason"] == "estimated" && blocker["detail"].as_str().is_some_and(|x| x.contains("By it none overlaps")), "{blocker}");
    assert!(pairs(&proof["checks"]["clearance"]).iter().all(|p| p["status"] != "holds"), "{}", pretty(&proof["checks"]["clearance"]));
}

/// What counts overlaps says first how many wires it is without. And of a bare wire that lies in the plate it is screwed to, that
/// the plate is what it ends on.
#[test]
fn wires_that_are_not_laid_are_told_before_what_is_counted() {
    let s = Scratch::new("unlaid");
    let m = s.model(
        "wired.ink",
        "(import \"std\")\n(body plate (shape (box-bounds -8 8 -10 10 -4 0)) (port p (axes (origin -4 0 0) (x 0 -1 0) (z 1 0 0)) (pins a b) (pitch 6) (lead 14)))\n\
         (assembly root (instance a plate) (instance b plate (at (rot-z 180) (move 90 0 0)))\n\
           (wiring loom (wire one a/p/a b/p/b (fep-wire 20)) (wire two a/p/b b/p/a (fep-wire 20) (length 30))))\n",
    );
    let d = ink(["interfere", &m]);
    let note = "Ink could not lay all of 1 wire: root/loom/two. These results cover no more than the pieces it laid. Run `ink require FILE --name 'wiring:*/laid/*'` to see why.";
    assert!(d["wires_not_laid"] == json!({"note": note, "wires": ["root/loom/two"]}), "{}", pretty(&d));
    assert!(d["by_estimate"]["note"].as_str().unwrap().starts_with(note), "{}", pretty(&d));
    let one = pairs(&d).iter().find(|p| p["status"] == "fails" && p["pair"] == json!(["root/a", "root/loom/one"])).unwrap_or_else(|| panic!("{}", pretty(&d)));
    assert!(one["note"].as_str().is_some_and(|x| x.contains("the part the wire ends on") && x.contains("lug")), "{one}");
    let edit = ink(["check", &m, "--stage", "edit"]);
    assert!(edit["checks"]["clearance"]["wires_not_laid"]["note"] == note, "{}", pretty(&edit));
    // Placed twice, it is two everywhere, and in no bill.
    let twice = s.model("twice.ink", "(import \"std\") (import \"wired.ink\" as w) (assembly root (instance u0 w.root) (instance u1 w.root (at (move 0 0 50))))\n");
    let two = json!(["root/u0/loom/two", "root/u1/loom/two"]);
    let (load, edit) = (ink(["check", &twice, "--load"]), ink(["check", &twice, "--stage", "edit"]));
    for d in [&ink(["interfere", &twice]), &load, &edit["checks"]["clearance"], &edit["checks"]["bom"]] {
        assert!(d["wires_not_laid"]["wires"] == two, "{}", pretty(d));
    }
    // One of the file's own that the machine leaves out is asked for all the same: its load says so, once.
    let spare = std::fs::read_to_string(&m).unwrap().replace("(assembly root", "(assembly unit") + "(assembly root (instance a plate))\n";
    let load = ink(["check", &s.model("spare.ink", &spare), "--load"]);
    assert!(load["wires_not_laid"]["wires"] == json!(["unit/loom/two (in unit, which nothing places here)"]), "{}", pretty(&load));
    let counted = edit["checks"]["bom"]["quantities"].as_object().unwrap();
    assert!(counted.keys().any(|k| k.ends_with("loom/one")) && !counted.keys().any(|k| k.ends_with("loom/two")), "{counted:?}");
}

#[test]
fn moving_interfere_without_t_span_is_incomplete_not_passed() {
    let s = Scratch::new("unspanned-motion");
    let moving = s.model(
        "travel.ink",
        "(import \"std\")\n(body carriage (shape (box 4 6 4)))\n(body post (shape (box 2 4 10)))\n\
         (assembly root (instance carriage carriage (at) (slide x (* (/ t 1s) 40))) (instance post post (at (move 13 0 0))))\n",
    );
    let run = s.ink(["interfere", &moving]).run();
    let d = run.json();
    assert_eq!(run.code, Some(3), "{}", pretty(&d));
    assert_eq!(d["verdict"], "incomplete", "{}", pretty(&d));
    assert_eq!(d["all_pairs_proven_clear"], false, "{}", pretty(&d));
    assert_eq!(d["motion_at_one_pose"], true, "{}", pretty(&d));
    assert!(d["blockers"].as_array().unwrap().iter().any(|b| b["reason"] == "undeclared_motion" && b["detail"].as_str().unwrap().contains("--t-span")), "{}", pretty(&d));
    assert!(d["next"].as_str().unwrap().contains("--t-span"), "{}", pretty(&d));

    let clash_now = s.model(
        "clash-t0.ink",
        "(import \"std\")\n(body carriage (shape (box 4 6 4)))\n(body post (shape (box 2 4 10)))\n\
         (assembly root (instance carriage carriage (at) (slide x (* (/ t 1s) 40))) (instance post post (at (move 2 0 0))))\n",
    );
    let run = s.ink(["interfere", &clash_now]).run();
    let d = run.json();
    assert_eq!(run.code, Some(3), "{}", pretty(&d));
    assert_eq!(d["verdict"], "failed", "{}", pretty(&d));
    assert_eq!(d["all_pairs_proven_clear"], false, "{}", pretty(&d));
    assert!(d["blockers"].as_array().unwrap().iter().any(|b| b["reason"] == "failed"), "{}", pretty(&d));
    assert!(d["blockers"].as_array().unwrap().iter().any(|b| b["reason"] == "undeclared_motion"), "{}", pretty(&d));

    let pose = s.ink(["interfere", &moving, "--t", "0"]).run();
    let d = pose.json();
    assert_eq!(pose.code, Some(0), "{}", pretty(&d));
    assert_eq!(d["verdict"], "passed", "{}", pretty(&d));
    assert_eq!(d["all_pairs_proven_clear"], true, "{}", pretty(&d));
    assert!(d["motion_at_one_pose"].is_null() && d["blockers"].as_array().unwrap().is_empty(), "{}", pretty(&d));

    let swept = s.ink(["interfere", &moving, "--t-span", "0:1"]).run();
    let d = swept.json();
    assert_eq!(swept.code, Some(3), "{}", pretty(&d));
    assert_eq!(d["verdict"], "failed", "{}", pretty(&d));
    assert_eq!(d["overlapping_pairs"], 1, "{}", pretty(&d));

    let keepout = s.model("shuttle.ink", "(import \"std\")\n(body shuttle (shape (box 4 4 4)))\n(assembly root (instance shuttle shuttle (at) (slide x (* (/ t 1s) 30))))\n");
    let zone = "zone:14,-5,-5:18,5,5";
    let unspanned = s.ink(["interfere", &keepout, "--keepout-box", zone]).run();
    let d = unspanned.json();
    assert_eq!(unspanned.code, Some(3), "{}", pretty(&d));
    assert_eq!(d["verdict"], "incomplete", "{}", pretty(&d));
    assert_eq!(d["all_pairs_proven_clear"], false, "{}", pretty(&d));
    assert_eq!(d["motion_at_one_pose"], true, "{}", pretty(&d));
    assert!(d["blockers"].as_array().unwrap().iter().any(|b| b["reason"] == "undeclared_motion"), "{}", pretty(&d));
    assert!(d["next"].as_str().unwrap().contains("--t-span"), "{}", pretty(&d));

    let at0 = s.ink(["interfere", &keepout, "--keepout-box", zone, "--t", "0"]).run();
    assert_eq!(at0.code, Some(0));
    assert_eq!(at0.json()["verdict"], "passed");

    let swept = s.ink(["interfere", &keepout, "--keepout-box", zone, "--t-span", "0:1"]).run();
    assert_eq!(swept.code, Some(3));
    assert_eq!(swept.json()["verdict"], "failed");

    let moving_zone = s.model(
        "moving-zone.ink",
        "(import \"std\")\n(body cube (shape (box 4 4 4)))\n(assembly root (instance a cube) (instance b cube (at (move 10 0 0)))\n\
         (instance c cube (at (move 0 50 0))) (instance d cube (at (move 20 50 0)))\n\
         (contact a b (move (sphere 30) (* 100 (/ t 1s)) 0 0)))\n",
    );
    let zrun = s.ink(["interfere", &moving_zone, "--min-clearance", "8"]).run();
    let d = zrun.json();
    assert_eq!(zrun.code, Some(3), "{}", pretty(&d));
    assert_eq!(d["verdict"], "incomplete", "{}", pretty(&d));
    assert_eq!(d["all_pairs_proven_clear"], false, "{}", pretty(&d));
    assert_eq!(d["motion_at_one_pose"], true, "{}", pretty(&d));
    assert!(d["blockers"].as_array().unwrap().iter().any(|b| b["reason"] == "undeclared_motion"), "{}", pretty(&d));
    assert_eq!(s.ink(["interfere", &moving_zone, "--min-clearance", "8", "--t", "0"]).run().code, Some(0));
    assert_eq!(s.ink(["interfere", &moving_zone, "--min-clearance", "8", "--t-span", "0:1"]).run().code, Some(3));
    // An unused moving zone (apart by boxes for the requested gap, or outside --target) must not block static pairs.
    let small_gap = s.ink(["interfere", &moving_zone, "--min-clearance", "1"]).run();
    assert_eq!(small_gap.code, Some(0), "{}", pretty(&small_gap.json()));
    let static_pair = s.ink(["interfere", &moving_zone, "--target", "root/c,root/d", "--min-clearance", "8"]).run();
    assert_eq!(static_pair.code, Some(0), "{}", pretty(&static_pair.json()));
}
