use super::*;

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
    for (target, n) in [("root/carried", 1), ("root/m", 2), ("root/m/p", 1), ("root/m/q", 1)] {
        let d = run(&s, &["interfere", &w, "--target", target]);
        assert!(d["overlapping_pairs"] == 0 && d["pairs"].as_array().unwrap().len() == n && zoned(&d), "{target}: {}", pretty(&d));
        for (k, v) in full_pairs(&d) {
            assert_eq!(full_pairs(&whole).get(&k), Some(&v), "{target}: {k}");
        }
    }
    let d = run(&s, &["interfere", &w, "--target", "pair"]);
    assert!(d["overlapping_pairs"] == 1, "{}", pretty(&d));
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
    let d = run(
        &s,
        &[
            "interfere",
            &s.model(
                "interfere-accuracy.ink",
                "(import \"std\")\n(body b (shape (box 1 1 1)))\n\
        (assembly root (instance a b) (instance c b (at (move 0.95 0 0))))\n",
            ),
        ],
    );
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
