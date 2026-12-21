//! std's mechanical features: hole cutters, moulded features, frame members and shaft features. Sizes are
//! hand calculations; faces are found by bisecting the field and must land within 1e-6, and the fields said
//! to be exact are read against the true distance at points whose nearest feature is an edge or corner.
//! A hole is exact outside (in the part's material) and, inside, never past the distance.

use ink::claims::{ClaimOptions, Status, run_asserts};
use ink::eval::eval_point;
use ink::lang::Value;
use ink::tape::Tape;
use ink::view::ModelView;
use std::path::Path;

struct Model(ModelView);

fn model(src: &str) -> Model {
    let doc = ink::load_str(&format!("(import \"std\")\n{src}"), "mech", Path::new(".")).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = doc.ctx(&[], 0.0).unwrap();
    Model(ModelView::new(doc, ctx))
}

impl Model {
    fn tape(&self, name: &str) -> Tape {
        let Value::Field(f, _) = self.0.doc.def(name).unwrap_or_else(|| panic!("no def {name}")).clone() else { panic!("{name} is not a field") };
        Tape::new(&self.0.doc.g, f)
    }
    fn at(&self, name: &str, p: [f64; 3]) -> f64 {
        eval_point(&self.tape(name), &self.0.ctx, p)
    }
    fn number(&self, name: &str) -> f64 {
        self.at(name, [0.0; 3])
    }
    /// Where `name`'s surface crosses from `a` to `b`, as the coordinate `i` there.
    fn face(&self, name: &str, a: [f64; 3], b: [f64; 3], i: usize) -> f64 {
        let t = self.tape(name);
        let p = |s: f64| [0, 1, 2].map(|k| a[k] + s * (b[k] - a[k]));
        let inside = |s: f64| eval_point(&t, &self.0.ctx, p(s)) < 0.0;
        let (mut lo, mut hi) = (0.0, 1.0);
        let start = inside(lo);
        assert_ne!(start, inside(hi), "{name}: no face between {a:?} and {b:?}");
        for _ in 0..80 {
            let m = 0.5 * (lo + hi);
            if inside(m) == start { lo = m } else { hi = m }
        }
        p(lo)[i]
    }
    fn claims(&mut self) -> Vec<(String, Status)> {
        run_asserts(&mut self.0, None, false, ClaimOptions::default()).unwrap().asserts.into_iter().map(|a| (a.name, a.check.status)).collect()
    }
    fn check_failures(&self) -> Vec<String> {
        self.0.doc.check_failures(&self.0.ctx, 0.0, &[])
    }
}

fn near(got: f64, want: f64, what: &str) {
    assert!((got - want).abs() < 1e-6, "{what}: {got} against {want}");
}

fn tan(deg: f64) -> f64 {
    deg.to_radians().tan()
}

#[test]
fn a_counterbore_has_its_faces_and_is_exact_in_the_material_round_it() {
    // M5 socket head: 5.5 clearance (ISO 273 medium) 12 deep under a 10 counterbore 5.4 deep
    let m = model("(def f (counterbore-hole 5.5 12 10 5.4))");
    near(m.face("f", [0.0, 0.0, -8.0], [4.0, 0.0, -8.0], 0), 2.75, "bore wall");
    near(m.face("f", [0.0, 0.0, -2.0], [8.0, 0.0, -2.0], 0), 5.0, "counterbore wall");
    near(m.face("f", [4.0, 0.0, -2.0], [4.0, 0.0, -8.0], 2), -5.4, "counterbore floor");
    near(m.face("f", [1.0, 0.0, -8.0], [1.0, 0.0, -20.0], 2), -12.0, "bottom");
    // open above: material-free up the bore at any height
    assert!(m.at("f", [0.0, 0.0, 50.0]) < 0.0 && m.at("f", [4.9, 0.0, 50.0]) < 0.0);
    // inside, beside the step's re-entrant edge (2.75, -5.4), it is short of the distance, never past it
    let v = m.at("f", [2.5, 0.0, -5.2]);
    assert!(v < 0.0 && v >= -(0.25f64.hypot(0.2)) - 1e-12, "inside, by the step's edge: {v}");
    near(m.at("f", [0.0, 1.0, -8.0]), -1.75, "inside the bore, square to its wall");
    // outside: below the bottom, and beyond the step's corner
    near(m.at("f", [0.0, 0.0, -15.0]), 3.0, "below the bottom");
    near(m.at("f", [3.0, 0.0, -9.0]), 0.25, "beside the bore");
    near(m.at("f", [0.0, 7.0, -7.0]), 2.0f64.hypot(1.6), "off the counterbore's floor edge");
    // the counterbore sunk in a plate takes an ISO 4762 M5 head (8.5 across, 5 high) below its face
    let mut m = model(
        "(def plate (subtract (move (box 30 30 10) 0 0 -5) (counterbore-hole (iso273-clearance 5 \"medium\") inf 10 5.4)))
(require head-sits (disjoint plate (move (cylinder-z 4.25 5) 0 0 -2.9)))
(require shank-clears (clearance plate (move (cylinder-z 2.5 20) 0 0 -10) 0.2))",
    );
    for (n, st) in m.claims() {
        assert_eq!(st, Status::Holds, "{n}");
    }
}

#[test]
fn a_countersink_has_its_cone_and_its_exact_distance_off_the_rim() {
    // 5.5 hole 12 deep, 11 countersink at 90 degrees: the cone is r = 5.5 + z, meeting the bore at z = -2.75
    let m = model("(def f (countersink-hole 5.5 12 11 90)) (def g (countersink-hole 5.5 12 11 82))");
    let (r1, r2) = (m.face("f", [0.0, 0.0, -1.0], [8.0, 0.0, -1.0], 0), m.face("f", [0.0, 0.0, -2.0], [8.0, 0.0, -2.0], 0));
    near(r1, 4.5, "cone at z -1");
    near(r1 - r2, 1.0, "the cone's slope, tan 45");
    near(m.face("f", [0.0, 0.0, -4.0], [4.0, 0.0, -4.0], 0), 2.75, "bore wall under the cone");
    near(m.face("f", [1.0, 0.0, -4.0], [1.0, 0.0, -20.0], 2), -12.0, "bottom");
    near(m.face("f", [0.0, 0.0, 3.0], [8.0, 0.0, 3.0], 0), 5.5, "above the face, its widest");
    let s = m.face("g", [0.0, 0.0, -1.0], [8.0, 0.0, -1.0], 0) - m.face("g", [0.0, 0.0, -2.0], [8.0, 0.0, -2.0], 0);
    near(s, tan(41.0), "the 82 degree cone's slope");
    // outside: square to the cone, and nearest the rim's edge (5.5, 0)
    near(m.at("f", [6.0, 0.0, -3.0]), 3.5 / 2f64.sqrt(), "off the cone");
    near(m.at("f", [8.0, 0.0, -2.0]), 2.5f64.hypot(2.0), "off the rim");
    // inside, near the cone's foot on the bore (2.75, -2.75): never past the distance
    let v = m.at("f", [2.6, 0.0, -2.6]);
    assert!(v < 0.0 && v >= -(0.15f64.hypot(0.15)) - 1e-12, "inside, by the cone's foot: {v}");
    near(m.at("f", [7.0, 0.0, -8.0]), 4.25, "off the bore below the cone");
}

#[test]
fn a_drilled_hole_ends_in_its_point_and_a_slot_is_obround() {
    // 6 drill, 10 to its full diameter, 118 point: the apex 3 / tan 59 below
    let h = 3.0 / tan(59.0);
    let m = model("(def f (drill-hole 6 10 118)) (def s (slot-hole 6 20 4)) (def through (drill-hole 6 inf 0))");
    near(m.face("f", [0.0, 0.0, -5.0], [0.0, 0.0, -20.0], 2), -10.0 - h, "the apex");
    near(m.face("f", [0.0, 1.5, -5.0], [0.0, 1.5, -20.0], 2), -10.0 - h + 1.5 / tan(59.0), "the point's cone");
    near(m.face("f", [0.0, 0.0, -5.0], [5.0, 0.0, -5.0], 0), 3.0, "wall");
    near(m.at("f", [0.0, 0.0, -15.0]), 5.0 - h, "below the apex");
    near(m.at("f", [0.0, 0.0, -10.0]), -(h * (59f64).to_radians().sin()), "inside, over the point");
    near(m.face("s", [0.0, 0.0, -2.0], [12.0, 0.0, -2.0], 0), 10.0, "slot end");
    near(m.face("s", [8.0, 0.0, -2.0], [8.0, 4.0, -2.0], 1), 8f64.sqrt(), "slot end's arc");
    near(m.face("s", [0.0, 0.0, -2.0], [0.0, 5.0, -2.0], 1), 3.0, "slot side");
    near(m.face("s", [0.0, 0.0, -2.0], [0.0, 0.0, -6.0], 2), -4.0, "slot floor");
    assert!(m.at("through", [0.0, 0.0, -1e6]) < 0.0, "through");
}

#[test]
fn standard_sizes_come_from_their_tables() {
    let m = model(
        "(def m6 (iso273-clearance 6 \"medium\")) (def m3f (iso273-clearance 3 \"fine\")) (def m20c (iso273-clearance 20 \"coarse\"))
(def m18f (iso273-clearance 1.8 \"fine\")) (def m7m (iso273-clearance 7 \"medium\")) (def m27c (iso273-clearance 27 \"coarse\"))
(def k (din6885-key 25)) (def b (nth k 0)) (def kh (nth k 1)) (def t1 (nth k 2)) (def t2 (nth k 3)) (def b30 (nth (din6885-key 30) 0))",
    );
    for (n, v) in [("m6", 6.6), ("m3f", 3.2), ("m20c", 24.0), ("m18f", 1.9), ("m7m", 7.6), ("m27c", 32.0), ("b", 8.0), ("kh", 7.0), ("t1", 4.0), ("t2", 3.3), ("b30", 8.0)] {
        near(m.number(n), v, n);
    }
    for (src, says) in [
        ("(def bad (iso273-clearance 9 \"medium\"))", "no M size"),
        ("(def bad (din6885-key 120))", "over 6 up to 110"),
        ("(def bad (iso273-clearance 6 \"loose\"))", "the series"),
    ] {
        let e = ink::load_str(&format!("(import \"std\")\n{src}"), "mech", Path::new(".")).err().unwrap_or_else(|| panic!("loaded {src}"));
        assert!(e.message.contains(says), "{src}: {}", e.message);
    }
    // Slot and keyway require length >= width; equality yields a circular cut.
    for bad in ["(def bad (slot-2d 6 4))", "(def bad (keyway 25 6 4 4))"] {
        let fails = model(bad).check_failures();
        assert!(!fails.is_empty(), "expected check failure for {bad}");
    }
    let eq = model("(def s (slot-2d 6 6)) (def k (keyway 25 6 4 6))");
    assert!(eq.check_failures().is_empty(), "unexpected check failures: {:?}", eq.check_failures());
    near(eq.face("s", [0.0, 0.0, 0.0], [5.0, 0.0, 0.0], 0), 3.0, "circular slot when l == w");
    near(eq.face("k", [0.0, 12.0, 3.0], [0.0, 12.0, 8.0], 2), 6.0, "circular keyway when len == w");
}

const FLOOR: &str = "(def floor (move (box 80 80 4) 0 0 -2))";

/// The fillet of radius `fr` in the corner of the floor (z = 0) and a wall at `w0` across its root leaning in
/// by `draft`: its face's distance across at height `z`.
fn fillet_at(w0: f64, fr: f64, draft: f64, z: f64) -> f64 {
    let c = w0 - fr * tan(draft) + fr / draft.to_radians().cos();
    c - (fr * fr - (fr - z) * (fr - z)).sqrt()
}

#[test]
fn a_boss_is_drafted_bored_and_filleted_into_its_floor() {
    let m = model(&format!("{FLOOR} (def f (on-floor floor (boss 10 4 12 1) 1 1))"));
    let wall = |z: f64| m.face("f", [3.0, 0.0, z], [8.0, 0.0, z], 0);
    near(wall(6.0), 5.0 - 6.0 * tan(1.0), "outer wall at z 6");
    near(wall(3.0) - wall(9.0), 6.0 * tan(1.0), "outer draft");
    near(m.face("f", [0.0, 0.0, 6.0], [0.0, 3.5, 6.0], 1), 2.0 + 6.0 * tan(1.0), "bore, widening up");
    near(m.face("f", [0.0, 0.0, 5.0], [0.0, 0.0, -1.0], 2), 0.0, "bore's blind bottom on the floor");
    near(m.face("f", [3.5, 0.0, 10.0], [3.5, 0.0, 14.0], 2), 12.0, "top");
    near(wall(0.3), fillet_at(5.0, 1.0, 1.0, 0.3), "root fillet at z 0.3");
    near(m.face("f", [20.0, 0.0, 1.0], [20.0, 0.0, -1.0], 2), 0.0, "the floor beyond");
    near(m.face("f", [0.0, 0.0, -1.0], [0.0, 0.0, -5.0], 2), -4.0, "the floor's underside, under the boss");
}

#[test]
fn a_rib_is_drafted_and_filleted_and_runs_into_a_boss() {
    let m = model(&format!("{FLOOR} (def f (on-floor floor (rib 30 10 3 1) 0.5 1)) (def g (on-floor floor (min (boss 10 4 12 1) (move (rib 27 10 3 1) 3 0 0)) 0.5 1))"));
    near(m.face("f", [15.0, 0.0, 5.0], [15.0, 4.0, 5.0], 1), 1.5 - 5.0 * tan(1.0), "side at z 5");
    near(m.face("f", [15.0, 0.0, 5.0], [15.0, -4.0, 5.0], 1), -(1.5 - 5.0 * tan(1.0)), "other side");
    near(m.face("f", [15.0, 0.0, 5.0], [15.0, 0.0, 12.0], 2), 10.0, "top");
    near(m.face("f", [15.0, 0.0, 5.0], [35.0, 0.0, 5.0], 0), 30.0, "end");
    near(m.face("f", [15.0, 0.0, 0.2], [15.0, 4.0, 0.2], 1), fillet_at(1.5, 0.5, 1.0, 0.2), "root fillet at z 0.2");
    // a rib into a boss, started inside its wall: the bore stays clear
    assert!(m.at("g", [6.0, 0.0, 5.0]) < 0.0 && m.at("g", [0.0, 0.0, 5.0]) > 0.0 && m.at("g", [0.0, 6.0, 5.0]) > 0.0);
}

#[test]
fn a_snap_hook_has_its_undercut_ramp_and_taper() {
    // 20 long, 2 thick at the root to 1.2 at the tip, 6 wide; hook 1 proud, its face 3 from the tip
    let m = model("(def f (cantilever-snap 20 2 1.2 6 1 3))");
    let top = |x: f64| 2.0 - 0.8 * x / 20.0;
    near(m.face("f", [10.0, 0.0, 0.5], [10.0, 0.0, 3.0], 2), top(10.0), "the taper at mid-length");
    near(m.face("f", [10.0, 0.0, 0.5], [10.0, 0.0, -1.0], 2), 0.0, "the back");
    near(m.face("f", [16.0, 0.0, 1.8], [17.5, 0.0, 1.8], 0), 17.0, "the retention face");
    near(m.face("f", [16.9, 0.0, 0.5], [16.9, 0.0, 3.0], 2), top(16.9), "under the undercut");
    let crest = top(17.0) + 1.0;
    near(m.face("f", [18.5, 0.0, 0.5], [18.5, 0.0, 3.0], 2), crest - (crest - 1.2) * 1.5 / 3.0, "the ramp");
    near(m.face("f", [19.0, 0.0, 0.6], [21.0, 0.0, 0.6], 0), 20.0, "the tip");
    near(m.face("f", [10.0, 0.0, 0.5], [10.0, 5.0, 0.5], 1), 3.0, "the side");
    assert!(m.at("f", [-1.0, 0.0, 1.0]) < 0.0, "the root runs on into its wall");
}

#[test]
fn an_enclosure_lip_sits_in_its_groove_with_the_clearance() {
    // a 60 x 40 box, corners 5 round, 2 wall; a 1 wide lip 2 high in a groove 0.2 clear
    let mut m = model(
        "(def g (rounded-rect-2d 60 40 5))
(def lip (enclosure-lip g 2 1 2))
(def lower (min (extrude-z (band-2d g -2 0) -20 0) lip))
(def upper (subtract (extrude-z (band-2d g -2 0) 0 20) (enclosure-groove g 2 1 2 0.2)))
(require apart (disjoint lower upper))
(require clear (clearance lip upper 0.19) (accuracy 0.002))
(require not-clearer (clearance lip upper 0.21) (accuracy 0.002))",
    );
    near(m.face("upper", [28.5, 0.0, 1.0], [28.5, 0.0, 3.0], 2), 2.2, "the groove's ceiling");
    near(m.face("upper", [28.5, 0.0, 1.0], [29.9, 0.0, 1.0], 0), 29.2, "the groove's outer wall");
    near(m.face("lower", [28.5, 0.0, 1.0], [29.9, 0.0, 1.0], 0), 29.0, "the lip's outer face");
    near(m.face("lower", [28.5, 0.0, 1.0], [28.5, 0.0, 3.0], 2), 2.0, "the lip's top");
    near(m.face("lower", [28.5, 0.0, 1.0], [27.0, 0.0, 1.0], 0), 28.0, "the lip's inner face, flush with the wall's");
    let results = m.claims();
    let status = |name: &str| results.iter().find(|(n, _)| n == name).map(|(_, s)| *s).unwrap_or_else(|| panic!("missing claim {name}"));
    assert_eq!(status("apart"), Status::Holds);
    assert_eq!(status("clear"), Status::Holds);
    assert_eq!(status("not-clearer"), Status::Fails);
}

#[test]
fn mitred_members_close_a_corner_flush() {
    let mut m = model(
        "(def a (miter-cut (rect-2d 20 10) 100 45 30))
(def m (miter-cut (rect-2d 20 10) 100 45 45))
(def b (warp m z y x))
(require apart (disjoint m b))
",
    );
    near(m.face("a", [5.0, 0.0, 20.0], [5.0, 0.0, -10.0], 2), 5.0, "the start, z = x tan 45, at x 5");
    near(m.face("a", [-5.0, 0.0, 20.0], [-5.0, 0.0, -10.0], 2), -5.0, "and at x -5");
    near(m.face("a", [5.0, 0.0, 50.0], [5.0, 0.0, 110.0], 2), 100.0 - 5.0 * tan(30.0), "the end, z = len - x tan 30");
    near(m.face("a", [0.0, 0.0, 50.0], [0.0, 0.0, 110.0], 2), 100.0, "the length on the axis");
    near(m.face("a", [0.0, 0.0, 50.0], [15.0, 0.0, 50.0], 0), 10.0, "the profile");
    // flush: material on both sides of the shared plane, a billionth off it
    assert!(m.at("m", [3.0, 0.0, 3.0 + 1e-9]) < 0.0 && m.at("b", [3.0 + 1e-9, 0.0, 3.0]) < 0.0);
    assert!(m.at("m", [3.0 + 1e-9, 0.0, 3.0]) > 0.0 && m.at("b", [3.0, 0.0, 3.0 + 1e-9]) > 0.0);
    for (n, st) in m.claims() {
        assert_eq!(st, Status::Holds, "{n}");
    }
}

#[test]
fn a_coped_tube_sits_flush_on_its_target() {
    // a 20 x 2 round tube coped onto a 30 tube at 90 and at 60 degrees
    for deg in [90.0f64, 60.0] {
        let mut m = model(&format!(
            "(def tube (cope-tube (ring-2d 8 10) 80 15 {deg}))
(def u (vec 0 (sin (deg->rad {deg})) (cos (deg->rad {deg}))))
(def target (max (- (norm (- here (* (dot here u) u))) 15) (- (abs (dot here u)) 100)))
(require apart (disjoint tube target))
(require sits (touches tube target))"
        ));
        let (s, c) = (deg.to_radians().sin(), deg.to_radians().cos());
        // the end's face on the target: (y cos - z sin)^2 + x^2 = 15^2
        for (x, y) in [(9.0, 0.0), (0.0, 9.0), (0.0, -9.0), (6.0, 6.0), (-6.5, -6.5)] {
            let want = (y * c + (225.0f64 - x * x).sqrt()) / s;
            near(m.face("tube", [x, y, 60.0], [x, y, 0.0], 2), want, &format!("{deg}: the cope at ({x}, {y})"));
        }
        near(m.face("tube", [9.0, 0.0, 60.0], [9.0, 0.0, 90.0], 2), 80.0, "the far end");
        for (n, st) in m.claims() {
            assert_eq!(st, Status::Holds, "{deg}: {n}");
        }
    }
    // Oblique 30° cope of a wide profile must keep only the outgoing side (no material below the cylinder at y = 18, no spurious flat cut at z = 0 for y = -18).
    let ob = model("(def wide (cope-tube (rect-2d 10 40) 80 12 30))");
    assert!(ob.check_failures().is_empty(), "unexpected check failures: {:?}", ob.check_failures());
    assert!(ob.at("wide", [0.0, 18.0, 5.0]) > 0.0, "no material below the target cylinder on the wrong side");
    assert!(ob.at("wide", [0.0, 18.0, 60.0]) < 0.0, "material above the target cylinder on the outgoing side");
    assert!(ob.at("wide", [0.0, -18.0, -5.0]) < 0.0, "outgoing side extends past z = 0 to meet the oblique cylinder");
    for bad in ["(def c (cope-tube (ring-2d 8 10) 80 15 0))", "(def c (cope-tube (ring-2d 8 10) 80 15 180))"] {
        let fails = model(bad).check_failures();
        assert!(!fails.is_empty(), "expected check failure for {bad}");
    }
}

#[test]
fn a_stepped_shaft_has_its_diameters_shoulders_and_chamfers() {
    let m = model("(def f (stepped-shaft (vec (vec 20 30 1 0) (vec 30 10) (vec 25 40 0 1.5)))) (def g (stepped-shaft (vec (vec 20 10) (vec 20 10 0 1))))");
    let r = |z: f64| m.face("f", [0.0, 0.0, z], [0.0, 20.0, z], 1);
    near(r(15.0), 10.0, "first section");
    near(r(35.0), 15.0, "collar");
    near(r(60.0), 12.5, "last section");
    near(r(0.5), 9.5, "bottom chamfer");
    near(r(79.0), 12.0, "top chamfer");
    near(m.face("f", [12.0, 0.0, 25.0], [12.0, 0.0, 35.0], 2), 30.0, "shoulder");
    near(m.face("f", [14.0, 0.0, 35.0], [14.0, 0.0, 45.0], 2), 40.0, "collar's top");
    near(m.face("f", [0.0, 0.0, 70.0], [0.0, 0.0, 90.0], 2), 80.0, "top, on the axis");
    near(m.face("f", [5.0, 0.0, 10.0], [5.0, 0.0, -1.0], 2), 0.0, "bottom");
    near(m.face("g", [0.0, 0.0, 10.0], [0.0, 20.0, 10.0], 1), 10.0, "two sections of one diameter");
    near(m.face("g", [0.0, 0.0, 19.5], [0.0, 20.0, 19.5], 1), 9.5, "and its top chamfer");
}

#[test]
fn a_keyway_and_ring_groove_cut_a_shaft_to_their_standards() {
    // 25 shaft: DIN 6885-1 key 8 x 7, keyseat 4 deep, hub 3.3; a 30 long keyseat; DIN 471's 25 ring groove 23.9 x 1.3
    let m = model(
        "(def k (din6885-key 25))
(def shaft (subtract (cylinder-z 12.5 200) (keyway 25 (nth k 0) (nth k 2) 30) (move (retaining-ring-groove 23.9 1.3) 0 0 50)))
(def cut (keyway 25 8 4 30))
(def hub (subtract (extrude-z (ring-2d 12.5 25) 0 30) (hub-keyway 25 (nth k 0) (nth k 3))))
(def groove (retaining-ring-groove 23.9 1.3))",
    );
    near(m.face("shaft", [0.0, 0.0, 15.0], [0.0, 12.0, 15.0], 1), 8.5, "keyseat floor, 4 below the top");
    near(m.face("shaft", [0.0, 10.0, 15.0], [6.0, 10.0, 15.0], 0), 4.0, "keyseat side");
    near(m.face("shaft", [0.0, 10.0, 15.0], [0.0, 10.0, 35.0], 2), 30.0, "keyseat's round end, at its middle");
    near(m.face("shaft", [3.0, 10.0, 15.0], [3.0, 10.0, 35.0], 2), 26.0 + 7.0f64.sqrt(), "and off its middle");
    near(m.at("cut", [0.0, 10.0, 31.0]), 1.0, "past its end");
    near(m.at("cut", [6.0, 8.0, 15.0]), 2.0f64.hypot(0.5), "off the floor's edge");
    near(m.face("hub", [0.0, 14.0, 15.0], [0.0, 20.0, 15.0], 1), 15.8, "hub keyway, 3.3 beyond the bore");
    near(m.face("hub", [0.0, 14.0, 15.0], [6.0, 14.0, 15.0], 0), 4.0, "hub keyway side");
    near(m.face("shaft", [0.0, -10.0, 50.0], [0.0, -13.0, 50.0], 1), -11.95, "ring groove's bottom");
    near(m.face("shaft", [0.0, -12.2, 50.0], [0.0, -12.2, 52.0], 2), 50.65, "ring groove's side");
    near(m.at("groove", [0.0, 11.0, 1.0]), 0.95f64.hypot(0.35), "off the groove's corner");
    near(m.at("groove", [0.0, 20.0, 0.0]), -0.65, "in the groove, beyond the shaft");
}

#[test]
fn a_straight_sided_spline_has_its_teeth() {
    // ISO 14 light 6 x 23 x 26: 6 teeth 6 wide
    let m = model("(def f (extrude-z (spline-2d 6 23 26 6) -5 5))");
    near(m.face("f", [10.0, 0.0, 0.0], [14.0, 0.0, 0.0], 0), 13.0, "major");
    let (s, c) = (30f64.to_radians().sin(), 30f64.to_radians().cos());
    let between = m.face("f", [10.0 * c, 10.0 * s, 0.0], [14.0 * c, 14.0 * s, 0.0], 0) / c;
    near(between, 11.5, "minor, between teeth");
    near(m.face("f", [12.0, 0.0, 0.0], [12.0, 4.0, 0.0], 1), 3.0, "flank");
    let (s, c) = (60f64.to_radians().sin(), 60f64.to_radians().cos());
    near(m.face("f", [10.0 * c, 10.0 * s, 0.0], [14.0 * c, 14.0 * s, 0.0], 0) / c, 13.0, "the next tooth");
    near(m.at("f", [0.0, 0.0, 0.0]), -5.0, "centre: the ends nearest");
}
