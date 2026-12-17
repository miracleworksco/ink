//! A motor turning a drum on bearings of its own through a shaft coupling, read as a rated design reads it: each bearing's
//! radial and axial load, each side its own bodies' (ink-dynamics' answers/shaft_coupling.rs has the model's own checks).
use crate::Scratch;
use ink_claims::{Claims, Design, Fact, Tool, about};
use ink_ext as ink;
use std::path::Path;

const SRC: &str = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(import "bearing.ink" as brg)
(body rotor (shape (move (cylinder-z 12 40) 0 0 20)) (attr mass 140g) (attr spin-inertia 10080g*mm2))
(body drum (shape (move (cylinder-z 30 50) 0 0 80)) (attr mass 1kg) (attr spin-inertia 450000g*mm2))
(assembly (hoist (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -1e4N*mm 1e4N*mm))
  (instance ra brg.bearing (at (move 0 0 5)))
  (instance rb brg.bearing (at (move 0 0 35)))
  (instance drum drum (at) (turn z a))
  (instance da brg.bearing (at (move 0 0 60)))
  (instance db brg.bearing (at (move 0 0 100)))
  (supports rotor ra rb)
  (supports drum da db)
  (relate rotor drum (shaft-coupling)))
(assembly root (instance h (hoist (* 1000 (/ t 1s) (/ t 1s)))))"#;

/// By hand: each pair of bearings, equally either side of its part's centre, holds half that part's weight across its bore and
/// nothing along it; the drum's weight never reaches the motor's bearings, nor the rotor's the drum's.
#[test]
fn each_sides_bearings_carry_their_own_parts_weight() {
    let dir = Scratch::new("shaft-coupling");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/dynamics");
    for f in ["bearing.ink", "ratings.json"] {
        std::fs::copy(fixtures.join(f), dir.0.join(f)).unwrap();
    }
    let file = dir.0.join("hoist.ink");
    std::fs::write(&file, SRC).unwrap();
    let view = ink::view::ModelView::load_in(ink::registry(), &file, &[], 0.0).unwrap_or_else(|e| panic!("{}", e.message));
    let effort = ink_effort::Effort::new(Box::leak(Box::new(std::cell::RefCell::new(view))), "root").unwrap();
    let moment = effort.at(0).unwrap();
    let (design, tools) = (Design::default(), [&moment as &dyn Tool]);
    let mut claims = Claims::new(&design, &tools);
    let mut fact = |what: &str, on: &str| -> Fact { claims.answer(&about(what, on)) };
    for (bearing, kg) in [("ra", 0.14), ("rb", 0.14), ("da", 1.0), ("db", 1.0)] {
        let on = format!("root/h/{bearing}");
        let (radial, axial) = (fact("radial-load", &on), fact("axial-load", &on));
        let want = 0.5 * kg * 9.81;
        let got = radial.value.unwrap_or_else(|| panic!("{on}: {radial:?}"));
        assert!((got - want).abs() <= 1e-5 * want, "{on}'s radial load: {got} against {want}: {radial:?}");
        assert!(radial.notes.iter().any(|n| n.contains("by statics")), "{radial:?}");
        assert!(axial.value.is_some_and(|x| x.abs() <= 1e-9), "{on}'s axial load: {axial:?}");
    }
    let tension = fact("tension", "root/h/drum");
    assert!(tension.value.is_none(), "a shaft coupling pulls nothing: {tension:?}");
}
