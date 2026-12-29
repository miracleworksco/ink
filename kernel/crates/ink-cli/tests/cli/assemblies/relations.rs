use super::*;

fn failed(s: &Scratch, args: &[&str]) -> Vec<String> {
    short(s, args).into_iter().filter(|(_, v)| v != "holds").map(|(k, _)| k).collect()
}

const GEARS: &str = "(import \"std\")\n(param gap 0)\n(param lift 0)\n(param tilt 0)\n(param hub 4)\n(param turn 0)\n(param phase 0)\n\
    (fn gear (n mo h) (subtract (extrude-z (involute-gear-2d n mo 20 0.1) 0 h) (cylinder-z 2 20)))\n\
    (body pinion (shape (min (gear 15 1 8) (cylinder-z hub 30))))\n(body wheel (shape (gear 45 1 8)))\n\
    (assembly root (instance p pinion (at (rot-z turn)))\n\
    \x20 (instance w wheel (at (rot-z (+ phase (mesh-turn 15 45 0 turn))) (rot-y tilt) (move (+ gap (mesh-distance 15 45 1)) 0 lift)))";

fn related() -> String {
    format!("{GEARS}\n  (relate p w (gear-mesh 15 45 1 20 0.2)))\n")
}

#[test]
fn a_related_gear_pairs_teeth_are_checked_not_zoned() {
    let s = sc("mesh");
    let m = s.model("mesh.ink", &related());
    let d = run(&s, &["interfere", &m, "--param", "turn=7"]);
    let p = &d["pairs"][0];
    let rel = &p["relations"][0];
    assert!(
        d["overlapping_pairs"] == 0
            && rel["kind"] == "gear-mesh"
            && rel.get("skipped").is_none()
            && nums(&rel["data"]["teeth"]) == [15.0, 45.0]
            && p.get("contact_zones").is_none(),
        "{}",
        pretty(&d["pairs"])
    );
    for extra in [&["--param", "phase=4"][..], &["--param", "hub=9"]] {
        let mut a = vec!["interfere", m.as_str(), "--param", "turn=7"];
        a.extend_from_slice(extra);
        let d = run(&s, &a);
        assert!(d["overlapping_pairs"] == 1 && verdict(&d["pairs"][0]) == "fails", "{extra:?}: {}", pretty(&d["pairs"]));
    }
    let free = s.model("mesh-free.ink", &format!("{GEARS})\n"));
    let d: Vec<Value> = [&[][..], &["--param", "phase=4"]]
        .iter()
        .map(|p| {
            let mut a = vec!["interfere", free.as_str(), "--param", "turn=7"];
            a.extend_from_slice(p);
            run(&s, &a)["overlapping_pairs"].clone()
        })
        .collect();
    assert_eq!(d, [0, 1]);
}

#[test]
fn gear_mesh_claims_fail_too_close_tilted_or_past_tip_clearance() {
    let s = sc("mesh-claims");
    let m = s.model("mesh-claims.ink", &related());
    let r = short(&s, &[&m]);
    assert!(r.len() == 3 && r.values().all(|v| v == "holds"), "{r:?}");
    assert_eq!(failed(&s, &[&m, "--param", "gap=-0.6"]), ["centre-distance"], "0.6 mm too close");
    assert_eq!(failed(&s, &[&m, "--param", "tilt=1"]), ["parallel-axes"], "tilted 1 degree, past what the backlash allows");
    let plain = s.model("mesh-plain.ink", &format!("{GEARS}\n  (relate p w (gear-mesh 15 45 1)))\n"));
    let r: Vec<String> = ["0", "0.2", "-0.2", "0.3"].iter().map(|g| short(&s, &[&plain, "--param", &format!("gap={g}")])["centre-distance"].clone()).collect();
    assert_eq!(r, ["holds", "holds", "holds", "fails"]);
}

#[test]
fn a_planetary_stage_is_related_by_gear_mesh_over_the_motion_ring_included() {
    let s = sc("planetary");
    let m = s.model(
        "planetary.ink",
        "(import \"std\")\n(param fall 0)\n(t-span 0 1s)\n\
         (fn gear (n) (subtract (extrude-z (involute-gear-2d n 1 20 0.1) 0 8) (cylinder-z 2 20)))\n\
         (body sun (shape (gear 12)))\n(body planet (shape (gear 12)))\n(body carrier (shape (extrude-z (circle-2d 16) -4 -1)))\n\
         (body ring (shape (max (extrude-z (involute-gear-2d -36 1 20 0.1) 0 8) (cylinder-z 22 20))))\n\
         (def c (* 360 (/ t 1s)))\n(def s (* 4 c))\n(def rp (* (mesh-distance 12 12 1) (- 1 (* fall (/ t 1s)))))\n\
         (assembly root (instance carrier carrier (at (rot-z c))) (instance sun sun (at (rot-z s))) (instance ring ring)\n\
         \x20 (for i (range 3)\n\
         \x20   (instance p$i planet (at (rot-z (- (mesh-turn 12 12 (+ c (* 120 i)) s) (+ c (* 120 i)))) (move rp 0 0) (rot-z (+ c (* 120 i)))))\n\
         \x20   (relate sun p$i (gear-mesh 12 12 1 20 0.1))\n\
         \x20   (relate p$i ring (gear-mesh 12 -36 1 20 0.1))))\n",
    );
    let d = run(&s, &["require", &m]);
    let held = d["requirements"].as_array().unwrap().iter().filter(|a| a["status"] == "holds" && a["name"].as_str().unwrap().starts_with("relate:root/")).count();
    assert!(d["all_proven"] == true && held == 18, "{}", pretty(&d));
    let e = refused(&s, &["require", &m, "--param", "fall=2"]);
    assert!(msg(&e).contains("(unit across)") && msg(&e).contains("zero length at t = 0.5"), "{}", pretty(&e));
    let pr = s.model(
        "planet-ring.ink",
        "(import \"std\")\n(param a 0)\n(param off 0)\n\
         (body ring (shape (max (extrude-z (involute-gear-2d -36 1 20 0.1) 0 8) (cylinder-z 22 20))))\n\
         (body planet (shape (extrude-z (involute-gear-2d 12 1 20 0.1) 0 8)))\n\
         (assembly root (instance p planet (at (rot-z a)))\n\
         \x20 (instance r ring (at (rot-z (+ off (mesh-turn 12 -36 30 a))) (move (mesh-distance 12 -36 1) 0 0) (rot-z 30))))\n",
    );
    let o: Vec<Value> = [["a=0", "off=0"], ["a=7", "off=0"], ["a=7", "off=5"]]
        .iter()
        .map(|p| run(&s, &["interfere", &pr, "--param", p[0], "--param", p[1]])["overlapping_pairs"].clone())
        .collect();
    assert_eq!(o, [0, 0, 1]);
}

#[test]
fn assemblies_built_with_different_relations_are_built_apart() {
    let s = sc("relation-cache");
    let m = s.model(
        "relation-cache.ink",
        "(import \"std\")\n(body block (shape (box 1 1 1)))\n(fn rule (v) (relation check (claim c v 0 0)))\n\
         (assembly (pair (r (rule 0))) (instance a block) (instance b block) (relate a b (lambda (fa fb sa sb) r)))\n\
         (assembly root (instance good (pair (rule 0))) (instance bad (pair (rule 1))))\n",
    );
    let d = run(&s, &["require", &m]);
    let bad = d["requirements"].as_array().unwrap().iter().find(|a| a["name"].as_str().unwrap().ends_with("bad/a~b/c"));
    assert!(bad.is_some_and(|a| a["status"] == "fails"), "{}", pretty(&d["requirements"]));
}

#[test]
fn a_gear_mesh_holds_each_gear_to_the_numbers_its_body_declares() {
    let s = sc("mesh-declared");
    let m = |attrs: (&str, &str), kind: &str| {
        format!(
            "(import \"std\")\n(param mb 1)\n(fn gear (n) (extrude-z (involute-gear-2d n 1 20 0.1) 0 8))\n\
             (body a (shape (gear 20)){})\n(body b (shape (gear 40)){})\n\
             (assembly root (instance a a) (instance b b (at (rot-z (mesh-turn 20 40 0 0)) (move 30 0 0))) (relate a b {kind}))\n",
            attrs.0, attrs.1
        )
    };
    let claim = |d: &Value, n: &str| d["requirements"].as_array().unwrap().iter().find(|a| a["name"] == format!("relate:root/a~b/{n}")).cloned();
    let declared = (" (attr gear (vec 20 1 20))", " (attr gear (vec 40 mb 20))");
    let wrong = s.model("wrong.ink", &m(declared, "(gear-mesh 10 20 2 20 0.2)"));
    let d = run(&s, &["require", &wrong]);
    assert_eq!(failed(&s, &[&wrong]), ["a-module", "a-teeth", "b-module", "b-teeth"]);
    let at = claim(&d, "a-teeth").unwrap();
    assert!(f(&at["terms"]["a-teeth"]) == 20.0 && f(&at["terms"]["lo"]) == 10.0, "{}", pretty(&at));
    let right = s.model("right.ink", &m(declared, "(gear-mesh 20 40 1 20 0.2)"));
    assert_eq!(failed(&s, &[&right]), Vec::<String>::new());
    assert_eq!(failed(&s, &[&right, "--param", "mb=1.5"]), ["b-module"]);
    for (attr, says) in [
        (" (attr gears (vec (vec 27 1 20) (vec 40 1 20)))", "'gears' is not how this end declares"),
        (" (attr centre-teeth 30)", "'centre-teeth' is not how this end declares"),
        (" (attr gear (vec 40 1 20)) (attr teeth 40)", "'teeth' is not how this end declares"),
        (" (attr gear (vec (vec 40 999 20) 1 20))", "a gear declares (vec teeth module pressure-angle)"),
        (" (attr gear (vec 40 1))", "a gear declares (vec teeth module pressure-angle)"),
        (" (attr gear (vec))", "a gear declares (vec teeth module pressure-angle)"),
        (" (attr gear (vec (vec 40) 1 20))", "expected a field (number expression), got a vec"),
        (" (attr rack (vec 1 20))", "'rack' is not how this end declares"),
    ] {
        let e = refused(&s, &["require", &s.model("odd.ink", &m((" (attr gear (vec 20 1 20))", attr), "(gear-mesh 20 40 1 20 0.2)"))]);
        assert!(msg(&e).contains(says), "{attr}: {}", pretty(&e));
    }
    for (kind, says) in [("(gear-mesh -36 -12 1 20 0.2)", "two rings do not mesh"), ("(gear-mesh 40 -20 1 20 0.2)", "a ring meshes only a pinion of fewer teeth")] {
        let e = refused(&s, &["require", &s.model("rings.ink", &m(("", ""), kind))]);
        assert!(msg(&e).contains(says), "{kind}: {}", pretty(&e));
    }
    let compound = |end: &str| {
        format!(
            "(import \"std\")\n(fn gear (n z0) (extrude-z (involute-gear-2d n 1 20 0.1) z0 (+ z0 8)))\n\
             (body a (shape (gear 40 0)) (attr gear (vec 40 1 20)))\n\
             (body small (shape (gear 20 0)) (attr gear (vec 20 1 20)))\n(body big (shape (gear 40 10)) (attr gear (vec (vec 40 42) 1 20)))\n\
             (assembly compound (instance s small) (instance g big))\n\
             (assembly root (instance a a) (instance b compound (at (rot-z (mesh-turn 40 20 0 0)) (move 30 0 0))) (relate a {end} (gear-mesh 40 20 1 20 0.2)))\n"
        )
    };
    let e = refused(&s, &["require", &s.model("compound.ink", &compound("b"))]);
    assert!(msg(&e).contains("'b' is an assembly, and a relation reading its ends' attributes relates bodies: relate the one meshing by its path"), "{}", pretty(&e));
    assert_eq!(failed(&s, &[&s.model("compound-s.ink", &compound("b/s"))]), Vec::<String>::new());
    let bare = s.model("bare.ink", &m(("", ""), "(gear-mesh 10 20 2 20 0.2)"));
    let r = short(&s, &[&bare]);
    assert!(r.len() == 3 && r.values().all(|v| v == "holds"), "nothing declared, nothing checked of the teeth: {r:?}");
    let ranged = s.model("ranged.ink", &m(declared, "(gear-mesh 20 40 1 20 0.2)").replace("(param mb 1)", "(param mb 1 (tol -0.1 0.1))"));
    let d = run(&s, &["require", &ranged]);
    let bm = claim(&d, "b-module").unwrap();
    assert!(bm["status"] == "unknown" && bm.to_string().contains("ranged mb as one number"), "{}", pretty(&bm));
    let e = refused(&s, &["require", &s.model("field.ink", &m((" (attr module (+ x 1))", ""), "(gear-mesh 20 40 1 20 0.2)"))]);
    assert!(msg(&e).contains("attribute 'module' is no number a relation's kind can read: a field of x y z"), "{}", pretty(&e));
    let painted = s.model("painted.ink", &m((" (attr color (vec (+ 0.5 (* 0.001 x)) 0.5 0.5))", ""), "(gear-mesh 20 40 1 20 0.2)"));
    let r = short(&s, &[&painted]);
    assert!(r.len() == 3 && r.values().all(|v| v == "holds"), "{r:?}");
}

#[test]
fn a_gear_on_a_datum_turned_half_round_has_exactly_parallel_axes() {
    let s = sc("mesh-flipped");
    let m = s.model(
        "mesh-flipped.ink",
        "(import \"std\")\n(fn gear (n h) (subtract (extrude-z (involute-gear-2d n 1 20 0.1) 0 h) (cylinder-z 2 20)))\n\
        (body pinion (shape (gear 15 8)) (frame top (at (move 0 0 8))))\n(body wheel (shape (gear 45 8)))\n\
        (body datum (shape (box 4 4 2)) (frame under (at (rot-x 180) (move 0 0 -1))))\n\
        (assembly root (instance d datum (at (move 0 0 9))) (instance p pinion (frame-of d under) top)\n\
        \x20 (instance w wheel (at (rot-z (mesh-turn 15 45 0 0)) (move (mesh-distance 15 45 1) 0 0)))\n\
        \x20 (relate p w (gear-mesh 15 45 1 20 0)))\n",
    );
    let r = short(&s, &[&m]);
    assert_eq!(r.get("parallel-axes").map(String::as_str), Some("holds"), "{r:?}");
}

#[test]
fn check_lists_a_relation_and_refuses_clauses_and_zones_it_cannot_take() {
    let s = sc("relate");
    let a = &run(&s, &["check", &s.model("mesh-check.ink", &related())])["assemblies"][0]["relations"][0];
    assert!(
        strs(&a["pair"]) == ["p", "w"]
            && a["kind"] == "gear-mesh"
            && f(&a["data"]["module"]) == 1.0
            && strs(&a["claims"]) == ["relate:root/p~w/centre-distance", "relate:root/p~w/parallel-axes", "relate:root/p~w/faces-meet"],
        "{}",
        pretty(a)
    );
    let e = refused(
        &s,
        &[
            "check",
            &s.model(
                "relate-probe.ink",
                "(import \"std\")\n(body cube (shape (box 2 2 2)))\n(assembly root (instance a cube) (instance b cube (at (move 5 0 0)))\n\
        \x20 (relate a b (lambda (fa fb sa sb) (relation probed (material inside a 0 0 0)))))\n",
            ),
        ],
    );
    assert!(msg(&e).contains("bad relation clause") && !e["error"].to_string().contains("(material"), "{}", pretty(&e));
    let e = refused(
        &s,
        &[
            "interfere",
            &s.model(
                "relate-open.ink",
                "(import \"std\")\n(body b (shape (box 1 1 1)))\n(assembly root (instance a b) (instance b b)\n\
        \x20 (relate a b (lambda (fa fb sa sb) (relation open (zone \"all\" -1 -1)))))\n",
            ),
        ],
    );
    assert!(msg(&e).contains("not proven bounded"), "a relation's zone, as a contact's: {}", pretty(&e));
    let d = run(
        &s,
        &[
            "check",
            &s.model(
                "relate-empty.ink",
                "(import \"std\")\n(assembly empty)\n(body cube (shape (box 1 1 1)))\n\
        (assembly root (instance e empty) (instance c cube) (relate e c (lambda (fa fb sa sb) (relation empty))))\n",
            ),
        ],
    );
    assert!(d["assemblies"][1]["relations"][0]["kind"] == "empty", "{}", pretty(&d["assemblies"]));
}

const APART: &str = "(import \"std\")\n\
    (fn gear (n) (subtract (extrude-z (involute-gear-2d n 1 20 0.0851) 0 8) (cylinder-z 2 20)))\n\
    (body pinion (shape (gear 15)))\n(body wheel (shape (gear 45)))\n\
    (assembly root (instance p pinion)\n  (instance w wheel (at (rot-z (mesh-turn 15 45 0 0)) (move (mesh-distance 15 45 1) 0 0)))";

#[test]
fn a_mesh_holds_its_gears_whatever_their_backlash() {
    let s = sc("mesh-apart");
    let held = s.model("mesh-held.ink", &format!("{APART}\n  (relate p w (gear-mesh 15 45 1 20 0.1702)))\n"));
    let r = short(&s, &[&held]);
    assert!(!r.is_empty() && r.values().all(|v| v == "holds"), "{r:?}");
}

const TURNED: &str = "(import \"std\")\n(fn gear (n) (subtract (extrude-z (involute-gear-2d n 1 20 0.1) 0 8) (cylinder-z 2 20)))\n\
    (body pinion (shape (gear 15)))\n(body wheel (shape (place (gear 45) (at (rot-y 90)))))\n\
    (assembly root (instance p pinion)\n\
    \x20 (instance w wheel (at (rot-y -90) (rot-z (mesh-turn 15 45 0 0)) (move (mesh-distance 15 45 1) 0 0)))\n";

fn all_hold() -> BTreeMap<String, String> {
    map([("centre-distance", "holds"), ("faces-meet", "holds"), ("parallel-axes", "holds")])
}

#[test]
fn a_gear_whose_axis_is_not_its_z_is_related_at_a_frame_on_its_axis() {
    let s = sc("mesh-framed");
    let r = short(&s, &[&s.model("mesh-framed.ink", &format!("{TURNED}  (relate p (w (at (rot-y 90))) (gear-mesh 15 45 1 20 0.2)))\n"))]);
    assert_eq!(r, all_hold(), "at (PATH FRAME)");
    let r = short(&s, &[&s.model("mesh-unframed.ink", &format!("{TURNED}  (relate p w (gear-mesh 15 45 1 20 0.2)))\n"))]);
    assert_eq!(r["parallel-axes"], "fails", "at its own frame its z is not its axis: {r:?}");
    let e = refused(&s, &["check", &s.model("mesh-end.ink", &format!("{TURNED}  (relate p (w (at) 2) (gear-mesh 15 45 1)))\n"))]);
    assert!(msg(&e).contains("(PATH FRAME)"), "an end neither a path nor (PATH FRAME): {}", pretty(&e));
}

#[test]
fn a_bevel_pairs_claims_fail_pushed_aside_tilted_or_slid_and_its_teeth_are_checked() {
    let s = sc("bevel");
    let bevel = "(import \"std\")\n(param push 0)\n(param side 0)\n(param tilt 0)\n(param slide 0)\n\
        (fn bevel (n d) (max (straight-bevel-gear n 1.5 20 0 (rad->deg d) 25.576 35.576) (- (len3 x y z) 40)))\n\
        (body pinion (shape (bevel 15 (atan2 15 45))))\n(body wheel (shape (bevel 45 (atan2 45 15))))\n\
        (assembly root (instance p pinion (at (move (* slide (sin (atan2 15 45))) 0 (+ push (* slide (cos (atan2 15 45)))))))\n\
        \x20 (instance w wheel (at (rot-y (+ 90 tilt)) (move 0 side 0)))\n\
        \x20 (relate p w (bevel-mesh 15 45 1.5 10 20 0.1)))\n";
    let b = s.model("bevel.ink", bevel);
    let r: Vec<Vec<String>> = [&[][..], &["--param", "push=0.1"], &["--param", "push=1"], &["--param", "side=0.5"], &["--param", "tilt=1"], &["--param", "slide=30"]]
        .iter()
        .map(|p| failed(&s, &[&[b.as_str()][..], *p].concat()))
        .collect();
    let want: [&[&str]; 6] = [&[], &[], &["apexes", "pitch-cones"], &["apexes"], &["pitch-cones", "square-axes"], &["apexes"]];
    assert!(r.iter().zip(want).all(|(x, y)| x == y), "{r:?}");
    let e = refused(&s, &["check", &s.model("bevel-centre.ink", &bevel.replace("(bevel-mesh 15 45", "(bevel-mesh (vec 15 16) 45"))]);
    assert!(msg(&e).contains("plain tooth counts"), "(vec teeth centre-teeth): {}", pretty(&e));
    let d = run(&s, &["interfere", &b]);
    assert!(verdict(&d["pairs"][0]) == "holds" && d["pairs"][0]["relations"][0].get("skipped").is_none(), "teeth checked, no zone: {}", pretty(&d["pairs"]));
    let a = &run(&s, &["check", &b])["assemblies"][0]["relations"][0];
    assert!(a["kind"] == "bevel-mesh" && f(&a["data"]["ratio"]) == 3.0 && (f(&a["data"]["pitch-angles"][0]) - 18.43494882).abs() < 1e-6, "{}", pretty(a));
}

#[test]
fn a_pinion_on_std_s_rack_meshes_and_fails_lifted_past_the_end_or_beside() {
    let s = sc("rack");
    let rk = s.model(
        "rack.ink",
        "(import \"std\")\n(param lift 0)\n(param slide 0)\n(param across 0)\n\
        (body pinion (shape (subtract (extrude-z (involute-gear-2d 20 1 20 0.05) 0 8) (cylinder-z 2 20))))\n\
        (body rack (shape (max (extrude-z (involute-rack-2d 1 20 0.05) 0 8) (slab-x -40 40) (- -4 y))))\n\
        (assembly root (instance p pinion (at (rot-z 9) (move slide (+ 10 lift) across))) (instance r rack)\n\
        \x20 (relate p r (rack-mesh 20 1 20 0.1)))\n",
    );
    let r: Vec<Vec<String>> =
        [&[][..], &["--param", "lift=0.3"], &["--param", "slide=200"], &["--param", "across=10"]].iter().map(|p| failed(&s, &[&[rk.as_str()][..], *p].concat())).collect();
    let want: [&[&str]; 4] = [&[], &["pitch-line"], &["faces-meet"], &["faces-meet"]];
    assert!(r.iter().zip(want).all(|(x, y)| x == y), "{r:?}");
    let d = run(&s, &["interfere", &rk]);
    let a = &run(&s, &["check", &rk])["assemblies"][0]["relations"][0];
    assert!(verdict(&d["pairs"][0]) == "holds" && (f(&a["data"]["lead"]) - std::f64::consts::PI * 20.0).abs() < 1e-6, "{}\n{}", pretty(&d["pairs"]), pretty(a));
    let text = std::fs::read_to_string(&rk).unwrap();
    let declared = |pa: &str| text.replace("(- -4 y))))", &format!("(- -4 y))) (attr rack (vec 1 {pa})))"));
    assert_eq!(failed(&s, &[&s.model("rack-20.ink", &declared("20"))]), Vec::<String>::new());
    assert_eq!(failed(&s, &[&s.model("rack-25.ink", &declared("25"))]), ["b-pressure-angle"]);
    let racks = "(body rack (shape (shape-of rack1)) (attr rack (vec 1 20)))\n(assembly racks (instance a rack) (instance b rack (at (move 0 -20 0))))\n(assembly root";
    let two = text.replace("(body rack ", "(body rack1 ").replace("(instance r rack)", "(instance r racks)").replace("(assembly root", racks);
    let e = refused(&s, &["require", &s.model("rack-two.ink", &two)]);
    assert!(msg(&e).contains("'r' is an assembly"), "{}", pretty(&e));
    let e = refused(&s, &["require", &s.model("rack-gear.ink", &text.replace("(- -4 y))))", "(- -4 y))) (attr gear (vec 20 1 20)))"))]);
    assert!(msg(&e).contains("'gear' is not how this end declares"), "{}", pretty(&e));
}

/// A gripper's jaw (dogfood round 3D): a plate, a riser and a finger, with a module 1 rack cut along its edge over
/// x0..20. The jaw slides 14 mm over the motion under a 20 tooth pinion: its pitch point runs from 14 to 0 along the
/// rack. The finger lies in the band where the pinion's teeth work, so the jaw's material spans x -24..20 whatever
/// teeth it has.
const JAW: &str = "(import \"std\")\n(param x0 8)\n(t-span 0 1s)\n\
    (body pinion (shape (subtract (extrude-z (involute-gear-2d 20 1 20 0.05) 0 8) (cylinder-z 2 20))))\n\
    (body jaw (shape (min (box-bounds -18 18 -26 -2 0 5) (max (involute-rack-2d 1 20 0.05) (slab-y -5 2) (slab-x x0 20) (slab-z 0 11))\n\
    \x20 (box-bounds -24 -18 -10 -2 0 47) (box-bounds -24 -18 -2 22 14 47))))\n\
    (assembly root (instance p pinion (at (rot-z 9) (move 0 10 0))) (instance j jaw (at (move -14 0 0)) (slide x (* 14 (/ t 1s))))\n\
    \x20 (relate p j (rack-mesh 20 1 20 0.1)))\n";

#[test]
fn a_rack_cut_into_a_larger_part_is_measured_by_its_teeth() {
    let s = sc("rack-jaw");
    let m = s.model("jaw.ink", JAW);
    // Teeth over 8..20: the pinion leaves them after about 5 of the 14 mm, though the jaw's material runs on to -24.
    let d = run(&s, &["require", &m]);
    let fm = d["requirements"].as_array().unwrap().iter().find(|x| x["name"].as_str().unwrap().ends_with("faces-meet")).unwrap();
    assert!(fm["status"] == "fails" && f(&fm["t"]) > 0.3 && f(&fm["t"]) < 1.0, "{}", pretty(fm));
    assert_eq!(failed(&s, &[&m]), ["faces-meet"]);
    // Teeth over -20..20: the pitch point stays on them all the way.
    assert_eq!(failed(&s, &[&m, "--param", "x0=-20"]), Vec::<String>::new());
}

#[test]
fn a_toothless_block_is_no_rack() {
    let s = sc("rack-block");
    let block = JAW.replace("(min (box-bounds -18 18 -26 -2 0 5) (max (involute-rack-2d 1 20 0.05)", "(min (box-bounds -18 18 -26 -2 0 5) (max (- y 1)");
    let e = refused(&s, &["require", &s.model("block.ink", &block)]);
    assert!(msg(&e).contains("has no teeth of this module"), "{}", pretty(&e));
}

/// A 20 mm carriage on a 50 mm rail along x, placed at its middle and slid s along it.
const RAIL: &str = "(import \"std\")\n(param s 0)\n(param turn 0)\n(t-span 0 1s)\n\
    (body rail (shape (box-bounds 0 50 -5 5 0 8)))\n(body car (shape (box-bounds -10 10 -8 8 0 6)))\n\
    (assembly root (instance r rail) (instance c car (at (rot-z turn) (move 25 0 8)) (slide x s))\n  (relate c r (rail-guide)))\n";

#[test]
fn a_carriage_stays_on_its_rail_or_fails_on_rail() {
    let s = sc("rail-guide");
    let m = s.model("rail.ink", RAIL);
    assert_eq!(short(&s, &[&m]), map([("along-rail", "holds"), ("on-rail", "holds")]));
    let d = run(&s, &["require", &m]);
    let on = d["requirements"].as_array().unwrap().iter().find(|x| x["name"] == "relate:root/c~r/on-rail").unwrap();
    // 15 mm of rail beyond each of its ends, read off bounds: each part's box up to a 256th of its size too big.
    let slack = 50.0 / 256.0;
    assert!((f(&on["terms"]["on-rail"]) - 15.0).abs() < slack, "{}", pretty(on));
    // Run 40 mm along, its far end is 25 mm past the rail's.
    assert_eq!(failed(&s, &[&m, "--param", "s=40"]), ["on-rail"]);
    assert_eq!(failed(&s, &[&m, "--param", "s=-40"]), ["on-rail"]);
    // Turned 5 degrees about z it is not along the rail.
    assert_eq!(failed(&s, &[&m, "--param", "turn=5"]), ["along-rail"]);
    let a = &run(&s, &["check", &m])["assemblies"][0]["relations"][0];
    let (rail, car) = (f(&a["data"]["rail-length"]), f(&a["data"]["carriage-length"]));
    assert!(a["kind"] == "rail-guide" && (50.0..50.0 + 2.0 * slack).contains(&rail) && (20.0..20.0 + 2.0 * slack).contains(&car), "{}", pretty(a));
    // Run 60 mm over the motion it leaves the rail's end a quarter of the way through.
    let moving = s.model("rail-moving.ink", &RAIL.replace("(slide x s)", "(slide x (* 60 (/ t 1s)))"));
    let d = run(&s, &["require", &moving]);
    let on = d["requirements"].as_array().unwrap().iter().find(|x| x["name"] == "relate:root/c~r/on-rail").unwrap();
    assert!(on["status"] == "fails" && f(&on["t"]) > 0.25 && f(&on["t"]) <= 1.0, "{}", pretty(on));
}

#[test]
fn a_mesh_whose_pinion_is_built_with_its_assemblys_argument_loads_and_holds() {
    let s = sc("mesh-swapped");
    let m = s.model(
        "mesh-swapped.ink",
        "(import \"std\")\n(fn gear (n) (subtract (extrude-z (involute-gear-2d n 1 20 0.1) 0 8) (cylinder-z 2 20)))\n\
        (body (pinion (n 15)) (shape (gear n)))\n(body wheel (shape (gear 45)))\n\
        (assembly (pair (k 15)) (instance p (pinion k))\n\
        \x20 (instance w wheel (at (rot-z (mesh-turn k 45 0 0)) (move (mesh-distance k 45 1) 0 0)))\n\
        \x20 (relate p w (gear-mesh k 45 1 20 0.2)))\n(assembly root (instance g (pair 16)))\n",
    );
    assert_eq!(short(&s, &[&m]), all_hold());
}

#[test]
fn a_backlash_written_where_the_pressure_angle_goes_is_an_error_naming_the_order() {
    let s = sc("mesh-old");
    let e = refused(&s, &["check", &s.model("mesh-old.ink", &format!("{APART}\n  (relate p w (gear-mesh 15 45 1 0.1702 20)))\n"))]);
    assert!(msg(&e).contains("pa [backlash [efficiency]]"), "{}", pretty(&e));
}

const LIFTED: &str = "(import \"std\")\n(param lift 0)\n(fn gear (n) (subtract (extrude-z (involute-gear-2d n 1 20 0.1) 0 8) (cylinder-z 2 20)))\n\
    (body pinion (shape (gear 15)))\n(body wheel (shape (gear 45)))\n\
    (assembly root (instance p pinion)\n  (instance w wheel (at (rot-z (mesh-turn 15 45 0 0)) (move (mesh-distance 15 45 1) 0 lift)))\n\
    \x20 (relate p w (gear-mesh 15 45 1)))\n";

#[test]
fn faces_meet_is_read_off_both_shapes_where_the_mates_teeth_work() {
    let s = sc("mesh-faces");
    let m = s.model("mesh-lift.ink", LIFTED);
    let d = run(&s, &["require", &m]);
    assert_eq!(statuses(&d).into_iter().map(|(k, v)| (k.rsplit('/').next().unwrap().to_string(), v)).collect::<BTreeMap<_, _>>(), all_hold());
    let fm = d["requirements"].as_array().unwrap().iter().find(|x| x["name"].as_str().unwrap().ends_with("faces-meet")).unwrap();
    let (v, hi) = (f(&fm["terms"]["faces-meet"]), f(&fm["terms"]["hi"]));
    assert!(7.9 < v && v < 8.4 && hi > 2.0 * v - 1e-6, "{}", pretty(fm));
    assert_eq!(short(&s, &[&m, "--param", "lift=100"]), map([("centre-distance", "holds"), ("faces-meet", "fails"), ("parallel-axes", "holds")]));
    let disc = s.model("mesh-disc.ink", &LIFTED.replace("(body pinion (shape (gear 15)))", "(body pinion (shape (extrude-z (circle-2d 5) 0 8)))"));
    let e = refused(&s, &["check", &disc]);
    assert!(msg(&e).contains("where its mate's teeth work"), "{}", pretty(&e));
    let shafted = s.model("mesh-shaft.ink", &LIFTED.replace("(body pinion (shape (gear 15)))", "(body pinion (shape (min (gear 15) (move (cylinder-z 6.2 30) 0 0 23))))"));
    assert_eq!(short(&s, &[&shafted, "--param", "lift=20"])["faces-meet"], "fails");
}

#[test]
fn a_mesh_needs_positive_tooth_overlap_throughout_the_turn() {
    let s = sc("mesh-contact");
    let m = s.model("lift.ink", &related());
    for (lift, want) in [("7.84", "holds"), ("8", "fails"), ("8.01", "fails")] {
        let d = run(&s, &["require", &m, "--param", &format!("lift={lift}")]);
        let face = d["requirements"].as_array().unwrap().iter().find(|x| x["name"] == "relate:root/p~w/faces-meet").unwrap();
        assert_eq!(face["status"], want, "{lift}: {}", pretty(face));
        assert!((f(&face["terms"]["faces-meet"]) - (8.0 - lift.parse::<f64>().unwrap())).abs() < 1e-6, "{}", pretty(face));
    }
    // At a radius of 22.5 mm the tilt moves the end by 0.39 mm, more than the overlap at the shaft.
    assert_eq!(short(&s, &[&m, "--param", "lift=7.84", "--param", "tilt=1"])["faces-meet"], "fails");
    assert_eq!(short(&s, &[&m, "--param", "lift=7.84", "--param", "tilt=-1"]), all_hold());
    // Over a 120 mm shaft offset a degree also moves the entire wheel radially past the pinion tip.
    let far = s.model("offset.ink", &related().replace("(shape (gear 45 1 8))", "(shape (move (gear 45 1 8) 0 0 120))"));
    assert_eq!(short(&s, &[&far, "--param", "lift=-120"]), all_hold());
    assert_eq!(short(&s, &[&far, "--param", "lift=-112.52", "--param", "tilt=1"])["centre-distance"], "fails");
    // Both ends of the turn are fully engaged. Only the middle loses contact.
    let moving = related().replace("(param turn 0)", "(t-span 0 1s) (def turn (* 360 (/ t 1s)))").replace("0 lift)", "0 (* lift (sin (* pi (/ t 1s)))))");
    let m = s.model("moving.ink", &moving);
    assert_eq!(short(&s, &[&m, "--param", "lift=7.84"]), all_hold());
    // The axes stay parallel even at the instant the overlap vanishes.
    let separated = short(&s, &[&m, "--param", "lift=8.01"]);
    assert_eq!(separated["faces-meet"], "fails");
    assert_eq!(separated["parallel-axes"], "holds");
    let tight = s.model("tight.ink", &moving.replace("1 20 0.2)", "1 20 0)"));
    assert_eq!(short(&s, &[&tight, "--param", "lift=8.01"])["parallel-axes"], "holds");
    assert_eq!(short(&s, &[&tight, "--param", "lift=8.01", "--param", "tilt=0.01"])["parallel-axes"], "fails");
}

#[test]
fn catalog_gear_torque_needs_that_gears_whole_face_throughout_the_turn() {
    let s = sc("mesh-torque");
    for w in [5, 10] {
        s.model(&format!("{w}.json"), &format!(r#"{{"units":"mm","geometry":{{"face-width":{w}}},"gearing":{{"surface-torque-Nm":1.45}}}}"#));
    }
    s.model(
        "limit.json",
        r#"{"surface":{"ordered":[{"number":0,"unit":"N*m"},{"read":"torque"},{"number":{"record":["gearing","surface-torque-Nm"]},"unit":"N*m"}],"from":"gear table"}}"#,
    );
    let pair = r#"(import "std")
        (t-span 0 1s) (param lift 0) (param tilt 0) (param demand 1.44)
        (def turn (* 360 (/ t 1s)))
        (def limit (read-json "limit.json"))
        (fn gear (n w) (extrude-z (involute-gear-2d n 1 20 0.1) 0 w))
        (body pinion (shape (gear 15 5)) (attr spec (read-json "5.json")) (attr ratings limit))
        (body wheel (shape (gear 45 10)) (attr spec (read-json "10.json")) (attr ratings limit))
        (assembly root
          (instance p pinion (at (rot-z turn)) (fact torque (* demand 1N*m)))
          (instance w wheel (at (rot-z (mesh-turn 15 45 0 turn)) (rot-y tilt) (move 30 0 (* lift (sin (* pi (/ t 1s)))))) (fact torque (* demand 1N*m)))
          (relate p w (gear-mesh 15 45 1 20 0.2)))
        (require small (within-ratings root/p))
        (require large (within-ratings root/w))"#;
    let check = |text: &str, param: &str, small: &str, large: &str, why: &str| {
        let d = run(&s, &["require", &s.model("pair.ink", text), "--param", param]);
        let row = |name: &str| d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap();
        assert_eq!(row("relate:root/p~w/faces-meet")["verdict"], "yes");
        assert_eq!(row("small")["verdict"], small, "{}", pretty(row("small")));
        assert_eq!(row("large")["verdict"], large, "{}", pretty(row("large")));
        if !why.is_empty() {
            assert!(row("large")["headline"].as_str().unwrap().contains(why), "{}", pretty(row("large")));
        }
    };
    check(pair, "lift=0", "yes", "not settled", "overlap 5 mm");
    check(pair, "tilt=0.1", "not settled", "not settled", "parallel axes");
    check(pair, "lift=4.9", "not settled", "not settled", "10 mm");
    check(pair, "demand=1.46", "no", "no", "");
    // A recess around the hub has an end plane just past the tooth face.
    let recessed = "(shape (subtract (min (gear 15 5) (extrude-z (circle-2d 4) 4 11)) (extrude-z (ring-2d 4 6) 4 5.1)))";
    check(&pair.replace("(shape (gear 15 5))", recessed), "lift=0", "yes", "not settled", "overlap 5 mm");
    // An oversize hub reaching the tooth tips must not supply the missing width, on either end.
    check(&pair.replace("(shape (gear 15 5))", "(shape (min (gear 15 5) (extrude-z (circle-2d 8.5) 5 10)))"), "lift=0", "not settled", "not settled", "hub");
}

#[test]
fn tooth_rings_do_not_engage_across_the_gap_between_them() {
    let s = sc("mesh-rings");
    let rings = related().replace("(gear 15 1 8)", "(gear 15 1 2) (move (gear 15 1 2) 0 0 6)").replace("(gear 45 1 8)", "(gear 45 1 2)");
    let m = s.model("rings.ink", &rings);
    // The hub joins the two 2 mm tooth rings. The wheel fits entirely between them.
    let apart = map([("centre-distance", "holds"), ("faces-meet", "fails"), ("parallel-axes", "holds")]);
    for lift in ["2", "3", "4"] {
        assert_eq!(short(&s, &[&m, "--param", &format!("lift={lift}")]), apart);
    }
    for lift in ["1.9", "4.1"] {
        assert_eq!(short(&s, &[&m, "--param", &format!("lift={lift}")]), all_hold());
    }
    // A 6 mm wheel spans the gap. The two 1 mm engagements are separate.
    let bridge = s.model("bridge.ink", &rings.replace("(gear 45 1 2)", "(gear 45 1 6)"));
    let d = run(&s, &["require", &bridge, "--param", "lift=1"]);
    let face = d["requirements"].as_array().unwrap().iter().find(|x| x["name"].as_str().unwrap().ends_with("faces-meet")).unwrap();
    assert!(face["proven"] == true && (f(&face["terms"]["faces-meet"]) - 1.0).abs() < 1e-6, "{}", pretty(face));
    // Engaged at the start, middle and end of a turn. Between those it crosses the gap.
    let moving = rings.replace("(param turn 0)", "(t-span 0 1s) (def turn (* 360 (/ t 1s)))").replace("0 lift)", "0 (* lift (sin (* pi (/ t 1s)))))");
    let m = s.model("moving.ink", &moving);
    assert_eq!(short(&s, &[&m, "--param", "lift=1.9"]), all_hold());
    assert_eq!(short(&s, &[&m, "--param", "lift=6"]), apart);
}

#[test]
fn a_flush_seam_cannot_move_the_pitch_point_of_a_tilted_gear() {
    let s = sc("mesh-seam");
    // Spacing at the middle of the 8 mm face exceeds the limit. At
    // the middle of the first 5 mm section alone it would pass.
    let pair = related().replace("(gear 45 1 8)", "(gear 45 1 12)");
    let flush = pair.replace("(gear 15 1 8)", "(gear 15 1 5) (move (gear 15 1 3) 0 0 5)");
    for m in [s.model("one.ink", &pair), s.model("flush.ink", &flush)] {
        let checks = short(&s, &[&m, "--param", "lift=-2", "--param", "gap=0.228", "--param", "tilt=0.5"]);
        assert_eq!(checks, map([("centre-distance", "fails"), ("faces-meet", "holds"), ("parallel-axes", "holds")]));
    }
}

#[test]
fn a_shifted_pinion_meets_its_mate_at_its_centre_radius() {
    let s = sc("mesh-shift");
    let m = s.model(
        "shift.ink",
        "(import \"std\")\n(param lift 0)\n(param tilt 0)\n\
         (body a (shape (extrude-z (involute-gear-shifted-2d 16 1 14.5 0.06 1) 0 8)))\n\
         (body b (shape (extrude-z (involute-gear-2d 88 1 14.5 0.06) 0 8)))\n\
         (assembly root (instance a a) (instance b b (at (rot-y tilt) (move 53.2 0 lift)))\n\
         \x20 (relate a b (gear-mesh (vec 16 18) 88 1 14.5)))\n",
    );
    assert_eq!(short(&s, &[&m]), all_hold());
    // Even the lowest possible tip, 9.572 - 45 sin(2 degrees), is above 8 mm.
    assert_eq!(short(&s, &[&m, "--param", "lift=9.572", "--param", "tilt=-2"])["faces-meet"], "fails");
}

#[test]
fn a_mesh_of_a_param_module_loads_and_one_reading_a_toleranced_face_is_unknown_over_its_range() {
    let s = sc("mesh-params");
    let pmod = LIFTED
        .replace("(import \"std\")", "(import \"std\")\n(param module 1)")
        .replace("(involute-gear-2d n 1 20 0.1)", "(involute-gear-2d n module 20 0.1)")
        .replace("(mesh-distance 15 45 1)", "(mesh-distance 15 45 module)")
        .replace("(gear-mesh 15 45 1)", "(gear-mesh 15 45 module)");
    let pm = s.model("mesh-pmod.ink", &pmod);
    assert_eq!(short(&s, &[&pm]), all_hold());
    assert_eq!(short(&s, &[&pm, "--param", "module=1.5"]), all_hold(), "at module 1.5");
    let tol = LIFTED
        .replace("(param lift 0)", "(param lift 0)\n(param w 8 (tol -0.1 0.1))")
        .replace("(body wheel (shape (gear 45)))", "(fn wide (n h) (subtract (extrude-z (involute-gear-2d n 1 20 0.1) 0 h) (cylinder-z 2 20)))\n(body wheel (shape (wide 45 w)))")
        + "(require wide (value w > 7))\n";
    let t = s.model("mesh-tol.ink", &tol);
    let d = run(&s, &["require", &t]);
    let a: BTreeMap<&str, &Value> = d["requirements"].as_array().unwrap().iter().map(|x| (x["name"].as_str().unwrap().rsplit('/').next().unwrap(), x)).collect();
    assert!(
        a["wide"]["status"] == "holds"
            && ["centre-distance", "faces-meet"].iter().all(|n| a[n]["status"] == "unknown" && a[n]["unavailable"].as_str().unwrap_or("").contains("ranged w")),
        "{}",
        pretty(&d["requirements"])
    );
    let r = short(&s, &[&t, "--nominal"]);
    assert!(r.len() == 4 && r.values().all(|v| v == "holds"), "at its values: {r:?}");
    let moving = LIFTED
        .replace("(param lift 0)", "(param lift 0)\n(t-span 0 1s)")
        .replace("(body wheel (shape (gear 45)))", "(body wheel (shape (subtract (extrude-z (involute-gear-2d 45 1 20 0.1) 0 (+ 8 (/ t 1s))) (cylinder-z 2 20))))");
    let e = refused(&s, &["check", &s.model("mesh-moving.ink", &moving)]);
    assert!(msg(&e).contains("KIND read a box of a part that moves"), "{}", pretty(&e));
}

/// std's heat-set fit allows the knurl's bite and no more: an undrilled boss, a hole under the one stated and an insert off
/// its axis still overlap, and a hole the insert cannot enter or would drop through fails its claim.
#[test]
fn a_heat_set_insert_is_allowed_its_knurls_bite_and_no_more() {
    let s = sc("heat-set");
    let m = |hole: &str, fit: &str| {
        s.model(
            "insert.ink",
            &format!(
                "(import \"std\")\n(def spec (data geometry (data outer-d 4.6 length 5) installation (data hole-diameter 4)))\n\
                 (body boss (shape (subtract (box-bounds -8 8 -8 8 -8 5) {hole})))\n(body insert (shape (extrude-z (ring-2d 1.5 2.3) 0 5)))\n\
                 (assembly root (instance boss boss) (instance ins insert) (relate ins boss (heat-set spec{fit})))\n"
            ),
        )
    };
    let clear = |hole: &str, fit: &str| run(&s, &["interfere", &m(hole, fit), "--accuracy", "0.02"])["all_pairs_proven_clear"] == true;
    let hole = |r: f64, x: f64| format!("(move (extrude-z (circle-2d {r}) -7 6) {x} 0 0)");
    assert!(clear(&hole(2.0, 0.0), "") && clear(&hole(2.1, 0.0), " 4.2"));
    assert!(!clear("(sphere 0.1)", ""), "no hole at all");
    assert!(!clear(&hole(1.9, 0.0), "") && !clear(&hole(2.0, 0.0), " 4.2"), "a hole under the one stated");
    assert!(!clear(&hole(2.0, 0.2), ""), "off its axis");
    let fails = |r: f64, fit: &str| failed(&s, &[&m(&hole(r, 0.0), fit)]).iter().map(|k| k.rsplit('/').next().unwrap().to_string()).collect::<Vec<_>>();
    assert!(fails(2.0, "").is_empty() && fails(2.25, " 4.5").is_empty(), "{:?} {:?}", fails(2.0, ""), fails(2.25, " 4.5"));
    assert_eq!((fails(1.9, " 3.8"), fails(2.35, " 4.7")), (vec!["hole".into()], vec!["hole".into()]), "a hole this insert does not take");
}
