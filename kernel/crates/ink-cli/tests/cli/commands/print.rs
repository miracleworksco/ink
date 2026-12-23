use super::*;
use crate::imports::png_rows;

const TEE: &str = "(import \"std\")\n(body t (shape (min (move (box 6 6 20) 0 0 10) (move (box 30 30 4) 0 0 22))))\n";

#[test]
fn print_check_passes_a_box_on_the_bed_and_finds_a_ceiling_and_a_floating_block() {
    let s = Scratch::new("print-check");
    let cube = s.model("box.ink", "(import \"std\")\n(body b (shape (move (box 20 20 10) 0 0 5)))\n");
    let d = ink(["print-check", &cube]);
    let b = &d["targets"][0];
    assert!(d["printable"] == true && b["printable"] == true && b["issues"] == serde_json::json!([]), "{}", pretty(&d));
    assert!((num(&b["bed_contact_area"]) - 400.0).abs() < 2.0 && num(&b["overhang_area"]) == 0.0, "{}", pretty(b));

    let d = ink(["print-check", &s.model("tee.ink", TEE)]);
    let t = &d["targets"][0];
    let ceiling = &t["overhang_clusters"][0];
    assert!(d["printable"] == false && (num(&t["bed_contact_area"]) - 36.0).abs() < 1.0, "{}", pretty(&d));
    assert!((num(&ceiling["area"]) - 864.0).abs() < 9.0 && (num(&ceiling["centroid"][2]) - 20.0).abs() < 0.1, "{}", pretty(t));
    assert!(t["issues"][0].as_str().unwrap().starts_with("overhang: "), "{}", pretty(t));
    // Its blocker says the finding, not that evidence contradicts the check.
    assert_eq!(
        d["blockers"],
        serde_json::json!([{"check": "printability", "reason": "failed", "count": 1, "subject": ["t"], "detail": format!("t: {}", t["issues"][0].as_str().unwrap())}]),
        "{}",
        pretty(&d)
    );

    let floating = s.model("float.ink", "(import \"std\")\n(body f (shape (min (move (box 10 10 4) 0 0 2) (move (box 6 6 4) 30 0 12))))\n");
    let d = ink(["print-check", &floating]);
    let island = &d["targets"][0]["floating_islands"][0];
    assert!(d["printable"] == false && (num(&island["z"]) - 10.0).abs() < 0.1 && (num(&island["area"]) - 36.0).abs() < 1.0, "{}", pretty(&d));
    assert!((num(&island["centroid"][0]) - 30.0).abs() < 0.1 && num(&island["centroid"][1]).abs() < 0.1, "{}", pretty(island));

    let e = &ink_err(["print-check", &cube, "--max-overhang", "95"])["error"];
    assert_eq!(e["message"], "overhang limit 95° is not between 0° and 90°");
}

#[test]
fn watertight_pieces_on_the_same_bed_can_be_detached() {
    let s = Scratch::new("separate");
    let part = s.model("split.ink", r#"(import "std") (body b (shape (min (box 4 4 2) (move (box 2 2 2) 3.1 0 0))))"#);
    let d = ink(["print-check", &part, "--res", "0.05"]);
    assert_eq!(d["printable"], false, "{d}");
    assert_eq!(d["targets"][0]["shells"]["outward"], 2, "{d}");
    let d = ink(["mesh", &part, "--res", "0.05", "--print-check", "-o", &s.path("split.stl"), "-o", &s.path("split.3mf")]);
    for file in d["outputs"].as_array().unwrap() {
        let t = &file["print_check"]["targets"][0];
        assert!(file["watertight"] == true && file["objects"][0]["hint"].as_str().unwrap().contains("2 outward shells"), "{file}");
        assert!(t["status"] == "issues" && t["floating_islands"] == serde_json::json!([]), "{t}");
    }
}

#[test]
fn render_highlight_overhangs_reds_a_ceiling_and_not_a_foot_on_the_bed() {
    let s = Scratch::new("render-overhangs");
    let tee = s.model("tee.ink", TEE);
    let (plain, red) = (s.path("plain.png"), s.path("red.png"));
    ink(["render", &tee, "--view", "bottom", "--size", "128", "--out", &plain]);
    let d = ink(["render", &tee, "--view", "bottom", "--size", "128", "--out", &red, "--highlight-overhangs"]);
    assert!(num(&d["overhangs"]["max_overhang"]) == 45.0 && num(&d["overhangs"]["above_z"]) < 0.2, "{}", pretty(&d));
    let (_, _, plain) = png_rows(&plain);
    let (_, _, red) = png_rows(&red);
    let px = |rows: &[Vec<u8>], x: usize, y: usize| -> [i32; 3] { std::array::from_fn(|c| rows[y][1 + 3 * x + c] as i32) };
    let reddish = |p: [i32; 3]| p[0] > p[1] + 60 && p[0] > p[2] + 60;
    let ceiling = (px(&red, 64, 24), px(&plain, 64, 24));
    assert!(reddish(ceiling.0) && !reddish(ceiling.1), "{ceiling:?}");
    assert_eq!(px(&red, 64, 64), px(&plain, 64, 64), "the column's foot is on the bed");

    let d = ink(["render", &tee, "--size", "128", "--out", &s.path("sheet.png"), "--highlight-overhangs"]);
    assert_eq!(d["views"][1]["view"], "from +x -y -z", "the sheet looks up at the overhangs: {}", pretty(&d));
}

/// Catches a face at exactly the overhang limit failing on float rounding: an exact 45° chamfer's facets
/// read 45.000000000000007° to 45.000000000012° and `>` 45° flagged most of the face. At the
/// limit passes, half a degree past it still fails.
#[test]
fn print_check_passes_a_chamfer_at_exactly_the_limit_and_fails_one_past_it() {
    let s = Scratch::new("print-chamfer");
    let block = "(move (box 20 20 20) 0 0 10)";
    let at_45 = [
        ("chamfer", format!("(max {block} (half-space 1 0 -1 0))")),
        ("chamfer-unit", format!("(max {block} (half-space 0.7071067811865476 0 -0.7071067811865476 0))")),
        ("corner", format!("(max {block} (half-space 1 1 -1.4142135623730951 0))")),
        ("turned", "(max (move (rotate-y (box 20 20 20) 45) 0 0 5) (- 0 z))".to_string()),
    ];
    for (name, shape) in &at_45 {
        let m = s.model(&format!("{name}.ink"), &format!("(import \"std\")\n(body c (shape {shape}))\n"));
        let d = ink(["print-check", &m]);
        let t = &d["targets"][0];
        assert!(d["printable"] == true && num(&t["overhang_area"]) == 0.0 && t["overhang_clusters"] == serde_json::json!([]), "{name}: {}", pretty(&d));
        assert_eq!(num(&d["max_overhang"]), 45.0, "the limit reported is the one asked");
        // A limit below 45° still sees the face.
        let d = ink(["print-check", &m, "--max-overhang", "44.9"]);
        assert!(d["printable"] == false && num(&d["targets"][0]["overhang_area"]) > 1.0, "{name} at 44.9°: {}", pretty(&d));
    }
    for deg in [45.5f64, 46.0, 50.0] {
        let (c, sn) = (deg.to_radians().cos(), deg.to_radians().sin());
        let m = s.model(&format!("over-{deg}.ink"), &format!("(import \"std\")\n(body c (shape (max {block} (half-space {c} 0 {} 0))))\n", -sn));
        let d = ink(["print-check", &m]);
        let t = &d["targets"][0];
        let steepest = num(&t["overhang_clusters"][0]["steepest_deg"]);
        assert!(d["printable"] == false && num(&t["overhang_area"]) > 200.0 && (steepest - deg).abs() < 1e-6, "{deg}°: {}", pretty(&d));
    }
}

#[test]
fn render_highlights_what_print_check_counts_at_the_limit() {
    let s = Scratch::new("render-overhang-limit");
    let red_px =
        |png: &str| -> usize { png_rows(png).2.iter().map(|r| r[1..].chunks(3).filter(|p| p[0] as i32 > p[1] as i32 + 60 && p[0] as i32 > p[2] as i32 + 60).count()).sum() };
    for (deg, flagged) in [(45.0f64, false), (50.0, true)] {
        let (c, sn) = (deg.to_radians().cos(), deg.to_radians().sin());
        let m = s.model(&format!("lean-{deg}.ink"), &format!("(import \"std\")\n(body c (shape (max (move (box 20 20 20) 0 0 10) (half-space {c} 0 {} 0))))\n", -sn));
        let png = s.path(&format!("lean-{deg}.png"));
        ink(["render", &m, "--view", "bottom", "--size", "128", "--out", &png, "--highlight-overhangs"]);
        let red = red_px(&png);
        assert_eq!(red > 500, flagged, "{deg}°: {red} red pixels");
    }
}

/// Catches print-check reading a curved face by its facets: a facet's plane is a chord, and slivers on
/// an exact 45° round chamfer leaned up to 89°, failing the cylinder as 117 mm² of overhang. The face
/// is read by the field's normal: exactly at the limit passes, under it fails.
#[test]
fn print_check_passes_a_round_45_chamfer_on_the_bed() {
    let s = Scratch::new("print-round-chamfer");
    let m = s.model("chamfer.ink", "(import \"std\")\n(body c (shape (extrude-z-chamfer-ends (circle-2d 20) 0 30 2.0 2.0)))\n");
    let d = ink(["print-check", &m]);
    let t = &d["targets"][0];
    assert!(d["printable"] == true && num(&t["overhang_area"]) == 0.0 && t["overhang_clusters"] == serde_json::json!([]), "{}", pretty(&d));
    // The chamfer is 338 mm² of cone; under its first half layer, 321.
    let d = ink(["print-check", &m, "--max-overhang", "44.9"]);
    let t = &d["targets"][0];
    let steepest = num(&t["overhang_clusters"][0]["steepest_deg"]);
    assert!(d["printable"] == false && num(&t["overhang_area"]) > 300.0 && (steepest - 45.0).abs() < 1e-6, "at 44.9°: {}", pretty(&d));
}

/// A curved face past the limit still fails, at its own angle: a cone leaning 46° to 50°, a cylinder's
/// round bottom edge (to 75° just over the bed), a horizontal hole's roof (90° at its crown).
#[test]
fn print_check_fails_a_curved_overhang_at_its_angle() {
    let s = Scratch::new("print-curved-overhang");
    for deg in [46.0f64, 48.0, 50.0] {
        let r1 = 10.0 + 20.0 * deg.to_radians().tan();
        let m = s.model(&format!("cone-{deg}.ink"), &format!("(import \"std\")\n(body c (shape (cone-z 10 {r1} 0 20)))\n"));
        let d = ink(["print-check", &m]);
        let t = &d["targets"][0];
        let steepest = num(&t["overhang_clusters"][0]["steepest_deg"]);
        assert!(d["printable"] == false && num(&t["overhang_area"]) > 1000.0 && (steepest - deg).abs() < 1e-6, "{deg}°: {}", pretty(&d));
    }
    let round = s.model("round.ink", "(import \"std\")\n(body c (shape (move (rotate-x (extrude-z-round (circle-2d 15) 0 20 3) 180) 0 0 20)))\n");
    let d = ink(["print-check", &round]);
    let (t, c) = (&d["targets"][0], &d["targets"][0]["overhang_clusters"][0]);
    assert!(d["printable"] == false && num(&t["overhang_area"]) > 100.0 && num(&c["steepest_deg"]) > 70.0 && num(&c["centroid"][2]) < 1.0, "round edge: {}", pretty(&d));
    let hole = s.model("hole.ink", "(import \"std\")\n(body c (shape (subtract (move (box 30 20 30) 0 0 15) (move (cylinder-y 5 40) 0 0 15))))\n");
    let d = ink(["print-check", &hole]);
    let (t, c) = (&d["targets"][0], &d["targets"][0]["overhang_clusters"][0]);
    assert!(d["printable"] == false && num(&t["overhang_area"]) > 140.0 && num(&c["steepest_deg"]) > 88.0 && num(&c["centroid"][2]) > 18.0, "hole roof: {}", pretty(&d));
}

/// An instance turned or mirrored onto the bed is read by its placed surface: a round 45° chamfer
/// passes, a cone leaning 50° fails at 50°.
#[test]
fn print_check_reads_a_turned_or_mirrored_instance_by_its_surface() {
    let s = Scratch::new("print-placed-curve");
    let r1 = 10.0 + 20.0 * 50f64.to_radians().tan();
    let m = s.model(
        "placed.ink",
        &format!(
            "(import \"std\")
(body cap (shape (extrude-z-chamfer-ends (circle-2d 20) 0 30 0 2)))
(body cone (shape (cone-z {r1} 10 0 20)))
(assembly root
  (instance flipped cap (at (rot-x 180) (rot-z 30) (move 5 -7 30)))
  (instance mirrored cap (at (mirror-z) (rot-z 17) (move 60 0 30)))
  (instance over cone (at (rot-y 180) (move 0 80 20)))
  (instance over-mirrored cone (at (mirror-z) (rot-z 17) (move 0 -80 20))))
"
        ),
    );
    for (target, printable) in [("root/flipped", true), ("root/mirrored", true), ("root/over", false), ("root/over-mirrored", false)] {
        let d = ink(["print-check", &m, "--target", target]);
        let t = &d["targets"][0];
        assert_eq!(d["printable"], printable, "{target}: {}", pretty(&d));
        match printable {
            true => assert!(num(&t["overhang_area"]) == 0.0 && num(&t["bed_contact_area"]) > 900.0, "{target}: {}", pretty(&d)),
            false => assert!((num(&t["overhang_clusters"][0]["steepest_deg"]) - 50.0).abs() < 1e-6, "{target}: {}", pretty(&d)),
        }
    }
}

/// Catches coarse default mesh resolution (`max_extent / 256 ≈ 0.85 mm` on a 216 mm part) flagging
/// one of two identical 45° conical counterbores as a false-positive `floating ring` while leaving
/// real flat counterbores caught.
#[test]
fn print_check_verifies_floating_rings_against_the_exact_surface() {
    let s = Scratch::new("print-floating-ring-cone");
    let cone_holes = s.model(
        "conical.ink",
        "(import \"std\")\n\
         (def slab (extrude-z (polygon (vec (vec -108 -30) (vec 108 -30) (vec 108 76) (vec -108 76))) 0 8))\n\
         (fn cone-hole (cx cy)\n\
           (move (min (extrude-z (circle-2d 1.7) -1 10)\n\
                      (revolve-z (polygon (vec (vec 0 -1) (vec 3.3 -1) (vec 3.3 4.0) (vec 1.7 5.6) (vec 0 5.6)))))\n\
                 cx cy 0))\n\
         (body sled (shape (subtract slab (cone-hole 51.5 9.5) (cone-hole 51.5 42.5))))\n",
    );
    let d = ink(["print-check", &cone_holes]);
    let t = &d["targets"][0];
    assert!(d["printable"] == true && t["floating_rings"] == serde_json::json!([]) && num(&t["overhang_area"]) == 0.0, "45° cones must pass at default res: {}", pretty(&d));

    // A genuine flat counterbore facing the bed must still fail as a floating ring.
    let flat_cbore = s.model(
        "flat-cbore.ink",
        "(import \"std\")\n\
         (def slab (extrude-z (polygon (vec (vec -108 -30) (vec 108 -30) (vec 108 76) (vec -108 76))) 0 8))\n\
         (fn flat-hole (cx cy)\n\
           (move (min (extrude-z (circle-2d 1.7) -1 10) (extrude-z (circle-2d 3.3) -1 4.0)) cx cy 0))\n\
         (body sled (shape (subtract slab (flat-hole 51.5 9.5) (flat-hole 51.5 42.5))))\n",
    );
    let d = ink(["print-check", &flat_cbore]);
    let t = &d["targets"][0];
    assert!(d["printable"] == false && !t["floating_rings"].as_array().unwrap().is_empty(), "flat counterbore must still fail: {}", pretty(&d));
}

/// A flat roof held at both ends failed as an overhang by its angle alone, where the slicer and `ink
/// verify dfm` strung it across. What fails here has a strand with air at one end, or too long a one.
#[test]
fn print_check_tells_a_bridge_from_a_ledge() {
    let s = Scratch::new("print-bridge");
    let check = |name: &str, shape: &str, args: &[&str]| {
        let m = s.model(&format!("{name}.ink"), &format!("(import \"std\")\n(body b (shape {shape}))\n"));
        let d = ink([&["print-check", &m], args].concat());
        (d["printable"] == true, d["targets"][0].clone())
    };
    let tunnel = |w: f64| format!("(subtract (box-bounds 0 {0} 0 20 0 10) (box-bounds 4 {1} -1 21 2 6))", w + 8.0, w + 4.0);
    let bridges = [
        ("slot", tunnel(3.0), 3.0),
        ("slot-turned", format!("(rotate-z {} 33)", tunnel(3.0)), 3.0),
        ("room", "(subtract (box-bounds 0 50 0 20 0 10) (box-bounds 5 45 5 15 2 6))".into(), 10.0),
        // Round corners step up to the roof: 13 wide, 11.83 between its walls at 45 degrees.
        ("port", "(subtract (box-bounds 0 20 0 6 0 14) (place (extrude-z (rounded-rect-2d 13 7.2 2) -10 10) (at (rot-x 90) (move 10 3 7))))".into(), 11.83),
        // A strap slot curved in plan.
        ("strap", "(subtract (box-bounds 40 80 -10 10 0 10) (max (subtract (cylinder-z 72.8 6) (cylinder-z 70 8)) (- (abs y) 8)))".into(), 2.8),
    ];
    for (name, shape, span) in &bridges {
        let (ok, t) = check(name, shape, &[]);
        assert!(ok && t["overhang_clusters"] == serde_json::json!([]) && num(&t["overhang_area"]) == 0.0, "{name}: {}", pretty(&t));
        assert!((num(&t["bridges"][0]["span"]) - span).abs() < 0.1, "{name}: {}", pretty(&t));
        let (ok, t) = check(name, shape, &["--max-bridge", &format!("{}", span - 0.2)]);
        assert!(!ok && t["bridges"] == serde_json::json!([]), "{name} past the limit: {}", pretty(&t));
    }
    let post = "(box-bounds 0 6 0 20 0 10)";
    let roof = |z: &str| format!("(subtract (box-bounds 0 18 0 20 0 10) (max (box-bounds 4 14 -1 21 2 9) (- z {z})))");
    // A rise of 0.08 mm between two layers' planes, 5.1 and 5.3, prints level. Through 5.1 it does not.
    let (ok, t) = check("near-level", &roof("(+ 5.12 (* 0.008 x))"), &[]);
    assert!(ok && (num(&t["bridges"][0]["span"]) - 10.0).abs() < 0.1, "{}", pretty(&t));
    // A chamfered slot: its walls lean back at the limit from the roof's own ends.
    let (ok, t) = check("chamfered", "(subtract (box-bounds 0 18 0 20 0 10) (max (box-bounds 4 14 -1 21 2 6) (- (+ (abs (- x 9)) z) 10)))", &[]);
    assert!(ok && (num(&t["bridges"][0]["span"]) - 8.0).abs() < 0.1, "{}", pretty(&t));
    let overhangs = [
        ("ledge", format!("(min {post} (box-bounds 0 10 0 20 6 10))")),
        // Two ledges from walls 3 mm apart, a 0.4 mm slit between them.
        ("slit", format!("(subtract {} (box-bounds 5.3 5.7 -1 21 5 11))", tunnel(3.0))),
        // Held on one side for part of its length: a ledge joined to a sound bridge.
        ("wing", format!("(min {} (box-bounds 0 11 -4 0 6 10))", tunnel(3.0))),
        ("long", "(subtract (box-bounds 0 48 0 20 0 10) (box-bounds 4 44 -1 21 2 6))".into()),
        ("hole", "(subtract (box-bounds -8 8 -5 5 0 16) (move (cylinder-y 4 20) 0 0 8))".into()),
        // Sound walls at both ends, but no one layer runs between them. Each of the tilt's 7 layers, and
        // of the crown's 3 a side, reaches 1.33 mm past the one under it.
        ("tilt", roof("(+ 5 (* 0.15 x))")),
        ("crown", roof("(- 6 (* 0.15 (abs (- x 9))))")),
        // Level for four fifths of the way, then down 0.3 mm over the last 2: 1.33 mm a layer again.
        ("sag", roof("(- 6 (max 0 (* 0.15 (- x 12))))")),
        // Sliced at 5.9 and 6.1, the layer at 6.1 comes 9.05 mm from the far wall and stops 0.95 short.
        ("tilt-phase", roof("(- 6.11 (* 0.0105 (- x 4)))")),
        ("tilt-through", roof("(+ 5 (* 0.008 x))")),
        // Level for most of the way, then a corner the layer at 6.1 reaches 2.29 mm along.
        ("corner-phase", roof("(- 6.11 (max 0 (* 0.04 (- x 11)) (+ 0.092 (* 0.5 (- x 13.3)))))")),
        // Level at both walls and up a step of two layers between them: neither height runs across.
        ("step", roof("(select (- (abs (- x 9)) 4) 6.4 6)")),
    ];
    for (name, shape) in &overhangs {
        let (ok, t) = check(name, shape, &[]);
        assert!(!ok && t["overhang_clusters"].as_array().is_some_and(|c| !c.is_empty()), "{name}: {}", pretty(&t));
    }
    let e = &ink_err(["print-check", &s.path("slot.ink"), "--max-bridge", "-1"])["error"];
    assert_eq!(e["message"], "bridge limit -1 mm is not a length");
}

/// Lines a bead apart, for a bead of a nanometre, were 200 million rows: 4.8 GB asked for at once.
#[test]
fn a_bead_far_finer_than_the_mesh_does_not_fill_memory() {
    let s = Scratch::new("print-bridge-fine");
    let m = s.model("wide.ink", "(import \"std\")\n(body b (shape (subtract (box-bounds 0 180 0 200 0 100) (box-bounds 40 140 -1 201 20 60))))\n");
    for (limit, printable) in [("0", false), ("15", false), ("100000", true)] {
        let d = ink(["print-check", &m, "--bead-width", "0.000001", "--layer-height", "2", "--res", "2", "--max-bridge", limit]);
        let t = &d["targets"][0];
        assert_eq!(t["bridges"].as_array().unwrap().len(), usize::from(printable), "{limit}: {}", pretty(t));
        assert_eq!(t["overhang_clusters"].as_array().unwrap().is_empty(), printable, "{limit}: {}", pretty(t));
    }
}
