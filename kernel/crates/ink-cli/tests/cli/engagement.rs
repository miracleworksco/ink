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
/// of the motor pulley's teeth off below its root, 150..195 degrees, inside the arc the belt wraps over the motion;
/// 2 drills a set screw's hole that nicks one side of its first tooth.
const BELT: &str = "(import \"std\")\n(t-span 0 2s)\n(param case 0)\n(def ca (sync-belt-center-distance 2 24 60 92))\n\
    (fn wedge (a b) (let ((p (deg->rad a)) (q (deg->rad b))) (max (- (* x (sin p)) (* y (cos p))) (- (* y (cos q)) (* x (sin q))))))\n\
    (fn pulley (n)\n  (min (extrude-z (gt-pulley-teeth-2d n 2 0) -3.5 3.5)\n\
    \x20      (move (cylinder-z (+ 1.2 (/ n pi)) 1) 0 0 4) (move (cylinder-z (+ 1.2 (/ n pi)) 1) 0 0 -4)))\n\
    (def ground (max (extrude-z (ring-2d 6 9) -3.5 3.5) (wedge 150 195)))\n\
    (def screw (move (cylinder-x 0.15 20) 10 0.25 0))\n\
    (body small (shape (subtract (pulley 24) (nth (vec (move (sphere 1) 99 0 0) ground screw) case))) (attr density 2.7g/cm3))\n\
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
    // The belt is phased by a whole tooth, not by the nicked one, whose middle is off.
    let nicked = drive_claims(&s, &[&m, "--param", "case=2"], "drive:root/belt/");
    assert!(nicked["seats-motor"] == "holds" && nicked["seats-driven"] == "holds", "{nicked:?}");
}

#[test]
fn lead_counts_the_screw_once_even_when_its_nut_shares_the_record() {
    let s = Scratch::new("drive-lead");
    s.model("pair.json", r#"{"geometry":{"lead":8,"pitch":4,"starts":2}}"#);
    s.model(
        "pair.ink",
        r#"(import "std") (def spec (read-json "pair.json"))
        (body screw (shape (cylinder-z 4 20)))
        (body nut (shape (extrude-z (ring-2d 5 8) 0 8)))
        (assembly root (instance shaft screw) (instance carriage nut))"#,
    );
    let model = s.model(
        "drive.ink",
        r#"(import "std") (import "pair.ink" as p)
        (param advance 4)
        (assembly root (instance axis p.root)
            (relate axis axis/carriage (lambda (fa fb sa sb) (relation lead-screw (data lead advance)))))"#,
    );
    let wrong = s.ink(["check", &model, "--stage", "proof"]).any();
    assert_eq!(wrong["verdict"], "failed", "{wrong}");
    let detail = wrong["blockers"][0]["detail"].as_str().unwrap();
    assert!(["root/axis/shaft", "8 mm per turn", "4 mm per turn"].iter().all(|w| detail.contains(w)), "{detail}");
    let right = s.ink(["check", &model, "--stage", "proof", "--param", "advance=-8.000000000000004"]).any();
    assert_eq!(right["checks"]["load"]["verdict"], "passed", "{right}");
    assert!(!right["headline"].as_str().unwrap().contains("not looked at"), "a lead its record settles leaves nothing to say: {right}");
}

#[test]
fn coupling_bores_are_named_once_without_a_fit_verdict() {
    let s = Scratch::new("drive-bores");
    s.model("coupling/hub.json", r#"{"name":"Shaft Coupler","geometry":{"bore-radius":3.175}}"#);
    s.model(
        "coupling/hub.ink",
        r#"(import "std") (def spec (read-json "hub.json"))
        (body half (shape (extrude-z (ring-2d 3.175 6) 0 2)))
        (assembly root (instance a half) (instance b half (at (move 0 0 2))))"#,
    );
    let model = s.model(
        "drive.ink",
        r#"(import "std") (import "coupling/hub.ink" as c)
        (body shaft (shape (cylinder-z 3.175 10)))
        (assembly root (instance a shaft) (instance b shaft (at (move 0 0 60)))
            (instance hub c.root) (instance second c.root (at (move 0 0 60)))
            (relate a b (lambda (fa fb sa sb) (relation shaft-coupling))))"#,
    );
    let proof = s.ink(["check", &model, "--stage", "proof"]).any();
    assert_eq!(proof["verdict"], "passed", "{proof}");
    let questions: Vec<_> = proof["not_checked"].as_array().unwrap().iter().filter(|q| q["ask"].as_str().unwrap().contains("shaft couplings")).collect();
    assert_eq!(questions.len(), 1, "{proof}");
    let line = questions[0]["why_not"].as_str().unwrap();
    for path in ["root/hub", "root/second"] {
        assert_eq!(line.matches(path).count(), 1, "{line}");
        assert!(line.contains(&format!("{path} (6.35 mm and 6.35 mm)")), "{line}");
    }
    let open = "the fit of 1 shaft coupling";
    let strict = s.ink(["check", &model, "--stage", "proof", "--require-proven"]).any();
    for proof in [&proof, &strict] {
        assert!(proof["verdict"] == "passed" && proof["headline"] == format!("passed what was asked; not looked at: {open}"), "{proof}");
    }
    let two = s.model("two.ink", &format!("{} (assembly bare (instance shaft shaft))", std::fs::read_to_string(&model).unwrap()));
    let covered = |target: &str| s.ink(["check", &two, "--stage", "proof", "--target", target]).any()["covered"].clone();
    let (drive, bare) = (covered("root"), covered("bare"));
    assert!(drive["nothing_open_in_it"] == false && drive["note"].as_str().unwrap().contains(open), "{drive}");
    assert_eq!(bare["nothing_open_in_it"], true, "{bare}");
}

/// A drive built of the user's own parts carries no record to compare: the proof asks for the comparison and guesses no size.
#[test]
fn a_drive_of_unrecorded_parts_is_named_as_not_compared() {
    let s = Scratch::new("drive-unrecorded");
    let model = s.model(
        "drive.ink",
        r#"(import "std")
        (body rod (shape (cylinder-z 4 40)))
        (body block (shape (extrude-z (ring-2d 5 8) 0 8)))
        (body sleeve (shape (extrude-z (ring-2d 4 8) 0 20)))
        (assembly root
            (instance motor rod (at (move 0 0 -40))) (instance joint sleeve (at (move 0 0 -10))) (instance screw rod) (instance nut block (at (move 0 0 20)))
            (relate motor screw (lambda (fa fb sa sb) (relation shaft-coupling)))
            (relate screw nut (lambda (fa fb sa sb) (relation lead-screw (data lead 8)))))"#,
    );
    let proof = s.ink(["check", &model, "--stage", "proof"]).any();
    let said = |ask: &str| {
        let rows: Vec<_> = proof["not_checked"].as_array().unwrap().iter().filter(|q| q["ask"].as_str().unwrap().contains(ask)).collect();
        assert_eq!(rows.len(), 1, "{ask}: {proof}");
        rows[0]["why_not"].as_str().unwrap().to_owned()
    };
    let lead = said("screw lead");
    assert!(["root/screw", "root/nut", "the 8 mm per turn", "compared with nothing"].iter().all(|w| lead.contains(w)), "{lead}");
    let fit = said("shaft couplings");
    assert!(fit.contains("root/motor to root/screw") && fit.contains("No coupling with recorded bores was found"), "{fit}");
    assert!(proof["checks"]["load"]["drive_fit"].is_null(), "{proof}");
    let line = proof["coverage_line"].as_str().unwrap();
    assert!(line.contains("1 screw lead, 1 coupling link"), "{line}");
    assert_eq!(proof["headline"], "incomplete; not looked at: the lead of 1 screw drive, the fit of 1 shaft coupling", "{proof}");
    let source = std::fs::read_to_string(&model).unwrap();
    let unstated = s.model("unstated.ink", &source.replace("(relation lead-screw (data lead 8))", "(relation lead-screw)"));
    let proof = s.ink(["check", &unstated, "--stage", "proof"]).any();
    assert!(proof["not_checked"].to_string().contains("The drive from root/screw to root/nut states no lead"), "{proof}");
}

/// Every top-level assembly a proof covers has its drives compared, whether or not one is called root.
#[test]
fn a_wrong_lead_fails_in_whichever_assembly_it_stands() {
    let s = Scratch::new("drive-tops");
    s.model("screw.json", r#"{"geometry":{"lead":4}}"#);
    s.model(
        "screw.ink",
        r#"(import "std") (def spec (read-json "screw.json"))
        (body screw (shape (cylinder-z 4 40))) (body nut (shape (extrude-z (ring-2d 5 8) 0 8)))"#,
    );
    let drive = |name: &str, lead: u32| {
        format!("(assembly {name} (instance s p.screw) (instance n p.nut (at (move 0 0 20))) (relate s n (lambda (fa fb sa sb) (relation lead-screw (data lead {lead})))))")
    };
    for (file, main) in [("mixed", "root"), ("separate", "first")] {
        let m = s.model(&format!("{file}.ink"), &format!(r#"(import "std") (import "screw.ink" as p) {} {}"#, drive(main, 4), drive("second", 8)));
        let wrong = |more: &[&str]| {
            let proof = s.ink([&["check", &m, "--stage", "proof"], more].concat()).any();
            proof["checks"]["load"]["drive_fit"].as_array().map_or(0, Vec::len)
        };
        assert_eq!((wrong(&[]), wrong(&["--target", "second"]), wrong(&["--target", main])), (1, 1, 0), "{file}");
    }
}

#[test]
fn screw_motion() {
    let s = Scratch::new("screw-motion");
    let m = s.model(
        "motion.ink",
        r#"(import "std")
        (t-span 0 1s)
        (param rate -360)
        (def u (/ t 1s))
        (body rod (shape (cylinder-z 4 40)))
        (body socket (shape (extrude-z (ring-2d 5 8) 0 8)))
        (assembly root
          (instance a rod (at) (turn z (* rate u)))
          (instance b socket (at (move 0 0 (+ 10 (* 4 u)))))
          (relate a b (lambda (fa fb sa sb) (relation lead-screw (data lead -4)))))"#,
    );
    for rate in [0, 360, -180, -360] {
        let d = s.ink(["require", &m, "--param", &format!("rate={rate}")]).any();
        let q = d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "relate:root/a~b/screw-slip").unwrap();
        assert_eq!(q["status"], if rate == -360 { "holds" } else { "fails" }, "{d}");
    }
}

#[test]
fn integral_screw_without_a_declared_pair_leaves_motion_open() {
    let s = Scratch::new("integral-screw");
    for (name, style, rotor) in [("fixed", 1, ""), ("split", 1, "(instance spindle shaft (at (move -169 17 66)) (turn z (* -360 (/ lift 4))))"), ("plain", 0, "")] {
        s.model(&format!("{name}.json"), &format!(r#"{{"family":"nema-stepper","geometry":{{"shaft-style":{style},"screw-lead":4}}}}"#));
        let m = s.model(
            &format!("{name}.ink"),
            &format!(
                r#"(import "std")
          (param lift 39)
          (def beam-z (+ 103 lift))
          (def record (read-json "{name}.json"))
          (body actuator (shape (min (extrude-z (rect-2d 40 40) -40 0) (cylinder-z 4 {length}))) (attr spec record))
          (body shaft (shape (cylinder-z 4 300)))
          (body socket (shape (cylinder-z 9 10)) (attr status "concept"))
          (assembly root
            (instance drive actuator (at (move -169 17 66)))
            {rotor}
            (instance block socket (at (move -169 17 (+ beam-z 12)))))"#,
                length = if rotor.is_empty() { 300 } else { 1 }
            ),
        );
        let proof = s.ink(["check", &m, "--stage", "proof"]).any();
        let open = proof["not_checked"].as_array().unwrap().iter().any(|q| q["why_not"].as_str().is_some_and(|w| w.contains("root/drive") && w.contains("no declared lead-screw")));
        assert_eq!(open, style == 1, "{proof}");
        assert_eq!(proof["headline"].as_str().unwrap().contains("motion of 1 screw drive"), style == 1, "{proof}");
    }
}

#[test]
fn screw_motion_reads_only_the_relative_drive_coordinates() {
    let s = Scratch::new("screw-coordinates");
    for (name, mount, travel, why) in [
        ("literal", "0", "10", "no relative screw motion"),
        ("shared", "mount", "10", "no relative screw motion"),
        ("riding", "u", "10", "no relative screw motion"),
        ("pose", "mount", "lift", "no relative screw motion"),
        ("solved", "mount", r#"(estimate-when 10 (< u 2) "travel unknown")"#, "time-dependent solve"),
    ] {
        let file = s.model(
            &format!("{name}.ink"),
            &format!(
                r#"(import "std")
        (param lift 10) (param mount 5) (param trim 2)
        (t-span 0 1s) (def u (/ t 1s))
        (body rod (shape (cylinder-z 1 20)))
        (assembly slider (instance block rod (at (move 30 0 trim))))
        (assembly root
          (instance a rod (at (move 0 0 {mount})))
          (instance b slider (at (move u 0 (+ {mount} {travel}))))
          (relate a b (lambda (fa fb sa sb) (relation lead-screw (data lead -4)))))"#
            ),
        );
        let proof = s.ink(["check", &file, "--stage", "proof"]).any();
        assert_eq!(proof["execution_status"], "complete", "{proof}");
        let report = proof["checks"]["requirements"]["open"].to_string();
        assert_eq!(proof["verdict"], "incomplete", "{proof}");
        assert!(report.contains("screw-slip"), "{proof}");
        assert!(report.contains(why), "{proof}");
    }
}

#[test]
fn a_split_motor_has_one_screw_and_only_the_selected_build_needs_a_drive() {
    let s = Scratch::new("split-motor");
    s.model("part.json", r#"{"family":"nema-stepper","geometry":{"shaft-style":1,"screw-lead":4}}"#);
    s.model("track.json", r#"{"geometry":{"lead":8}}"#);
    s.model("track.ink", r#"(import "std") (def spec (read-json "track.json")) (body screw (shape (cylinder-z 2 60)))"#);
    let file = s.model(
        "machine.ink",
        r#"(import "std") (import "track.ink" as p)
        (def record (read-json "part.json"))
        (param advance -4)
        (body base (shape (move (box 20 20 20) 0 0 -12)) (attr spec record) (frame mount (at)))
        (body output (shape (cylinder-z 2 60)) (attr spec record))
        (body follower (shape (extrude-z (ring-2d 3 6) 0 5)))
        (t-span 0 1s)
        (assembly root (instance a base) (instance b output (at) (turn z (* -360 (/ t 1s))))
          (instance c follower (at (move 0 0 (+ 10 (* 4 (/ t 1s))))))
          (relate b c (lambda (fa fb sa sb) (relation lead-screw (data lead advance)))))
        (assembly product (instance a base) (instance b output))
        (assembly spare (instance a base) (instance b output (at (move 0 0 1))) (instance c p.screw (at (move 40 0 0))))"#,
    );
    let proof = |args: &[&str]| s.ink([&["check", &file, "--stage", "proof"], args].concat()).any();
    let right = proof(&[]);
    assert_eq!(right["checks"]["load"]["verdict"], "passed", "{right}");
    assert!(!right["not_checked"].to_string().contains("lead-screw") && !right["blockers"].to_string().contains("screw-slip"), "{right}");
    let wrong = proof(&["--param", "advance=-8"]);
    assert!(wrong["checks"]["load"]["drive_fit"].to_string().contains("root/b advances 4 mm per turn"), "{wrong}");
    let spare = proof(&["--target", "spare"]);
    let open = spare["not_checked"].to_string();
    assert_eq!(open.matches("no declared lead-screw").count(), 2, "{spare}");
    assert!(open.contains("spare/b") && open.contains("spare/c"), "{spare}");
}
