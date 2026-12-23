//! Routed cables (std.ink, routed cables): out of an open box by its mouth, between headers whose pin rows are
//! turned, onto a moving part, and no longer than the router lays out.
use crate::common::*;
use serde_json::Value;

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
