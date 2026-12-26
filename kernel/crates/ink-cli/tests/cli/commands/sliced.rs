//! A moving pair a search leaves undecided over the whole motion is proven over steps of it; and `ink slice` draws a cut file whose every side, read back from
//! the DXF, keeps to the exact section.

use super::*;

/// A 12-tooth pinion turning 480° along its rack: over the whole 2 s the search runs out of boxes, over a quarter of
/// it each search is proven.
const RACK: &str = "(import \"std\")\n(t-span 0 2s)\n(def teeth 12)\n(def m 2)\n(def pa 20)\n(def backlash 0.12)\n(def rp (* 0.5 m teeth))\n\
(def turned (* 480 (/ t 2s)))\n(def drop (* rp (deg->rad turned)))\n\
(body pinion (shape (max (involute-gear-2d teeth m pa (* 0.5 backlash)) (- (abs z) 4))))\n\
(body rack (shape (max (warp (involute-rack-2d m pa (* 0.5 backlash)) (- x (* 0.5 pi m)) y z) (- (abs x) 70) (- -6 y) (- (abs z) 4))))\n\
(assembly root\n  (instance pinion pinion (at (move 0 rp 0)) (turn z turned))\n  (instance rack rack (at (move 0 0 0)) (slide x drop))\n\
  (relate pinion rack (rack-mesh teeth m pa backlash)))\n";

#[test]
fn a_moving_pair_undecided_over_the_motion_is_proven_over_its_steps() {
    let s = Scratch::new("sliced-rack");
    let m = s.model("rack.ink", RACK);
    let d = s.ink(["interfere", &m, "--accuracy", "0.05"]).ok();
    let p = &d["pairs"][0];
    assert!(d["overlapping_pairs"] == 0 && d["undecided_pairs"] == 0, "{}", pretty(&d));
    assert_eq!(d["all_pairs_proven_clear"], true);
    assert!(p["status"] == "holds" && p["accuracy"] == 0.05 && p["motion"]["span"] == serde_json::json!([0.0, 2.0]), "proven, not estimated, over all of it: {}", pretty(p));
}

/// A block that starts too close to call over a plate, lifts, and dips into it for a millisecond; and one that circles
/// a post too fast to settle for a quarter of the motion, then strikes it for a tenth of one.
#[test]
fn a_brief_clash_is_found_where_the_rest_of_the_motion_is_not_settled() {
    let s = Scratch::new("brief-clash");
    let lift = "(import \"std\")\n(t-span 0 1s)\n(def u (/ t 1s))\n\
(def lift (- (* 1 (clamp (* 20 u) 0 1)) (* 1.5 (max 0 (- 1 (/ (abs (- u 0.7771)) 0.0005))))))\n\
(body plate (shape (max (box 40 40 4) (neg (- (len2 (- x 9) y) 3)))))\n(body block (shape (box 20 20 4)))\n\
(assembly root (instance plate plate (at)) (instance block block (at (move 0 0 3.9)) (slide z lift)))\n";
    let orbit = "(import \"std\")\n(t-span 0 1s)\n(def u (/ t 1s))\n(def w (min u 0.25))\n(def a (* 200000 w w))\n\
(def r (- 15 (* 14 (max 0 (- 1 (/ (abs (- u 0.7771)) 0.00005))))))\n\
(body post (shape (cylinder-z 4 20)))\n(body block (shape (cylinder-z 5 6)))\n\
(assembly root (instance post post (at)) (instance block block (at (move (* r (cos a)) (* r (sin a)) 0))))\n";
    for (name, src, accuracy) in [("lift.ink", lift, "0.05"), ("orbit.ink", orbit, "0.02")] {
        let m = s.model(name, src);
        let d = s.ink(["interfere", &m, "--accuracy", accuracy]).any();
        let p = &d["pairs"][0];
        assert!(p["status"] == "fails", "{name}: {}", pretty(p));
    }
}

/// A `w` mm square plate 2 mm thick with a hole of radius `r` through its middle.
fn holed_plate(s: &Scratch, name: &str, w: f64, r: f64) -> String {
    s.model(name, &format!("(import \"std\")\n(body plate (shape (max (box {w} {w} 2) (neg (- (len2 x y) {r})))))\n"))
}

/// Each closed polyline of a DXF R12 file: its layer and vertices.
fn polylines(path: &str) -> Vec<(String, Vec<[f64; 2]>)> {
    let text = std::fs::read_to_string(path).unwrap();
    let lines: Vec<&str> = text.split('\n').map(str::trim).collect();
    let mut out: Vec<(String, Vec<[f64; 2]>)> = vec![];
    let mut entity = "";
    for &[c, v] in lines.as_chunks::<2>().0 {
        if c == "0" {
            entity = v;
            match v {
                "POLYLINE" => out.push((String::new(), vec![])),
                "VERTEX" => out.last_mut().unwrap().1.push([f64::NAN; 2]),
                _ => {}
            }
            continue;
        }
        let Some((layer, pts)) = out.last_mut() else { continue };
        match (entity, c) {
            ("POLYLINE", "8") => *layer = v.to_string(),
            ("VERTEX", "10") => pts.last_mut().unwrap()[0] = v.parse().unwrap(),
            ("VERTEX", "20") => pts.last_mut().unwrap()[1] = v.parse().unwrap(),
            _ => {}
        }
    }
    out
}

/// How far a drawn closed contour strays from the exact section `field` (a distance, positive in air): into the air
/// and into the material, read every 1/256 of every side.
fn strays(pts: &[[f64; 2]], field: impl Fn([f64; 2]) -> f64) -> (f64, f64) {
    let (mut air, mut material) = (0.0f64, 0.0f64);
    for k in 0..pts.len() {
        let (a, b) = (pts[k], pts[(k + 1) % pts.len()]);
        for i in 0..256 {
            let t = i as f64 / 256.0;
            let f = field([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
            (air, material) = (air.max(f), material.max(-f));
        }
    }
    (air, material)
}

/// The radius of the largest circle about the origin clear of every side: what a pin through the hole meets.
fn inscribed(pts: &[[f64; 2]]) -> f64 {
    (0..pts.len())
        .map(|k| {
            let (a, b) = (pts[k], pts[(k + 1) % pts.len()]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let t = (-(a[0] * d[0] + a[1] * d[1]) / (d[0] * d[0] + d[1] * d[1])).clamp(0.0, 1.0);
            (a[0] + d[0] * t).hypot(a[1] + d[1] * t)
        })
        .fold(f64::INFINITY, f64::min)
}

struct Cut {
    d: Value,
    /// The hole's and outline's records with their drawn polylines (the hole's the one nearest the middle).
    hole: (Value, Vec<[f64; 2]>),
    outer: (Value, Vec<[f64; 2]>),
}

fn cut(s: &Scratch, model: &str, name: &str, extra: &[&str]) -> Cut {
    let out = s.path(name);
    let mut args = vec!["slice", model, "--target", "plate", "--at", "0", "--out", &out];
    args.extend_from_slice(extra);
    let d = ink(args);
    let mut polys = polylines(&out);
    assert!(polys.len() == 2 && polys.iter().all(|(l, p)| l == "plate" && p.len() >= 3), "{polys:?}");
    polys.sort_by(|a, b| inscribed(&a.1).total_cmp(&inscribed(&b.1)));
    let mut loops = records(&d["loops"]);
    loops.sort_by_key(|l| l["kind"] != "hole");
    assert!(loops.len() == 2 && loops[0]["kind"] == "hole" && loops[1]["kind"] == "outer", "{}", pretty(&d));
    let (outer, hole) = (polys.pop().unwrap().1, polys.pop().unwrap().1);
    let (h, o) = (loops.remove(0), loops.remove(0));
    Cut { d, hole: (h, hole), outer: (o, outer) }
}

/// The exact section of `holed_plate`: positive in air, a distance near the hole and the edges.
fn section(w: f64, r: f64) -> impl Fn([f64; 2]) -> f64 {
    move |q: [f64; 2]| {
        let (dx, dy) = (q[0].abs() - w / 2.0, q[1].abs() - w / 2.0);
        let edge = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0);
        edge.max(r - q[0].hypot(q[1]))
    }
}

/// The drawn hole keeps clear of a pin of its full radius, and the stray `ink slice` reports for it is what the DXF
/// holds, within `accuracy`.
fn hole_kept(c: &Cut, w: f64, r: f64, accuracy: f64) {
    let (rec, pts) = &c.hole;
    let (air, material) = strays(pts, section(w, r));
    assert!(inscribed(pts) >= r - 1e-6 && air <= 1e-6, "the hole narrowed to radius {} (air {air}): {}", inscribed(pts), pretty(&c.d));
    let (into_air, into_material) = (num(&rec["max_inward_intrusion_mm"]), num(&rec["max_outward_deviation_mm"]));
    assert!(into_air <= 1e-6, "reported intrusion {into_air}");
    assert!((into_material - material).abs() <= 1e-4 * accuracy.max(material), "reported {into_material} into the material, the DXF holds {material}");
    assert!(material <= accuracy, "{material} past accuracy {accuracy}");
}

#[test]
fn a_cable_window_is_cut_never_narrower_than_drawn() {
    let s = Scratch::new("dxf-window");
    let m = holed_plate(&s, "window.ink", 60.0, 14.0);
    for extra in [&[][..], &["--cut-only"]] {
        let c = cut(&s, &m, "window.dxf", extra);
        // Chords across the R14 window once left 0.0177 mm of plate inside it.
        hole_kept(&c, 60.0, 14.0, 0.025);
        let (air, material) = strays(&c.outer.1, section(60.0, 14.0));
        let into_material = num(&c.outer.0["max_outward_deviation_mm"]);
        assert!(
            air <= 1e-6 && material <= 0.025 && into_material <= 0.025 && into_material >= material - 1e-5,
            "outline: air {air}, material {material}, reported {into_material}"
        );
        let d = &c.d;
        assert!(d["accuracy"] == 0.025 && num(&d["max_outward_deviation_mm"]) == num(&c.hole.0["max_outward_deviation_mm"]).max(into_material), "{}", pretty(d));
        assert!(d["max_inward_intrusion_mm"].as_f64().is_some_and(|e| e <= 1e-6) && d.get("warnings").is_none(), "{}", pretty(d));
        assert!(c.hole.1.len() <= 64 && c.outer.1.len() <= 12, "the hole in {} sides, the outline in {}", c.hole.1.len(), c.outer.1.len());
    }
}

#[test]
fn a_small_clearance_hole_keeps_its_diameter_at_any_accuracy() {
    let s = Scratch::new("dxf-clearance");
    let m = holed_plate(&s, "clear.ink", 20.0, 1.0);
    hole_kept(&cut(&s, &m, "clear.dxf", &[]), 20.0, 1.0, 0.025);
    // At 0.3 mm a Ø2 hole once came out a square of inscribed radius 0.707.
    let c = cut(&s, &m, "coarse.dxf", &["--accuracy", "0.3"]);
    hole_kept(&c, 20.0, 1.0, 0.3);
    assert!(c.hole.1.len() <= 16 && c.d.get("warnings").is_none(), "{} sides: {}", c.hole.1.len(), pretty(&c.d));
    // At 1 mm the hole once simplified to two points, a line leaving 0.98 mm of plate.
    let c = cut(&s, &m, "rough.dxf", &["--accuracy", "1"]);
    hole_kept(&c, 20.0, 1.0, 1.0);
}

#[test]
fn a_cut_that_cannot_keep_to_its_accuracy_says_how_far_it_strays() {
    let s = Scratch::new("dxf-too-fine");
    let m = holed_plate(&s, "fine.ink", 20.0, 1.0);
    // No side is split shorter than an eighth of a 0.5 mm cell: a chord that short still sags 0.0005 mm.
    let c = cut(&s, &m, "fine.dxf", &["--res", "0.5", "--accuracy", "0.0001"]);
    let (air, material) = strays(&c.hole.1, section(20.0, 1.0));
    let reported = num(&c.hole.0["max_outward_deviation_mm"]);
    assert!(inscribed(&c.hole.1) >= 1.0 - 1e-6 && air <= 1e-6, "still never narrower: {}", inscribed(&c.hole.1));
    assert!(material > 0.0001 && (reported - material).abs() <= 1e-4 * material, "reported {reported}, the DXF holds {material}");
    let w = c.d["warnings"].as_array().map(|w| w.iter().filter_map(Value::as_str).collect::<Vec<_>>()).unwrap_or_default();
    assert!(w.iter().any(|w| w.contains("the hole of 'plate'") && w.contains("(--accuracy 0.0001)") && w.contains("finer --res")), "{}", pretty(&c.d));
}

#[test]
fn a_straight_edged_flat_stays_lean() {
    let s = Scratch::new("dxf-flat");
    let m = s.model("flat.ink", "(import \"std\")\n(body plate (shape (box 40 20 2)))\n");
    let out = s.path("flat.dxf");
    let d = ink(["slice", &m, "--target", "plate", "--cut-only", "--out", &out]);
    let polys = polylines(&out);
    let box_field = |q: [f64; 2]| {
        let (dx, dy) = (q[0].abs() - 20.0, q[1].abs() - 10.0);
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0)
    };
    let (air, material) = strays(&polys[0].1, box_field);
    assert!(polys.len() == 1 && polys[0].1.len() <= 12 && air <= 1e-6 && material <= 0.025, "{polys:?} air {air} material {material}");
    assert!(num(&d["max_outward_deviation_mm"]) <= 0.025 && d.get("warnings").is_none(), "{}", pretty(&d));
}

/// The exact section of a `w` mm square plate less `hole` (a distance, positive in the hole).
fn plate_less(w: f64, hole: impl Fn([f64; 2]) -> f64) -> impl Fn([f64; 2]) -> f64 {
    move |q: [f64; 2]| {
        let (dx, dy) = (q[0].abs() - w / 2.0, q[1].abs() - w / 2.0);
        (dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0)).max(hole(q))
    }
}

/// Whether two sides of a closed polyline that share no corner cross.
fn crosses_itself(p: &[[f64; 2]]) -> Option<(usize, usize)> {
    let side = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let m = p.len();
    (0..m).flat_map(|i| (i + 2..m).map(move |j| (i, j))).filter(|&(i, j)| (j + 1) % m != i).find(|&(i, j)| {
        let (a, b, c, d) = (p[i], p[(i + 1) % m], p[j], p[(j + 1) % m]);
        side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0
    })
}

#[test]
fn a_turned_rectangular_hole_is_cut_with_its_four_corners_at_any_accuracy() {
    let s = Scratch::new("dxf-slot");
    // A plain max of two slabs, no distance: following its slope once ran 11 mm past a corner, and the cut left
    // 5.5 mm of plate in the hole across 107k vertices; a corner cut across left 0.007 mm.
    let (cx, cy, hx, hy, deg) = (0.0137, -0.0291, 5.01, 2.003, 33.1f64);
    let (c, sn) = (deg.to_radians().cos(), deg.to_radians().sin());
    let (u, v) = (format!("(+ (* (- x {cx}) {c}) (* (- y {cy}) {sn}))"), format!("(+ (* (- x {cx}) {}) (* (- y {cy}) {c}))", -sn));
    let m = s.model("slot.ink", &format!("(import \"std\")\n(body plate (shape (max (box 20 20 2) (neg (max (- (abs {u}) {hx}) (- (abs {v}) {hy}))))))\n"));
    let slot = |q: [f64; 2]| {
        let (x, y) = (q[0] - cx, q[1] - cy);
        let (dx, dy) = ((x * c + y * sn).abs() - hx, (-x * sn + y * c).abs() - hy);
        -(dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0))
    };
    for extra in [&[][..], &["--accuracy", "0.3"], &["--accuracy", "1"]] {
        let c = cut(&s, &m, "slot.dxf", extra);
        for (rec, pts) in [&c.hole, &c.outer] {
            let (air, material) = strays(pts, plate_less(20.0, slot));
            assert!(pts.len() == 4 && air <= 1e-6 && material <= 1e-6, "{extra:?}: {pts:?} air {air} material {material}");
            assert!(num(&rec["max_inward_intrusion_mm"]) <= 1e-6 && num(&rec["max_outward_deviation_mm"]) <= 1e-6, "{}", pretty(&c.d));
        }
        assert!(c.d.get("warnings").is_none(), "{}", pretty(&c.d));
    }
}

#[test]
fn a_slot_narrower_than_a_cell_is_reported_not_folded() {
    let s = Scratch::new("dxf-sliver");
    // Turned 11 degrees, so the grid catches pieces of it.
    let (c, sn) = (11f64.to_radians().cos(), 11f64.to_radians().sin());
    let (u, v) = (format!("(+ (* x {c}) (* y {sn}))"), format!("(+ (* x {}) (* y {c}))", -sn));
    let m = s.model("sliver.ink", &format!("(import \"std\")\n(body plate (shape (max (box 20 20 2) (neg (max (- (abs {u}) 4) (- (abs {v}) 0.01))))))\n"));
    let out = s.path("sliver.dxf");
    let d = ink(["slice", &m, "--target", "plate", "--at", "0", "--out", &out]);
    let polys: Vec<Vec<[f64; 2]>> = polylines(&out).into_iter().map(|p| p.1).collect();
    let all: Vec<[f64; 2]> = polys.iter().flatten().copied().collect();
    assert!(polys.iter().all(|p| crosses_itself(p).is_none()) && all.len() < 1000, "{} vertices", all.len());
    let w = d["warnings"].as_array().map_or(0, Vec::len);
    assert!(w > 0 && num(&d["max_inward_intrusion_mm"]) > 1e-3, "a 0.02 mm slot under a 0.05 mm cell is not cut clean, and says so: {}", pretty(&d));
}

#[test]
fn two_overlapping_holes_are_cut_as_one_simple_loop() {
    let s = Scratch::new("dxf-pair");
    let m = s.model("pair.ink", "(import \"std\")\n(body plate (shape (max (box 30 30 2) (neg (- (len2 (- x 4.5) y) 5)) (neg (- (len2 (+ x 4.5) y) 5)))))\n");
    let holes = |q: [f64; 2]| (5.0 - (q[0] - 4.5).hypot(q[1])).max(5.0 - (q[0] + 4.5).hypot(q[1]));
    for (name, extra) in [("pair.dxf", &[][..]), ("coarse.dxf", &["--accuracy", "0.3"])] {
        let c = cut(&s, &m, name, extra);
        let (air, _) = strays(&c.hole.1, plate_less(30.0, holes));
        // Moved out of the holes, the sides beside the cusp where they meet once ran backward across each other.
        assert_eq!(crosses_itself(&c.hole.1), None, "{extra:?}: {:?}", c.hole.1);
        assert!(air <= 1e-6 && c.d.get("warnings").is_none(), "{extra:?}: plate left in the holes {air}: {}", pretty(&c.d));
    }
}

#[test]
fn ordinary_slice_removes_a_coplanar_join_but_keeps_a_real_slot() {
    let s = Scratch::new("coplanar");
    let model = s.model(
        "aligned.ink",
        r#"
(import "std")
(param overlap 0)
(param seam -0.05664062499998579)
(def top (box-bounds -8 8 4 6 -1 1))
(def side (box-bounds seam 5 -6 5 -1 1))
(def web (box-bounds -2 (+ seam overlap) -2 5 -1 1))
(body root (shape (min top side web)))
"#,
    );
    for overlap in ["0", "0.25", "-0.5"] {
        let out = s.path(&format!("section-{overlap}.dxf"));
        let d = s
            .ink([
                "slice",
                &model,
                "--param",
                &format!("overlap={overlap}"),
                "--axis",
                "z",
                "--at",
                "0",
                "--res",
                "0.25",
                "--accuracy",
                "0.012",
                "--keys",
                "kind,closed,points",
                "--compact",
                "--out",
                &out,
            ])
            .ok();
        assert!(d.get("unresolved").is_none(), "{}", pretty(&d));
        let loops = records(&d["loops"]);
        assert_eq!(loops.len(), 1);
        assert_eq!(loops[0]["closed"], true);
        assert_eq!(loops[0]["kind"], "outer");
        let polys = polylines(&out);
        assert_eq!(polys.len(), 1);
        let pts = &polys[0].1;
        assert_eq!(loops[0]["points"], serde_json::json!(pts));
        // Across y=0, an internal return trip adds two coincident crossings.
        let mut xs = Vec::new();
        for (&a, &b) in pts.iter().zip(pts.iter().cycle().skip(1)) {
            if (a[1] < 0.) != (b[1] < 0.) {
                xs.push(a[0] - a[1] * (b[0] - a[0]) / (b[1] - a[1]));
            }
        }
        xs.sort_by(f64::total_cmp);
        eprintln!("overlap {overlap}: {xs:?}");
        if overlap == "-0.5" {
            assert_eq!(xs.len(), 4);
            assert!((xs[2] - xs[1] - 0.5).abs() < 0.012);
        } else {
            assert_eq!(xs.len(), 2);
        }
    }
}
