//! Routed cables (std.ink, routed cables): out of an open box by its mouth, between headers whose pin rows are
//! turned, onto a moving part, and no longer than the router lays out.
use crate::common::*;
use serde_json::{Value, json};

/// The claim on a cable's end, cable:FILE:LINE/END, named by the file and line that ask for the cable: how its name
/// ends.
fn site(text: &str, file: &str, end: &str) -> String {
    let line = text.lines().position(|l| l.starts_with("(def flat")).unwrap() + 1;
    format!("{file}:{line}/{end}")
}

fn claim<'a>(d: &'a Value, site: &str) -> Option<&'a Value> {
    d["requirements"].as_array().unwrap().iter().find(|r| r["name"].as_str().is_some_and(|n| n.starts_with("cable:") && n.ends_with(site)))
}

fn message(e: &Value) -> String {
    e["error"]["message"].as_str().unwrap_or("").to_string()
}

/// A port 17 mm above the floor of a 100 x 118 x 40 mm tray points up out of its open top, its far port straight
/// above (dogfood round 3, P1-1). The pocket is cut to `top`: 1 mm past the rim, as every window and lid opening is
/// cut; below 40 the tray has a lid.
const TRAY: &str = "(import \"std\")\n(param top 41)\n\
    (def a (cable-port (vec 0 0 20) (vec 0 0 1) 4 (vec 1 0 0)))\n(def b (cable-port (vec 0 0 90) (vec 0 0 -1) 4 (vec 1 0 0)))\n\
    (def tray (subtract (box-bounds -50 50 -59 59 0 40) (box-bounds -47.5 47.5 -56.5 56.5 3 top)))\n\
    (def run (route-path a b tray .7 .4 8))\n(def len (path-length run))\n";

#[test]
fn a_cable_leaves_an_open_box_through_its_mouth() {
    let s = Scratch::new("wire-open-box");
    let m = s.model("tray.ink", TRAY);
    // In the mouth the tray's value is the cut's overshoot, 0.5 to 1 mm, under the wire's reach of 1.1 mm, though
    // the nearest metal is 47 mm away: read as a clearance it refused every route. Read by its solid the straight
    // run is clear, and it is the very run the value's own test finds with the pocket cut 3 mm past the rim.
    let run = |top: &str, name: &str| s.ink(["check", &m, "--name", name, "--param", &format!("top={top}")]).ok()["value"].clone();
    for top in ["41", "42"] {
        assert_eq!(run(top, "run"), run("43", "run"), "pocket to {top}");
        assert_eq!(run(top, "len").as_f64(), Some(70.0), "pocket to {top}");
    }
}

#[test]
fn a_box_with_a_lid_still_refuses_and_says_where() {
    let s = Scratch::new("wire-lid");
    let m = s.model("tray.ink", TRAY);
    let e = s.ink(["check", &m, "--name", "run", "--param", "top=39"]).err();
    let msg = message(&e);
    assert!(msg.starts_with("no clear cable route found with these leads and bend radius: the straight run meets material near ("), "{}", pretty(&e));
    // Near the lid, z 39..40, on the run's line.
    let at: Vec<f64> = msg.rsplit("near (").next().unwrap().trim_end_matches(')').split(", ").map(|v| v.parse().unwrap()).collect();
    assert!(at[0].abs() < 1e-9 && at[1].abs() < 1e-9 && (37.0..42.0).contains(&at[2]), "{msg}");
}

/// Two-wire bundles from a header at x = -50 (exit +x, row +y), with no obstacles (dogfood round 3, P1-2): its twin
/// facing it (rows opposite), one turned 90 degrees in the rows' plane, and one turned 90 degrees about its exit.
/// Each wire is held clear of the other by the kernel's clearance claim, by the bundle's gap.
fn turned(case: usize, length: &str) -> String {
    format!(
        "(import \"std\")\n(def a (cable-port (vec -50 0 0) (vec 1 0 0) 4 (vec 0 1 0)))\n\
         (def b (nth (vec (cable-port (vec 50 0 0) (vec -1 0 0) 4 (vec 0 -1 0)) (cable-port (vec 0 50 0) (vec 0 -1 0) 4 (vec 1 0 0))\n\
         \x20 (cable-port (vec 50 0 0) (vec -1 0 0) 4 (vec 0 0 1))) {case}))\n\
         (def loom (wire-bundle a b inf 2.5 .8 .35 8 (vec \"#C82D26\" \"#1E2024\") {length}))\n(def cuts (cut-lengths loom))\n\
         (require apart (clearance (nth (cable-shapes loom) 0) (nth (cable-shapes loom) 1) .35))\n"
    )
}

#[test]
fn a_bundle_runs_between_turned_headers_each_wire_clear_of_the_other() {
    let s = Scratch::new("wire-turned");
    for case in 0..3 {
        let m = s.model(&format!("turned-{case}.ink"), &turned(case, ""));
        let d = s.ink(["require", &m]).ok();
        assert_eq!(statuses(&d)["apart"], "holds", "case {case}: {}", pretty(&d));
        let cuts = s.ink(["check", &m, "--name", "cuts"]).ok()["value"].clone();
        assert!(cuts.as_array().unwrap().iter().all(|c| c.as_f64().unwrap() > 70.0), "case {case}: {cuts}");
    }
}

#[test]
fn a_bought_bundle_runs_between_turned_headers_at_its_length() {
    let s = Scratch::new("wire-turned-bought");
    for case in 0..3 {
        let m = s.model(&format!("turned-{case}.ink"), &turned(case, "(length 140)"));
        let cuts = s.ink(["check", &m, "--name", "cuts"]).ok()["value"].clone();
        assert!(cuts.as_array().unwrap().iter().all(|c| (c.as_f64().unwrap() - 140.0).abs() < 1e-6), "case {case}: {cuts}");
        assert_eq!(statuses(&s.ink(["require", &m]).ok())["apart"], "holds", "case {case}");
    }
}

/// A carriage slides 40 mm up over the motion; a flat cable runs from a fixed header to the carriage's (dogfood
/// round 3, P1-4). `still` = 1 puts the far header on a part turned about the header's own exit, by 0 degrees or
/// by 90 over the motion.
const LIFT: &str = "(import \"std\")\n(param turn 0)\n(t-span 0 1s)\n(def lift (* 40 (/ t 1s)))\n\
    (body carriage (shape (box-bounds -10 10 -5 5 0 30)) (attr material \"aluminum-6061\")\n\
    \x20 (frame header (at (rot-y 90) (move 10 0 15))))\n\
    (body post (shape (box-bounds 60 70 -5 5 0 10)) (attr material \"aluminum-6061\") (frame header (at (move 65 0 10))))\n\
    (body spinner (shape (box-bounds -2 2 -2 2 -1 0)) (attr material \"aluminum-6061\") (frame header (at)))\n\
    (assembly machine\n  (instance post post)\n  (instance carriage carriage (at (move 0 0 20)) (slide z lift) (limits 0 40))\n\
    \x20 (instance spinner spinner (at (rot-y 90) (move 13 30 35)) (turn z (* turn (/ t 1s)))))\n\
    (def a (port-at (frame-of machine/post header) 3))\n";

/// `LIFT` with a cable to the frame of an instance, `made` as the options say.
fn wired(instance: &str, options: &str) -> String {
    format!(
        "{LIFT}(def flat (ribbon-cable a (port-at (frame-of machine/{instance} header) 3) inf 8 .6 .5 6 \"#B8BCC2\"{options}))\n(body cable (shape (cable-shape flat)))\n(assembly root (instance machine machine) (instance cable cable))\n\
         (require reaches (value (- (norm (- (path-point (nth (cable-paths flat) 0) (nth (cut-lengths flat) 0)) (get (frame-of machine/{instance} header) \"origin\"))) .05) <= 0))\n"
    )
}

#[test]
fn a_cable_to_a_moving_part_follows_it_at_one_length() {
    let s = Scratch::new("wire-moving");
    for (file, options, cut) in [("lift.ink", "", None), ("bought.ink", " (length 130)", Some(130.0))] {
        let text = wired("carriage", options);
        let m = s.model(file, &text);
        let d = s.ink(["check", &m, "--name", "flat"]).ok();
        let length = d["value"][0][0][4].as_f64().unwrap_or_else(|| panic!("{}", pretty(&d)));
        assert!(cut.map_or(length > 60.0 && length.fract() == 0.0, |l| l == length), "cut to {length} mm");
        // Proven over the motion: its length as it bends, and its far end on the carriage's header.
        let d = s.ink(["require", &m]).ok();
        let kept = claim(&d, &site(&text, file, "length")).unwrap_or_else(|| panic!("{}", pretty(&d)));
        assert!(kept["status"] == "holds" && kept["terms"]["tightest-bend-mm"].as_f64().unwrap() >= 6.0, "{}", pretty(kept));
        let reaches = d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "reaches").unwrap();
        assert_eq!(reaches["status"], "holds", "{}", pretty(reaches));
        assert!(claim(&d, &site(&text, file, "to")).is_none(), "its end is on its port by its making");
    }
}

/// A folded ribbon, and a cable asked for before any motion is stated, are laid out once and claimed to stay.
#[test]
fn a_cable_that_does_not_follow_a_moving_part_is_claimed_to_stay_on_its_port() {
    let s = Scratch::new("wire-still");
    let folded = wired("carriage", " (folded 1mm)").replace("(* 40 (/ t 1s))", "(* 0.5 (/ t 1s))").replace("(rot-y 90) (move 10 0 15)", "(rot-x 180) (move 0 0 -5)");
    let unstated = wired("carriage", "").replace("(t-span 0 1s)\n", "") + "(t-span 0 1s)\n";
    for (file, text) in [("folded.ink", folded), ("unstated.ink", unstated)] {
        let m = s.model(file, &text);
        let (to, from) = (site(&text, file, "to"), site(&text, file, "from"));
        // It loads (a port that read t was a load error), and says at once what it does not do.
        let d = s.ink(["check", &m]).ok();
        let said = d.to_string();
        assert!(said.contains("is routed once, where the model loads, and does not follow it") && said.contains(&to), "{}", pretty(&d));
        // The cable's end leaves its connector as the carriage rises: a counterexample, and how far.
        let d = s.ink(["require", &m]).ok();
        let end = claim(&d, &to).unwrap_or_else(|| panic!("{}", pretty(&d)));
        assert!(end["status"] == "fails" && end["t"].as_f64().unwrap() > 0.0 && end["terms"]["moved-mm"].as_f64().unwrap() > 0.0, "{}", pretty(end));
        assert!(claim(&d, &from).is_none(), "the post does not move");
    }
}

#[test]
fn a_port_that_reads_t_holds_while_still_and_is_followed_turned_in_place() {
    let s = Scratch::new("wire-turning");
    let text = wired("spinner", "");
    let m = s.model("spin.ink", &text);
    let end = |turn: &str, end: &str| {
        let d = s.ink(["require", &m, "--param", &format!("turn={turn}")]).ok();
        claim(&d, &site(&text, "spin.ink", end)).map(|c| c["status"].as_str().unwrap().to_string())
    };
    // Its frame reads t but stays put: it is laid out once, and its end holds.
    assert_eq!((end("0", "to"), end("0", "length")), (Some("holds".into()), None));
    // Turned about its own exit its point and exit stay, its row does not: the cable twists after it.
    assert_eq!((end("90", "to"), end("90", "length")), (None, Some("holds".into())));
}

/// A length the router cannot lay out in its dense solve is refused at once, not solved for hours
/// (15 m at a 5 mm bend), allocated past memory (1e8 mm) or overflowed (1e308 mm).
#[test]
fn a_cable_longer_than_the_router_lays_out_is_refused_at_once() {
    let s = Scratch::new("wire-long");
    let loom = |l: &str| {
        format!(
            "(import \"std\")\n(def a (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)))\n(def b (cable-port (vec 100 0 0) (vec -1 0 0) 4 (vec 0 1 0)))\n\
             (def loom (wire-bundle a b inf 1.25 .43 .2 5 (vec \"#C82D26\" \"#1E2024\") (length {l})))\n(def cuts (cut-lengths loom))\n"
        )
    };
    let m = s.model("ok.ink", &loom("150"));
    let cuts = s.ink(["check", &m, "--name", "cuts"]).ok()["value"].clone();
    assert!(cuts.as_array().unwrap().iter().all(|c| (c.as_f64().unwrap() - 150.0).abs() < 1e-6), "{cuts}");
    for l in ["15000", "1e8", "1e308"] {
        let begun = std::time::Instant::now();
        let e = s.ink(["check", &s.model("long.ink", &loom(l)), "--name", "cuts"]).err();
        assert!(message(&e).contains("is more than this router lays out with a 5 mm bend radius: 96 arcs"), "{l}: {}", pretty(&e));
        assert!(begun.elapsed().as_secs_f64() < 20.0, "{l}: {:?}", begun.elapsed());
    }
}

/// A part whose shape is an estimate is gone round as it is drawn, by the way a part drawn so and sure is. Where the real one may
/// reach further, the wire's clearance is an estimate that says why, and past all it can reach a proof.
#[test]
fn a_wire_goes_round_a_part_that_is_an_estimate() {
    let s = Scratch::new("wire-estimate");
    let ask = |name: &str, post: &str, y: f64| {
        let m = s.model(
            &format!("{name}.ink"),
            &format!(
                r#"(import "std")
                (body post (shape {post}))
                (def loom (wire-bundle (cable-port (vec 0 {y} -50) (vec 0 0 1) 4 (vec 0 1 0)) (cable-port (vec 0 {y} 50) (vec 0 0 -1) 4 (vec 0 1 0))
                                       (shape-of post) 3 1 1 6 (vec "red")))
                (body wire (shape (cable-shape loom)))
                (def cuts (cut-lengths loom))
                (assembly root (instance post post) (instance wire wire))
                (require apart (disjoint (shape-of post) (shape-of wire)))"#
            ),
        );
        let long = s.ink(["check", &m, "--name", "cuts"]).ok()["value"][0].as_f64().unwrap();
        (s.ink(["require", &m]).any()["requirements"][0].clone(), long)
    };
    let guessed = r#"(max (box 20 60 60) (tag "estimated: feature how far it stands out" (box 20 20 20)))"#;
    let (sure, straight) = ask("sure", "(box 20 20 20)", 0.0);
    let (near, bent) = ask("near", guessed, 0.0);
    assert!(sure["verdict"] == "yes" && sure["strength"] == "proven", "{sure}");
    assert!(near["verdict"] == "yes" && near["strength"] == "estimated" && near["estimated"][0] == "feature how far it stands out", "{near}");
    assert!((bent - straight).abs() < 1e-6 && bent > 101.0, "the same way round: {bent} and {straight} mm");
    let (far, _) = ask("far", guessed, 40.0);
    assert!(far["verdict"] == "yes" && far["strength"] == "proven", "{far}");
}

/// A wire that is not laid has no shape: `check` says that it does not lie and why, and nothing of its having no bounds. A body
/// that has none is told of still.
#[test]
fn a_wire_not_laid_is_not_said_to_be_unbounded() {
    let s = Scratch::new("wire-no-shape");
    let m = s.model(
        "m.ink",
        r#"(import "std")
(body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
(body slab (shape (- z 1)))
(assembly root (instance a plug (at (rot-y 90))) (instance b plug (at (rot-y -90) (move 60 0 0)))
  (wiring loom (wire w a/p b/p (fep-wire 24) (length 50))))"#,
    );
    let d = s.ink(["check", &m]).any();
    let warned: Vec<&str> = d["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    let of = |what: &str| warned.iter().filter(|w| w.contains(what)).copied().collect::<Vec<_>>();
    assert!(of("too short").iter().any(|w| w.contains("'w' is not laid")), "{warned:#?}");
    assert!(of("not proven bounded").iter().all(|w| w.contains("'slab'")) && of("not proven bounded").len() == 1, "{warned:#?}");
    assert!(of("infinity minus infinity").is_empty(), "{warned:#?}");
}

/// The wires of a pattern nobody places at its defaults are laid once it is asked for by name, and every command says so
/// or shows them.
#[test]
fn a_pattern_has_its_wires_where_it_is_placed_or_asked_for() {
    let s = Scratch::new("wire-pattern");
    let m = s.model(
        "m.ink",
        r#"(import "std")
(body box2 (shape (box-bounds -8 8 -10 10 0 20)) (port p (at (rot-x 90) (move 0 -10 10)) (pins + -) (pitch 6) (lead 3)))
(assembly (pair (far 50)) (instance a box2 (at (rot-z 90) (move (neg far) 0 0))) (instance b box2 (at (rot-z -90) (move far 0 0)))
  (wiring loom (wire w a/p/+ b/p/- (fep-wire 24) (spare 9))))
(assembly root (instance here (pair 40)))"#,
    );
    let row = |d: &Value, name: &str| d["assemblies"].as_array().unwrap().iter().find(|a| a["name"] == name).unwrap().clone();
    let d = s.ink(["check", &m]).ok();
    assert!(row(&d, "pair")["wires_not_laid"].is_string() && row(&d, "root/here")["wires_not_laid"].is_null(), "{}", pretty(&d));
    let d = s.ink(["require", &m]).any();
    assert_eq!(d["wires_not_laid"], json!(["pair"]), "{}", pretty(&d));
    let wires = |args: &[&str], at: &str, name: &str| {
        let d = s.ink(args).ok();
        d.pointer(at).and_then(Value::as_array).unwrap_or_else(|| panic!("no {at}: {d}")).iter().filter(|r| r[name].as_str().is_some_and(|n| n.ends_with("/loom/w"))).count()
    };
    assert_eq!(wires(&["inspect", &m, "--targets", "pair"], "/targets/0/instances", "path"), 1);
    assert_eq!(wires(&["bounds", &m, "--target", "pair"], "/targets", "target"), 1);
    assert_eq!(wires(&["bounds", &m], "/targets", "target"), 1);
}

/// A supply, a stop button and a lamp: `wires` between them, and what else is asked.
fn lit(wires: &str, asked: &str) -> String {
    format!(
        r#"(import "std")
(body deck (shape (box-bounds -90 90 -60 60 -3 0)))
(body supply (shape (box-bounds -15 15 -10 10 0 20)) (port out (at (rot-x 90) (move 0 -10 10)) (pins + - pe) (pitch 6) (lead 3) (limit 10A 300V)
  (gives (+ -) 24V 2A (trip 3A)) (earth pe origin)))
(body button (shape (box-bounds -8 8 -8 8 0 14)) (states released pressed)
  (port c (at (rot-x 90) (move 0 -8 7)) (pins 11 12) (pitch 6) (lead 3) (limit 6A 250V) (limit 1A 30V dc) (joins 11 12 (when released))))
(body lamp (shape (box-bounds -10 10 -8 8 0 14)) (port in (at (rot-x 90) (move 0 -8 7)) (pins + - pe) (pitch 6) (lead 3) (limit 10A 300V)
  (takes (+ -) 24V 0.5A) (earth pe)))
(assembly root (instance deck deck) (instance psu supply (at (move -60 20 0))) (instance stop button (at (move 0 20 0))) (instance lamp lamp (at (move 60 20 0)))
  (wiring loom (wire back psu/out/- lamp/in/- (pvc-wire 20 "black") (at (move 0 -20 6))) {wires}))
{asked}"#
    )
}

/// Four amps through both line and neutral. The insulation voltage alone
/// leaves the current rating open, even on a neutral near earth potential.
#[test]
fn mains_contact_ratings_are_named_before_power() {
    let s = Scratch::new("mains-contact");
    let brief = |volts: &str, rating: &str| {
        let model = format!(
            r#"(import "std")
(param supply {volts})
(body wall (shape (box-bounds -15 15 -10 10 0 20))
  (port out (at (rot-x 90) (move 0 -10 10)) (pins l n) (pitch 6) (lead 3) (gives (l n) supply 5A ac (trip 5A)) (limit 10A 250V ac)))
(body heater (shape (box-bounds -15 15 -10 10 0 20))
  (port in (at (rot-x 90) (move 0 -10 10)) (pins l n) (pitch 6) (lead 3) (takes (l n) supply 4A ac) (limit {rating})))
(assembly root (instance wall wall (at (move -60 0 0))) (instance heater heater (at (move 60 0 0)))
  (wiring loom (wire l wall/out/l heater/in/l (pvc-wire 16 "brown")) (wire n wall/out/n heater/in/n (pvc-wire 16 "blue"))))"#
        );
        s.ink(["require", &s.model("heater.ink", &model), "--plain"]).run().stdout
    };
    let missing = brief("230V", "250V ac");
    let ask = "the most one contact of root/heater/in may carry";
    assert!(missing.contains(ask) && !missing.contains("more only the maker"), "{missing}");
    let low = brief("24V", "250V ac");
    assert!(!low.contains(ask) && low.contains("1 more only the maker"), "{low}");
    let alternate = brief("24V (cases 230V)", "250V ac");
    assert!(alternate.contains(ask), "{alternate}");
    for (first, other) in [(120, 230), (230, 120), (24, 230), (230, 24)] {
        let wrong_kind = brief(&format!("{first}V (cases {other}V)"), "6A 250V dc");
        let expanded = s.ink(["require", &s.path("heater.ink"), "--plain", "--all"]).run().stdout;
        for v in [first, other] {
            let question = format!("the most one contact of root/heater/in/n may carry at {v} V ac");
            let detail = expanded.split_once(&question).unwrap().1.lines().nth(1).unwrap();
            assert!(detail.contains(&format!("carries at {v} V ac")), "{detail}");
            let line = wrong_kind.lines().find(|l| l.contains(&format!("may carry at {v} V ac"))).unwrap();
            assert!(line.contains("root/heater/in/l") && line.contains("root/heater/in/n") && !line.contains("settles"), "{line}");
        }
        let report = s.ink(["require", &s.path("heater.ink")]).any();
        let pin = report["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "wiring:current/root/heater/in/n").unwrap();
        assert_eq!(pin["lacks"].as_array().unwrap().len(), 2);
        for (case, v) in [(&pin["at_values_result"], first), (&pin["cases"][0], other)] {
            assert!(case["lacks"][0]["figure"].as_str().unwrap().ends_with(&format!("{v} V ac")), "{case}");
        }
    }
    let over = brief("230V", "2A 250V ac");
    assert!(over.contains("wiring:current/root/heater/in/n: NO, proven") && over.contains("carries 4 A, and is good for 2 A"), "{over}");
    let right = brief("230V", "6A 250V ac");
    assert!(right.contains("no fault found: wiring:current") && !right.contains(ask) && !right.contains("NO, proven"), "{right}");
}

#[test]
fn a_lamps_missing_draw_is_asked_once_and_every_check_can_be_read() {
    let s = Scratch::new("lamp-draw");
    let wires = r#"(wire feed psu/out/+ stop/c/11 (pvc-wire 20 "red")) (wire lit stop/c/12 lamp/in/+ (pvc-wire 20 "red"))"#;
    let file = s.model("lamp.ink", &lit(wires, "").replace("24V 0.5A", "24V"));
    let rows = s.ink(["require", &file]).run();
    let brief = s.ink(["require", &file, "--plain"]).run();
    let full = s.ink(["require", &file, "--plain", "--all"]).run();
    assert_eq!((brief.code, full.code), (rows.code, rows.code));
    assert_eq!(brief.stdout.matches("the current root/lamp/in/(+ -) draws").count(), 1, "{}", brief.stdout);
    let data = rows.json();
    let waiting: Vec<_> = data["requirements"].as_array().unwrap().iter().filter(|r| r["lacks"][0]["of"] == "root/lamp/in/(+ -)").collect();
    assert!(waiting.len() > 1);
    assert!(brief.stdout.contains(&format!("settles {} checks", waiting.len())), "{}", brief.stdout);
    for row in waiting {
        let path = row["name"].as_str().unwrap();
        assert!(full.stdout.contains(path) && !brief.stdout.contains(path), "{path}");
    }
}

#[test]
fn an_unmarked_battery_is_neither_an_empty_plug_nor_a_known_supply() {
    let s = Scratch::new("unmarked-battery");
    let ask = |name: &str, gives: &str, wires: &str| {
        let model = format!(
            r#"(import "std")
(body pack (shape (box 10 10 10)) (port plug (at (move 0 0 5)) (pins left right) (pitch 4) {gives}))
(body lamp (shape (box 10 10 10)) (port in (at (rot-x 180) (move 0 0 -5)) (pins + -) (pitch 4) (takes (+ -) 3.8V 1A)))
(assembly root (instance b pack) (instance l lamp (at (move 0 0 80))) (wiring w {wires}))"#
        );
        let d = s.ink(["require", &s.model(name, &model)]).run().json();
        d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "wiring:power/root/l/in/(+ -)").unwrap().clone()
    };
    let one = r#"(wire p b/plug/right l/in/+ (pvc-wire 22 "red"))"#;
    let both = format!(r#"{one} (wire m b/plug/left l/in/- (pvc-wire 22 "black"))"#);
    let power = ask("pack.ink", "(gives ?)", &both);
    assert!(power["verdict"] == "not available" && power["notes"][0].as_str().unwrap().contains("+ and - are not identified"), "{power}");
    assert_eq!(ask("loose.ink", "(gives ?)", one)["verdict"], "no");
    assert_eq!(ask("plug.ink", "", &both)["verdict"], "no");
}

#[test]
fn a_charger_needs_the_packs_full_voltage() {
    let s = Scratch::new("charge-voltage");
    let ask = |spec: &str, volts: &str| {
        let model = format!(
            r#"(import "std")
(body pack {spec} (shape (box 10 10 10)) (port p (at) (pins + -) (pitch 4) (gives (+ -) {volts} 5A) (takes (+ -) 1A)))
(body charger (attr spec (data electrical (data charge-voltage-V 8.4)))
  (shape (box 10 10 10)) (port out (at) (pins + -) (pitch 4) (gives (+ -) 0.5A)))
(assembly root (instance b pack) (instance c charger (at (move 0 0 80)))
  (wiring w (wire p b/p/+ c/out/+ (pvc-wire 22)) (wire m b/p/- c/out/- (pvc-wire 22))))"#
        );
        let d = s.ink(["require", &s.model("charge.ink", &model)]).run().json();
        let rows = d["requirements"].as_array().unwrap();
        let find = |what: &str| rows.iter().find(|r| r["name"].as_str().unwrap().starts_with(what)).unwrap().clone();
        assert_eq!(find("wiring:charge/")["why"], "no fault found");
        find("wiring:charge-voltage/")
    };
    assert_eq!(ask("", "(range 6V 8.4V)")["why"], "no fault found");
    assert_eq!(ask("", "(range 9.6V 12.6V)")["verdict"], "no");
    assert_eq!(ask("", r#"7.4V (nominal "example" 8.4V)"#)["verdict"], "not available");
    assert_eq!(ask("(attr spec (data electrical (data charge-voltage-V 4.2)))", "(range 2V 4.25V)")["verdict"], "no");
    assert_eq!(ask("(attr spec (data electrical (data charge-voltage-V 8.4)))", "(range 6V 8.5V)")["why"], "no fault found");
}

#[test]
fn a_plug_fitted_to_a_port_reads_the_gauge_of_each_wire() {
    let s = Scratch::new("fitted-gauge");
    s.model("plug.json", r#"{"contact-current":{"source":"test","wire-port":"wires","at-awg":24}}"#);
    s.model(
        "plug.ink",
        r#"(import "std")
(body part (shape (box-bounds -3 3 -2 2 0 5)) (attr spec (read-json "plug.json"))
  (frame mate (at (rot-x 180)))
  (port wires (at (move 0 0 5)) (pins 1 2) (pitch 2) (limit 2A 100V))
  (port contacts (at (rot-x 180)) (pins 1 2) (pitch 2) (limit 2A 100V))
  (joins wires contacts))"#,
    );
    let file = s.model(
        "case.ink",
        r#"(import "std")
(import "plug.ink" as ph)
(body board (shape (box-bounds -10 10 -5 5 -2 0))
  (port source (at) (pins + -) (pitch 2) (mates ph.part) (gives (+ -) 24V 1A (trip 1.5A))))
(body lamp (shape (box-bounds -10 10 -5 5 0 2))
  (port in (at (rot-x 180)) (pins + -) (pitch 2) (takes (+ -) 24V 0.5A)))
(assembly root (instance pcb board) (instance load lamp (at (move 0 0 100)))
  (wiring loom
    (wire red pcb/source/+ load/in/+ (fep-wire 24))
    (wire black pcb/source/- load/in/- (fep-wire 26))))"#,
    );
    let d = s.ink(["require", &file, "--name", "wiring:current/*", "--name", "wiring:protected/*"]).any();
    let rows = d["requirements"].as_array().unwrap();
    for what in ["current", "protected"] {
        let name = format!("wiring:{what}/root/loom/pcb.source-plug/wires/1");
        let r = rows.iter().find(|r| r["name"] == name).unwrap();
        assert!(r["why"] == "no fault found" && r["notes"][0].as_str().unwrap().contains("2 A on 24 AWG"), "{r}");
    }
    assert!(rows.iter().any(|r| r["verdict"] == "not available" && r["lacks"][0]["figure"] == "what one contact of {} may carry on 26 AWG"), "{rows:?}");
}

#[test]
fn a_fixed_lead_and_its_crimp_are_distinct_from_the_contact_they_meet() {
    let s = Scratch::new("lead-current");
    let model = |leads: &str, end: &str| {
        let make = if leads == "(leads)" { "(pvc-wire 20)" } else { "(supplied)" };
        format!(
            r#"(import "std")
(body fan (shape (box 20 20 20)) (port tail (at (move 0 0 10)) (pins + -) (pitch 8) {leads} (takes (+ -) 24V 0.5A)))
(body supply (shape (box 20 20 20)) (port out (at (move 0 0 10)) (pins + -) (pitch 8) (gives (+ -) 24V 2A)))
(body tip (shape (cylinder-z 1 4)) (frame mate (at (rot-x 180))) (port wire (at (move 0 0 2)) {end}))
(assembly root (instance f fan) (instance s supply (at (rot-x 180) (move 0 0 90)))
  (wiring loom (wire red f/tail/+ s/out/+ {make} (end to tip)) (wire black f/tail/- s/out/- {make})))"#
        )
    };
    let check = |leads, end| s.ink(["require", &s.model("lead.ink", &model(leads, end))]).any();
    let known = "(leads (pvc-wire 20) 80mm)";
    let fits = "(takes-wire (awg 20 20)) (limit as-wire)";
    let good = check(known, fits);
    let rows = |d: &Value| {
        d["requirements"]
            .as_array()
            .unwrap_or_else(|| panic!("{}", pretty(d)))
            .iter()
            .filter(|r| r["name"].as_str().unwrap().starts_with("wiring:current/"))
            .cloned()
            .collect::<Vec<_>>()
    };
    let current = rows(&good);
    assert!(current.iter().any(|r| r["notes"].to_string().contains("wire's own ampacity") && r["verdict"] == "not settled"), "{current:?}");
    assert!(!current.iter().any(|r| r["name"] == "wiring:current/root/f/tail"));
    let mated = model(known, fits).replace("0 0 90", "0 0 20");
    let (parts, _) = mated.split_once("(wiring loom").unwrap();
    let direct = s.model("direct.ink", &format!("{parts}(wiring loom (mate f/tail s/out)))"));
    let direct = rows(&s.ink(["require", &direct]).any());
    assert!(direct.iter().any(|r| r["name"] == "wiring:current/root/f/tail" && r["verdict"] == "not available" && r["notes"].to_string().contains("(supplied)")));
    let spring = rows(&check("(leads)", "(takes-wire (awg 20 20))"));
    assert!(spring.iter().any(|r| r["notes"].to_string().contains("what wire is this fixed lead")), "{spring:?}");
    assert!(spring.iter().any(|r| r["notes"].to_string().contains("what its contacts carry")), "{spring:?}");
    let small = check(known, "(takes-wire (awg 24 24)) (limit as-wire)");
    assert!(small["requirements"].as_array().unwrap().iter().any(|r| r["name"] == "wiring:root/fits" && r["verdict"] == "no"), "{}", pretty(&small));
    assert!(rows(&small).iter().any(|r| r["notes"].to_string().contains("what its contacts carry")));
    assert!(check(known, "(limit as-wire)")["error"]["message"].as_str().unwrap().contains("needs (takes-wire"));
}

#[test]
fn pin_maps_check_fixed_connections_only() {
    let s = Scratch::new("pin-map");
    let wires = r#"(wire feed psu/out/+ stop/c/11 (pvc-wire 20 "red")) (wire lit stop/c/12 lamp/in/+ (pvc-wire 20 "red"))"#;
    let cases = [
        ("right", "(root/psu/out/+ root/stop/c/11) (root/lamp/in/+ root/stop/c/12)", "not settled", "distinct nets"),
        ("swapped", "(root/psu/out/+ root/stop/c/12) (root/lamp/in/+ root/stop/c/11)", "no", "reaches root/stop/c/11"),
        ("switch", "(root/psu/out/+ root/lamp/in/+)", "no", "no fixed connection"),
        ("same", "(root/stop/c/11 root/stop/c/11)", "no", "same pin"),
        ("joined", "(root/psu/out/+ root/stop/c/11) (root/stop/c/11 root/psu/out/+)", "no", "share a net"),
        ("unplaced", "(supply/out/+ root/stop/c/11)", "no", "not a pin of this machine"),
    ];
    for (name, pairs, verdict, why) in cases {
        let text = lit(wires, &format!("(require harness (pin-map {pairs}))"));
        let j = s.ink(["require", &s.model(&format!("{name}.ink"), &text)]).run().json();
        let row = j["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "harness").unwrap();
        assert_eq!(row["verdict"], verdict, "{row}");
        assert!(row["notes"].to_string().contains(why), "{row}");
    }
}

/// A misspelt pin must not turn the check off, even if another pair is right.
#[test]
fn a_pin_map_must_name_real_pins() {
    let s = Scratch::new("pin-map-typo");
    let alone = r#"(import "std")
(body brd (shape (box-bounds -8 8 -10 10 0 20)) (port p (at) (pins A B) (pitch 6)))
(require harness (pin-map (brd/p/A brd/p/B)))"#;
    let j = s.ink(["check", &s.model("alone.ink", alone), "--stage", "proof"]).err();
    assert!(j["error"]["message"].as_str().is_some_and(|m| m.contains("pin-map needs a machine")), "{j}");
    for (pin, why) in [("stop/c/21", "has no pin '21'"), ("stop/C/11", "has no port 'C'"), ("stop/c", "needs one pin"), ("bad/c/11", "names no pin")] {
        let text = lit("", &format!("(require harness (pin-map (root/psu/out/- root/lamp/in/-) (root/psu/out/+ root/{pin})))"));
        let j = s.ink(["check", &s.model("typo.ink", &text), "--stage", "proof"]).err();
        assert!(j["error"]["message"].as_str().is_some_and(|m| m.contains(why)), "{pin}: {j}");
    }
}

/// A pin may be named by the port an assembly passes on.
#[test]
fn a_pin_map_reads_ports_passed_on_and_every_pair() {
    let s = Scratch::new("pin-map-names");
    let ask = |name: &str, pairs: &str| {
        let text = format!(
            r#"(import "std")
(body sock (shape (box-bounds -8 8 -5 5 -5 0)) (port p (at) (pins A B) (pitch 6)))
(body plug (shape (box-bounds -8 8 -5 5 0 5)) (port q (at (rot-x 180)) (pins A B) (pitch 6)))
(assembly mod (instance g plug) (port enc (frame-of g q)))
(assembly root (instance s sock) (instance g mod) (wiring loom (mate s/p g/enc)))
(require harness (pin-map {pairs}))"#
        );
        let j = s.ink(["require", &s.model(&format!("{name}.ink"), &text)]).run().json();
        let row = j["requirements"].as_array().unwrap_or_else(|| panic!("{}", pretty(&j))).iter().find(|r| r["name"] == "harness").unwrap();
        (row["verdict"].as_str().unwrap().to_string(), row["notes"].to_string())
    };
    for port in ["g/enc", "g/g/q"] {
        assert_eq!(ask("right", &format!("(root/s/p/A root/{port}/A) (root/s/p/B root/{port}/B)")).0, "not settled", "{port}");
        let (verdict, why) = ask("wrong", &format!("(root/s/p/B root/{port}/B) (root/s/p/A root/{port}/B)"));
        assert!(verdict == "no" && why.contains("root/s/p/A has no fixed connection to root/g/g/q/B"), "{port}: {verdict} {why}");
    }
}

/// A pin whose name has a space is named in quotes, as a wire names it.
#[test]
fn a_pin_map_takes_the_quoted_paths_a_wire_takes() {
    let s = Scratch::new("pin-map-quoted");
    for (name, on_a, on_b, verdict) in [("right", "A 1", "B 1", "not settled"), ("swapped", "B 1", "A 1", "no")] {
        let text = format!(
            r#"(import "std")
(body sock (shape (box-bounds -8 8 -5 5 -5 0)) (port p (at) (pins "A 1" "B 1") (pitch 6)))
(body plug (shape (box-bounds -8 8 -5 5 0 5)) (port q (at (rot-x 180)) (pins "A 1" "B 1") (pitch 6)))
(assembly root (instance s sock) (instance g plug) (wiring loom (mate s/p g/q)))
(require harness (pin-map ("root/s/p/A 1" "root/g/q/{on_a}") ("root/s/p/B 1" "root/g/q/{on_b}")))"#
        );
        let j = s.ink(["require", &s.model(&format!("{name}.ink"), &text)]).run().json();
        let row = j["requirements"].as_array().unwrap_or_else(|| panic!("{}", pretty(&j))).iter().find(|r| r["name"] == "harness").unwrap();
        assert_eq!(row["verdict"], verdict, "{row}");
    }
}

/// A wiring is searched for faults and never called safe: nothing it says is a yes, a proof passes beside it and says so,
/// and a fault fails it.
#[test]
fn a_wiring_is_searched_for_faults_and_never_called_safe() {
    const LIVE: &str = r#"(wire feed psu/out/+ stop/c/11 (pvc-wire 20 "red")) (wire lit stop/c/12 lamp/in/+ (pvc-wire 20 "red"))"#;
    const EARTH: &str = r#"(wire pe psu/out/pe lamp/in/pe (pvc-wire 20 "green") (at (move 0 -40 6)))"#;
    const ASKED: &str = "(require off (unpowered root/lamp (state stop pressed))) (require bond (earthed root/lamp))";
    let s = Scratch::new("wired-circuit");
    let ask = |name: &str, wires: &str, asked: &str| s.ink(["require", &s.model(name, &lit(wires, asked))]).run().json();
    let said = |v: &Value, what: &str| v["requirements"].as_array().unwrap().iter().find(|r| r["name"].as_str().unwrap().starts_with(what)).map(|r| r["verdict"].clone());
    let searched = |v: &Value| v["requirements"].as_array().unwrap().iter().filter(|r| r["searched_for_faults"] == true).cloned().collect::<Vec<_>>();

    let right = ask("right.ink", &format!("{LIVE} {EARTH}"), ASKED);
    let rows = searched(&right);
    assert!(rows.len() > 5 && rows.iter().all(|r| r["verdict"] == "not settled" && r["why"] == "no fault found"), "{}", pretty(&right));
    assert_eq!([said(&right, "off"), said(&right, "bond")], [Some("not settled".into()), Some("not settled".into())]);
    assert!(right["all_yes"] == false && right["all_proven"] == false, "{}", pretty(&right));
    let plain = s.ink(["require", &s.model("right.ink", &lit(&format!("{LIVE} {EARTH}"), ASKED)), "--plain"]).run().stdout;
    for told in [right["wiring_not_proven_safe"].as_str(), right["not_checked_here"][0].as_str(), Some(&plain)] {
        assert!(told.unwrap().starts_with("THE WIRING WAS SEARCHED FOR FAULTS AND IS NOT PROVEN SAFE"), "{told:?}");
    }

    // What found nothing is one line, unless it is asked for; what the design itself asks is told.
    assert!(plain.contains("not settled, no fault found: wiring:current (") && !plain.contains("wiring:current/root/loom/lit:") && plain.contains("\noff: not settled"), "{plain}");
    let named = s.ink(["require", &s.model("right.ink", &lit(&format!("{LIVE} {EARTH}"), ASKED)), "--plain", "--name", "wiring:current/root/loom/lit"]).run().stdout;
    assert!(named.contains("wiring:current/root/loom/lit:") && named.contains("looked at in"), "{named}");
    let all = s.ink(["require", &s.model("right.ink", &lit(&format!("{LIVE} {EARTH}"), ASKED)), "--name", "wiring:current/*"]).any();
    let asked = all["requirements"].as_array().unwrap();
    assert!(asked.len() > 1 && asked.iter().all(|r| r["name"].as_str().unwrap().starts_with("wiring:current/")) && all["verdict"] == "incomplete", "{}", pretty(&all));

    let past = r#"(wire feed psu/out/+ stop/c/11 (pvc-wire 20 "red")) (wire lit stop/c/11 lamp/in/+ (pvc-wire 20 "red"))"#;
    let past = ask("past.ink", &format!("{past} {EARTH}"), ASKED);
    assert_eq!(said(&past, "off"), Some("no".into()), "a wire past the button's contact keeps it lit");

    let bare = ask("bare.ink", LIVE, ASKED);
    assert_eq!([said(&bare, "bond"), said(&bare, "wiring:unwired/root/lamp/in")], [Some("no".into()), Some("no".into())]);
}

/// An emergency stop that nobody asks what it stops, and mains beside metal that nobody asks to be earthed, are named before all
/// else, and no more once they are asked.
#[test]
fn a_stop_and_an_earth_that_nobody_asks_for_are_named() {
    let s = Scratch::new("wired-unasked");
    let named = |file: &str, change: &[(&str, &str)], asked: &str| {
        let wires = r#"(wire feed psu/out/+ stop/c/11 (pvc-wire 20 "red")) (wire lit stop/c/12 lamp/in/+ (pvc-wire 20 "red")) (wire pe psu/out/pe lamp/in/pe (pvc-wire 20 "green") (at (move 0 -40 6)))"#;
        let model = change.iter().fold(lit(wires, asked), |m, (old, new)| m.replace(old, new));
        let v = s.ink(["require", &s.model(file, &model)]).run().json();
        assert!(v["requirements"].is_array(), "{}", pretty(&v));
        let all: Vec<String> = v["wiring_unasked"].as_array().into_iter().flatten().map(|x| x.as_str().unwrap().to_string()).collect();
        assert!(all.iter().zip(v["not_checked_here"].as_array().unwrap()).all(|(a, b)| a == b), "{}", pretty(&v));
        let plain = s.ink(["require", &s.path(file), "--plain"]).run().stdout;
        let first: Vec<&str> = plain.lines().take_while(|line| !line.starts_with("THE WIRING WAS SEARCHED")).collect();
        assert_eq!(first, all, "plain says the same first: {plain}");
        all
    };
    const STOP: (&str, &str) = ("(states released pressed)", r#"(attr spec (data family "Emergency-stop buttons")) (states released pressed)"#);
    const MAINS: (&str, &str) = ("24V", "230V ac");
    const METAL: (&str, &str) = ("(body deck", r#"(body deck (attr material "aluminum-6061")"#);
    const OFF: &str = "(require off (unpowered root/lamp (state stop pressed)))";
    const BOND: &str = "(require bond (earthed root/lamp))";
    let starts = |all: Vec<String>, with: &[&str]| assert!(all.len() == with.len() && all.iter().zip(with).all(|(a, w)| a.starts_with(w)), "{all:?} for {with:?}");
    starts(
        named("both.ink", &[STOP, MAINS, METAL], ""),
        &["THE EMERGENCY STOP root/stop IS NOT ASKED WHAT IT STOPS", "NOTHING HERE IS ASKED TO BE EARTHED: mains is wired in (root/psu/out/+)"],
    );
    starts(named("off.ink", &[STOP, MAINS, METAL], OFF), &["NOTHING HERE IS ASKED TO BE EARTHED"]);
    starts(named("asked.ink", &[STOP, MAINS, METAL], &format!("{OFF} {BOND}")), &[]);
    starts(named("start.ink", &[METAL], ""), &[]);
    starts(named("plastic.ink", &[MAINS], ""), &[]);
    // A stop whose part says no contacts, wired or not, and one that no wire goes to.
    const MUTE: [(&str, &str); 2] = [("(states released pressed)", r#"(attr spec (data family "Emergency-stop buttons"))"#), ("(when released)", "")];
    const PAST: (&str, &str) = (r#"stop/c/11 (pvc-wire 20 "red")) (wire lit stop/c/12 "#, "");
    starts(named("mute.ink", &MUTE, ""), &["WHAT THE EMERGENCY STOP root/stop STOPS CANNOT BE CHECKED"]);
    starts(named("past.ink", &[STOP, PAST], ""), &["NO WIRE GOES TO THE EMERGENCY STOP root/stop"]);
    starts(named("unused-stop.ink", &[STOP, PAST, ("(wiring loom", "(wiring loom (unused stop/c)")], ""), &[]);
    starts(named("mute-past.ink", &[MUTE[0], MUTE[1], PAST], ""), &["NO WIRE GOES TO THE EMERGENCY STOP root/stop"]);
}

/// The circuit it was solved as, for a tool that must not solve its own: the way to the lamp and back, and that a pressed stop
/// leaves none.
#[test]
fn the_solved_circuit_is_printed() {
    let s = Scratch::new("wired-data");
    let wires = r#"(wire feed psu/out/+ stop/c/11 (pvc-wire 20 "red")) (wire lit stop/c/12 lamp/in/+ (pvc-wire 20 "red")) (wire pe psu/out/pe lamp/in/pe (pvc-wire 20 "green") (at (move 0 -40 6)))"#;
    let said = s.ink(["inspect", &s.model("lit.ink", &lit(wires, "")), "--ports"]).run().json();
    let circuit = said["targets"][0]["circuit"].as_array().unwrap_or_else(|| panic!("{}", pretty(&said)));
    let [lamp] = &circuit[..] else { panic!("{}", pretty(&said["targets"][0]["circuit"])) };
    assert_eq!((&lamp["load"], &lamp["source"]), (&json!(["root/lamp/in/+", "root/lamp/in/-"]), &json!(["root/psu/out/+", "root/psu/out/-"])));
    let names = |way: &Value| way.as_array().unwrap().iter().map(|s| s["wire"].as_str().or(s["contact"][0].as_str()).unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(names(&lamp["ways"][0]), ["root/loom/feed", "root/stop/c/11", "root/loom/lit"]);
    assert_eq!(names(&lamp["ways"][1]), ["root/loom/back"]);
    assert!(lamp["amps"] == 0.5 && lamp["ways"][0][0]["amps"] == 0.5 && lamp["volts"].as_f64().is_some_and(|v| v > 23.9 && v < 24.0), "{}", pretty(lamp));
    assert!(lamp["set"].is_null(), "it runs so");
    let feed = &said["targets"][0]["wiring"]["loom"]["wires"]["feed"];
    assert_eq!((&feed["awg"], &feed["insulation_c"], &feed["volts"]), (&json!(20.0), &json!(80.0), &json!(300.0)), "what the wire is, in numbers: {}", pretty(feed));
}

/// What a drive is set to is said by the port the board passes on, as every wire names it.
#[test]
fn a_set_reaches_the_drive_inside_a_bought_board() {
    let s = Scratch::new("wired-set");
    let model = r#"(import "std")
(body supply (shape (box-bounds -15 15 -10 10 0 20)) (port out (at (rot-x 90) (move 0 -10 10)) (pins + -) (pitch 6) (lead 3) (gives (+ -) 24V 5A)))
(body pcb (shape (box-bounds -20 20 -10 10 0 10)) (port in (at (rot-x 90) (move -10 -10 5)) (pins + -) (pitch 6) (lead 3) (takes (+ -) 24V 0.2A))
  (port drive (at (rot-x 90) (move 10 -10 5)) (pins a b) (pitch 6) (lead 3) (gives (a b) 3A (when (powered in/+ in/-)))))
(assembly bought (instance pcb pcb) (port in (frame-of pcb in)) (port drive (frame-of pcb drive)))
(body motor (shape (box-bounds -10 10 -8 8 0 14)) (port coil (at (rot-x 90) (move 0 -8 7)) (pins a b) (pitch 6) (lead 3) (takes (a b) 1A)))
(assembly root (instance psu supply (at (move -70 0 0))) (instance board bought) (instance motor motor (at (move 70 0 0)))
  (wiring loom (set board/drive 0.8A) (wire p psu/out/+ board/in/+ (pvc-wire 20 "red")) (wire n psu/out/- board/in/- (pvc-wire 20 "black"))
    (wire a board/drive/a motor/coil/a (pvc-wire 20 "red")) (wire b board/drive/b motor/coil/b (pvc-wire 20 "blue"))))"#;
    let amps = |file: &str, model: &str| {
        let said = s.ink(["inspect", &s.model(file, model), "--ports"]).run().json();
        let circuit = said["targets"][0]["circuit"].as_array().unwrap_or_else(|| panic!("{}", pretty(&said)));
        circuit.iter().find(|l| l["load"][0] == "root/motor/coil/a").unwrap_or_else(|| panic!("{}", pretty(&said)))["amps"].clone()
    };
    assert_eq!(amps("set.ink", model), 0.8);
    assert_eq!(amps("bounded.ink", &model.replace("0.8A)", "0.8A (most 35V))")), 0.8);
    assert_eq!(amps("root.ink", &model.replace("(set board/drive", "(set root/board/drive")), 0.8, "a path as every answer writes it");
}

/// A supply's switch, a drive with two coils on it and a charger with two states, none of which the wiring says the setting of: each is asked once, and every
/// line that the question names can be put into the wiring as it stands, and settles it, also where a short name there is the assembly's own.
#[test]
fn the_designer_can_reuse_the_lines_asking_for_missing_settings() {
    let s = Scratch::new("wired-asks");
    let model = |lines: &str| {
        format!(
            r#"(import "std")
(body wall (shape (box-bounds -15 15 -10 10 0 20)) (port out (at (rot-x 90) (move 0 -10 10)) (pins l n) (pitch 6) (lead 3) (gives (l n) 230V 10A ac)))
(body supply (shape (box-bounds -20 20 -10 10 0 20)) (states "115V" "230V")
  (port in (at (rot-x 90) (move -10 -10 10)) (pins l n) (pitch 6) (lead 3) (takes (l n) (range 90V 132V) 1A ac (when "115V")) (takes (l n) (range 180V 264V) 0.5A ac (when "230V")))
  (port out (at (rot-x 90) (move 10 -10 10)) (pins + -) (pitch 6) (lead 3) (gives (+ -) 24V 5A)))
(body pcb (shape (box-bounds -40 40 -10 10 0 10)) (states slow fast) (port in (at (rot-x 90) (move -30 -10 5)) (pins + -) (pitch 6) (lead 3) (takes (+ -) 24V 0.2A))
  (port drive (at (rot-x 90) (move 0 -10 5)) (pins a b c d) (pitch 6) (lead 3) (gives (a b) 3A) (gives (c d) 3A))
  (port bat (at (rot-x 90) (move 30 -10 5)) (pins + -) (pitch 6) (lead 3) (takes (+ -) 3.7V 0.1A) (gives (+ -) (when slow)) (gives (+ -) (when fast))))
(body motor (shape (box-bounds -15 15 -8 8 0 14)) (port coil (at (rot-x 90) (move 0 -8 7)) (pins a b c d) (pitch 6) (lead 3) (takes (a b) 1A) (takes (c d) 1A)))
(body pack (shape (box-bounds -10 10 -8 8 0 14)) (port out (at (rot-x 90) (move 0 -8 7)) (pins + -) (pitch 6) (lead 3) (gives (+ -) 3.7V 2A) (takes (+ -) 0.5A)))
(assembly root (instance wall wall (at (move -200 0 0))) (instance psu supply (at (move -120 0 0))) (instance board pcb) (instance motor motor (at (move 100 0 0))) (instance pack pack (at (move 160 0 0)))
  (wiring loom (part root motor) {lines} (wire l wall/out/l psu/in/l (pvc-wire 18 "brown")) (wire n wall/out/n psu/in/n (pvc-wire 18 "blue"))
    (wire p psu/out/+ board/in/+ (pvc-wire 20 "red")) (wire m psu/out/- board/in/- (pvc-wire 20 "black"))
    (wire a board/drive/a motor/coil/a (pvc-wire 20)) (wire b board/drive/b motor/coil/b (pvc-wire 20)) (wire c board/drive/c motor/coil/c (pvc-wire 20)) (wire d board/drive/d motor/coil/d (pvc-wire 20))
    (wire bp board/bat/+ pack/out/+ (pvc-wire 20 "red")) (wire bm board/bat/- pack/out/- (pvc-wire 20 "black"))))"#
        )
    };
    let ask = |file: &str, lines: &str, more: &[&str]| {
        let v = s.ink(["require", &s.model(file, &model(lines))].into_iter().chain(more.iter().copied())).run().json();
        assert!(v["requirements"].is_array(), "{lines}: {}", pretty(&v));
        v
    };
    let asks = |v: &Value| v["wiring_unasked"].as_array().into_iter().flatten().map(|x| x.as_str().unwrap().to_string()).filter(|a| a.starts_with("SAY ")).collect::<Vec<_>>();
    let lines = |ask: &str| -> Vec<String> {
        let at = |(i, _): (usize, &str)| Some(ask[i..=i + ask[i..].find(')')?].to_string());
        ask.match_indices("(state ").chain(ask.match_indices("(set ")).filter_map(at).collect()
    };
    let bare = ask("bare.ink", "", &[]);
    let all = asks(&bare);
    assert_eq!(all.iter().map(|a| lines(a).len()).collect::<Vec<_>>(), [2, 1, 1], "{all:#?}");
    for (k, line) in all.iter().enumerate().flat_map(|(k, a)| lines(a).into_iter().map(move |line| (k, line))) {
        let left = asks(&ask("one.ink", &line, &[]));
        assert_eq!(left, all.iter().enumerate().filter(|(other, _)| *other != k).map(|(_, a)| a.clone()).collect::<Vec<_>>(), "{line}");
    }
    let each: String = all.iter().map(|a| lines(a).pop().unwrap()).collect();
    assert!(asks(&ask("all.ink", &each, &[])).is_empty(), "{each}");
    // Below it is not asked again. Of one answer that waits for one of them, that one stands above it.
    let notes = |v: &Value| v["requirements"].as_array().unwrap().iter().map(|r| r["notes"].to_string()).collect::<String>();
    assert!(notes(&bare).contains("waits for the setting of root/board/drive above") && !notes(&bare).contains("say (set "), "{}", notes(&bare));
    let one = ask("bare.ink", "", &["--name", "wiring:charge/*"]);
    assert!(asks(&one) == all[2..] && notes(&one).contains("waits for the setting of root/board/bat above"), "{}", pretty(&one));
    let fed = ask("bare.ink", "", &["--name", "wiring:power/root/psu/in/(l n)"]);
    let said = notes(&fed);
    assert!(asks(&fed) == all[..1] && said.contains("a fault, unless root/psu is set to") && said.contains("waits for the setting of root/psu above"), "{}", pretty(&fed));
    assert!(!notes(&bare).contains("(state "), "{}", notes(&bare));
    // A known charger over the pack's limit offers a correction in the note itself.
    let charge = |lines: &str| {
        let rated = model(lines).replace("(gives (+ -) (when slow)) (gives (+ -) (when fast))", "(gives (+ -) 2A)");
        s.ink(["require", &s.model("charge.ink", &rated), "--name", "wiring:charge/*"]).run().json()
    };
    let offered = charge("");
    let changes = offered["requirements"][0]["notes"].as_array().unwrap().iter().filter_map(Value::as_str).flat_map(lines).collect::<Vec<_>>();
    assert_eq!(changes, ["(set board/bat 0.5A)"]);
    let fixed = charge(&changes[0]);
    assert!(notes(&fixed).contains("charges with 0.5 A"), "{}", pretty(&fixed));
}

/// A board that nobody says stops with its supply keeps a lamp lit past the stop, as far as is known: that is told, with what to say, and is
/// no fault once it is said.
#[test]
fn a_fault_that_hangs_on_what_nobody_said_is_told_as_that() {
    let s = Scratch::new("wired-hangs");
    let ask = |cmd: &str, when: &str, plain: &[&str]| {
        let model = format!(
            r#"(import "std")
(body supply (shape (box-bounds -15 15 -10 10 0 20)) (port out (at (rot-x 90) (move 0 -10 10)) (pins + -) (pitch 6) (lead 3) (gives (+ -) 24V 5A)))
(body button (shape (box-bounds -8 8 -8 8 0 14)) (states released pressed)
  (port c (at (rot-x 90) (move 0 -8 7)) (pins 11 12) (pitch 6) (lead 3) (joins 11 12 (when released))))
(body board (shape (box-bounds -20 20 -10 10 0 10)) (port in (at (rot-x 90) (move -10 -10 5)) (pins + -) (pitch 6) (lead 3) (takes (+ -) 24V 0.2A))
  (port fan (at (rot-x 90) (move 10 -10 5)) (pins + -) (pitch 6) (lead 3) (gives (+ -) 12V 1A{when})))
(body lamp (shape (box-bounds -10 10 -8 8 0 14)) (port in (at (rot-x 90) (move 0 -8 7)) (pins + -) (pitch 6) (lead 3) (takes (+ -) 12V 0.5A)))
(assembly root (instance psu supply (at (move -120 0 0))) (instance stop button (at (move -60 0 0))) (instance board board) (instance lamp lamp (at (move 70 0 0)))
  (wiring loom (wire a psu/out/+ stop/c/11 (pvc-wire 20 "red")) (wire b stop/c/12 board/in/+ (pvc-wire 20 "red")) (wire c psu/out/- board/in/- (pvc-wire 20 "black"))
    (wire d board/fan/+ lamp/in/+ (pvc-wire 20 "red")) (wire e board/fan/- lamp/in/- (pvc-wire 20 "black"))))
(require off (unpowered root/lamp (state stop pressed)))"#
        );
        let file = s.model("hangs.ink", &model);
        s.ink([cmd, &file].into_iter().chain(plain.iter().copied())).run()
    };
    // It stands first, and holds a proof up.
    let off = ask("require", "", &[]).json()["requirements"][0].clone();
    assert!(off["name"] == "off" && off["verdict"] == "not settled" && off["why"] == "a fault unless something not said is otherwise", "{}", pretty(&off));
    let proof = ask("check", "", &["--stage", "proof"]).json();
    let held_up = proof["blockers"].as_array().unwrap().iter().any(|b| b["detail"].as_str().unwrap().starts_with("'off': a fault, unless something not said is otherwise: "));
    assert!(held_up, "{}", pretty(&proof["blockers"]));
    let plain = ask("require", "", &["--plain"]).stdout;
    let summary = "0 confirmed faults, 1 possible fault in";
    assert!(plain.contains(summary) && !plain.contains("no fault was found") && plain.contains("still has power, 12 V"), "{plain}");
    assert!(proof["wiring_not_proven_safe"].as_str().unwrap().contains(summary), "{}", pretty(&proof));
    let off = ask("require", " (when (powered in/+ in/-))", &["--plain"]).stdout;
    assert!(!off.contains("unless something not said") && !off.contains("possible fault"), "{off}");
}

/// Two halves of a plug, one of a supply and one of a lamp: nothing of it rests on an estimate, so all but the wiring is proven.
#[test]
fn a_proof_passes_beside_a_wiring_and_says_that_is_not_proven_safe() {
    let model = |volts: u32| {
        format!(
            r#"(import "std")
(body supply (shape (box-bounds -15 15 -10 10 0 20)) (port out (at (move 0 0 20.25)) (pins + -) (pitch 6) (lead 3) (limit 10A 300V) (gives (+ -) {volts}V 2A (trip 3A))))
(body lamp (shape (box-bounds -10 10 -8 8 0 14)) (port in (at (move 0 0 14.25)) (pins + -) (pitch 6) (lead 3) (limit 10A 300V) (takes (+ -) 24V 0.5A)))
(assembly root (instance psu supply) (instance lamp lamp (frame-of psu out) in) (wiring loom (mate psu/out lamp/in)))
(require apart (clearance (shape-of root/psu) (shape-of root/lamp) 0.2))"#
        )
    };
    let s = Scratch::new("wired-proof");
    let proof = |file: &str| s.ink(["check", file, "--stage", "proof", "--require-proven"]).run();
    let good = proof(&s.model("good.ink", &model(24)));
    let d = good.json();
    // Loading alone asks nothing of it, and says so.
    let loaded = s.ink(["check", &s.model("loaded.ink", &model(24))]).run().json();
    assert!(loaded["verdict"] == "passed" && loaded["not_asked"] == "its requirements and its wiring", "{}", pretty(&loaded));
    assert!(d["not_asked"].is_null(), "{}", pretty(&d));
    assert!(good.code == Some(0) && d["verdict"] == "passed", "{}", pretty(&d));
    assert!(d["coverage_line"].as_str().unwrap().contains("searched for faults, NOT proven safe: wiring"), "{}", pretty(&d));
    assert!(d["wiring_not_proven_safe"].is_string() && d["not_checked"][0]["ask"] == "Is its wiring safe?", "{}", pretty(&d));
    let weak = model(24).replace("2A (trip 3A)", "16A");
    let possible = proof(&s.model("weak.ink", &weak)).json();
    let row = &possible["checks"]["requirements"];
    assert!(row["requirements"].as_array().unwrap().iter().any(|c| c["why"] == "a fault unless something not said is otherwise") && row["verdict"] == "unknown", "{}", pretty(row));
    let bad = proof(&s.model("bad.ink", &model(48)));
    assert!(bad.code == Some(3) && bad.json()["verdict"] == "failed", "{}", pretty(&bad.json()));
}

/// Two pins with no straight lead, as a board's headers have: each wire turns from the pin on, and is cut square there.
#[test]
fn a_wire_that_turns_at_its_pin_is_whole_and_stays_above_it() {
    let s = Scratch::new("wired-no-lead");
    let file = s.model(
        "bare.ink",
        r#"(import "std")
(body header (shape (box-bounds -4 4 -2 2 0 10)) (attr material "brass") (port pins (at (move 0 0 10)) (pins 1 2) (pitch 2.54)))
(assembly root (instance a header) (instance b header (at (move 40 10 0)))
  (wiring loom (wire one a/pins/1 b/pins/1 (pvc-wire 22 "red")) (wire two a/pins/2 b/pins/2 (pvc-wire 22 "black"))))"#,
    );
    let d = s.ink(["check", &file]).run().json();
    assert!(d["verdict"] == "passed" && d["warnings"].as_array().is_none_or(|w| w.is_empty()), "{}", pretty(&d));
    let d = s.ink(["interfere", &file]).run().json();
    assert_eq!(d["overlapping_pairs"], 0, "{}", pretty(&d));
}

/// 400 V on wires of 300 V insulation, and on a connector for 24 V that nothing is on: told with no load too.
#[test]
fn volts_above_what_a_wire_or_a_contact_is_made_for() {
    let s = Scratch::new("wired-volts");
    let nos = |name: &str, volts: u32, end: &str| {
        let model = format!(
            r#"(import "std")
(body supply (shape (box-bounds -15 15 -10 10 0 20)) (port out (at (rot-x 90) (move 0 -10 10)) (pins + -) (pitch 6) (lead 3) (gives (+ -) {volts}V 4A (trip 5A))))
(body end (shape (box-bounds -8 8 -8 8 0 14)) (port in (at (rot-x 90) (move 0 -8 7)) (pins + -) (pitch 6) (lead 3) {end}))
(assembly root (instance psu supply (at (move -50 0 0))) (instance end end (at (move 50 0 0)))
  (wiring loom (wire plus psu/out/+ end/in/+ (pvc-wire 20 "red")) (wire minus psu/out/- end/in/- (pvc-wire 20 "black"))))"#
        );
        let said = s.ink(["require", &s.model(name, &model)]).run().json();
        let no = |r: &&Value| r["verdict"] == "no" && r["name"].as_str().unwrap().starts_with("wiring:insulated/");
        said["requirements"].as_array().unwrap().iter().filter(no).map(|r| r["name"].as_str().unwrap().trim_start_matches("wiring:insulated/root/").to_string()).collect::<Vec<_>>()
    };
    assert_eq!(nos("load.ink", 400, "(takes (+ -) 400V 0.5A)"), ["loom/plus"]);
    assert_eq!(nos("open.ink", 400, "(limit 3A 24V)"), ["end/in/+", "end/in/-", "loom/plus"]);
    assert!(nos("right.ink", 24, "(limit 3A 24V)").is_empty());
}

/// A wiring that says nothing is as warm as the assembly round it says. Of two there that differ neither is said of it, so no fault goes by them.
#[test]
fn how_warm_it_is_comes_from_the_assembly_round_a_wiring() {
    let s = Scratch::new("wired-warmth");
    let lamp = |name: &str, around: &str| {
        let model = format!(
            r#"(import "std")
(body supply (shape (box-bounds -15 15 -10 10 0 20)) (port out (at (rot-x 90) (move 0 -10 10)) (pins + -) (pitch 6) (lead 3) (gives (+ -) 24V 4A (trip 5A))))
(body lamp (shape (box-bounds -8 8 -8 8 0 14)) (port in (at (rot-x 90) (move 0 -8 7)) (pins + -) (pitch 6) (lead 3) (limit 6A (range 10degC 6A 60degC 2A)) (takes (+ -) 24V 3A)))
(assembly light (instance psu supply (at (move -50 0 0))) (instance lamp lamp (at (move 50 0 0)))
  (wiring loom (wire plus psu/out/+ lamp/in/+ (pvc-wire 16 "red")) (wire minus psu/out/- lamp/in/- (pvc-wire 16 "black"))))
(assembly root (instance light light) {around})"#
        );
        let said = s.ink(["require", &s.model(name, &model)]).run().json();
        said["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "wiring:current/root/light/lamp/in/+").unwrap()["verdict"].clone()
    };
    assert_eq!(lamp("one.ink", "(wiring a (ambient 60degC))"), "no");
    assert_eq!(lamp("same.ink", "(wiring a (ambient 60degC)) (wiring b (ambient 60degC))"), "no");
    assert_eq!(lamp("two.ink", "(wiring a (ambient 10degC)) (wiring b (ambient 60degC))"), "not available");
}

/// What a wire is made for is read of each part of it, who lies by whom of ties too, and volts of pins that are named together.
#[test]
fn volts_of_named_pins_of_a_tie_and_of_a_loose_core() {
    let s = Scratch::new("wired-volts-of");
    let nos = |name: &str, model: &str| {
        let model = format!("(import \"std\")\n(def low (vec 0.8 6 8 30 100 20 \"low\" (vec \"volts\" 60V)))\n{model}");
        let said = s.ink(["require", &s.model(name, &model)]).run().json();
        let no = |r: &&Value| r["verdict"] == "no" && r["name"].as_str().unwrap().starts_with("wiring:insulated/");
        said["requirements"].as_array().unwrap().iter().filter(no).map(|r| r["name"].as_str().unwrap().trim_start_matches("wiring:insulated/root/").to_string()).collect::<Vec<_>>()
    };
    let two = |gives: &str, end: &str, wires: &str| {
        format!(
            r#"(body supply (shape (box-bounds -15 15 -10 10 0 20)) (port out (at (rot-x 90) (move 0 -10 10)) (pins + -) (pitch 6) (lead 3) (gives (+ -) {gives} 1A (trip 1.2A))))
(body end (shape (box-bounds -8 8 -8 8 0 14)) (port in (at (rot-x 90) (move 0 -8 7)) (pins + -) (pitch 6) (lead 3)) {end})
(assembly root (instance psu supply (at (move -75 0 0))) (instance end end (at (move 75 0 0))) (wiring loom {wires}))"#
        )
    };
    let pins = two("48V", "(limit (in/+ in/-) 30V dc)", r#"(wire plus psu/out/+ end/in/+ (pvc-wire 18 "red")) (wire minus psu/out/- end/in/- (pvc-wire 18 "black"))"#);
    assert_eq!(nos("pins.ink", &pins), ["end/in/+", "end/in/-"]);
    let cord = r#"(def cord (vec 2.0 12 25 100 300 20 "cord" (vec "cores" "r" "k") (vec "core" low) (vec "volts" 300V 500V)))"#;
    let loose = two("230V", "", "(wire power cord (cores (r psu/out/+ end/in/+) (k psu/out/- end/in/-)) (strip to 30))").replace("1A (trip", "1A ac (trip");
    assert_eq!(nos("loose.ink", &format!("{cord}\n{loose}")), ["loom/power/k", "loom/power/r"]);
    let tied = |tie: &str| {
        format!(
            r#"(body supply (shape (box-bounds -15 15 -10 10 0 20)) (port out (at (rot-x 90) (move 0 -10 10)) (pins a b c) (pitch 6) (lead 3) (gives (a b) 48V 1A (trip 1.2A)) (gives (b c) 48V 1A (trip 1.2A))))
(body end (shape (box-bounds -12 12 -8 8 0 14)) (port in (at (rot-x 90) (move 0 -8 7)) (pins a b c) (pitch 6) (lead 3)))
(assembly root (instance psu supply (at (move -80 30 0))) (instance end end (at (move 80 30 0)))
  (wiring loom (wire a psu/out/a end/in/a low) (wire b psu/out/b end/in/b low) (wire c psu/out/c end/in/c low) {tie}))"#
        )
    };
    assert_eq!(nos("tied.ink", &tied("(tied 80 a b c)")), ["loom/a", "loom/c"]);
    assert!(nos("apart.ink", &tied("")).is_empty());
}

/// A wire across a joint is laid at one pose of its slider. What it touches elsewhere is not asked, and that is said by name.
#[test]
fn a_wire_that_a_slider_moves_is_told_as_looked_at_in_one_pose() {
    let s = Scratch::new("wired-one-pose");
    let ask = |angle: &str, args: &[&str]| {
        let model = format!(
            r#"(import "std") {angle}
(body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
(assembly arm (instance end plug (at (rot-y 180) (move 40 0 0))))
(assembly root (instance hub plug (at (rot-y 180))) (instance arm arm (at) (turn z angle) (limits 0 60))
  (wiring loom (wire lead hub/p arm/end/p (fep-wire 24) (length 90))))"#
        );
        s.ink([&[args[0], &s.model("pose.ink", &model)], &args[1..]].concat()).run()
    };
    let (slider, over_t) = ("(param angle 10 (limits 0 60))", "(t-span 0 1s) (def angle (* 10 (/ t 1s)))");
    let told = "root/loom/lead was looked at in one pose, not over the travel of 'angle' (0 to 60). Make that a function of t over a (t-span ...) and ask `ink interfere`";
    let left = |d: &Value| d["not_checked"].as_array().unwrap().iter().map(|q| q["why_not"].clone()).collect::<Vec<_>>();
    let proof = ask(slider, &["check", "--stage", "proof"]).json();
    assert!(left(&proof).contains(&json!(told)), "{}", pretty(&proof));
    let require = ask(slider, &["require"]).json();
    assert!(require["not_checked_here"].as_array().unwrap().contains(&json!(told)), "{}", pretty(&require));
    assert!(ask(slider, &["require", "--plain"]).stdout.contains(told));
    // Over t a proof looks at every pair, and the requirements alone do not.
    let proof = ask(over_t, &["check", "--stage", "proof"]).json();
    assert!(!left(&proof).iter().any(|w| w.as_str().is_some_and(|w| w.contains("one pose"))), "{}", pretty(&proof));
    let require = ask(over_t, &["require"]).json();
    assert!(require["not_checked_here"].to_string().contains("root/loom/lead was looked at in one pose, not over the travel of t. Ask"), "{}", pretty(&require));
}

#[test]
fn only_wired_pads_exactly_on_the_parts_pins_suggest_migration() {
    let s = Scratch::new("wired-old-pads");
    let text = r#"(import "std")
(param offset 0)
(body board (shape (box-bounds -5 5 -5 5 0 2))
  (frame VIN (at (move -1 0 2)))
  (port power (at (move 0 0 2)) (pins VIN GND) (pitch 2) (takes (VIN GND) 5V)))
(assembly old (instance pcb board)
  (port input (frame-of pcb VIN))
  (port ground (at (move (+ 1 offset) 0 2)) (pins G) (seats 2)))
(body source (shape (box-bounds -5 5 -5 5 0 2))
  (port out (at (move 0 0 2)) (pins + -) (pitch 2) (gives (+ -) 5V 1A)))
(assembly root (instance load old (at (move 0 50 0))) (instance src source)
  (wiring loom (wire p src/out/+ load/input (pvc-wire 24 "red")) (wire m src/out/- load/ground (pvc-wire 24 "black"))))"#;
    for (name, model) in [
        ("same", text.to_string()),
        ("shared", text.replace("(port out", "(states left right) (port bridge (at (move 0 4 2)) (pins hi lo mid) (pitch 2) (gives (hi lo) 3V 1A) (joins hi mid (when left)) (joins lo mid (when right))) (joins bridge/lo out/-) (port out")),
        ("near", text.replace("offset 0", "offset 0.001")),
        ("reversed", text.replace("src/out/+", "src/out/x").replace("src/out/-", "src/out/+").replace("src/out/x", "src/out/-")),
        ("voltage", text.replace("(gives (+ -) 5V", "(gives (+ -) 24V")),
        ("close", text.replace("(gives (+ -) 5V", "(gives (+ -) 5.1V")),
        ("unknown", text.replace("(gives (+ -) 5V 1A)", "")),
        ("two", text.replace("(port power", "(port more (at (move 0 0 2)) (pins v g) (pitch 2) (takes (v g) 24V)) (port power")),
    ] {
        let result = s.ink(["require", &s.model(&format!("{name}.ink"), &model)]).run().json();
        let faults = result["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| matches!(r["name"].as_str(), Some("wiring:unwired/root/load/pcb/power" | "wiring:unwired/root/load/pcb/more")))
            .collect::<Vec<_>>();
        assert_eq!(faults.len(), if name == "two" { 2 } else { 1 }, "{name}");
        for fault in faults {
            assert_eq!(fault["verdict"], "no");
            let notes = fault["notes"].to_string();
            assert_eq!(notes.contains("same places"), matches!(name, "same" | "shared"), "{name}: {notes}");
            assert_eq!(notes.contains("unused"), !matches!(name, "same" | "shared"), "{name}: {notes}");
        }
    }
}

/// A board's port and two pins of its header stay bare on purpose, and the wiring that places the board says so: neither the plug on the
/// header, nor what is bare, nor what has no power asks for them. Said beside the wiring, the message tells where it goes.
#[test]
fn what_stays_bare_on_purpose() {
    let s = Scratch::new("wired-bare");
    let model = |clause: &str, beside: &str, plus: &str, minus: &str| {
        format!(
            r#"(import "std")
(body supply (shape (box-bounds -15 15 -10 10 0 20)) (port out (at (rot-x 90) (move 0 -10 10)) (pins + -) (pitch 6) (lead 3) (limit 10A 300V) (gives (+ -) 24V 5A (trip 6.5A))))
(body board (shape (box-bounds -30 30 -8 8 0 14))
  (port power (at (rot-x 90) (move -20 -8 7)) (pins + -) (pitch 6) (lead 3) (limit 10A 300V) (takes (+ -) 24V 0.1A))
  (port bed (at (rot-x 90) (move 0 -8 7)) (pins + -) (pitch 6) (lead 3) (limit 10A 300V) (takes (+ -) 24V) (joins - power/-))
  (port probe (at (move 15 0 14.25)) (pins 1 2 3 4 5) (pitch 2.54) (lead 3) (limit 1A 30V) (signal 1 out 24V) (signal 2 in 24V) (joins 3 power/-) (signal 4 in 24V) (signal 5 in 24V)))
(body plug (shape (box-bounds -5 5 -3 3 0 8)) (port face (at (rot-x 180)) (pins a b c) (pitch 2.54) (lead 3) (limit 1A 30V) (joins a b)))
(assembly root (instance psu supply (at (move -120 0 0))) (instance board board) (instance plug plug (at (move 12.46 0 14.5)))
  (wiring loom (wire p psu/out/+ board/power/+ (pvc-wire 18 "{plus}")) (wire m psu/out/- board/power/- (pvc-wire 18 "{minus}")) (mate plug/face board/probe) {clause}) {beside})"#
        )
    };
    let nos = |name: &str, clause: &str| {
        let said = s.ink(["require", &s.model(name, &model(clause, "", "red", "black"))]).run().json();
        let no = |r: &&Value| r["verdict"] == "no" && r["name"].as_str().unwrap().starts_with("wiring:");
        said["requirements"].as_array().unwrap().iter().filter(no).map(|r| (r["name"].as_str().unwrap().to_string(), r.to_string())).collect::<Vec<_>>()
    };
    let bare = nos("bare.ink", "");
    let names: Vec<&str> = bare.iter().map(|n| &*n.0).collect();
    for name in ["wiring:root/loom/mates/plug/face", "wiring:unwired/root/board/bed", "wiring:power/root/board/bed/(+ -)"] {
        assert!(names.contains(&name), "{name}: {names:?}");
    }
    let mates = &bare.iter().find(|n| n.0.ends_with("mates/plug/face")).unwrap().1;
    assert!(
        mates.contains("2 of them on none, board/probe/4 board/probe/5. Of a plug that is meant for a part of them, say so in the wiring: (unused board/probe/4 board/probe/5)"),
        "{mates}"
    );
    assert_eq!(nos("meant.ink", "(unused board/bed board/probe/4 board/probe/5)"), []);
    let refused = |name: &str, clause: &str, beside: &str| s.ink(["require", &s.model(name, &model(clause, beside, "red", "black"))]).err().to_string();
    assert!(refused("beside.ink", "", "(unused board/bed)").contains("(wiring NAME (unused board/bed))"));
    assert!(refused("no-port.ink", "(unused board/bad)", "").contains("'board' has no port or frame 'bad'"));
    let said = s.ink(["require", &s.model("colours.ink", &model("(unused board/bed board/probe/4 board/probe/5)", "", "black", "red"))]).run().json();
    let colours = said["requirements"].as_array().unwrap().iter().filter(|r| r["name"].as_str().unwrap().starts_with("wiring:colours/")).cloned().collect::<Vec<_>>();
    assert!(
        colours.len() == 1 && colours[0]["verdict"] == "not available" && colours[0]["notes"][0].as_str().unwrap().starts_with("no fault, but the colours are the other way round"),
        "{colours:?}"
    );
}

/// A tooth down each plug's centre cuts the copper. Translating everything together used to carry the
/// permitted contact twice, putting the tooth in the annulus where only the insulation may touch.
#[test]
fn a_wire_carries_its_contact_once() {
    let s = Scratch::new("sliding-tooth");
    let tooth = r#"(import "std")
        (t-span 0 1s)
        (body plug (shape (min (box-bounds -2 2 -2 2 -4 -1) (box-bounds -0.1 0.1 -0.1 0.1 1 3)))
          (port p (at) (pins pin) (lead 4)))
        (assembly arm
          (instance a plug (at (rot-y 90)))
          (instance b plug (at (rot-y -90) (move 100 0 0))))
        (assembly root (instance arm arm (at) (slide y (* 0.5 (/ t 1s))))
          (wiring loom (wire lead arm/a/p arm/b/p (fep-wire 24) (length 104))))"#;
    let nested = tooth
        .replace("(assembly root", "(assembly link (instance arm arm (at) (slide y (* 0.25 (/ t 1s))))) (assembly root")
        .replace("(instance arm arm (at) (slide y (* 0.5", "(instance link link (at) (slide y (* 0.25")
        .replace("arm/", "link/arm/");
    let neighbour = tooth.replace("(assembly arm", "(body post (shape (box-bounds 1 3 -0.1 0.1 0.4 0.5))) (assembly arm (instance c post)");
    for (name, src) in [("tooth.ink", tooth), ("nested.ink", &nested)] {
        let file = s.model(name, src);
        for t in ["0", "1"] {
            let d = s.ink(["interfere", &file, "--t", t]).run().json();
            assert_eq!(d["overlapping_pairs"], 2, "{name} at {t}: {d}");
            for pair in d["pairs"].as_array().unwrap() {
                assert_eq!(pair["status"], "fails", "{pair}");
                assert!((pair["depth"].as_f64().unwrap() - 0.1).abs() < 0.001, "{pair}");
            }
        }
    }
    // A different part beside the pin gets no contact allowance, even at the straight lead.
    let d = s.ink(["interfere", &s.model("neighbour.ink", &neighbour), "--t", "1"]).run().json();
    let unsolved = d["unsolved_items"].as_array().unwrap();
    assert!(unsolved.len() == 1 && unsolved[0]["item"] == "root/loom/lead", "{d}");
    assert!(unsolved[0]["unavailable"].as_str().unwrap().contains("'root/arm/c' is in front of it"), "{d}");
    assert!(d["verdict"] == "incomplete" && d["all_pairs_proven_clear"] == false, "{d}");
}

/// What no one asked is said: how far wires run with nothing holding them. Asked, it is a claim like any other. And a
/// wire too short in mid-travel fails the proof, with the moment and how much is missing.
#[test]
fn a_proof_names_long_runs_and_a_wire_too_short() {
    let s = Scratch::new("wire-runs");
    let proof = |name: &str, more: &str, at: &str, wiring: &str| {
        let text = format!(
            "(import \"std\")\n{more}(body deck (shape (box-bounds -40 560 -40 40 -4 0)))\n(body block (shape (box-bounds -10 10 -10 10 0 20)))\n\
             (body end (shape (box-bounds -10 10 -10 10 0 20)) (port p (at (rot-y 90) (move 10 0 10)) (pins a) (lead 3)))\n\
             (assembly root (instance deck deck) (instance a end) (instance b end (at (rot-z 180) (move {at} 0 0))) (wiring loom {wiring}))\n"
        );
        s.ink(["check", &s.model(name, &text), "--stage", "proof"]).ok()
    };
    let asked =
        |d: &Value| d["not_checked"].as_array().unwrap().iter().find(|q| q["ask"] == "Are its wires held often enough?").map(|q| q["why_not"].as_str().unwrap().to_string());
    let bare = proof("bare.ink", "", "500", "(wire one a/p b/p (pvc-wire 22))");
    let said = asked(&bare).unwrap_or_else(|| panic!("{}", pretty(&bare)));
    assert!(said.contains("One wire runs over 305 mm") && said.contains("root/loom/one, 48") && said.contains("from a/p to b/p") && said.contains("(held every 305mm)"), "{said}");
    let demanded = proof("demanded.ink", "", "500", "(held every 400mm) (wire one a/p b/p (pvc-wire 22))");
    let failed =
        |d: &Value| d["blockers"].as_array().unwrap().iter().find(|b| b["check"] == "requirements" && b["reason"] == "failed").map(|b| b["detail"].as_str().unwrap().to_string());
    assert!(
        asked(&demanded).is_none() && failed(&demanded).is_some_and(|x| x.contains("'wiring:root/loom/held'") && x.contains("'one' runs the farthest")),
        "{}",
        pretty(&demanded)
    );
    assert!(asked(&proof("short.ink", "", "250", "(wire one a/p b/p (pvc-wire 22))")).is_none());

    let moving = proof("moving.ink", "(t-span 0 2s)\n", "(+ 150 (* 50 (sin (* 180deg/s t))))", "(wire one a/p b/p (pvc-wire 22) (length 160))");
    let detail = failed(&moving).unwrap_or_else(|| panic!("{}", pretty(&moving)));
    assert!(detail.contains("At t=0.5 they need at least 180.0 mm of it, and it is 160.0 mm long: 20.0 mm too short"), "{detail}");
}

/// What never runs, what never rests and what has nothing on it stand before all that was found right, each as what it is; and a stop is
/// tried with start pressed too.
#[test]
fn what_stands_at_the_top() {
    let s = Scratch::new("wired-top");
    let ask = |name: &str, hold: &str, start: &str| {
        let past = if start == "k/k/22" { r#"(wire g psu/out/+ k/k/21 (pvc-wire 18 "red"))"# } else { "" };
        let model = format!(
            r#"(import "std")
(body supply (shape (box-bounds -15 15 -10 10 0 20)) (port out (at (rot-x 90) (move 0 -10 10)) (pins + -) (pitch 6) (lead 3) (seats 4) (gives (+ -) 24V 5A (trip 6.5A))))
(body stop (shape (box-bounds -8 8 -8 8 0 14)) (states released pressed) (port c (at (rot-x 90) (move 0 -8 7)) (pins 11 12) (pitch 6) (lead 3) (seats 2) (joins 11 12 (when released))))
(body start (shape (box-bounds -8 8 -8 8 0 14)) (states released pressed) (port c (at (rot-x 90) (move 0 -8 7)) (pins 13 14) (pitch 6) (lead 3) (joins 13 14 (when pressed))))
(body relay (shape (box-bounds -25 25 -8 8 0 14))
  (port k (at (rot-x 90) (move 0 -8 7)) (pins a1 a2 13 14 21 22) (pitch 6) (lead 3) (seats 2)
    (takes (a1 a2) 24V 0.1A) (joins 13 14 (when (powered a1 a2))) (joins 21 22 (when (unpowered a1 a2)))))
(body board (shape (box-bounds -20 20 -8 8 0 14)) (port in (at (rot-x 90) (move -10 -8 7)) (pins + -) (pitch 6) (lead 3) (takes (+ -) 24V 0.1A))
  (port probe (at (rot-x 90) (move 10 -8 7)) (pins s g) (pitch 6) (lead 3) (signal s in 24V) (joins g in/-)))
(assembly root (instance psu supply (at (move -160 0 0))) (instance estop stop (at (move -100 0 0))) (instance go start (at (move -60 0 0))) (instance k relay) (instance board board (at (move 70 0 0)))
  (wiring loom (wire a psu/out/+ estop/c/11 (pvc-wire 18 "red")) (wire b {start} go/c/13 (pvc-wire 18 "red")) (wire c go/c/14 k/k/a1 (pvc-wire 18 "red")) (wire d k/k/a2 psu/out/- (pvc-wire 18 "black"))
    (wire e estop/c/12 k/k/13 (pvc-wire 18 "red")) (wire f k/k/14 {hold} (pvc-wire 18 "red")) {past}
    (wire h psu/out/+ board/in/+ (pvc-wire 18 "red")) (wire i psu/out/- board/in/- (pvc-wire 18 "black"))))
(require off (unpowered root/k (state estop pressed)))"#
        );
        let said = s.ink(["require", &s.model(name, &model)]).run().json();
        said["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["name"].as_str().unwrap().to_string(), r["verdict"].as_str().unwrap().to_string(), r["notes"][0].as_str().unwrap_or("").to_string()))
            .collect::<Vec<_>>()
    };
    let top = |said: &[(String, String, String)], k: usize, name: &str, verdict: &str, says: &str| {
        assert!(said[k].0 == name && said[k].1 == verdict && said[k].2.contains(says), "{k}: {:?}", &said[..4.min(said.len())]);
    };
    // Right, but for the socket that nothing is on.
    let right = ask("right.ink", "k/k/a1", "estop/c/12");
    top(&right, 0, "wiring:unwired/root/board", "not available", "not one wire is on root/board/probe");
    // The holding contact on 0 V.
    let short = ask("short.ink", "psu/out/-", "estop/c/12");
    top(&short, 0, "wiring:power/root/psu/out/(+ -)", "no", "of one source are joined: a short");
    top(&short, 1, "wiring:rest/root/k/k/(a1 a2)", "not settled", "with root/go pressed the machine never comes to rest");
    // Start on 0 V.
    let never = ask("never.ink", "k/k/a1", "psu/out/-");
    top(&never, 0, "wiring:power/root/k/k/(a1 a2)", "not settled", "has no power in any state tried");
    // Start past the stop.
    let past = ask("past.ink", "k/k/a1", "k/k/22");
    top(&past, 0, "off", "no", "with root/estop pressed, root/k/k/(a1 a2) still has power, 24 V");
}

/// A wire that goes on past a hold or out of a cable chain as a loop is drawn as two bodies which share an end. That is no
/// clash and no gap too small, wherever its holder has slid or turned to, whichever end the wire is written from. Where the two
/// come near each other away from there is still told.
#[test]
fn a_wire_does_not_clash_with_itself_where_it_goes_on_as_a_loop() {
    let s = Scratch::new("goes-on");
    let plug = "(body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))";
    let far = "(at (rot-y 90) (move -45 0 -30))";
    let clipped = |arm: &str, end: &str, wire: &str| {
        format!(
            r#"(import "std") (t-span 0 1s) {plug}
            (body post (shape (box-bounds -3 3 4 7 -10 10)) (hold clip (at) (grip 6)) (frame over (at (move 0 0 12))))
            (assembly arm (instance post post) (instance start plug (at (rot-x 180) (move 25 0 50))))
            (assembly root (instance arm arm {arm}) (instance end plug {end}) (wiring loom (wire lead {wire})))"#
        )
    };
    let chained = |turned: &str, wire: &str| {
        format!(
            r#"(import "std") (t-span 0 1s) (def travel (- (* 240 (/ t 1s)) 120)) {plug}
            (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
              (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
            (body post (shape (subtract (box-bounds -8 0 -15 15 -12 12) (box-bounds -9 1 -11 11 -6 6))) (frame chain (at (rot-x 90)))
              (port p (axes (origin -90 0 0) (x 0 1 0) (z 1 0 0)) (pins a b c) (pitch 6) (lead 3)))
            (assembly root (instance low post) (instance high post (at (rot-x 180) {turned} (move travel 0 60)))
              (instance head plug (at (rot-y 90) (move (- travel 110) 0 (+ 35 (* 8 (/ t 1s))))))
              (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180))))
              (wiring loom (wire lead {wire})))"#
        )
    };
    // The two bodies' row at a moment, and what it says of the overlap or the gap.
    let halves = |name: &str, src: &str, [a, b]: [&str; 2], asked: &[&str]| {
        let m = s.model(&format!("{name}.ink"), src);
        let d = s.ink([&["interfere", &m, "--compact"], asked].concat()).any();
        let named = |p: &&Value| [a, b].iter().all(|n| p["pair"].as_array().unwrap().iter().any(|x| x == &format!("root/loom/lead-{n}")));
        d["pairs"].as_array().unwrap_or_else(|| panic!("{name}: {}", pretty(&d))).iter().find(named).unwrap_or_else(|| panic!("{name}: {}", pretty(&d))).clone()
    };
    let ways = [("on", ["2", "3"], "low/p/b head/p/pin (fep-wire 24) chain (stretch 140)"), ("back", ["1", "2"], "head/p/pin low/p/b (fep-wire 24) (stretch 140) chain")];
    for (holder, turned) in [("slides", ""), ("turns", "(rot-y (* 10 (/ t 1s)))")] {
        for (way, pair, wire) in ways {
            let row = halves(&format!("chain-{holder}-{way}"), &chained(turned, wire), pair, &["--t", "0.5"]);
            assert_eq!(row["status"], "holds", "out of a chain whose end {holder}, {way}: {}", pretty(&row));
        }
    }
    let ways = [
        ("on", "arm/start/p end/p (fep-wire 24) (spare 5) arm/post/over arm/post/clip (stretch 130)"),
        ("back", "end/p arm/start/p (fep-wire 24) (stretch 130) arm/post/clip arm/post/over (spare 5)"),
    ];
    for (way, wire) in ways {
        for (holder, arm) in [("slides", "(at (move (* 40 (/ t 1s)) 0 0))"), ("turns", "(at (move 30 0 0) (rot-z (* 60 (/ t 1s))))")] {
            let row = halves(&format!("clip-{holder}-{way}"), &clipped(arm, far, wire), ["1", "2"], &["--t", "0.5", "--min-clearance", "0.2"]);
            assert!(row["status"] == "holds" && row["clearance"]["status"] != "fails", "past a clip that {holder}, {way}: {}", pretty(&row));
        }
        // The plug it ends in hangs 3 mm beside its own other half, 9 mm above the clip.
        let row = halves(
            &format!("near-{way}"),
            &clipped("(at (move (* 20 (/ t 1s)) 0 0))", "(at (rot-x 180) (move 23.5 0 9))", wire),
            ["1", "2"],
            &["--t", "1", "--min-clearance", "4"],
        );
        let (gap, at) = (&row["clearance"], row["clearance"]["witness"][2].as_f64());
        assert!(gap["status"] == "fails" && at.is_some_and(|z| z > 5.0), "{way}: {}", pretty(&row));
    }
}

#[test]
fn the_supply_wired_to_a_motor_sets_its_continuous_torque_stall_line_and_speed() {
    let s = Scratch::new("motor-volts");
    let motor = r#"{
        "electrical":{"operating-voltage-V":{"min":6,"max":7.4}},
        "motor":{"voltage-V":7.4,"rated-torque-Nm":0.490333,"stall-torque-Nm":1.9123,"free-speed-rpm":52,
                 "points":[{"voltage-V":6,"rated-torque-Nm":0.392266,"stall-torque-Nm":1.6181,"free-speed-rpm":42.0168}]},
        "ratings":{
            "rated-torque":{"ordered":[{"read":"rms-torque"},{"number":{"record":["motor","rated-torque-Nm"]},"unit":"N*m"}],"sizes":true,"from":"STS3215 rated torque"},
            "free-speed":{"ordered":[{"read":"speed"},{"number":{"record":["motor","free-speed-rpm"]},"unit":"rpm"}],"sizes":true,"from":"STS3215 no-load speed"},
            "stall-line":{"ordered":[{"read":"torque"},{"table":{"line":true,"x":"rpm","y":"N*m",
                "points":[[0,{"record":["motor","stall-torque-Nm"]}],[{"record":["motor","free-speed-rpm"]},0]]},
                "at":{"read":"speed"}}],"sizes":true,"from":"STS3215 stall line"}
        }
    }"#;
    s.model("motor.json", motor);
    let run = |supply: &str, torque: f64, rpm: i32| {
        let loom = if supply.is_empty() {
            ""
        } else {
            r#"(wiring loom (wire red src/out/+ drive/case/bus/+ (pvc-wire 20 "red"))
                       (wire black src/out/- drive/case/bus/- (pvc-wire 20 "black")))"#
        };
        let v = if supply.is_empty() { "6" } else { supply };
        let file = s.model(
            "servo.ink",
            &format!(
                r#"(import "std")
(def spec (read-json "motor.json"))
(body supply (shape (box 10 10 10)) (port out (at (move 0 0 5)) (pins + -) (pitch 3) (lead 3) (gives (+ -) {v}V 3A)))
(body case (shape (box 10 10 10)) (port bus (at (move 0 0 5)) (pins + -) (pitch 3) (lead 3) (takes (+ -) (range 4V 8V) 1A)))
(body output (shape (box 2 2 2)) (attr ratings (get spec "ratings")) (attr spec spec))
(assembly servo (instance case case) (instance output output (at (move 0 0 -7))))
(assembly root (instance src supply (at (move -50 0 0))) (instance drive servo (fact torque output {torque}N*m) (fact speed output {rpm}rpm)) {loom})
(require load (within-ratings root/drive))"#
            ),
        );
        let result = s.ink(["require", &file, "--name", "load"]).run().json();
        assert_eq!(result["requirements"][0]["name"], "load", "{}", pretty(&result));
        result["requirements"][0]["verdict"].clone()
    };
    // At 34 rpm, 0.35 N·m is below both continuous limits but above the 6 V line.
    assert_eq!(run("6", 0.35, 34), "no");
    assert_eq!(run("7.4", 0.35, 34), "yes");
    assert_eq!(run("6", 0., -44), "no");
    assert_eq!(run("7.4", 0., -44), "yes");
    let ask = |v, t| run(v, t, 0);
    assert_eq!(ask("6", 0.45), "no");
    assert_eq!(ask("7.4", 0.45), "yes");
    for volts in ["", "7"] {
        assert_eq!(ask(volts, 0.39), "yes");
        assert_eq!(ask(volts, 0.45), "not settled");
        assert_eq!(ask(volts, 0.50), "no");
    }
    assert_eq!(ask("5", 0.39), "not settled");
    assert_eq!(ask("5", 0.45), "no");
    assert_eq!(ask("8", 0.50), "not available");

    // Repeated measurements bracket a demand, in either order.
    let mut spec: Value = serde_json::from_str(motor).unwrap();
    spec["electrical"]["operating-voltage-V"]["min"] = json!(5);
    s.model("motor.json", &spec.to_string());
    assert_eq!(ask("", 0.39), "not settled");
    for rating in [0.41, 0.38] {
        let mut point = spec["motor"]["points"][0].clone();
        point["rated-torque-Nm"] = json!(rating);
        spec["motor"]["points"].as_array_mut().unwrap().push(point);
        s.model("motor.json", &spec.to_string());
        assert_eq!(ask("6", 0.40), "not settled");
        assert_eq!(ask("6", 0.37), "yes");
        assert_eq!(ask("6", 0.42), "no");
    }
}

#[test]
fn a_jump_leaves_a_separate_wires_bend_settled() {
    let s = Scratch::new("independent-bends");
    let model = r#"(import "std") (t-span 0 1s)
(def m (concat (fep-wire 24) (vec (vec "moving-bend" 4))))
(body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
(assembly root
 (instance a socket (at (rot-y 90)))
 (instance b socket (at (rot-y -90) (move (select (- t 0.37s) 100 97) 0 0)))
 (instance c socket (at (rot-y 90) (move 0 300 0)))
 (instance d socket (at (rot-y -90) (move (+ 100 (* 2 (/ t 1s))) 300 0)))
 (wiring loom (clearance 0.1)
   (wire jump a/p b/p m (length 130))
   (wire smooth c/p d/p m (length 130))))"#;
    let m = s.model("jump.ink", model);
    let plain = s.ink(["require", &m, "--plain", "--name", "wiring:*/motion/bend"]).run().stdout;
    assert!(plain.contains("1 yes, 1 open (root/loom/jump)"), "{plain}");
    assert!(plain.contains("wiring:root/loom/smooth/motion/bend: YES, estimated"), "{plain}");
    assert!(plain.contains("wiring:root/loom/jump/motion/bend: not settled"), "{plain}");

    // A neighbour inside the failed walk's reach cannot claim the same independence.
    let near = s.model("near.ink", &model.replace("300", "7"));
    let plain = s.ink(["require", &near, "--plain", "--name", "wiring:*/motion/bend"]).run().stdout;
    assert!(plain.contains("0 yes, 2 open"), "{plain}");
}

#[test]
fn a_mounted_tie_cannot_clear_a_stop_from_only_one_clip_position() {
    let s = Scratch::new("tie-position");
    let src = r#"(import "std")
        (t-span 0 1s)
        (def face (polygon (vec (vec 0 0) (vec 3 4) (vec 0 4))))
        (def shift (select (warp face 0 2 0) 5 0))
        (body sock (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body wall (shape (box 2 2 2)))
        (body clip (shape (box-bounds -5 5 -3 0 -5 5)) (hold h (at) (grip 10) (face 1) (wide 12) (tie)))
        (assembly root (instance a sock (at (rot-y 90))) (instance b sock (at (rot-y -90) (move 100 0 0)))
          (instance stop wall (at (move 50 48 0))) (instance k clip (at (rot-y 90) (move 50 (* 9 shift) 0)))
          (wiring loom (wire lead a/p b/p (fep-wire 24) k (length 150))))"#;
    let check = |name: &str, wiring: &str, model: &str, verdict: &str, code: i32| {
        let file = s.model(&format!("{name}.ink"), model);
        let tie = format!("root/{wiring}/tie-1");
        let result = s.ink(["interfere", &file, "--target", &format!("{tie},root/stop"), "--require-proven"]).run();
        let report = result.json();
        assert_eq!(result.code, Some(code), "{name}: {report}");
        assert_eq!(report["verdict"], verdict, "{name}: {report}");
        assert_eq!(report["all_pairs_proven_clear"], code == 0, "{name}: {report}");
        if verdict == "incomplete" {
            assert_eq!(report["unsolved_items"][0]["item"], tie, "{report}");
        }
    };
    let fixed = src.replace("(* 9 shift)", "0");
    check("clear", "loom", &fixed, "passed", 0);
    check("clash", "loom", &src.replace("(* 9 shift)", "45"), "failed", 3);
    check("edge", "loom", src, "incomplete", 3);
    check("split", "loom", &src.replace("move 100", "move (+ 100 (* 8 (/ t 1s)))"), "incomplete", 3);
    check("face", "loom", &fixed.replace("(face 1)", "(face (+ 1 (* 9 shift)))"), "incomplete", 3);

    // Packing reorders holds across wirings. The refusal belongs only to k.
    let two = src.replace(
        "(wiring loom",
        r#"(instance c sock (at (rot-y 90) (move 0 200 0)))
          (instance d sock (at (rot-y -90) (move 100 200 0)))
          (instance k2 clip (at (rot-y 90) (move 50 200 0)))
          (wiring far (wire z c/p d/p (fep-wire 24) k2 (length 150)))
          (wiring loom"#,
    );
    check("two", "loom", &two, "incomplete", 3);
    check("other", "far", &two, "passed", 0);
}

/// A strap the model draws, and then the same strap as the hold's own tie: only the second is asked whether it has room.
#[test]
fn a_hold_is_looked_at_again_when_only_what_belongs_to_it_changes() {
    let s = Scratch::new("hold-owners");
    let drawn = r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body wall (shape (box 1 1 1)))
        (body strap (shape (place (tie-shape (vec (vec 0 0 0.6))) (axes (origin 0 0 0) (x 1 0 0) (z 0 0 1)))) (hold h (at) (grip 6)))
        (assembly root (instance a plug (at (move 0 0 -40))) (instance b plug (at (rot-y 180) (move 0 0 40)))
          (instance stop wall (at (move 2 0 0)))
          (instance clip strap)
          (wiring loom (wire lead a/p b/p (wire-make 0.6 5 10 100 200 "test") clip)))"#;
    let own = drawn.replace("(instance clip strap)", "(hold clip (at) (grip 6) (tie))");
    let refused = |model: &str, cache: &str| {
        let file = s.model("strap.ink", model);
        let told = s.ink(["check", &file, "--compact"]).env("INK_CACHE_DIR", s.path(cache)).run();
        format!("{}{}", told.stdout, told.stderr).contains("the tie of 'clip' would stand in the part 'root/stop'")
    };
    assert!(!refused(drawn, "kept"));
    assert!(refused(&own, "fresh"), "as it is loaded alone");
    assert!(refused(&own, "kept"), "after the other");
}

#[test]
fn a_wire_that_may_not_lie_is_not_clear_by_estimate() {
    let s = Scratch::new("wire-edge");
    let said = |name: &str, items: &str, target: &str| {
        let model = format!(
            r#"(import "std") (t-span 0 1s) (def face (polygon (vec (vec 0 0) (vec 3 4) (vec 0 4)))) (def shift (select (warp face 0 2 0) 5 0))
            (body sock (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
            (body pair (shape (box-bounds -2 2 -4 4 -4 0)) (port q (at) (pins a b) (pitch 3) (lead 4)))
            (body moved (shape (box-bounds -2 2 -4 4 -4 0)) (port q (at (move 0 (* 2 shift) 0)) (pins a b) (pitch 3) (lead 4)))
            (body wall (shape (box 2 2 2))) (body plate (shape (box 4 4 60)))
            (assembly ends (instance a sock (at (rot-y 90))) (instance b sock (at (rot-y -90) (move (+ 100 (* 10 (/ t 1s))) 0 0)))
              (wiring loom (wire lead a/p b/p (fep-wire 24) (length 130))))
            (assembly root {items})"#
        );
        let told = s.ink(["interfere", &s.model(&format!("{name}.ink"), &model), "--target", target]).run().json();
        let clear = told["pairs_apart_by_estimated_boxes"].as_u64().unwrap_or(0) > 0 || told["pairs"].as_array().unwrap().iter().any(|p| p["status"] == "holds");
        clear.then(|| name.to_string())
    };
    let ends = "(instance a sock (at (rot-y 90))) (instance b sock (at (rot-y -90) (move (+ 100 (* 10 (/ t 1s))) 0 0))) (instance stop wall (at (move 50 5 -24)))";
    let pair = "root/loom/lead,root/stop";
    let wrong: Vec<String> = [
        said("obstacle", &format!("{ends} (instance gate plate (at (move 8 (- 8 (* 1.6 shift)) -10))) (wiring loom (wire lead a/p b/p (fep-wire 24) (length 130)))"), pair),
        said("gap", &format!("{ends} (instance gate plate (at (move 8 5 -10))) (wiring loom (clearance (+ 0.1 shift)) (wire lead a/p b/p (fep-wire 24) (length 130)))"), pair),
        said(
            "parent",
            "(instance ends ends) (instance stop wall (at (move 50 5 -24))) (instance gate plate (at (move 8 (- 8 (* 1.6 shift)) -10)))",
            "root/ends/loom/lead,root/stop",
        ),
        said(
            "cores",
            r#"(instance a pair (at (rot-y 90))) (instance b moved (at (rot-y -90) (move 160 0 0))) (instance stop plate (at (move 152 10 0)))
              (wiring loom (wire lead (wire-make 1.6 10 16 120 1200 "cable" (vec "moving-bend" 10mm) (vec "cores" "r" "k") (vec "core" (fep-wire 26)))
                (cores (r a/q/a b/q/a) (k a/q/b b/q/b)) (strip from 30) (strip to 40)))"#,
            "root/loom/lead.r-to,root/stop",
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    assert_eq!(wrong, [""; 0], "called clear by estimate");
}

/// A wire's own make may turn on such a point too. The contact takes the thinner of the two alone. A choice that nothing of the design
/// reads leaves its wires as they are.
#[test]
fn a_wire_of_one_of_two_makes_is_not_proven_to_fit() {
    let s = Scratch::new("wire-edge-make");
    let fits = |name: &str, x: &str, gauge: &str| {
        let model = format!(
            r#"(import "std") (t-span 0 1s) (def face (polygon (vec (vec 0 0) (vec 3 4) (vec 0 4)))) (def gauge (select (warp face {x} 2 0) 16 24))
            (body sock (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4) (takes-wire (awg 24 20))))
            (assembly root (instance a sock (at (rot-y 90))) (instance b sock (at (rot-y -90) (move 100 0 0))) (wiring loom (wire lead a/p b/p (fep-wire {gauge}))))"#
        );
        let told = s.ink(["require", &s.model(&format!("{name}.ink"), &model), "--name", "wiring:root/fits"]).run().json();
        told["requirements"][0]["verdict"].as_str().unwrap().to_owned()
    };
    assert_eq!([fits("in", "0.5", "gauge"), fits("out", "-1", "gauge"), fits("on", "0", "gauge"), fits("unread", "0", "24")], ["no", "yes", "not settled", "yes"]);
}

/// The app's own check asks for the file's quick claims by name. A fault the search of the wiring found comes with them, and the rest of
/// that search does not, but for how much of it there was.
#[test]
fn the_automatic_check_says_a_wiring_fault_no_one_asked_for() {
    let s = Scratch::new("wired-automatic");
    let model = |plus: &str, minus: &str| {
        format!(
            r#"(import "std")
(body supply (shape (box-bounds -15 15 -10 10 0 20)) (port out (at (rot-x 90) (move 0 -10 10)) (pins + -) (pitch 6) (lead 3) (limit 10A 300V) (gives (+ -) 24V 5A (trip 6.5A))))
(body lamp (shape (box-bounds -30 30 -8 8 0 14)) (port power (at (rot-x 90) (move -20 -8 7)) (pins + -) (pitch 6) (lead 3) (limit 10A 300V) (takes (+ -) 24V 0.1A)))
(assembly root (instance psu supply (at (move -120 0 0))) (instance lamp lamp)
  (wiring loom (wire p psu/out/+ lamp/power/{plus} (pvc-wire 18 "red")) (wire m psu/out/- lamp/power/{minus} (pvc-wire 18 "black"))))"#
        )
    };
    let faults = |name: &str, model: String| {
        let dir = s.path(name);
        std::fs::create_dir(&dir).unwrap();
        let said = s.ink(["check", &s.model(&format!("{name}.ink"), &model)]).env("INK_CHECK_SESSION", &dir).run().json();
        let rows = said["requirements"].as_array().unwrap().clone();
        assert!(!rows.is_empty() && said["wiring_not_proven_safe"].as_str().unwrap().contains("questions"), "{}", pretty(&said));
        let searched: Vec<Value> = rows.into_iter().filter(|r| r["searched_for_faults"] == true).collect();
        assert!(searched.iter().all(|r| r["verdict"] == "no"), "{searched:?}");
        searched.iter().map(|r| (r["name"].as_str().unwrap().to_owned(), r["cases"].clone())).collect::<Vec<_>>()
    };
    assert_eq!(faults("right", model("+", "-")), []);
    let crossed = "wiring:power/root/lamp/power/(+ -)".to_owned();
    assert_eq!(faults("crossed", model("-", "+")), [(crossed.clone(), Value::Null)]);
    // A fault at another of the design's cases only is said, and of which.
    let cases = |body: &str| format!("(param volts 24 (cases 48))\n{}", body.replace("(gives (+ -) 24V", "(gives (+ -) (* volts 1V)"));
    let at_one = faults("at-one-case", cases(&model("+", "-")));
    assert!(at_one.len() == 1 && at_one[0].0 == crossed && at_one[0].1[0]["case"]["volts"] == 48.0, "{at_one:?}");
}

/// A proof cut off among its pairs says the wiring faults known by then, and that the rest was not asked. (What each stage would
/// answer if it were the last is in the progress record: a call that is cancelled reads its answer there.)
#[test]
fn a_proof_cut_off_among_its_pairs_says_the_wiring_faults_it_knows() {
    let s = Scratch::new("wired-cut-off");
    let model = |second: &str| {
        format!(
            r#"(import "std")
(body supply (shape (box-bounds -15 15 -10 10 0 20)) (port out (at (rot-x 90) (move 0 -10 10)) (pins + -) (pitch 6) (lead 3) (limit 10A 300V) (gives (+ -) 24V 5A (trip 6.5A))))
(body lamp (shape (box-bounds -30 30 -8 8 0 14)) (port power (at (rot-x 90) (move -20 -8 7)) (pins + -) (pitch 6) (lead 3) (limit 10A 300V) (takes (+ -) 24V 0.1A)))
(assembly root (instance psu supply (at (move -120 0 0))) (instance lamp lamp)
  (wiring loom (wire p psu/out/+ lamp/power/- (pvc-wire 18 "red")) (wire m psu/out/- lamp/power/+ (pvc-wire 18 "black")) {second}))"#
        )
    };
    let said = |name: &str, second: &str| {
        let log = s.path(&format!("{name}.log"));
        let told = s.ink(["check", &s.model(&format!("{name}.ink"), &model(second)), "--stage", "proof"]).env("INK_PROGRESS", &log).run().json();
        let events: Vec<Value> = std::fs::read_to_string(&log).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let cut = events.into_iter().find(|e| e["status"] == "frames").unwrap()["answer"].clone();
        (told, cut)
    };
    let no = |of: &Value| -> Vec<String> {
        let rows = of["checks"]["requirements"]["requirements"].as_array().cloned().unwrap_or_default();
        rows.iter().filter(|r| r["verdict"] == "no").map(|r| r["name"].as_str().unwrap().to_owned()).collect()
    };
    let (told, cut) = said("two", r#"(wire n psu/out/- lamp/power/+ (pvc-wire 18 "black"))"#);
    let [crossed, seats] = ["wiring:power/root/lamp/power/(+ -)", "wiring:root/seats"].map(str::to_owned);
    assert!(no(&told).contains(&crossed) && no(&told).contains(&seats), "{:?}", no(&told));
    // Two wires in a terminal for one is known as soon as the design is loaded.
    let asked = &cut["checks"]["requirements"];
    assert!(no(&cut) == [seats] && cut["verdict"] == "failed" && cut["stopped"] == true && asked["verdict"] == "stopped", "{}", pretty(&cut));
    assert!(asked["unfinished_requirements"].as_array().unwrap().iter().any(|n| n == "wiring:root/loom/ends"), "{}", pretty(asked));
    // A crossed pair takes a search of the circuit. That runs while the pairs are asked, once the first of them are answered.
    let busy: String = (0..10).map(|i| format!("(instance g{i} knot (at (move {} (* 2 (/ t 1s)) 150))) (instance p{i} pin (at (move {} 7.45{i} 150)))", 13 * i, 13 * i)).collect();
    let slow = model("")
        .replace("(assembly root", "(t-span 0 2s) (body knot (shape (max (box 10 10 10) (gyroid 5)))) (body pin (shape (sphere 2)))\n(assembly root")
        .replace("(wiring loom", &format!("{busy}\n(wiring loom"));
    let log = s.path("slow.log");
    s.ink(["check", &s.model("slow.ink", &slow), "--stage", "proof"]).env("INK_PROGRESS", &log).run();
    let log = std::fs::read_to_string(&log).unwrap();
    let at = |what: &dyn Fn(&Value) -> bool| log.lines().position(|l| what(&serde_json::from_str(l).unwrap())).unwrap();
    let [pairs, found, asked] = [at(&|e| e["status"] == "clearance"), at(&|e| e["requirement_update"]["row"]["name"] == crossed.as_str()), at(&|e| e["status"] == "requirements")];
    assert!(pairs < found && found < asked, "{pairs} {found} {asked}");
    // With nothing found, nothing is said to have been asked.
    let (told, cut) = said("one", "");
    assert!(no(&told) == [crossed] && cut["checks"]["requirements"]["verdict"] == "skipped", "{}", pretty(&cut));
}

/// The same where the time runs out among the requirements: one known broken from the load does not turn into one not reached.
#[test]
fn a_requirement_known_broken_stays_so_when_a_slow_one_takes_the_time() {
    let s = Scratch::new("known-broken");
    let model = r#"(import "std")
(body pin (shape (sphere 1)))
(assembly root (instance a pin) (instance b pin (at (move 10 0 0))) (relate a b (lambda (fa fb sa sb) (relation carriage))))
(require slow (disjoint (max (box 40 40 40) (gyroid 2)) (max (box 40 40 40) (move (neg (gyroid 2)) 0.001 0 0))))
(require oops (value 3 < 2))"#;
    let told = s.ink(["check", &s.model("m.ink", model), "--stage", "proof", "--deadline-ms", "2000"]).run().json();
    let verdict = |name: &str| told["checks"]["requirements"]["requirements"].as_array().unwrap().iter().find(|r| r["name"] == name).map(|r| r["verdict"].clone());
    assert!(verdict("oops") == Some("no".into()) && verdict("slow") != Some("yes".into()), "{}", pretty(&told));
    assert!(told["execution_status"] == "stopped" && told["verdict"] == "failed", "{}", pretty(&told));
}
