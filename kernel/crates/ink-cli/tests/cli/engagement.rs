//! What holds a member on what drives it, proven over where it works: a pinion over a rack's teeth, not its body's
//! box, all along its travel; a belt or rope on its wheel at every tooth or step of the arc it wraps over the motion,
//! not at one contact anywhere round it.
use crate::common::*;

/// A 20 tooth module 1 pinion over a rack slid 40 mm under it: its pitch point runs from x 20 to -20 along the rack.
/// The rack's teeth run -40..40 on a backing (`gap` 0), or in two strips -40..-8 and 8..40, the middle recessed
/// below the root (`gap` 1); `ground` 1 grinds one tooth off level with the root at x 0.
const RACK: &str = "(import \"std\")\n(param gap 0)\n(param ground 0)\n(t-span 0 1s)\n\
    (body pinion (shape (subtract (extrude-z (involute-gear-2d 20 1 20 0.05) 0 8) (cylinder-z 2 20))))\n\
    (def teeth (max (involute-rack-2d 1 20 0.05) (slab-y -5 2) (slab-z 0 11)))\n\
    (def cut (if gap (min (max teeth (slab-x -40 -8)) (max teeth (slab-x 8 40))) (max teeth (slab-x -40 40))))\n\
    (def strips (if ground (subtract cut (box-bounds -1.2 1.2 -1.3 3 -1 12)) cut))\n\
    (body rack (shape (min (box-bounds -40 40 -8 -3 0 11) strips)))\n\
    (assembly root (instance p pinion (at (rot-z 9) (move 0 10 0))) (instance r rack (at (move -20 0 0)) (slide x (* 40 (/ t 1s))))\n\
    \x20 (relate p r (rack-mesh 20 1 20 0.1)))\n";

fn faces_meet(s: &Scratch, args: &[&str]) -> serde_json::Value {
    let mut a = vec!["require"];
    a.extend_from_slice(args);
    let d = s.ink(a).ok();
    d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "relate:root/p~r/faces-meet").cloned().unwrap_or_else(|| panic!("{}", pretty(&d)))
}

#[test]
fn a_pinion_over_a_toothless_stretch_of_its_rack_is_off_its_teeth() {
    let s = Scratch::new("rack-gap");
    let m = s.model("rack.ink", RACK);
    // Whole, the pitch point stays 8 mm and more inside the teeth all the way.
    let whole = faces_meet(&s, &[&m]);
    assert!(whole["status"] == "holds" && whole["terms"]["faces-meet"].as_f64().unwrap() > 8.0, "{}", pretty(&whole));
    // Two strips on one backing: the box round them is the whole rack's, but the pitch point crosses the gap
    // between them (x -8..8, t 0.3..0.7, less the strips' partial ends).
    let gap = faces_meet(&s, &[&m, "--param", "gap=1"]);
    assert!(gap["status"] == "fails" && (0.25..0.75).contains(&gap["t"].as_f64().unwrap()), "{}", pretty(&gap));
    // One tooth ground off: the pitch point is off the teeth over it (x near 0, t near 0.5).
    let ground = faces_meet(&s, &[&m, "--param", "ground=1"]);
    assert!(ground["status"] == "fails" && (0.4..0.6).contains(&ground["t"].as_f64().unwrap()), "{}", pretty(&ground));
}

/// A loop of 1 mm cable round a motor's capstan and a free sheave 100 mm off (assemblies/drives.rs's cable loop).
/// The far sheave is whole (`case` 0); undersized to 11 mm but for a land at 12 over 100..170 degrees, which the rope
/// never wraps (1); or undersized but for a land over -90..0, inside its wrap (2). The capstan turns 90 degrees, so
/// the free sheave turns 90 under its 180 degree wrap: the rope lies over -180..90 of it.
const LOOP: &str = "(import \"std\")\n(param case 0)\n\
    (fn wedge (a b) (let ((p (deg->rad a)) (q (deg->rad b))) (max (- (* x (sin p)) (* y (cos p))) (- (* y (cos q)) (* x (sin q))))))\n\
    (fn land (a b) (max (extrude-z (ring-2d 10.9 12) -3 3) (wedge a b)))\n\
    (def wheel (nth (vec (cylinder-z 12 6) (min (cylinder-z 11 6) (land 100 170)) (min (cylinder-z 11 6) (land -90 0))) case))\n\
    (body drum (shape (subtract (cylinder-z 12 6) (cylinder-z 2.5 10))) (attr density 2.7g/cm3))\n\
    (body pin (shape (subtract wheel (cylinder-z 1 10))) (attr density 2.7g/cm3))\n(def r 12.5)\n\
    (assembly (stage (a 0))\n  (instance motor drum (at) (turn z a))\n  (instance far pin (at (move 100 0 0)))\n\
    \x20 (drive rope (cable 1 wire-rope-7x49) (capstan motor 12) (sheave far 12) (advance (* r (/ pi 180) a)) (attr density 7.85g/cm3)))\n\
    (t-span 0 1s)\n(assembly root (instance stage (stage (* 90 (/ t 1s)))))\n";

fn drive_claims(s: &Scratch, args: &[&str], prefix: &str) -> std::collections::BTreeMap<String, String> {
    let mut a = vec!["require"];
    a.extend_from_slice(args);
    statuses(&s.ink(a).ok()).into_iter().filter_map(|(k, v)| Some((k.strip_prefix(prefix)?.to_string(), v))).collect()
}

#[test]
fn a_sheave_is_held_to_its_rope_all_along_the_arc_it_wraps() {
    let s = Scratch::new("sheave-arc");
    let m = s.model("loop.ink", LOOP);
    let want = |pairs: [(&str, &str); 4]| pairs.into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<std::collections::BTreeMap<_, _>>();
    let at = |case: &str| {
        let mut st = drive_claims(&s, &[&m, "--param", &format!("case={case}")], "drive:root/stage/rope/");
        st.retain(|k, _| k.starts_with("seats-") || k.starts_with("support-"));
        st
    };
    assert_eq!(at("0"), want([("seats-far", "holds"), ("support-far", "holds"), ("seats-motor", "holds"), ("support-motor", "holds")]));
    // One land touches the rope's ring, but where the rope never lies: over its wrap the rim is short everywhere.
    assert_eq!(at("1"), want([("seats-far", "fails"), ("support-far", "holds"), ("seats-motor", "holds"), ("support-motor", "holds")]));
    // A land inside the wrap touches it, and the rim is short over the rest: the same at no step.
    assert_eq!(at("2"), want([("seats-far", "holds"), ("support-far", "fails"), ("seats-motor", "holds"), ("support-motor", "holds")]));
    // It says the arc it holds the sheave to.
    let d = s.ink(["require", &m]).ok();
    let seats = d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "drive:root/stage/rope/seats-far").unwrap();
    assert!(seats.to_string().contains("from -180.0 to 90.0 degrees about its axis"), "{}", pretty(seats));
}

/// A 92 tooth GT2 loop on std's 24 and 60 tooth pulleys (assemblies/drives.rs's FILLED loop); `case` 1 grinds three
/// of the motor pulley's teeth off below its root, 150..195 degrees, inside the arc the belt wraps over the motion.
const BELT: &str = "(import \"std\")\n(t-span 0 2s)\n(param case 0)\n(def ca (sync-belt-center-distance 2 24 60 92))\n\
    (fn wedge (a b) (let ((p (deg->rad a)) (q (deg->rad b))) (max (- (* x (sin p)) (* y (cos p))) (- (* y (cos q)) (* x (sin q))))))\n\
    (fn pulley (n)\n  (min (extrude-z (gt-pulley-teeth-2d n 2 0) -3.5 3.5)\n\
    \x20      (move (cylinder-z (+ 1.2 (/ n pi)) 1) 0 0 4) (move (cylinder-z (+ 1.2 (/ n pi)) 1) 0 0 -4)))\n\
    (def ground (max (extrude-z (ring-2d 6 9) -3.5 3.5) (wedge 150 195)))\n\
    (body small (shape (if case (subtract (pulley 24) ground) (pulley 24))) (attr density 2.7g/cm3))\n\
    (body large (shape (pulley 60)) (attr density 2.7g/cm3))\n(def s (* 15 (/ t 1s)))\n\
    (assembly root\n  (instance motor small (at) (turn z (* (/ 180 pi) (/ s (/ 24 pi)))))\n  (instance driven large (at (move ca 0 0)))\n\
    \x20 (drive belt (timing-belt gt2-2mm 6) (pulley motor 24) (pulley driven 60) (teeth 92) (advance s) (attr density 1.31g/cm3)))\n";

#[test]
fn a_pulley_missing_teeth_does_not_hold_its_belt() {
    let s = Scratch::new("pulley-teeth");
    let m = s.model("belt.ink", BELT);
    let whole = drive_claims(&s, &[&m], "drive:root/belt/");
    assert!(["seats-motor", "support-motor", "seats-driven", "support-driven", "mesh-motor", "closure"].iter().all(|c| whole[*c] == "holds"), "{whole:?}");
    // The belt drawn round it still touches it at the teeth that are left: what fails is that its teeth repeat.
    let ground = drive_claims(&s, &[&m, "--param", "case=1"], "drive:root/belt/");
    assert!(ground["support-motor"] == "fails" && ground["seats-motor"] == "holds" && ground["support-driven"] == "holds", "{ground:?}");
}
