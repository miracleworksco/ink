//! `(drive ...)`: one belt drive from one declaration (std.ink, drives). Its belt, its runs' couplings, its
//! free wheels' turns and its claims come from the stations placed above it; a station deleted, a loop that
//! does not close or a wheel that is no pulley fails.
use super::*;

/// OSH Cut drive's layout: 24 and 60 teeth 47 mm apart, a smooth drum of radius 8 on the belt's back, the
/// height that closes goBILDA's 92 tooth loop (catalog/assemblies/oshcut-drive).
const PARTS: &str = "(import \"std\")\n\
    (fn wheel (n) (subtract (extrude-z (gt-pulley-teeth-2d n 2 0) -3.5 3.5) (cylinder-z 2.5 10)))\n\
    (body small (shape (wheel 24)) (attr density 2.7g/cm3))\n(body large (shape (wheel 60)) (attr density 2.7g/cm3))\n\
    (body drum (shape (subtract (cylinder-z 8 7) (cylinder-z 2.5 10))) (attr density 2.7g/cm3))\n\
    (body slab (shape (box 16 16 7)) (attr density 2.7g/cm3))\n(body shaft (shape (cylinder-z 2.4 20)) (attr density 7.85g/cm3))\n";

fn loop_of(stations: &str, options: &str, after: &str) -> String {
    format!(
        "{PARTS}(assembly (stage (s 0))\n  (instance motor small (at) (turn z (* (/ 180 pi) (/ s (sync-pitch-r 2 24)))))\n  (instance driven large (at (move 47 0 0)))\n  \
         (instance idler drum (at (move 17 12.472988 0)))\n  (instance fake slab (at (move 47 0 0)))\n  \
         (drive belt (timing-belt gt2-2mm 6) {stations} {options} (attr density 1.31g/cm3))\n{after})\n\
         (t-span 0 2s)\n(assembly root (instance stage (stage (* 6 (/ t 1s)))))\n"
    )
}

const STATIONS: &str = "(pulley motor 24) (pulley driven 60) (idler idler 8)";

#[test]
fn one_drive_is_its_belt_its_couplings_its_turns_and_its_claims() {
    let s = sc("drive");
    let f = s.model("drive.ink", &loop_of(STATIONS, "(teeth 92) (advance s)", "  (instance out shaft (frame-of driven))"));
    let st = statuses(&run(&s, &["require", &f]));
    // It closes on its teeth, the pulley the design turns meshes it over the whole motion, and the belt drawn round
    // each wheel sits on it: its teeth in the pulleys' grooves, its back on the idler's drum.
    for claim in ["closure", "mesh-motor", "seats-motor", "seats-driven", "seats-idler"] {
        let claim = format!("drive:root/stage/belt/{claim}");
        assert_eq!(st.get(&claim).map(String::as_str), Some("holds"), "{claim}: {st:?}");
    }
    let d = run(&s, &["check", &f]);
    let stage = d["assemblies"].as_array().unwrap().iter().find(|a| a["name"] == "root/stage").unwrap_or_else(|| panic!("{}", pretty(&d)));
    let inst = |n: &str| stage["instances"].as_array().unwrap().iter().find(|i| i["name"] == n).unwrap_or_else(|| panic!("no {n}: {}", pretty(stage))).clone();
    // The belt is a body placed as the drive's name; the wheels the design left still turn with it.
    assert_eq!(inst("belt")["kind"], "body", "{}", pretty(stage));
    for free in ["driven", "idler"] {
        assert_eq!(inst(free)["joint"]["drive"], "(drive belt)", "{}", pretty(&inst(free)));
    }
    assert!(inst("motor")["joint"]["drive"] != "(drive belt)", "the design's own turn is kept");
    let belt = d["bodies"].as_array().unwrap().iter().find(|b| b["name"] == "root/stage/belt").unwrap();
    assert!(!belt["attrs"]["carried"].is_null(), "what a viewer bends along the path: {}", pretty(belt));
    let solved = &belt["attrs"]["drive"]["data"];
    assert!(solved["closed"] == true && solved["teeth"] == 92.0 && (f64_of(&solved["length"]) - 184.0).abs() < 0.01, "{}", pretty(solved));
    assert_eq!(strs(&solved["turns"]), ["driven", "idler"]);
    // How far round each wheel the belt runs: the pulleys' wraps less the idler's back wrap are a whole turn, and a
    // pulley's teeth in mesh are its share of its teeth.
    let rows = solved["stations"].as_array().unwrap();
    let wrap = |i: usize| f64_of(&rows[i]["wrap_deg"]);
    assert!((wrap(0) + wrap(1) - wrap(2) - 360.0).abs() < 1e-9 && wrap(0) < 180.0 && wrap(2) > 0.0, "{}", pretty(solved));
    assert!((f64_of(&rows[0]["teeth_engaged"]) - wrap(0) / 360.0 * 24.0).abs() < 1e-9 && rows[2]["teeth_engaged"].is_null(), "{}", pretty(solved));
    let runs: Vec<String> = solved["runs"].as_array().unwrap().iter().map(|r| format!("{}~{}", r["from"].as_str().unwrap(), r["to"].as_str().unwrap())).collect();
    assert_eq!(runs, ["motor~driven", "driven~idler", "idler~motor"], "a run from each station to the next: {}", pretty(solved));
}

/// The solved belt `root/belt` of a file: its data, and which way it runs round each wheel.
fn solved(s: &Scratch, name: &str, text: &str) -> (Value, Vec<String>) {
    let f = s.model(name, &format!("{text}(def solved (attr-of root/belt drive))\n"));
    let d = run(s, &["check", &f, "--name", "solved"]);
    let data = d["value"]["data"].clone();
    let ways = data["stations"].as_array().unwrap_or_else(|| panic!("{}", pretty(&d))).iter().filter_map(|r| r["wraps"].as_str().map(str::to_string)).collect();
    (data, ways)
}

#[test]
fn a_belt_whose_toothed_wheel_stands_outside_its_loop_faces_its_teeth_out() {
    let s = sc("drive-teeth-out");
    // Four drums of radius 8 at a rectangle's corners, inside the belt, and a 20 tooth pulley on its top edge, outside:
    // the belt dips under it, teeth out, as on a CoreXY.
    let file = |order: &str| {
        format!(
            "{PARTS}(body p20 (shape (wheel 20)) (attr density 2.7g/cm3))\n(def s (* 6 (/ t 1s)))\n(t-span 0 2s)\n(assembly root\n  \
             (instance a drum (at)) (instance b drum (at (move 100 0 0))) (instance c drum (at (move 100 60 0))) (instance d drum (at (move 0 60 0)))\n  \
             (instance motor p20 (at (move 50 60 0)) (turn z (neg (* (/ 180 pi) (/ s (sync-pitch-r 2 20))))))\n  \
             (drive belt (timing-belt gt2-2mm 6) {order} (teeth 188) (fit 5) (attr density 1.31g/cm3)))\n"
        )
    };
    let round = "(idler a 8) (idler b 8) (idler c 8) (pulley motor 20) (idler d 8) (advance s)";
    let f = s.model("out.ink", &file(round));
    let (data, ways) = solved(&s, "out-solved.ink", &file(round));
    assert_eq!(ways, ["ccw", "ccw", "ccw", "cw", "ccw"], "{}", pretty(&data));
    // Its length by hand: three sides, half a turn at the lower corners, and over the top each side of the pulley a run
    // that crosses between the two circles.
    let (big, small) = (8.0 + 0.63 - 0.254, 20.0 / std::f64::consts::PI);
    let dip = ((big + small) / 50.0_f64).asin();
    let by_hand = 220.0 + big * std::f64::consts::PI + 2.0 * big * (0.5 * std::f64::consts::PI + dip) + 2.0 * 50.0 * dip.cos() + 2.0 * small * dip;
    assert!((f64_of(&data["length"]) - by_hand).abs() < 1e-6, "{by_hand}: {}", pretty(&data));
    // The motor turns against the belt's way round its loop, and meshes; the belt sits on every wheel.
    let st = statuses(&run(&s, &["require", &f]));
    for claim in ["closure", "mesh-motor", "seats-motor", "seats-a", "seats-d", "support-motor"] {
        assert_eq!(st.get(&format!("drive:root/belt/{claim}")).map(String::as_str), Some("holds"), "{claim}: {st:?}");
    }
    // Met in the other order it is the same belt, circulating the other way.
    let back = "(idler d 8) (pulley motor 20) (idler c 8) (idler b 8) (idler a 8) (advance (neg s))";
    let f = s.model("back.ink", &file(back));
    let (data, ways) = solved(&s, "back-solved.ink", &file(back));
    assert_eq!(ways, ["cw", "ccw", "cw", "cw", "cw"], "{}", pretty(&data));
    assert!((f64_of(&data["length"]) - by_hand).abs() < 1e-6, "{}", pretty(&data));
    assert_eq!(statuses(&run(&s, &["require", &f]))["drive:root/belt/mesh-motor"], "holds");
}

#[test]
fn where_a_belt_could_run_either_way_a_wheel_says_which() {
    let s = sc("drive-way");
    // From clamp to clamp in a line, between a pulley and a drum: over the one and under the other, or the reverse.
    let file = |pulley: &str, drum: &str| {
        format!(
            "{PARTS}(body p20 (shape (wheel 20)) (attr density 2.7g/cm3))\n(assembly root\n  (instance base slab (at (move 0 -60 0)))\n  \
             (instance p p20 (at)) (instance i drum (at (move 40 0 0)))\n  \
             (drive belt (timing-belt gt2-2mm 6) (clamp base (vec -100 60 0)) (pulley p 20 {pulley}) (idler i 8 {drum}) (clamp base (vec 140 60 0)) (length 245) (fit 9) (phase 0)))\n"
        )
    };
    let unsaid = s.model("unsaid.ink", &file("", ""));
    let (_, ways) = solved(&s, "unsaid-solved.ink", &file("", ""));
    assert_eq!(ways, ["ccw", "cw"]);
    let d = run(&s, &["require", &unsaid]);
    let row = d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "drive:root/belt/closure").unwrap();
    assert!(row["claim"].as_str().is_some_and(|c| c.contains("say cw or ccw at one")), "{}", pretty(row));
    for (k, (pulley, drum, want)) in [("cw", "", ["cw", "ccw"]), ("", "ccw", ["cw", "ccw"]), ("ccw", "cw", ["ccw", "cw"])].into_iter().enumerate() {
        let f = s.model(&format!("said{k}.ink"), &file(pulley, drum));
        assert_eq!(solved(&s, "said-solved.ink", &file(pulley, drum)).1, want, "{pulley} {drum}");
        let d = run(&s, &["require", &f]);
        assert!(!pretty(&d).contains("say cw or ccw at one"), "{}", pretty(&d));
    }
    // Its teeth and its back cannot both lie to one side.
    let e = refused(&s, &["check", &s.model("both.ink", &file("cw", "cw"))]);
    assert!(message_of(&e).contains("cannot run both ways said round 'p' and 'i'"), "{}", pretty(&e));
    // A loop round two pulleys, said to run the way it would cross itself.
    let e = refused(&s, &["check", &s.model("crossed.ink", &loop_of("(pulley motor 24 cw) (pulley driven 60) (idler idler 8)", "(teeth 92) (advance s)", ""))]);
    assert!(message_of(&e).contains("run cw round 'motor', the belt crosses itself"), "{}", pretty(&e));
    // Round a pulley on its teeth and a drum on its back no loop closes without crossing.
    let e = refused(&s, &["check", &s.model("eight.ink", &loop_of("(pulley motor 24) (idler idler 8)", "(teeth 60) (advance s)", ""))]);
    assert!(message_of(&e).contains("crosses itself whichever way"), "{}", pretty(&e));
}

#[test]
fn a_length_says_which_of_two_ways_closes_and_wheels_on_each_other_are_named() {
    let s = sc("drive-closes");
    // As above, the drum 8 mm higher: under it and over the pulley is longer than the reverse, by hand 247.937 mm for 240.780.
    let file = |drum: &str, length: &str| {
        format!(
            "{PARTS}(body p20 (shape (wheel 20)) (attr density 2.7g/cm3))\n(assembly root\n  (instance base slab (at (move 0 -60 0)))\n  \
             (instance p p20 (at)) (instance i drum (at (move {drum} 0)))\n  \
             (drive belt (timing-belt gt2-2mm 6) (clamp base (vec -100 60 0)) (pulley p 20) (idler i 8) (clamp base (vec 140 60 0)) (length {length}) (phase 0)))\n"
        )
    };
    for (length, status, says) in [
        ("240.78", "holds", "247.937 mm: only the way it runs closes"),
        ("247.937", "fails", "247.937 mm: the other way closes: say ccw at 'p'"),
        ("244", "fails", "247.937 mm: neither way closes"),
    ] {
        let d = run(&s, &["require", &s.model("way.ink", &file("40 8", length)), "--name", "drive:root/belt/closure"]);
        let row = &d["requirements"][0];
        assert!(row["status"] == status && row["claim"].as_str().is_some_and(|c| c.contains(says)), "{length}: {}", pretty(row));
    }
    // What it says to write closes.
    let said = file("40 8", "247.937").replace("(pulley p 20)", "(pulley p 20 ccw)");
    assert_eq!(statuses(&run(&s, &["require", &s.model("said.ink", &said)]))["drive:root/belt/closure"], "holds");
    // The drum pushed into the pulley: no run between them, which is no crossing.
    let e = refused(&s, &["check", &s.model("on.ink", &file("10 0", "240"))]);
    assert!(message_of(&e).contains("no straight run from 'p' to 'i': one is on the other, 10.000 mm apart"), "{}", pretty(&e));
}

#[test]
fn a_wheel_that_leaves_its_belt_in_the_motion_is_said() {
    let s = sc("drive-leaves");
    // A drum on the back of the upper run, pressing on it until it is lifted 14.74 mm above the pulleys' centres.
    let file = |to: &str| {
        format!(
            "{PARTS}(body p20 (shape (wheel 20)) (attr density 2.7g/cm3))\n(t-span 0 2s)\n(assembly root (instance a p20 (at)) (instance b p20 (at (move 100 0 0)))\n  \
             (instance i drum (at (move 50 (+ 14 (* {to} (/ t 1s))) 0)))\n  (drive belt (timing-belt gt2-2mm 6) (pulley a 20) (pulley b 20) (idler i 8) (teeth 120) (fit 8)))\n"
        )
    };
    let d = run(&s, &["require", &s.model("lifts.ink", &file("1")), "--name", "drive:root/belt/way"]);
    let row = &d["requirements"][0];
    assert!(row["status"] == "fails" && row["claim"].as_str().is_some_and(|c| c.contains("at 0.74") && c.contains("lifted off")), "{}", pretty(row));
    // Pressed further in it is the same belt all along, and there is nothing to say.
    let d = run(&s, &["require", &s.model("presses.ink", &file("-1"))]);
    assert!(!pretty(&d).contains("belt/way"), "{}", pretty(&d));
}

#[test]
fn a_station_deleted_or_a_wrong_length_fails_its_closure() {
    let s = sc("drive-closure");
    // Without its idler the loop is another length: 92 teeth no longer close it.
    let gone = s.model("gone.ink", &loop_of("(pulley motor 24) (pulley driven 60)", "(teeth 92) (advance s)", ""));
    let st = statuses(&run(&s, &["require", &gone]));
    assert_eq!(st["drive:root/stage/belt/closure"], "fails", "{st:?}");
    // A tooth too many.
    let long = s.model("long.ink", &loop_of(STATIONS, "(teeth 93) (advance s)", ""));
    let st = statuses(&run(&s, &["require", &long]));
    assert_eq!(st["drive:root/stage/belt/closure"], "fails", "{st:?}");
    // A loop states its teeth: with none there is nothing to close on.
    let unsaid = s.model("unsaid.ink", &loop_of(STATIONS, "(advance s)", ""));
    let e = refused(&s, &["check", &unsaid]);
    assert!(message_of(&e).contains("give (teeth N)"), "{}", pretty(&e));
    // One wheel is no loop.
    let one = s.model("one.ink", &loop_of("(pulley motor 24)", "(teeth 92)", ""));
    let e = refused(&s, &["check", &one]);
    assert!(message_of(&e).contains("a loop round two or more"), "{}", pretty(&e));
}

#[test]
fn a_slab_is_no_pulley_and_a_wrong_tooth_count_is_none_either() {
    let s = sc("drive-rim");
    let boxed = s.model("boxed.ink", &loop_of("(pulley motor 24) (pulley fake 60) (idler idler 8)", "(teeth 92) (advance s)", ""));
    let e = refused(&s, &["check", &boxed]);
    assert!(message_of(&e).contains("'fake' is no 60-tooth pulley of pitch 2 mm"), "{}", pretty(&e));
    let miscounted = s.model("miscounted.ink", &loop_of("(pulley motor 24) (pulley driven 48) (idler idler 8)", "(teeth 92) (advance s)", ""));
    let e = refused(&s, &["check", &miscounted]);
    assert!(message_of(&e).contains("'driven' is no 48-tooth pulley"), "{}", pretty(&e));
}

/// A 92 tooth GT2 loop on std's 24 and 60 tooth pulleys, flanges outside the 6 mm belt.
/// With fill > 0 each pulley keeps its tooth count and its tips, its grooves filled to a core `fill` under its tip
/// circle: at 0.35 a GT2 tooth (0.75 mm tall) cannot seat, though the rim the drive reads for its phase still shows
/// its grooves and the mesh band lets belt and pulley overlap there.
const FILLED: &str = "(import \"std\")\n(t-span 0 2s)\n(param fill 0)\n(def ca (sync-belt-center-distance 2 24 60 92))\n\
    (fn pulley (n)\n  (let ((tip (- (/ n pi) 0.254)))\n    (min (extrude-z (gt-pulley-teeth-2d n 2 0) -3.5 3.5) (cylinder-z (select (- 0 fill) (- tip fill) 0.1) 7)\n\
    \x20        (move (cylinder-z (+ 1.2 (/ n pi)) 1) 0 0 4) (move (cylinder-z (+ 1.2 (/ n pi)) 1) 0 0 -4))))\n\
    (body small (shape (pulley 24)) (attr density 2.7g/cm3))\n(body large (shape (pulley 60)) (attr density 2.7g/cm3))\n\
    (def s (* 15 (/ t 1s)))\n\
    (assembly root\n  (instance motor small (at) (turn z (* (/ 180 pi) (/ s (/ 24 pi)))))\n  (instance driven large (at (move ca 0 0)))\n  \
    (drive belt (timing-belt gt2-2mm 6) (pulley motor 24) (pulley driven 60) (teeth 92) (advance s) (attr density 1.31g/cm3)))\n";

#[test]
fn a_pulley_whose_grooves_are_filled_does_not_seat_its_belt() {
    let s = sc("drive-filled");
    let m = s.model("filled.ink", FILLED);
    let whole = [("closure", "holds"), ("mesh-motor", "holds"), ("seats-driven", "holds"), ("seats-motor", "holds"), ("support-driven", "holds"), ("support-motor", "holds")];
    assert_eq!(short(&s, &[&m]), map(whole));
    // The band still lets the belt and each pulley overlap where its teeth enter and leave, and says so, naming the
    // claim that holds its teeth in the grooves.
    let d = run(&s, &["interfere", &m]);
    assert_eq!(d["all_pairs_proven_clear"], true, "{}", pretty(&d));
    for wheel in ["motor", "driven"] {
        let p = d["pairs"].as_array().unwrap().iter().find(|p| p["pair"][0] == format!("root/{wheel}") && p["pair"][1] == "root/belt").unwrap();
        let band = &p["relations"][0];
        assert!(
            band["kind"] == "drive-mesh"
                && band["skipped"].as_str().is_some_and(|w| w.contains("entering and leaving"))
                && strs(&band["claims"]) == [format!("drive:root/belt/seats-{wheel}")],
            "{}",
            pretty(p)
        );
    }
    // Filled 0.35 mm: the belt cannot seat on either pulley, and nothing else the drive claims changes.
    let full = short(&s, &[&m, "--param", "fill=0.35"]);
    // Filled evenly, each pulley's rim is still the same at every tooth.
    let filled = [("closure", "holds"), ("mesh-motor", "holds"), ("seats-driven", "fails"), ("seats-motor", "fails"), ("support-driven", "holds"), ("support-motor", "holds")];
    assert_eq!(full, map(filled));
}

#[test]
fn an_idler_drawn_larger_or_smaller_than_its_radius_does_not_seat() {
    let s = sc("drive-idler-seat");
    for (drum, seats) in [("8", "holds"), ("8.2", "fails"), ("7.8", "fails")] {
        let text = loop_of(STATIONS, "(teeth 92) (advance s)", "").replace("(cylinder-z 8 7)", &format!("(cylinder-z {drum} 7)"));
        let st = statuses(&run(&s, &["require", &s.model("idler.ink", &text)]));
        let want = [("seats-idler", seats), ("seats-motor", "holds"), ("seats-driven", "holds"), ("closure", "holds")];
        assert!(want.iter().all(|(c, v)| st.get(&format!("drive:root/stage/belt/{c}")).map(String::as_str) == Some(*v)), "drum {drum}: {st:?}");
    }
}

#[test]
fn a_part_placed_on_a_wheel_before_its_drive_is_refused() {
    let s = sc("drive-rider");
    let text = loop_of(STATIONS, "(teeth 92) (advance s)", "").replace("  (drive belt", "  (instance out shaft (frame-of driven))\n  (drive belt");
    let e = refused(&s, &["check", &s.model("rider.ink", &text)]);
    assert!(message_of(&e).contains("the drive turns 'driven', which 'out' is already placed on"), "{}", pretty(&e));
}

/// A carriage on a 200 tooth loop round two 20 tooth pulleys 180 mm apart, and the same belt cut open
/// between two clamps.
fn axis(carriage: &str, drive: &str) -> String {
    format!(
        "{PARTS}(body p20 (shape (wheel 20)) (attr density 2.7g/cm3))\n(def r (sync-pitch-r 2 20))\n(assembly (axis (a 0))\n  \
         (instance motor p20 (at) (turn z (neg (* (/ 180 pi) a))))\n  (instance far p20 (at (move 180 0 0)))\n  \
         (instance carriage slab (at (move 60 20 0)) (slide x {carriage}))\n  {drive})\n\
         (t-span 0 2s)\n(assembly root (instance axis (axis (* 3 (/ t 1s)))))\n"
    )
}

#[test]
fn a_clamp_holds_the_belts_material_and_a_wrong_travel_does_not_mesh() {
    let s = sc("drive-clamp");
    let held = "(drive belt (timing-belt gt2-2mm 6) (pulley motor 20) (pulley far 20) (clamp carriage (vec 0 (- r 20) 0)) (teeth 200) (attr density 1.31g/cm3))";
    // The carriage travels the pulley's pitch radius a radian: the motor's pulley meshes over the travel.
    let st = statuses(&run(&s, &["require", &s.model("held.ink", &axis("(* a r)", held))]));
    for claim in ["drive:root/axis/belt/closure", "drive:root/axis/belt/mesh-motor", "drive:root/axis/belt/clamp-carriage"] {
        assert_eq!(st.get(claim).map(String::as_str), Some("holds"), "{claim}: {st:?}");
    }
    // A carriage written to travel 2% further slips teeth past the pulley.
    let st = statuses(&run(&s, &["require", &s.model("slips.ink", &axis("(* 1.02 a r)", held))]));
    assert_eq!(st["drive:root/axis/belt/mesh-motor"], "fails", "{st:?}");
    assert_eq!(st["drive:root/axis/belt/closure"], "holds", "{st:?}");
}

#[test]
fn an_open_belt_is_claimed_at_its_cut_length() {
    let s = sc("drive-open");
    // Clamp to clamp round both pulleys: 400 mm less the 40 mm between the clamps on the upper run.
    let open = |length: &str| {
        let drive = format!(
            "(drive belt (timing-belt gt2-2mm 6) (clamp carriage (vec -20 (- r 20) 0)) (pulley motor 20) (pulley far 20) (clamp carriage (vec 20 (- r 20) 0)) \
             (length {length}) (phase 0) (attr density 1.31g/cm3))"
        );
        axis("(* a r)", &drive)
    };
    let f = s.model("open.ink", &open("360"));
    let st = statuses(&run(&s, &["require", &f]));
    assert_eq!(st["drive:root/axis/belt/closure"], "holds", "{st:?}");
    // Each pulley holds half a turn of it: 10 of its 20 teeth in mesh.
    let d = run(&s, &["check", &f]);
    let belt = d["bodies"].as_array().unwrap().iter().find(|b| b["name"] == "root/axis/belt").unwrap();
    for row in belt["attrs"]["drive"]["data"]["stations"].as_array().unwrap().iter().filter(|r| r["kind"] == "pulley") {
        assert!((f64_of(&row["wrap_deg"]) - 180.0).abs() < 1e-9 && (f64_of(&row["teeth_engaged"]) - 10.0).abs() < 1e-9, "{}", pretty(row));
    }
    let st = statuses(&run(&s, &["require", &s.model("short.ink", &open("358"))]));
    assert_eq!(st["drive:root/axis/belt/closure"], "fails", "{st:?}");
    let e = refused(&s, &["check", &s.model("uncut.ink", &open("360").replace("(length 360)", ""))]);
    assert!(message_of(&e).contains("give (length MM)"), "{}", pretty(&e));
}

#[test]
fn a_pulley_on_a_shaft_held_at_its_arguments_defaults_is_still_the_designs() {
    let s = sc("drive-defaults");
    // The motor's pulley, its teeth clocked 5 degrees on its bore, rides a rotor the stage's argument turns. Read on its
    // own the stage holds that argument at its default: the rotor stands still there, and the pulley is the design's
    // all the same, so the belt's teeth start in its grooves there as they do under root.
    let text = loop_of(STATIONS, "(teeth 92) (advance s)", "")
        .replace("(body small ", "(body clocked (shape (rotate-z (wheel 24) 5)) (attr density 2.7g/cm3))\n(body small ")
        .replace("(instance motor small (at) (turn z ", "(instance motor clocked (frame-of rotor))\n  (instance rotor shaft (at) (turn z ");
    // The rotor is placed before the pulley that rides it.
    let (rides, turns) = ("  (instance motor clocked (frame-of rotor))\n", "  (instance rotor shaft (at) (turn z (* (/ 180 pi) (/ s (sync-pitch-r 2 24)))))\n");
    assert!(text.contains(rides) && text.contains(turns), "{text}");
    let text = text.replace(rides, "").replace(turns, &format!("{turns}{rides}"));
    let f = s.model("defaults.ink", &text);
    let st = statuses(&run(&s, &["require", &f]));
    for claim in ["drive:stage/belt/mesh-motor", "drive:root/stage/belt/mesh-motor"] {
        assert_eq!(st.get(claim).map(String::as_str), Some("holds"), "{claim}: {st:?}");
    }
}

#[test]
fn a_loop_that_does_not_close_says_its_path_its_belt_and_which_way() {
    let s = sc("drive-gap");
    let d = run(&s, &["require", &s.model("long.ink", &loop_of(STATIONS, "(teeth 93) (advance s)", ""))]);
    let row = d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "drive:root/stage/belt/closure").unwrap_or_else(|| panic!("{}", pretty(&d)));
    let t = &row["terms"];
    assert!((f64_of(&t["path"]) - 184.0).abs() < 0.01 && f64_of(&t["belt"]) == 186.0 && (f64_of(&t["gap"]) + 2.0).abs() < 0.01, "{}", pretty(row));
    let claim = row["claim"].as_str().unwrap_or_default();
    assert!(claim.contains("gap = path - belt") && claim.contains("too short") && claim.contains("fewer teeth"), "{claim}");
    // A pulley the design turns with a belt that stands still: the answer says what moves a belt.
    let d = run(&s, &["require", &s.model("still.ink", &loop_of(STATIONS, "(teeth 92)", ""))]);
    let row = d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "drive:root/stage/belt/mesh-motor").unwrap_or_else(|| panic!("{}", pretty(&d)));
    assert!(row["verdict"] == "no" && row["claim"].as_str().is_some_and(|c| c.contains("(advance MM)")), "{}", pretty(row));
    // A chain's the same, in its own words: its path, its links' length, and the centres that close two sprockets.
    let d = run(&s, &["require", &s.model("apart.ink", &chain_of("ANSI-25", "(+ c 2)", CHAIN, "(links 48)", ""))]);
    let row = d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "drive:root/stage/chain/closure").unwrap_or_else(|| panic!("{}", pretty(&d)));
    let t = &row["terms"];
    assert!(f64_of(&t["chain"]) == 48.0 * 6.35 && (f64_of(&t["path"]) - f64_of(&t["chain"]) - f64_of(&t["gap"])).abs() < 1e-9 && f64_of(&t["gap"]) > 3.9, "{}", pretty(row));
    assert!(row["claim"].as_str().is_some_and(|c| c.contains("gap = path - chain") && c.contains("(roller-chain-center-distance STANDARD TA TB LINKS)")), "{}", pretty(row));
}

#[test]
fn a_belt_count_read_from_a_param_must_still_be_whole_even_when_the_fit_allows_it() {
    let s = sc("drive-count");
    for (file, expr, why) in [("large", "500000000.5", "a whole number"), ("moving", "(+ 92 (/ t 1s))", "cannot vary with t")] {
        let text = loop_of(STATIONS, &format!("(teeth {expr}) (advance s)"), "");
        let e = refused(&s, &["check", &s.model(&format!("{file}.ink"), &text)]);
        assert!(message_of(&e).contains(why), "{}", pretty(&e));
    }
    for (count, want) in [("92", "holds"), ("92.5", "fails")] {
        let text = loop_of(STATIONS, "(teeth count) (fit 2) (advance s)", "").replace("(assembly (stage", &format!("(param count {count})\n(assembly (stage"));
        let st = statuses(&run(&s, &["require", &s.model(&format!("count-{count}.ink"), &text)]));
        assert_eq!(st["drive:root/stage/belt/closure"], "holds", "{st:?}");
        assert_eq!(st.get("drive:root/stage/belt/teeth").map(String::as_str), Some(want), "{st:?}");
    }
}

#[test]
fn a_member_no_function_makes_a_part_tooth_and_a_wheel_off_the_plane_are_each_said() {
    let s = sc("drive-said");
    // A member no function makes: said to be none of a drive's four, not an unknown function with a nearby name.
    let chain = loop_of(STATIONS, "(teeth 92) (advance s)", "").replace("(timing-belt gt2-2mm 6)", "(roller-chain 35)");
    let e = refused(&s, &["check", &s.model("chain.ink", &chain)]);
    assert!(message_of(&e).contains("(chain STANDARD), (cable DIAMETER ROPE) or (cable-chain LINK COUNT): 'roller-chain' is none of them"), "{}", pretty(&e));
    // A profile std does not have: the hint names those it has.
    let named = loop_of(STATIONS, "(teeth 92) (advance s)", "").replace("gt2-2mm", "gt2");
    let e = refused(&s, &["check", &s.model("named.ink", &named)]);
    assert!(e["error"]["hint"].as_str().is_some_and(|h| h.contains("gt2-2mm") && h.contains("htd-5m")), "{}", pretty(&e));
    // No loop is bought with half a tooth.
    let e = refused(&s, &["check", &s.model("half.ink", &loop_of(STATIONS, "(teeth 92.5) (advance s)", ""))]);
    assert!(message_of(&e).contains("a whole number: (teeth 92.5) is none"), "{}", pretty(&e));
    // A count worked out, a float's last bit under 92, is 92: the loop closes on it and is drawn with no tooth cut at its end.
    let f = s.model("worked.ink", &loop_of(STATIONS, "(teeth (/ 18.4 0.2)) (advance s)", ""));
    assert_eq!(statuses(&run(&s, &["require", &f]))["drive:root/stage/belt/closure"], "holds");
    let d = run(&s, &["check", &f]);
    let belt = d["bodies"].as_array().unwrap().iter().find(|b| b["name"] == "root/stage/belt").unwrap_or_else(|| panic!("{}", pretty(&d)));
    assert!(belt["attrs"]["drive"]["data"]["teeth"] == 92.0, "{}", pretty(&belt["attrs"]["drive"]["data"]));
    // A member a function of the design's makes is read as any other: only a head nothing can call is none.
    let own = loop_of(STATIONS, "(teeth 92) (advance s)", "").replace("(timing-belt gt2-2mm 6)", "(gt2-belt 6)").replacen(
        "(assembly (stage",
        "(fn gt2-belt (w) (timing-belt gt2-2mm w))\n(assembly (stage",
        1,
    );
    assert_eq!(statuses(&run(&s, &["require", &s.model("own.ink", &own)]))["drive:root/stage/belt/closure"], "holds");
    // A pulley a shaft's length off the belt's plane is that, not a wheel without teeth.
    let off = loop_of(STATIONS, "(teeth 92) (advance s)", "").replace("(instance driven large (at (move 47 0 0)))", "(instance driven large (at (move 47 0 24)))");
    let e = refused(&s, &["check", &s.model("off.ink", &off)]);
    assert!(message_of(&e).contains("'driven' is 24.000 mm off the belt's plane"), "{}", pretty(&e));
    // A sprocket likewise, off its chain's.
    let off = chain_of("ANSI-25", "c", CHAIN, "(links 48)", "").replace("(instance driven s32 (at (move c 0 0)))", "(instance driven s32 (at (move c 0 10)))");
    let e = refused(&s, &["check", &s.model("sprocket.ink", &off)]);
    assert!(message_of(&e).contains("'driven' is 10.000 mm off the chain's plane"), "{}", pretty(&e));
}

#[test]
fn an_idler_height_solved_through_a_param_says_why_it_is_not_settled() {
    let s = sc("drive-solved");
    // The idler height that closes 140 teeth, by Newton on the loop's length with a difference quotient. Its float is
    // right; its bounds, read through a param, are not: the answer says so and what to write instead.
    let solve = |centre: &str| {
        format!(
            "(import \"std\")\n{centre}\n(def ra (sync-pitch-r 2 20))\n(def rb (sync-pitch-r 2 60))\n(def ri (belt-back-pitch-r gt2-2mm 8))\n\
             (fn long (y) (path-length (belt-loop-path (vec (vec 0 0 ra 1) (vec cd 0 rb 1) (vec 42 y ri -1)))))\n\
             (def iy (fold (lambda (y i) (- y (/ (- (long y) 280) (/ (- (long (+ y 1e-4)) (long (- y 1e-4))) 2e-4)))) 10 (range 12)))\n\
             (require found (value iy > 0))\n(require timed (value (+ iy (/ t 1s)) < 0))\n(body b (shape (sphere 1)))\n"
        )
    };
    let d = run(&s, &["require", &s.model("param.ink", &solve("(param cd 95)"))]);
    let row = &d["requirements"][0];
    assert!(row["status"] == "unknown" && (f64_of(&row["value"]) - 0.898).abs() < 1e-3, "{}", pretty(row));
    assert!(row["note"].as_str().is_some_and(|n| n.contains("iterated solve") && n.contains("(def NAME ...)")), "{}", pretty(row));
    // A value that reads t, asked at one moment where it does not hold, is open for that: nothing is said of its bounds.
    let row = &d["requirements"][1];
    assert!(row["name"] == "timed" && row["status"] == "unknown" && row["note"].is_null(), "{}", pretty(row));
    // The same centre as a def is one number, and decided.
    let st = statuses(&run(&s, &["require", &s.model("def.ink", &solve("(def cd 95)"))]));
    assert_eq!(st["found"], "holds", "{st:?}");
}

#[test]
fn an_idler_height_solved_by_std_closes_its_loop_through_a_param() {
    let s = sc("drive-idler-solve");
    // OSH Cut drive's layout with its centre distance a param, the idler's height solved for its 92 teeth: by std, whose
    // steps read their slope off the runs, it is the catalog's digits and the drive closes; by a difference quotient, its
    // bounds are lost and the same drive's closure is not settled.
    let placed = |height: &str| {
        loop_of(STATIONS, "(teeth 92) (advance s)", "")
            .replace("(assembly (stage", &format!("(param cd 47)\n(fn long (y) (path-length (belt-loop-path (circles y))))\n{height}\n(assembly (stage"))
            .replace("(instance driven large (at (move 47 0 0)))", "(instance driven large (at (move cd 0 0)))")
            .replace("(instance idler drum (at (move 17 12.472988 0)))", "(instance idler drum (at (move 17 iy 0)))")
            .replace(
                "(param cd 47)",
                "(param cd 47)\n(fn circles (y) (vec (vec 0 0 (sync-pitch-r 2 24) 1) (vec cd 0 (sync-pitch-r 2 60) 1) (vec 17 y (belt-back-pitch-r gt2-2mm 8) -1)))",
            )
    };
    let std = placed("(def iy (belt-loop-solve (circles 4) 2 1 184))\n(require digits (value iy > 12.472987))\n(require digits-below (value iy < 12.472989))");
    let st = statuses(&run(&s, &["require", &s.model("std.ink", &std)]));
    for claim in ["digits", "digits-below", "drive:root/stage/belt/closure", "drive:root/stage/belt/mesh-motor"] {
        assert_eq!(st.get(claim).map(String::as_str), Some("holds"), "{claim}: {st:?}");
    }
    let quotient = placed("(def iy (fold (lambda (y i) (- y (/ (- (long y) 184) (/ (- (long (+ y 1e-4)) (long (- y 1e-4))) 2e-4)))) 4 (range 6)))");
    let st = statuses(&run(&s, &["require", &s.model("quotient.ink", &quotient)]));
    assert_eq!(st["drive:root/stage/belt/closure"], "unknown", "{st:?}");
}

#[test]
fn a_solve_cannot_certify_a_belt_that_does_not_close() {
    let s = sc("drive-no-solution");
    // Two 24-tooth wheels, pitch 2, at least 94 mm of straight runs. Moving
    // the second vertically cannot close a 140 mm belt. At y=0 the slope
    // vanishes, and changing the second to a large back roller loses tangency.
    for (name, start, radius, direction, expected) in [("short", 8, "r", 1, "fails"), ("flat", 0, "r", 1, "fails"), ("lost", 8, "50", -1, "unknown")] {
        let source = loop_of("(pulley motor 24) (pulley driven 24)", "(teeth 70) (advance s)", "")
            .replace(
                "(assembly (stage",
                &format!("(param cd 47) (def r (sync-pitch-r 2 24)) (def iy (belt-loop-solve (vec (vec 0 0 r 1) (vec cd {start} {radius} {direction})) 1 1 140)) (assembly (stage"),
            )
            .replace("driven large (at (move 47 0 0))", "driven small (at (move cd iy 0))");
        let st = statuses(&run(&s, &["require", &s.model(&format!("{name}.ink"), &source)]));
        assert_eq!(st["drive:root/stage/belt/closure"], expected, "{name}: {st:?}");
    }
}

fn f64_of(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}

fn message_of(e: &Value) -> String {
    e["error"]["message"].as_str().unwrap_or_default().to_string()
}

/// A #25 chain on std's sprockets of 16 and 32 teeth, at the centres that close 48 links.
const SPROCKETS: &str = "(import \"std\")\n\
    (fn wheel (r n) (subtract (extrude-z (roller-sprocket-2d r n) -1.397 1.397) (cylinder-z 3 10)))\n\
    (body s16 (shape (wheel ANSI-25 16)) (attr density 7.85g/cm3))\n(body s32 (shape (wheel ANSI-25 32)) (attr density 7.85g/cm3))\n\
    (body s13 (shape (wheel ANSI-25 13)) (attr density 7.85g/cm3))\n(body s6 (shape (wheel ANSI-25 6)) (attr density 7.85g/cm3))\n\
    (body s20-35 (shape (wheel ANSI-35 20)) (attr density 7.85g/cm3))\n(body disc (shape (cylinder-z 32.4 2.8)) (attr density 7.85g/cm3))\n\
    (def c (roller-chain-center-distance ANSI-25 16 32 48))\n";

fn chain_of(standard: &str, centre: &str, stations: &str, options: &str, placed: &str) -> String {
    format!(
        "{SPROCKETS}(assembly (stage (a 0))\n  (instance motor s16 (at) (turn z (* (/ 180 pi) a)))\n  (instance driven s32 (at (move {centre} 0 0)))\n  \
         (instance fake disc (at (move {centre} 0 0)))\n{placed}  \
         (drive chain (chain {standard}) {stations} {options} (advance (* a (sync-pitch-r 6.35 16))))\n)\n\
         (t-span 0 2s)\n(assembly root (instance stage (stage (* 3 (/ t 1s)))))\n"
    )
}

const CHAIN: &str = "(sprocket motor 16) (sprocket driven 32)";

#[test]
fn one_chain_drive_is_its_links_its_turns_and_its_claims() {
    let s = sc("drive-chain");
    let f = s.model("chain.ink", &chain_of("ANSI-25", "c", CHAIN, "(links 48)", ""));
    let st = statuses(&run(&s, &["require", &f]));
    // It closes on whole links, the sprocket the design turns keeps its gaps under the pins, and both hold a third of a turn.
    for claim in ["closure", "mesh-motor", "wrap-motor", "wrap-driven"] {
        assert_eq!(st.get(&format!("drive:root/stage/chain/{claim}")).map(String::as_str), Some("holds"), "{claim}: {st:?}");
    }
    let d = run(&s, &["check", &f]);
    let stage = d["assemblies"].as_array().unwrap().iter().find(|a| a["name"] == "root/stage").unwrap_or_else(|| panic!("{}", pretty(&d)));
    let inst = |n: &str| stage["instances"].as_array().unwrap().iter().find(|i| i["name"] == n).unwrap_or_else(|| panic!("no {n}: {}", pretty(stage))).clone();
    assert_eq!(inst("chain")["kind"], "body", "{}", pretty(stage));
    assert_eq!(inst("driven")["joint"]["drive"], "(drive chain)", "{}", pretty(&inst("driven")));
    let chain = d["bodies"].as_array().unwrap().iter().find(|b| b["name"] == "root/stage/chain").unwrap();
    let solved = &chain["attrs"]["drive"]["data"];
    assert!(solved["member"] == "chain" && solved["standard"] == "ANSI 25" && solved["links"] == 48.0 && solved["connecting_links"] == 1, "{}", pretty(solved));
    assert!((f64_of(&solved["length"]) - 48.0 * 6.35).abs() < 1e-6, "its loop is its links: {}", pretty(solved));
    // What is bought: a link short of the loop, which a connecting link closes, at its standard's mass a metre.
    let a = &chain["attrs"];
    assert!(a["links"] == 47.0 && a["process"] == "buy" && (f64_of(&a["mass"]) - 0.12 * 48.0 * 6.35).abs() < 1e-9, "{}", pretty(a));
    assert!(a["description"].as_str().is_some_and(|t| t.contains("ANSI 25 roller chain, 47 links and a connecting link")), "{}", pretty(a));
    // The larger sprocket turns half as fast: 16 teeth over 32, whatever their pitch circles' radii.
    let wraps: Vec<f64> = solved["stations"].as_array().unwrap().iter().map(|r| f64_of(&r["wrap_deg"])).collect();
    assert!((wraps[0] + wraps[1] - 360.0).abs() < 1e-9 && wraps[0] < 180.0, "{wraps:?}");
}

#[test]
fn a_connecting_link_rides_the_chain_as_a_part_of_its_own() {
    let s = sc("drive-chain-link");
    // A pin link's plates as the part: its first pin at its origin, its second a pitch along x.
    let link = "  (body link (shape (move (roller-chain-plates ANSI-25 1) 3.175 0 0)) (attr density 7.85g/cm3))\n";
    let text = chain_of("ANSI-25", "c", CHAIN, "(links 48) (connecting-link link)", "").replacen("(assembly (stage", &format!("{}(assembly (stage", link.trim_start()), 1);
    let d = run(&s, &["check", &s.model("link.ink", &text)]);
    let stage = d["assemblies"].as_array().unwrap().iter().find(|a| a["name"] == "root/stage").unwrap_or_else(|| panic!("{}", pretty(&d)));
    assert!(stage["instances"].as_array().unwrap().iter().any(|i| i["name"] == "chain-connecting-link"), "{}", pretty(stage));
    let chain = d["bodies"].as_array().unwrap().iter().find(|b| b["name"] == "root/stage/chain").unwrap();
    // The chain is then the 47 links cut from stock, in mass as in count, and says what rides it.
    let a = &chain["attrs"];
    assert!(a["links"] == 47.0 && (f64_of(&a["mass"]) - 0.12 * 47.0 * 6.35).abs() < 1e-9, "{}", pretty(a));
    assert_eq!(strs(&a["drive"]["data"]["rides"]), ["chain-connecting-link"]);
    // It moves with the chain: a pitch on, half a second later, where the chain runs 19.4 mm/s.
    let at = |t: &str| {
        let i = run(&s, &["inspect", &s.model("link.ink", &text), "--targets", "root/stage/chain-connecting-link", "--world", "--t", t]);
        let o = &i["targets"][0]["instances"][0]["placement"]["origin"];
        [f64_of(&o[0]), f64_of(&o[1])]
    };
    let (p0, p1) = (at("0"), at("0.5"));
    assert!((p0[0] - p1[0]).hypot(p0[1] - p1[1]) > 5.0, "{p0:?} then {p1:?}");
}

/// A carriage on the upper run of a #25 chain round two sprockets of 16 teeth, 30 pitches apart: 76 links would close it. The
/// pins of that run stand whole pitches from the motor's axis, and it runs away from its sprocket as `travel` says.
fn lift(travel: &str, stations: &str, options: &str, claims: &str) -> String {
    format!(
        "{SPROCKETS}(def R (roller-chain-r 6.35 16))\n(body block (shape (move (box 60 6 12) 0 12 0)) (attr density 2.7g/cm3))\n(body probe (shape (sphere 0.1)))\n\
         (assembly (lift (a 0))\n  (instance motor s16 (at) (turn z (neg (* (/ 180 pi) a))))\n  (instance far s16 (at (move 190.5 0 0)))\n  \
         (instance car block (at (move 63.5 R 0)) (slide x {travel}))\n  (drive chain (chain ANSI-25) {stations} {options}))\n\
         (t-span 0 2s)\n(assembly root (instance lift (lift (* 3 (/ t 1s)))))\n(fn at-car (x y z) (place (shape-of probe) (at (move x y z) (frame-of root/lift/car))))\n{claims}\n"
    )
}

#[test]
fn a_clamp_holds_a_chain_by_a_pin_or_a_link_and_it_moves_with_what_it_lifts() {
    let s = sc("drive-chain-clamp");
    let (ride, loop_of) = ("(* a (sync-pitch-r 6.35 16))", |clamp: &str| format!("(sprocket motor 16) (sprocket far 16) (clamp car {clamp})"));
    let verdicts = |name: &str, text: String| statuses(&run(&s, &["require", &s.model(name, &text)]));
    // Held by a pin: the motor's sprocket keeps its gaps under the pins as the carriage goes, and the pin goes with it.
    let pin = "(require pin-rides (subset (at-car 0 0 0) (shape-of root/lift/chain)))";
    let st = verdicts("pin.ink", lift(ride, &loop_of("(vec 0 0 0)"), "(links 76)", pin));
    for claim in ["drive:root/lift/chain/closure", "drive:root/lift/chain/mesh-motor", "drive:root/lift/chain/clamp-car", "drive:root/lift/chain/seats-far", "pin-rides"] {
        assert_eq!(st.get(claim).map(String::as_str), Some("holds"), "{claim}: {st:?}");
    }
    // By a link's middle, half a pitch on, where no pin is: said to be at one, it is not.
    let half = "(vec 3.175 0 0)";
    let st = verdicts("link.ink", lift(ride, &loop_of(&format!("{half} link")), "(links 76)", ""));
    assert!(st["drive:root/lift/chain/mesh-motor"] == "holds" && st["drive:root/lift/chain/clamp-car"] == "holds", "{st:?}");
    let st = verdicts("between.ink", lift(ride, &loop_of(half), "(links 76)", ""));
    assert!(st["drive:root/lift/chain/mesh-motor"] == "holds" && st["drive:root/lift/chain/clamp-car"] == "fails", "{st:?}");
    // A carriage written to travel 2% further.
    let st = verdicts("slips.ink", lift(&format!("(* 1.02 {ride})"), &loop_of("(vec 0 0 0)"), "(links 76)", ""));
    assert_eq!(st["drive:root/lift/chain/mesh-motor"], "fails", "{st:?}");
    // A sprocket's teeth 4 mm up its part, whose axis is the part's y: the station says where they are.
    let text = lift(ride, &loop_of("(vec 0 0 0)").replace("motor 16", "motor 16 (at (rot-x -90) (move 0 4 0))"), "(links 76)", pin)
        .replace("(assembly (lift", "(body up (shape (place (shape-of s16) (at (rot-x -90) (move 0 4 0)))) (attr density 7.85g/cm3))\n(assembly (lift")
        .replace("(instance motor s16 (at) (turn z (neg (* (/ 180 pi) a))))", "(instance motor up (at (move 0 -4 0) (rot-x 90)) (turn y (neg (* (/ 180 pi) a))))");
    assert!(text.contains("instance motor up") && text.contains("16 (at (rot-x"), "{text}");
    let st = verdicts("up.ink", text);
    for claim in ["drive:root/lift/chain/mesh-motor", "drive:root/lift/chain/clamp-car", "drive:root/lift/chain/seats-motor", "pin-rides"] {
        assert_eq!(st.get(claim).map(String::as_str), Some("holds"), "{claim}: {st:?}");
    }
    // The clamp says where the pins are; nothing else may.
    let e = refused(&s, &["check", &s.model("phase.ink", &lift(ride, &loop_of("(vec 0 0 0)"), "(links 76) (phase 1)", ""))]);
    assert!(message_of(&e).contains("holds a chain by a pin"), "{}", pretty(&e));
}

#[test]
fn an_open_chain_is_whole_links_from_clamp_to_clamp() {
    let s = sc("drive-chain-open");
    let ride = "(* a (sync-pitch-r 6.35 16))";
    // Cut, and joined through what it carries: from two pitches before the carriage's middle round to two or three after.
    let ends = |past: f64, more: &str| format!("(clamp car (vec -12.7 0 0)) (sprocket motor 16) (sprocket far 16) (clamp car (vec {past} 0 0){more})");
    // Its first link is an inner one, whole: its plate runs on round the end pin, and no other link's is there.
    let whole = "(require plate-round-the-end (subset (at-car -10.7 0 1.9) (shape-of root/lift/chain)))\n\
                 (require no-link-before-it (disjoint (at-car -13.5 2 2.8) (shape-of root/lift/chain)))\n\
                 (require second-link (subset (at-car -19.05 2 2.8) (shape-of root/lift/chain)))";
    // An even number of links, and an odd one, which a loop cannot have.
    for (past, links) in [(12.7, "72"), (19.05, "71")] {
        let f = s.model("open.ink", &lift(ride, &ends(past, ""), &format!("(links {links})"), whole));
        let st = statuses(&run(&s, &["require", &f]));
        for claim in ["closure", "mesh-motor", "clamps", "wrap-motor", "seats-motor"] {
            assert_eq!(st.get(&format!("drive:root/lift/chain/{claim}")).map(String::as_str), Some("holds"), "{links}, {claim}: {st:?}");
        }
        // (A probe this small goes too far in a step to be followed between moments.)
        for t in ["0", "0.7"] {
            let st = statuses(&run(&s, &["require", &f, "--t", t]));
            for claim in ["plate-round-the-end", "no-link-before-it", "second-link"] {
                assert_eq!(st[claim], "holds", "{links}, {claim} at {t}");
            }
        }
    }
    let st = statuses(&run(&s, &["require", &s.model("short.ink", &lift(ride, &ends(12.7, ""), "(links 70)", ""))]));
    assert_eq!(st["drive:root/lift/chain/closure"], "fails", "{st:?}");
    // It is bought whole: every link of it, at its standard's mass, and no link to close it.
    let d = run(&s, &["check", &s.model("bought.ink", &lift(ride, &ends(12.7, ""), "(links 72)", ""))]);
    let a = &d["bodies"].as_array().unwrap().iter().find(|b| b["name"] == "root/lift/chain").unwrap()["attrs"];
    assert!(a["links"] == 72.0 && (f64_of(&a["mass"]) - 0.12 * 72.0 * 6.35).abs() < 1e-9, "{}", pretty(a));
    assert!(a["description"].as_str().is_some_and(|t| t.contains("72 links (")), "{}", pretty(a));
    for (stations, options, why) in [
        (ends(12.7, " link"), "(links 72)", "an open chain ends at its pins"),
        (ends(12.7, ""), "(links 72) (slack 1)", "are a loop's"),
        (ends(12.7, ""), "(length 457.2)", "bought by its links"),
        (ends(12.7, ""), "(links 72.5)", "whole number"),
    ] {
        let e = refused(&s, &["check", &s.model("refused.ink", &lift(ride, &stations, options, ""))]);
        assert!(message_of(&e).contains(why), "{why}: {}", pretty(&e));
    }
}

#[test]
fn a_chain_that_does_not_close_on_whole_even_links_fails_or_is_refused() {
    let s = sc("drive-chain-closure");
    // Centres 2 mm out: the loop is no whole number of links.
    let st = statuses(&run(&s, &["require", &s.model("apart.ink", &chain_of("ANSI-25", "(+ c 2)", CHAIN, "(links 48)", ""))]));
    assert_eq!(st["drive:root/stage/chain/closure"], "fails", "{st:?}");
    // Hung slack by as much, it holds.
    let st = statuses(&run(&s, &["require", &s.model("slack.ink", &chain_of("ANSI-25", "(- c 0.2)", CHAIN, "(links 48) (slack 0.5)", ""))]));
    assert_eq!(st["drive:root/stage/chain/closure"], "holds", "{st:?}");
    let st = statuses(&run(&s, &["require", &s.model("tight.ink", &chain_of("ANSI-25", "(+ c 0.2)", CHAIN, "(links 48) (slack 0.5)", ""))]));
    assert_eq!(st["drive:root/stage/chain/closure"], "fails", "a chain does not stretch: {st:?}");
    for (links, why) in [("47", "needs an offset link"), ("48.5", "whole number"), ("", "give (links N)")] {
        let options = if links.is_empty() { String::new() } else { format!("(links {links})") };
        let e = refused(&s, &["check", &s.model("links.ink", &chain_of("ANSI-25", "c", CHAIN, &options, ""))]);
        assert!(message_of(&e).contains(why), "{links}: {}", pretty(&e));
    }
}

#[test]
fn a_disc_is_no_sprocket_and_another_chains_sprocket_is_none_either() {
    let s = sc("drive-chain-rim");
    let no = |stations: &str, standard: &str, placed: &str| message_of(&refused(&s, &["check", &s.model("rim.ink", &chain_of(standard, "c", stations, "(links 48)", placed))]));
    assert!(no("(sprocket motor 16) (sprocket fake 32)", "ANSI-25", "").contains("'fake' is no 32-tooth sprocket of pitch 6.35 mm"), "a disc");
    assert!(no("(sprocket motor 16) (sprocket driven 30)", "ANSI-25", "").contains("'driven' is no 30-tooth sprocket"), "a wrong count");
    // A #35 sprocket under a #25 chain, and a #35 sprocket under ISO 06B, the same pitch with a wider roller.
    let other = "  (instance other s20-35 (at (move 0 90 0)))\n";
    assert!(no("(sprocket motor 16) (sprocket other 20)", "ANSI-25", other).contains("'other' is no 20-tooth sprocket of pitch 6.35 mm"), "another pitch");
    assert!(no("(sprocket other 20) (sprocket driven 32)", "ISO-06B", other).contains("'other' does not seat this chain"), "another standard of its pitch");
    let small = "  (instance small s6 (at (move 0 90 0)))\n";
    assert!(no("(sprocket motor 16) (sprocket small 6)", "ANSI-25", small).contains("7 or more"), "too few teeth");
    assert!(no("(pulley motor 16) (sprocket driven 32)", "ANSI-25", "").contains("a chain's toothed wheel is (sprocket PATH TEETH)"), "a belt's word");
    assert!(no(CHAIN, "(data pitch 6.35)", "").contains("a chain standard is a record with 'roller-diameter'"), "no standard");
}

#[test]
fn a_sprocket_with_a_fat_tooth_does_not_seat_its_chain() {
    let s = sc("drive-chain-seat");
    let st = statuses(&run(&s, &["require", &s.model("seated.ink", &chain_of("ANSI-25", "c", CHAIN, "(links 48)", ""))]));
    assert!(["seats-motor", "seats-driven"].iter().all(|c| st[&format!("drive:root/stage/chain/{c}")] == "holds"), "{st:?}");
    // A bump on the flank of the seat on the motor sprocket's +x, above its pitch circle (16.27 mm): inside the roller
    // seated there, clear of the points the rim is read at, and inside the mesh band.
    let fat = chain_of("ANSI-25", "c", CHAIN, "(links 48)", "")
        .replace("(body s32 ", "(body s16-fat (shape (min (wheel ANSI-25 16) (move (cylinder-z 0.5 2) 17.1 0 0))) (attr density 7.85g/cm3))\n(body s32 ")
        .replace("(instance motor s16 ", "(instance motor s16-fat ");
    let st = statuses(&run(&s, &["require", &s.model("fat.ink", &fat)]));
    let want = [("seats-motor", "fails"), ("seats-driven", "holds"), ("mesh-motor", "holds"), ("closure", "holds")];
    assert!(want.iter().all(|(c, v)| st.get(&format!("drive:root/stage/chain/{c}")).map(String::as_str) == Some(*v)), "{st:?}");
}

#[test]
fn a_power_sprocket_wraps_a_third_of_a_turn_and_an_idler_need_not() {
    let s = sc("drive-chain-wrap");
    // A 13 tooth sprocket inside the loop, pressing its lower run out a little: it holds a few degrees of chain.
    let third = "  (instance tension s13 (at (move 37 -30 0)))\n";
    let st =
        statuses(&run(&s, &["require", &s.model("power.ink", &chain_of("ANSI-25", "c", "(sprocket motor 16) (sprocket tension 13) (sprocket driven 32)", "(links 48)", third))]));
    assert_eq!(st["drive:root/stage/chain/wrap-tension"], "fails", "{st:?}");
    let st = statuses(&run(
        &s,
        &["require", &s.model("idler.ink", &chain_of("ANSI-25", "c", "(sprocket motor 16) (sprocket tension 13 idler) (sprocket driven 32)", "(links 48)", third))],
    ));
    assert!(!st.contains_key("drive:root/stage/chain/wrap-tension") && st["drive:root/stage/chain/wrap-motor"] == "holds", "{st:?}");
}

/// A tendon from a motor's drum (axis z), over an idler whose axis is square to it, down to a weight: the drum
/// winds 9.3 mm a radian and the weight rises as much.
fn tendon(cable: &str, idler: &str, weight: &str, stations: &str, options: &str) -> String {
    format!(
        "(import \"std\")\n(body drum (shape (subtract (cylinder-z 9 6) (cylinder-z 2.5 10))) (attr density 2.7g/cm3))\n\
         (body wheel (shape (subtract (cylinder-z 8 4) (cylinder-z 1.5 10))) (attr density 2.7g/cm3))\n\
         (body block (shape (box 10 10 4)) (attr density 2.7g/cm3))\n(def rd 9.3) (def ri 8.3)\n\
         (assembly (arm (a 0))\n  (instance drum drum (at) (turn z a))\n  (instance idler wheel (at (rot-x 90) (move 60 {idler} (neg ri))))\n  \
         (instance weight block (at (move (+ 60 ri) (neg rd) -80)) (slide z {weight}))\n  \
         (drive tendon ({cable}) {stations} {options} (attr density 7.85g/cm3)))\n\
         (t-span 0 1s)\n(assembly root (instance arm (arm (* 90 (/ t 1s)))))\n"
    )
}

const TENDON: &str = "(anchor drum (vec 0 9 0)) (capstan drum 9) (sheave idler -8) (anchor weight (vec 0 0 2))";
const WINDS: &str = "(neg (* rd (/ pi 180) a))";

#[test]
fn a_tendon_runs_from_plane_to_plane_and_keeps_its_length() {
    let s = sc("drive-cable");
    let f = s.model("tendon.ink", &tendon("cable 0.6 wire-rope-7x19", "(neg rd)", WINDS, TENDON, ""));
    let st = statuses(&run(&s, &["require", &f]));
    for claim in ["closure", "bend-drum", "bend-idler", "fleet-drum", "fleet-idler", "seats-drum", "seats-idler"] {
        assert_eq!(st.get(&format!("drive:root/arm/tendon/{claim}")).map(String::as_str), Some("holds"), "{claim}: {st:?}");
    }
    let d = run(&s, &["check", &f]);
    let arm = d["assemblies"].as_array().unwrap().iter().find(|a| a["name"] == "root/arm").unwrap_or_else(|| panic!("{}", pretty(&d)));
    let inst = |n: &str| arm["instances"].as_array().unwrap().iter().find(|i| i["name"] == n).unwrap_or_else(|| panic!("no {n}: {}", pretty(arm))).clone();
    assert_eq!(inst("tendon")["kind"], "body", "{}", pretty(arm));
    // The sheave turns on its mount with the cable; the drum the cable ends on is the design's.
    assert_eq!(inst("idler")["joint"]["drive"], "(drive tendon)", "{}", pretty(&inst("idler")));
    assert!(inst("drum")["joint"]["drive"] != "(drive tendon)");
    let cable = d["bodies"].as_array().unwrap().iter().find(|b| b["name"] == "root/arm/tendon").unwrap();
    let solved = &cable["attrs"]["drive"]["data"];
    // Half a turn of the drum, 60 mm to the idler, a quarter turn of it, and down to the weight.
    let routed = std::f64::consts::PI * 9.3 + 60.0 + std::f64::consts::FRAC_PI_2 * 8.3 + (78.0 - 8.3);
    assert!(solved["member"] == "cable" && solved["closed"] == false && (f64_of(&solved["length"]) - routed).abs() < 1e-9, "{routed}: {}", pretty(solved));
    assert!(!cable["attrs"]["carried"].is_null() && (f64_of(&cable["attrs"]["cut-length-mm"]) - routed).abs() <= 5e-4, "{}", pretty(&cable["attrs"]));
    assert!(cable["attrs"]["description"].as_str().is_some_and(|t| t.starts_with("7x19 wire rope, 0.6 mm, cut 172.0 mm")), "{}", pretty(&cable["attrs"]));
    let runs: Vec<String> = solved["runs"].as_array().unwrap().iter().map(|r| format!("{}~{}", r["from"].as_str().unwrap(), r["to"].as_str().unwrap())).collect();
    assert_eq!(runs, ["drum~idler", "idler~weight"], "the cable ends on the drum, so it has no run to it: {}", pretty(solved));
    let wraps: Vec<f64> = solved["stations"].as_array().unwrap().iter().filter_map(|r| r["wrap_deg"].as_f64()).collect();
    assert!((wraps[0] - 180.0).abs() < 1e-9 && (wraps[1] - 90.0).abs() < 1e-9, "{wraps:?}");
}

#[test]
fn a_tendon_written_to_move_as_its_drum_does_not_wind_fails_its_length() {
    let s = sc("drive-cable-closure");
    // The weight written to fall as the drum winds in, and to rise 5% further than it winds.
    for (weight, what) in [("(* rd (/ pi 180) a)", "the wrong way"), ("(neg (* 1.05 rd (/ pi 180) a))", "5% further")] {
        let st = statuses(&run(&s, &["require", &s.model("wrong.ink", &tendon("cable 0.6 wire-rope-7x19", "(neg rd)", weight, TENDON, ""))]));
        assert_eq!(st["drive:root/arm/tendon/closure"], "fails", "{what}: {st:?}");
    }
    // A length stated a millimetre long is not the cable routed.
    let st = statuses(&run(&s, &["require", &s.model("long.ink", &tendon("cable 0.6 wire-rope-7x19", "(neg rd)", WINDS, TENDON, "(length 173)"))]));
    assert_eq!(st["drive:root/arm/tendon/closure"], "fails", "{st:?}");
}

#[test]
fn a_tight_sheave_fails_its_bend_and_one_out_of_plane_its_fleet() {
    let s = sc("drive-cable-rules");
    // A 1.5 mm 7x19 rope on 16 and 18 mm treads: 10.7 and 12 diameters, where Sava asks 25.
    let thick = tendon("cable 1.5 wire-rope-7x19", "(neg rd)", WINDS, TENDON, "").replace("(def rd 9.3) (def ri 8.3)", "(def rd 9.75) (def ri 8.75)");
    let st = statuses(&run(&s, &["require", &s.model("thick.ink", &thick)]));
    assert!(st["drive:root/arm/tendon/bend-drum"] == "fails" && st["drive:root/arm/tendon/bend-idler"] == "fails", "{st:?}");
    // A braid may be bent round 8 of its diameters, and says no fleet angle of its own.
    let st = statuses(&run(
        &s,
        &["require", &s.model("braid.ink", &thick.replace("wire-rope-7x19", "braided-rope").replace("(attr density 7.85g/cm3)))", "(fleet 2) (attr density 7.85g/cm3)))"))],
    ));
    assert!(st["drive:root/arm/tendon/bend-drum"] == "holds" && st["drive:root/arm/tendon/fleet-idler"] == "holds", "{st:?}");
    let e = refused(&s, &["check", &s.model("unsaid.ink", &thick.replace("wire-rope-7x19", "braided-rope"))]);
    assert!(message_of(&e).contains("gives no max-fleet-angle"), "{}", pretty(&e));
    // The idler 5 mm along its axis: the cable meets it 4.8 degrees out of its plane, and the weight's run with it.
    let st = statuses(&run(&s, &["require", &s.model("fleet.ink", &tendon("cable 0.6 wire-rope-7x19", "(- 5 rd)", WINDS, TENDON, ""))]));
    assert!(st["drive:root/arm/tendon/fleet-idler"] == "fails" && st["drive:root/arm/tendon/fleet-drum"] == "holds", "{st:?}");
}

#[test]
fn a_cable_that_cannot_be_routed_is_refused() {
    let s = sc("drive-cable-refused");
    let no = |cable: &str, stations: &str| message_of(&refused(&s, &["check", &s.model("no.ink", &tendon(cable, "(neg rd)", WINDS, stations, ""))]));
    assert!(no("cable 0.6 wire-rope-7x19", "(anchor drum (vec 0 9 0)) (capstan drum 9) (sheave idler -8)").contains("ends on two anchors"), "one end");
    assert!(
        no("cable 0.6 wire-rope-7x19", "(anchor weight (vec 0 0 2)) (pulley idler 8) (anchor drum (vec 0 9 0))").contains("a cable's wheels are (sheave PATH RADIUS)"),
        "a belt's word"
    );
    assert!(no("cable 0.6 (data name \"string\")", TENDON).contains("min-sheave-ratio"), "no rope");
    assert!(no("cable 0.6", TENDON).contains("a cable is (cable DIAMETER ROPE)"), "no rope at all");
    // An end on the weight, inside the circle the cable wraps on the idler, has no tangent to it.
    let inside = "(anchor drum (vec 0 9 0)) (capstan drum 9) (sheave idler -8) (anchor weight (vec -8 0 72))";
    assert!(no("cable 0.6 wire-rope-7x19", inside).contains("is inside the circle the cable wraps"), "inside a wheel");
}

#[test]
fn a_wheels_groove_may_be_at_a_frame_of_its_part() {
    let s = sc("drive-cable-groove");
    // The drum's second groove, 3 mm down its axis: the run to the idler leaves it 2.9 degrees out of its plane.
    let two = tendon("cable 0.6 wire-rope-7x19", "(neg rd)", WINDS, &TENDON.replace("(capstan drum 9)", "(capstan drum 9 low)"), "")
        .replace("(cylinder-z 2.5 10))) (attr density 2.7g/cm3))\n(body wheel", "(cylinder-z 2.5 10))) (attr density 2.7g/cm3) (frame low (at (move 0 0 -3))))\n(body wheel");
    let d = run(&s, &["check", &s.model("groove.ink", &two)]);
    let cable = d["bodies"].as_array().unwrap().iter().find(|b| b["name"] == "root/arm/tendon").unwrap_or_else(|| panic!("{}", pretty(&d)));
    let drum = &cable["attrs"]["drive"]["data"]["stations"][1];
    assert!((f64_of(&drum["fleet_deg"]) - (3.0f64 / 60.0).atan().to_degrees()).abs() < 0.05, "{}", pretty(drum));
    // The rope is drawn round the groove at its frame, in the part's coordinates: on a drum moved to z -6..0 it sits
    // on the drum 3 mm down (a groove read at +3 would be 3 mm clear of it), and it holds; at the drum's own z = 0, its
    // top edge, so does the plain station; a frame 10 mm down is off the drum.
    let st = |me: &Scratch, text: &str| statuses(&run(me, &["require", &me.model("groove-seat.ink", text)]))["drive:root/arm/tendon/seats-drum"].clone();
    let low = two.replace("(shape (subtract (cylinder-z 9 6) (cylinder-z 2.5 10)))", "(shape (subtract (move (cylinder-z 9 6) 0 0 -3) (cylinder-z 2.5 10)))");
    assert_eq!(st(&s, &low), "holds");
    assert_eq!(st(&s, &two.replace("(frame low (at (move 0 0 -3)))", "(frame low (at (move 0 0 -10)))")), "fails");
    // One groove cannot be met twice.
    let twice = TENDON.replace("(sheave idler -8)", "(sheave idler -8) (capstan drum 9)");
    let e = refused(&s, &["check", &s.model("twice.ink", &tendon("cable 0.6 wire-rope-7x19", "(neg rd)", WINDS, &twice, ""))]);
    assert!(message_of(&e).contains("'drum' is a station of this drive twice"), "{}", pretty(&e));
}

/// A loop of cable round a motor's capstan and a free sheave 100 mm off, in one plane.
fn cable_loop(advance: &str) -> String {
    format!(
        "(import \"std\")\n(body drum (shape (subtract (cylinder-z 12 6) (cylinder-z 2.5 10))) (attr density 2.7g/cm3))\n\
         (def r 12.5)\n(assembly (stage (a 0))\n  (instance motor drum (at) (turn z a))\n  (instance far drum (at (move 100 0 0)))\n  \
         (drive rope (cable 1 wire-rope-7x49) (capstan motor 12) (sheave far 12) (advance {advance}) (attr density 7.85g/cm3)))\n\
         (t-span 0 1s)\n(assembly root (instance stage (stage (* 90 (/ t 1s)))))\n"
    )
}

#[test]
fn a_loop_of_cable_turns_its_sheave_and_a_capstan_that_slips_fails() {
    let s = sc("drive-cable-loop");
    let f = s.model("loop.ink", &cable_loop("(* r (/ pi 180) a)"));
    let st = statuses(&run(&s, &["require", &f]));
    for claim in ["closure", "grip-motor", "bend-motor", "fleet-far"] {
        assert_eq!(st.get(&format!("drive:root/stage/rope/{claim}")).map(String::as_str), Some("holds"), "{claim}: {st:?}");
    }
    let d = run(&s, &["check", &f]);
    let rope = d["bodies"].as_array().unwrap().iter().find(|b| b["name"] == "root/stage/rope").unwrap();
    let solved = &rope["attrs"]["drive"]["data"];
    assert!(solved["closed"] == true && (f64_of(&solved["length"]) - (200.0 + std::f64::consts::TAU * 12.5)).abs() < 1e-9, "{}", pretty(solved));
    assert_eq!(strs(&solved["turns"]), ["far"]);
    // The cable written to pass the capstan 3% faster than its rim turns.
    let st = statuses(&run(&s, &["require", &s.model("slips.ink", &cable_loop("(* 1.03 r (/ pi 180) a)"))]));
    assert_eq!(st["drive:root/stage/rope/grip-motor"], "fails", "{st:?}");
}

#[test]
fn a_sheave_smaller_or_larger_than_its_radius_does_not_seat_its_cable() {
    let s = sc("drive-cable-seat");
    // The far sheave said to be 12 mm, its body a pin of radius 12, 4 (a D/d of 8, far under 7x49's least) or 20.
    for (far, seats) in [("12", "holds"), ("4", "fails"), ("20", "fails")] {
        let text = cable_loop("(* r (/ pi 180) a)")
            .replace("(def r 12.5)", &format!("(body pin (shape (subtract (cylinder-z {far} 6) (cylinder-z 1 10))) (attr density 2.7g/cm3))\n(def r 12.5)"))
            .replace("(instance far drum ", "(instance far pin ");
        let st = statuses(&run(&s, &["require", &s.model("pin.ink", &text)]));
        // bend-far is true given the radius written, and stays so: seats-far is what proves the radius.
        let want = [("seats-far", seats), ("seats-motor", "holds"), ("bend-far", "holds"), ("closure", "holds"), ("grip-motor", "holds")];
        assert!(want.iter().all(|(c, v)| st.get(&format!("drive:root/stage/rope/{c}")).map(String::as_str) == Some(*v)), "far {far}: {st:?}");
    }
}

/// Between two wheels whose axes are not parallel no formula gives the run: std's cable-run takes each end's
/// tangent from the other in turn. It ends tangent to both at once, on each wheel's circle, in each wrap's sense.
#[test]
fn a_run_between_wheels_on_skew_axes_is_tangent_to_both() {
    let s = sc("drive-cable-skew");
    let f = s.model(
        "skew.ink",
        "(import \"std\")\n(def ca (vec 0 0 0)) (def cb (vec 70 15 -25))\n\
         (def a (cable-wheel ca (vec 0 0 1) 10 1))\n(def b (cable-wheel cb (vec 0 1 0) 8 -1))\n\
         (def pq (cable-run a b 12))\n(def p (nth pq 0)) (def q (nth pq 1))\n(def d (unit (- q p)))\n\
         (body dot (shape (sphere 1)))\n(assembly root (instance dot dot))\n\
         (require radial-a (value (abs (dot d (/ (- p ca) 10))) < 1e-12))\n(require radial-b (value (abs (dot d (/ (- q cb) 8))) < 1e-12))\n\
         (require on-a (value (abs (- (norm (- p ca)) 10)) < 1e-12))\n(require on-b (value (abs (- (norm (- q cb)) 8)) < 1e-12))\n\
         (require in-plane-a (value (abs (nth (- p ca) 2)) < 1e-12))\n(require in-plane-b (value (abs (nth (- q cb) 1)) < 1e-12))\n\
         (require sense-a (value (dot d (cross (vec 0 0 1) (- p ca))) > 0))\n(require sense-b (value (dot d (cross (vec 0 1 0) (- q cb))) < 0))\n\
         (require out-of-plane (value (cable-fleet (vec 0 0 1) p q) > 0.1))\n",
    );
    let st = statuses(&run(&s, &["require", &f]));
    assert!(st.len() == 9 && st.values().all(|v| v == "holds"), "{st:?}");
}

#[test]
fn a_sprocket_needs_every_tooth_and_must_stay_square_through_motion() {
    let s = sc("drive-chain-geometry");
    let chain = chain_of("ANSI-25", "c", CHAIN, "(links 48)", "");
    // Fill the seat at -x, leaving the first tooth and all the other seats intact.
    let broken = chain.replace("(wheel ANSI-25 32)", "(min (wheel ANSI-25 32) (move (box 6 6 2) -32 0 0))");
    let e = refused(&s, &["check", &s.model("blocked.ink", &broken)]);
    assert!(message_of(&e).contains("'driven' is no 32-tooth sprocket"), "{}", pretty(&e));
    // Turning about x leaves the centre and the tooth datum unchanged.
    let tilted = chain.replace("driven s32 (at (move c 0 0))", "driven s32 (at (move c 0 0)) (turn x a)");
    let st = statuses(&run(&s, &["require", &s.model("tilt.ink", &tilted)]));
    assert_eq!(st["drive:root/stage/chain/axis-driven"], "fails", "{st:?}");
}

#[test]
fn cable_cut_length_is_fixed_and_fairlead_arcs_must_fit() {
    let s = sc("drive-cable-fit");
    let no = |stations: &str, options: &str| {
        let src = tendon("cable 0.6 wire-rope-7x19", "(neg rd)", WINDS, stations, options);
        message_of(&refused(&s, &["check", &s.model("bad.ink", &src)]))
    };
    assert!(no(TENDON, "(length (+ 172 a))").contains("fixed"));
    let corner = "(anchor drum (vec 0 0 0)) (fairlead idler (vec 0 0 0) 100) (anchor weight (vec 0 0 0))";
    assert!(no(corner, "").contains("fairlead"));
    let moving = tendon("cable 0.6 wire-rope-7x19", "(neg rd)", "(* 0.75 a)", &corner.replace("100", "12").replace("weight (vec 0", "weight (vec -8.3"), "");
    let st = statuses(&run(&s, &["require", &s.model("short.ink", &moving)]));
    assert_eq!(st["drive:root/arm/tendon/run-2"], "fails", "{st:?}");
}

#[test]
fn a_stationary_wheels_local_tooth_angle_cancels_its_mount_angle() {
    let s = sc("drive-rim-datum");
    // Equal 16-tooth wheels eight pitches apart. The first pin at +y is four teeth from +x.
    let model = format!(
        "{SPROCKETS}
        (body clocked (shape (rotate-z (wheel ANSI-25 16) 3)))
        (assembly root
          (instance motor clocked (at) (turn z -3))
          (instance far s16 (at (move 50.8 0 0)) (turn z 0))
          (drive loop (chain ANSI-25) (sprocket motor 16) (sprocket far 16) (links 32) (phase 0)))"
    );
    let st = statuses(&run(&s, &["require", &s.model("clocked.ink", &model)]));
    for wheel in ["motor", "far"] {
        assert_eq!(st[&format!("drive:root/loop/mesh-{wheel}")], "holds", "{st:?}");
    }
    let wrong = model.replace("(turn z -3)", "(turn z 3)");
    let st = statuses(&run(&s, &["require", &s.model("wrong.ink", &wrong)]));
    assert_eq!(st["drive:root/loop/mesh-motor"], "fails", "{st:?}");
}

#[test]
fn moving_wheels_must_still_share_a_tangent() {
    let s = sc("drive-moving-tangent");
    // The initial run lies along x. Moving the skew wheels closer needs more iterations.
    let f = s.model(
        "moving.ink",
        r#"(import "std")
        (body drum (shape (cylinder-z 9.5 2)) (attr density 2.7g/cm3))
        (t-span 0 1s)
        (assembly (stage (u 0))
          (instance a drum (at))
          (instance b drum (at (rot-x 90) (move (- 60 (* 45 u)) (- (* 4 u) 10) (- (* 4 u) 10))))
          (drive cord (cable 1 wire-rope-7x49)
            (anchor a (vec 0 9 0)) (capstan a 9.5) (capstan b -9.5) (anchor b (vec 9 0 0))))
        (assembly root (instance stage (stage (/ t 1s))))"#,
    );
    let st = statuses(&run(&s, &["require", &f]));
    assert_eq!(st["drive:root/stage/cord/tangent-2"], "fails", "{st:?}");
}

#[test]
fn a_mirrored_tooth_held_half_a_pitch_out_of_mesh_fails() {
    let s = sc("drive-mirror-mesh");
    // Equal pulleys 15 pitches apart must have their lands at the same angles.
    // A mirror puts the +5 degree land at -5. Leaving b at +5 misses by 1 mm.
    let model = |turn: i32| {
        format!(
            r#"(import "std")
            (body w (shape (extrude-z (gt-pulley-teeth-2d 18 2 5) -5 5)))
            (assembly root
              (instance a w (at (mirror-y)) (turn z 0))
              (instance b w (at (move 30 0 0)) (turn z {turn}))
              (drive loop (timing-belt gt2-2mm 6) (pulley a 18) (pulley b 18) (teeth 48)))"#
        )
    };
    let wrong = short(&s, &[&s.model("wrong.ink", &model(0))]);
    assert_eq!(wrong["mesh-b"], "fails", "{wrong:?}");
    let aligned = short(&s, &[&s.model("aligned.ink", &model(-10))]);
    for claim in ["mesh-a", "mesh-b", "seats-a", "seats-b"] {
        assert_eq!(aligned[claim], "holds", "{aligned:?}");
    }
}

#[test]
fn a_free_wheel_turns_in_its_mount_and_seats_at_its_own_height() {
    let s = sc("drive-mirror-free");
    // Both rims must end up identical. The free rim is centred 2.5 mm below its origin.
    // cw and ccw are seen from +z, even when a mirror reverses the local tooth angles.
    for (name, at, z, station) in [
        ("mirror", "(mirror-y)", 2.5, "ccw"),
        ("over", "(rot-x 180)", -2.5, "cw"),
        ("z", "(mirror-z)", -2.5, "cw"),
        // The groove changes the tooth coordinates but the mount still turns normally.
        ("groove", "", 2.5, "(at (mirror-y)) ccw"),
    ] {
        let model = format!(
            r#"(import "std")
            (body driver (shape (extrude-z (gt-pulley-teeth-2d 18 2 3) -3.5 3.5)))
            (body offset (shape (extrude-z (gt-pulley-teeth-2d 18 2 5) -6 1)))
            (assembly root
              (instance a driver (at) (turn z 0))
              (instance b offset (at {at} (move 30 0 {z})))
              (drive loop (timing-belt gt2-2mm 6) (pulley a 18 ccw) (pulley b 18 {station}) (teeth 48)))
            (require same (subset (shape-of root/b) (- (move (shape-of root/a) 30 0 0) 0.01)))"#
        );
        let st = short(&s, &[&s.model(&format!("{name}.ink"), &model)]);
        for claim in ["same", "mesh-a", "seats-b", "support-b"] {
            assert_eq!(st[claim], "holds", "{name} {st:?}");
        }
    }
}

#[test]
fn a_held_belt_counts_teeth_from_the_shafts_turn_even_in_a_mirrored_motor() {
    let s = sc("drive-mirror-shaft");
    // One pitch of carriage travel. A mirror before the joint reverses the motor's turn,
    // one after it doesn't. Compare the free wheel's frame to catch whole teeth of error.
    let frame = |placement: &str, driven: &str| {
        let model = format!(
            r#"(import "std")
            (body wheel (shape (extrude-z (gt-pulley-teeth-2d 20 2 0) -3.5 3.5)))
            (body shaft (shape (cylinder-z 1 20)))
            (assembly motor (instance spindle shaft (at) (turn z 18)))
            (assembly hub (instance pulley wheel (at) (turn z 18)))
            (assembly root
              {placement}
              (instance b wheel (at (move 180 0 0)))
              (instance carriage shaft (at (move 62 (sync-pitch-r 2 20) 0)))
              (drive loop (timing-belt gt2-2mm 6) (pulley {driven} 20) (pulley b 20) (clamp carriage (vec 0 0 0)) (teeth 200)))"#
        );
        let f = s.model("held.ink", &model);
        let d = run(&s, &["inspect", &f, "--targets", "root/b", "--construction"]);
        let matrix = &d["targets"][0]["construction"]["instances"][0]["transform"];
        [f64_of(&matrix[0][0]), f64_of(&matrix[1][0])]
    };
    let plain = frame("(instance spindle shaft (at) (turn z -18)) (instance a wheel (frame-of spindle))", "a");
    for other in [
        frame("(instance spindle shaft (at) (turn z -18)) (instance a wheel (frame-of spindle) (turn z 0))", "a"),
        frame("(instance m motor (at (mirror-y))) (instance a wheel (frame-of m/spindle))", "a"),
        frame("(instance spindle shaft (at) (turn z -18)) (instance a wheel (frame-of spindle (mirror-y)))", "a"),
        frame("(instance a wheel (at (mirror-y)) (turn z 18))", "a"),
        frame("(instance h hub (at (mirror-y)))", "h/pulley"),
    ] {
        assert!((plain[0] - other[0]).hypot(plain[1] - other[1]) < 1e-9, "{plain:?} {other:?}");
    }
}

#[test]
fn a_stationary_belt_pulley_still_has_to_mesh() {
    let s = sc("drive-belt-still");
    let model = format!(
        "{PARTS}
        (assembly root
          (instance motor small (at) (turn z 3))
          (instance far small (at (move 48 0 0)) (turn z 3))
          (drive loop (timing-belt gt2-2mm 6) (pulley motor 24) (pulley far 24) (teeth 72)))"
    );
    let st = statuses(&run(&s, &["require", &s.model("still.ink", &model)]));
    for wheel in ["motor", "far"] {
        assert_eq!(st[&format!("drive:root/loop/mesh-{wheel}")], "holds", "{st:?}");
    }
    let wrong = model.replace("(turn z 3))\n          (drive", "(turn z 0))\n          (drive");
    let st = statuses(&run(&s, &["require", &s.model("wrong.ink", &wrong)]));
    assert_eq!(st["drive:root/loop/mesh-far"], "fails", "{st:?}");
}

#[test]
fn a_makers_rope_name_is_literal_in_the_cut_list() {
    let s = sc("drive-cable-name");
    let rope = r#"cable 0.6 (data name "Braid \"A\"" min-sheave-ratio 8 max-fleet-angle 4)"#;
    let model = tendon(rope, "(neg rd)", WINDS, TENDON, "");
    let d = run(&s, &["check", &s.model("quoted.ink", &model)]);
    let body = d["bodies"].as_array().unwrap().iter().find(|b| b["name"] == "root/arm/tendon").unwrap();
    assert_eq!(body["attrs"]["description"], "Braid \"A\", 0.6 mm, cut 172.0 mm");
}

#[test]
fn a_belt_drive_declares_mesh_contact_bands_and_catches_flange_clashes() {
    let s = sc("drive-belt-contact");
    let model = |flange_z0: f64, flange_z1: f64, rate: &str| {
        format!(
            r#"(import "std")
            (t-span 0 2s)
            (fn pulley (n)
              (let ((r (sync-pitch-r 2 n)))
                (subtract (min (extrude-z (gt-pulley-teeth-2d n 2 0) -3.5 3.5)
                               (extrude-z (circle-2d (+ r 2)) {flange_z0} {flange_z1})
                               (extrude-z (circle-2d (+ r 2)) (neg {flange_z1}) (neg {flange_z0})))
                          (cylinder-z 2.5 12))))
            (body p20 (shape (pulley 20)) (attr density 2.7g/cm3))
            (body p60 (shape (pulley 60)) (attr density 2.7g/cm3))
            (body drum (shape (subtract (min (cylinder-z 8 7)
                                             (extrude-z (circle-2d 10) {flange_z0} {flange_z1})
                                             (extrude-z (circle-2d 10) (neg {flange_z1}) (neg {flange_z0})))
                                        (cylinder-z 2.5 12)))
              (attr density 2.7g/cm3))
            (def s (* 10 (/ t 1s)))
            (assembly root
              (instance motor p20 (at) (turn z (* (/ 180 pi) (/ {rate} (sync-pitch-r 2 20)))))
              (instance driven p60 (at (move 98 0 0)))
              (instance idler drum (at (move 45 10.122 0)))
              (drive belt (timing-belt gt2-2mm 6) (pulley motor 20) (pulley driven 60) (idler idler 8) (teeth 140) (advance s) (attr density 1.31g/cm3)))"#
        )
    };
    let clean = s.model("clean.ink", &model(3.5, 4.5, "s"));
    let d = run(&s, &["interfere", &clean]);
    assert_eq!(d["all_pairs_proven_clear"], true, "{}", pretty(&d));
    assert_eq!(d["overlapping_pairs"], 0, "{}", pretty(&d));
    assert_eq!(d["undecided_pairs"], 0, "{}", pretty(&d));
    let pairs = d["pairs"].as_array().unwrap();
    for wheel in ["root/motor", "root/driven", "root/idler"] {
        let p = pairs.iter().find(|p| p["pair"][0] == wheel && p["pair"][1] == "root/belt").unwrap_or_else(|| panic!("missing {wheel}: {}", pretty(&d)));
        assert_eq!(p["status"], "holds", "{wheel}: {}", pretty(p));
        assert_eq!(p["held"], "outright", "{wheel}: {}", pretty(p));
        assert!(p["note"].as_str().is_some_and(|n| n.contains("contact band")), "{wheel}: {}", pretty(p));
    }
    // Control 1: flanges protruding into the belt width must still fail interfere.
    let clash = s.model("clash.ink", &model(2.0, 3.0, "s"));
    let d = run(&s, &["interfere", &clash]);
    assert_eq!(d["all_pairs_proven_clear"], false, "{}", pretty(&d));
    assert_eq!(d["overlapping_pairs"], 3, "{}", pretty(&d));
    // Control 2: wrong ratio must still fail mesh-motor.
    let slip = s.model("slip.ink", &model(3.5, 4.5, "(* 1.1 s)"));
    let st = statuses(&run(&s, &["require", &slip]));
    assert_eq!(st["drive:root/belt/mesh-motor"], "fails", "{st:?}");
}

#[test]
fn a_chain_drive_declares_mesh_contact_bands_and_catches_hub_clashes() {
    let s = sc("drive-chain-contact");
    let model = |hub: &str, rate: &str, extra: &str| {
        format!(
            r#"(import "std")
            (t-span 0 2s)
            (fn sprocket (r n) (subtract (min (extrude-z (roller-sprocket-2d r n) -2.1336 2.1336) {hub}) (cylinder-z 6 10)))
            (body s14 (shape (sprocket ANSI-35 14)) (attr density 7.85g/cm3))
            (body s28 (shape (sprocket ANSI-35 28)) (attr density 7.85g/cm3))
            (def c (roller-chain-center-distance ANSI-35 14 28 60))
            (def a (* 3 (/ t 1s)))
            (assembly root
              (instance motor s14 (at) (turn z (* (/ 180 pi) {rate})))
              (instance driven s28 (at (move c 0 0)))
              (drive chain (chain ANSI-35) (sprocket motor 14) (sprocket driven 28) (links 60) (advance (* a (sync-pitch-r 9.525 14))))
              {extra})"#
        )
    };
    let clean = s.model("clean.ink", &model("1000", "a", ""));
    let d = run(&s, &["interfere", &clean]);
    assert_eq!(d["all_pairs_proven_clear"], true, "{}", pretty(&d));
    assert_eq!(d["overlapping_pairs"], 0, "{}", pretty(&d));
    assert_eq!(d["undecided_pairs"], 0, "{}", pretty(&d));
    let pairs = d["pairs"].as_array().unwrap();
    for wheel in ["root/motor", "root/driven"] {
        let p = pairs.iter().find(|p| p["pair"][0] == wheel && p["pair"][1] == "root/chain").unwrap_or_else(|| panic!("missing {wheel}: {}", pretty(&d)));
        assert_eq!(p["status"], "holds", "{wheel}: {}", pretty(p));
        assert_eq!(p["held"], "outright", "{wheel}: {}", pretty(p));
        assert!(p["note"].as_str().is_some_and(|n| n.contains("contact band")), "{wheel}: {}", pretty(p));
    }
    // Control 1: an oversized hub intruding into the chain's plates must still fail interfere.
    let hub_clash = s.model("hub_clash.ink", &model("(extrude-z (circle-2d 18.5) 2.1 8)", "a", ""));
    let d = run(&s, &["interfere", &hub_clash]);
    assert_eq!(d["all_pairs_proven_clear"], false, "{}", pretty(&d));
    assert_eq!(d["overlapping_pairs"], 1, "{}", pretty(&d));
    // Control 2: wrong ratio must still fail mesh-motor.
    let slip = s.model("slip.ink", &model("1000", "(* 1.1 a)", ""));
    let st = statuses(&run(&s, &["require", &slip]));
    assert_eq!(st["drive:root/chain/mesh-motor"], "fails", "{st:?}");
    // Control 3: a user-declared contact band alongside the drive's still unions cleanly.
    let custom = s.model("custom.ink", &model("1000", "a", "(contact motor chain (extrude-z (ring-2d 16 25) -4 4))"));
    let d = run(&s, &["interfere", &custom]);
    assert_eq!(d["all_pairs_proven_clear"], true, "{}", pretty(&d));
}

/// A point on a polygon's very edge may be on either side of it. What a drive works out as the model loads, at one of the
/// two, is not proven of the other.
#[test]
fn a_drive_placed_by_a_point_on_an_edge_is_not_proven_from_one_side() {
    let s = sc("drive-edge");
    let edge = |one: &str| format!("(import \"std\") (t-span 0 1s) (def face (polygon (vec (vec 0 0) (vec 3 4) (vec 0 4)))) (def side (select (warp face 0 2 0) {one} 0))");
    let asked = |name: &str, one: &str, model: &str, ask: &[&str], says: [(&str, i32); 2]| {
        for (side, (verdict, code)) in [(None, ("incomplete", 3)), (Some("0"), says[0]), (Some(one), says[1])] {
            let head = side.map_or(edge(one), |v| format!("(import \"std\") (t-span 0 1s) (def side {v})"));
            let file = s.model(&format!("{name}-{}.ink", side.unwrap_or("edge")), &format!("{head}{model}"));
            let told = s.ink([&[ask[0], &file], &ask[1..], &["--require-proven"]].concat()).run();
            let j = told.json();
            assert_eq!((j["verdict"].as_str(), told.code), (Some(verdict), Some(code)), "{name} {side:?}: {j}");
        }
    };
    // A wheel with a gap in its rim: turned half round, it is under the rope.
    let sheave = "(fn wedge (a b) (let ((p (deg->rad a)) (q (deg->rad b))) (max (- (* x (sin p)) (* y (cos p))) (- (* y (cos q)) (* x (sin q))))))
        (fn land (a b) (max (extrude-z (ring-2d 10.9 12) -3 3) (wedge a b)))
        (body drum (shape (subtract (cylinder-z 12 6) (cylinder-z 2.5 10))) (attr density 2.7g/cm3))
        (body wheel (shape (subtract (min (cylinder-z 11 6) LANDS) (cylinder-z 1 10))) (attr density 2.7g/cm3))
        (assembly (stage (a 0)) (instance motor drum (at) (turn z a)) (instance far wheel (at (rot-z side) (move 100 0 0)))
          (drive rope (cable 1 wire-rope-7x49) (capstan motor 12) (sheave far 12) (advance (* 12.5 (/ pi 180) a)) (attr density 7.85g/cm3)))
        (assembly root (instance stage (stage (* 5 (/ t 1s)))))";
    let gap = sheave.replace("LANDS", "(land -105 75) (land 75 100)");
    asked("gap", "180", &gap, &["check", "--stage", "proof"], [("passed", 0), ("failed", 3)]);
    let short = sheave.replace("LANDS", "(land -80 80)");
    asked("short", "180", &short, &["require", "--name", "drive:root/stage/rope/seats-far"], [("passed", 0), ("failed", 3)]);
    // The plane a belt lies in, the way it runs round, and the angle a wheel is turned from.
    let belt = |place: &str, idler: &str, stop: &str| {
        let wheels = "(fn wheel (n) (subtract (extrude-z (gt-pulley-teeth-2d n 2 0) -3.5 3.5) (cylinder-z 2.5 10))) (body pulley (shape (wheel 20)))
            (body drum (shape (subtract (cylinder-z 8 7) (cylinder-z 2.5 10)))) (body wall (shape (box 1.6 1.6 1.6)))";
        let i = if idler.is_empty() { "" } else { "(idler i 8)" };
        format!(
            "{wheels} (assembly root (instance a pulley (at {place})) (instance b pulley (at (move 100 0 0) {place})) {idler}
              (instance stop wall (at (move {stop}))) (drive belt (timing-belt gt2-2mm 6) (pulley a 20) (pulley b 20) {i} (teeth 122) (fit 8)))"
        )
    };
    let pair: &[&str] = &["interfere", "--target", "root/belt,root/stop"];
    asked("plane", "90", &belt("(rot-x side)", "", "0 0 -7"), pair, [("passed", 0), ("failed", 3)]);
    asked("way", "12", &belt("", "(instance i drum (at (move 50 (- 6 side) 0)))", "6 7 0"), pair, [("passed", 0), ("failed", 3)]);
    // A wheel only set at an angle by it is the drive's to turn all the same, by its teeth, into the stop.
    let set = "(fn wheel (n) (subtract (extrude-z (gt-pulley-teeth-2d n 2 0) -3.5 3.5) (cylinder-z 2.5 10))) (body pulley (shape (wheel 20)))
        (body lug (shape (min (wheel 20) (move (box 2 2 3) 4.5 0 5)))) (body wall (shape (box 1.6 1.6 1.6)))
        (assembly (stage (a 0)) (instance a pulley (at) (turn z a)) (instance b lug (at (rot-z side) (move 100 0 0)))
          (drive belt (timing-belt gt2-2mm 6) (pulley a 20) (pulley b 20) (teeth 120) (advance (* (/ pi 180) (sync-pitch-r 2 20) a))))
        (assembly root (instance stage (stage (* 60 (/ t 1s)))) (instance stop wall (at (move STOP))))";
    let swept: &[&str] = &["interfere", "--target", "root/stage/b,root/stop"];
    asked("set", "180", &set.replace("STOP", "103.2 -3.2 6"), swept, [("failed", 3); 2]);
    let lug = "(body drum (shape (subtract (cylinder-z 12 6) (cylinder-z 2.5 10)))) (body wall (shape (box 1.6 1.6 1.6)))
        (body wheel (shape (min (subtract (cylinder-z 12 6) (cylinder-z 2.5 10)) (move (box 3 3 4) 8 0 5))))
        (assembly (stage (a 0)) (instance motor drum (at) (turn z a)) (instance far wheel (at (move (+ 90 side) side 0)))
          (drive rope (cable 1 wire-rope-7x49) (capstan motor 12) (sheave far 12) (advance (* 12.5 (/ pi 180) a)) (length 280) (fit 30)))
        (assembly root (instance stage (stage (* 5 (/ t 1s)))) (instance stop wall (at (move 108 12 6))))";
    asked("lug", "10", lug, &["interfere", "--target", "root/stage/far,root/stop"], [("passed", 0), ("failed", 3)]);
    // Another way a clamp faces, and another run that climbs.
    let link = "(body link (shape (box-bounds -7 27 -10 10 -7 7)) (attr bend-radius 28) (attr cable-chain (data width 18 inside 5 outside 5))
          (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body end (shape (box-bounds -20 -8 -10 10 -7 7)) (frame pin (at (rot-x 90)))) (body wall (shape (box 2 2 2)))";
    let climb = format!(
        "{link} (assembly root (instance low end (at)) (instance high end (at (move 0 0 64))) (instance stop wall (at (move 145 0 -7.5)))
          (drive chain (cable-chain link 24) (clamp low pin) (clamp high pin) (climb low (vec 160 0 (+ -4 (* 0.8 side))) 60)))"
    );
    asked("climb", "90", &climb, &["interfere", "--target", "root/chain/link-7,root/stop"], [("passed", 0), ("failed", 3)]);
    let turn = format!(
        "{link} (assembly root (instance low end (at (rot-z side))) (instance high end (at (rot-z side) (move 0 0 64))) (instance stop wall (at (move 0 15 0)))
          (drive chain (cable-chain link 24) (clamp low pin) (clamp high pin)))"
    );
    asked("turn", "90", &turn, &["interfere", "--target", "root/chain/link-0,root/stop"], [("passed", 0), ("failed", 3)]);
}
