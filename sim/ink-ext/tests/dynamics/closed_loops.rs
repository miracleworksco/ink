//! A servo's horn and a pinned link lifting a lid on two rated bearings, read as a rated design reads it: each bearing's share of
//! the hinge's load, the link's force and the servo's torque by hand, the ratings settled over the lift and the books balanced
//! (ink-dynamics' answers/closed_loops.rs has the model's own checks, each loop against its free bodies).
use crate::Scratch;
use ink_claims::{Claims, Design, Fact, Tool, about};
use ink_ext as ink;
use ink_ext::claims::{ClaimOptions, Status, run_asserts};
use std::path::Path;

/// The lid of examples/lid-link.ink: `held`, what holds its hinge (two bearings 30 mm either side of the link's plane), and
/// `rated`, what its parts carry as ratings.
fn lid(angle: &str, held: &str, rated: [&str; 2]) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(import "bearing.ink" as brg)
(def sx 28) (def sy -22) (def arm 12) (def along 40) (def rod 31)
(body horn (shape (move (box 12 4 3) 6 0 0)) (attr mass 2g) (frame tip (at (move arm 0 0))){})
(body lid (shape (move (box 120 3 80) 60 0 0)) (attr mass 150g) (frame lug (at (move along 0 0))){})
(fn kx (a) (+ sx (* arm (cos (deg->rad a)))))
(fn ky (a) (+ sy (* arm (sin (deg->rad a)))))
(fn far (a) (sqrt (+ (square (kx a)) (square (ky a)))))
(fn lift (a) (+ (atan2 (ky a) (kx a)) (acos (/ (- (+ (* along along) (square (far a))) (* rod rod)) (* 2 along (far a))))))
(assembly (flap (a 0))
  (instance horn horn (at (move sx sy 0)) (turn z a) (effort-limits -40N*mm 40N*mm))
  (instance lid lid (at) (turn z (rad->deg (lift a))))
  {held}
  (relate horn lid (pin-link (get (frame-of horn tip) "origin") (get (frame-of lid lug) "origin"))))
(assembly root (instance e (flap {angle})))
(require lid-ok (within-ratings root/e))"#,
        rated[0], rated[1]
    )
}

const BEARINGS: &str = "(instance ha brg.bearing (at (move 0 0 -30)))\n  (instance hb brg.bearing (at (move 0 0 30)))\n  (supports lid ha hb)";

/// What the lid's parts are rated for: the servo's torque, the hinge's pins' load and the link's pins' load.
const RATINGS: &str = r#"{
  "horn": {"servo-torque": {"ordered": [{"read": "peak-torque"}, {"number": 0.04, "unit": "N*m"}], "sizes": true, "from": "the servo's stall torque"}},
  "lid": {"hinge-load": {"ordered": [{"read": "radial-load"}, {"number": 1.5, "unit": "N"}], "sizes": true, "from": "the hinge's pins"},
          "link-load": {"ordered": [{"read": "tension"}, {"number": 3, "unit": "N"}], "sizes": true, "from": "the link's pins"}}
}"#;

fn written(dir: &Scratch, src: &str) -> std::path::PathBuf {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/dynamics");
    for f in ["bearing.ink", "ratings.json"] {
        std::fs::copy(fixtures.join(f), dir.0.join(f)).unwrap();
    }
    let file = dir.0.join("lid.ink");
    std::fs::write(&file, src).unwrap();
    file
}

/// By hand, the lid held level (the servo at -45 deg): its 1.4715 N at 60 mm is 88.3 N mm about the hinge, the link's line
/// passes 39.7 mm from it, so the link pushes with 2.224 N; the hinge holds what is left, 0.780 N, half on each bearing and none
/// along them; the servo's shaft, the link's moment about it and the horn's own weight, 20.97 N mm.
#[test]
fn a_lids_bearings_link_and_servo_carry_their_loads_by_hand() {
    let dir = Scratch::new("lid-link");
    let file = written(&dir, &lid("-45", BEARINGS, ["", ""]));
    let view = ink::view::ModelView::load_in(ink::registry(), &file, &[], 0.0).unwrap_or_else(|e| panic!("{}", e.message));
    let effort = ink_effort::Effort::new(Box::leak(Box::new(std::cell::RefCell::new(view))), "root").unwrap();
    let moment = effort.at(0).unwrap();
    let (design, tools) = (Design::default(), [&moment as &dyn Tool]);
    let mut claims = Claims::new(&design, &tools);
    let mut fact = |what: &str, on: &str| -> Fact { claims.answer(&about(what, on)) };
    let (tip, hinge_to_lug, rod) = ([28.0 + 12.0 * (-45f64).to_radians().cos(), -22.0 + 12.0 * (-45f64).to_radians().sin()], 40.0, 31.0);
    let far = f64::hypot(tip[0], tip[1]);
    let lift = tip[1].atan2(tip[0]) + ((hinge_to_lug * hinge_to_lug + far * far - rod * rod) / (2.0 * hinge_to_lug * far)).acos();
    let lug = [hinge_to_lug * lift.cos(), hinge_to_lug * lift.sin()];
    let u = [(tip[0] - lug[0]) / rod, (tip[1] - lug[1]) / rod];
    let weight = 0.150 * 9.81;
    let push = weight * 60.0 * lift.cos() / (lug[0] * u[1] - lug[1] * u[0]);
    let hinge = f64::hypot(-push * u[0], weight - push * u[1]);
    let torque = (tip[0] - 28.0) * push * u[1] - (tip[1] + 22.0) * push * u[0] + 0.002 * 9.81 * 6.0 * (-45f64).to_radians().cos();
    assert!((push + 2.224).abs() < 1e-3 && (hinge - 0.780).abs() < 1e-3 && (torque - 20.97).abs() < 1e-2, "{push} {hinge} {torque}");
    for bearing in ["ha", "hb"] {
        let on = format!("root/e/{bearing}");
        let (radial, axial) = (fact("radial-load", &on), fact("axial-load", &on));
        let got = radial.value.unwrap_or_else(|| panic!("{on}: {radial:?}"));
        assert!((got - 0.5 * hinge).abs() <= 1e-5 * hinge, "{on}'s radial load: {got} against {}: {radial:?}", 0.5 * hinge);
        assert!(axial.value.is_some_and(|x| x.abs() <= 1e-9), "{on}'s axial load: {axial:?}");
    }
    let tension = fact("tension", "root/e/lid");
    let got = tension.value.unwrap_or_else(|| panic!("{tension:?}"));
    assert!((got - push.abs()).abs() <= 1e-5 * push.abs(), "the link's force: {got} against {}: {tension:?}", push.abs());
    assert!(tension.notes.iter().any(|n| n.contains("the force root/e/horn~root/e/lid (pin-link) passes")), "{tension:?}");
    let servo = fact("torque", "root/e/horn");
    let got = servo.value.unwrap_or_else(|| panic!("{servo:?}"));
    assert!((got - torque).abs() <= 1e-5 * torque, "the servo's torque: {got} against {torque}: {servo:?}");
}

/// Swung up and down again the ratings settle, each answered from the model: the servo's torque, the hinge's load and the
/// link's force. The link is the part between the servo and the lid, so nothing is left uncovered, and every joint's own balance
/// adds up: its reaction, its bodies' weight, the link's push and their masses times their accelerations.
#[test]
fn a_swung_lids_ratings_settle_and_its_books_balance() {
    let dir = Scratch::new("lid-link-lift");
    let rated = [r#" (attr ratings (get (read-json "lid.json") "horn"))"#, r#" (attr ratings (get (read-json "lid.json") "lid"))"#];
    std::fs::write(dir.0.join("lid.json"), RATINGS).unwrap();
    let file = written(&dir, &lid("(- 7.5 (* 52.5 (cos (* 360deg/s t))))", "", rated));
    let mut v = ink::view::ModelView::load_in(ink::registry(), &file, &[], 0.0).unwrap_or_else(|e| panic!("{}", e.message));
    v.set_motion(v.doc.t_span).unwrap();
    let asserts = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts;
    for a in &asserts {
        assert_eq!(a.check.status, Status::Holds, "{}: {:?}", a.name, a.check.evidence);
    }
    assert!(asserts.iter().any(|a| a.name == "effort-limits:root/e/horn"), "{:?}", asserts.iter().map(|a| &a.name).collect::<Vec<_>>());
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ink")).args(["require", file.to_str().unwrap()]).output().unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&said).unwrap_or_else(|e| panic!("{e}: {said}"));
    let ok = json["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "lid-ok").unwrap_or_else(|| panic!("{said}"));
    assert!(ok["verdict"] == "yes" && ok["ratings"] == 3, "{}", serde_json::to_string_pretty(ok).unwrap());
    assert!(ok["books_balanced"]["forces"].as_u64().unwrap_or(0) > 0 && ok["books_balanced"]["moments"].as_u64().unwrap_or(0) > 0, "{ok}");
    assert!(!said.contains("books_do_not_balance") && !said.contains("no part between them") && !said.contains("moves_with"), "{said}");
}
