//! What an effort says of the friction it leaves out. (No answer counts a joint's.)
use super::*;

/// A pulley that moves a cart by a belt over an idler, a cable chain to the cart, and a door that is none of theirs.
#[test]
fn an_effort_names_what_rubs_as_it_moves() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body wheel (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
        (body block (shape (box 20 20 10)) (attr mass 20g))
        (body link (shape (box-bounds 0 20 -12 12 -6 6)) (attr mass 5g) (attr bend-radius 28) (frame hinge-a (at (rot-x -90)))
          (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (assembly (axis (a 0))
          (instance motor wheel (at) (turn z a) (effort-limits -100N*mm 100N*mm))
          (instance idler wheel (at (move 400 0 0)) (turn z a))
          (instance cart block (at (move 100 -10 0)) (slide x (* 10 (deg->rad a))))
          (instance post block (at (move 100 60 0)))
          (relate motor cart (belt-span (vec (vec 0 -10 0) (vec (+ 100 (* 10 (deg->rad a))) -10 0)) 20N 0.95))
          (relate cart idler (belt-span (vec (vec (+ 100 (* 10 (deg->rad a))) -10 0) (vec 400 -10 0)) 20N 0.95))
          (relate idler motor (belt-span (vec (vec 400 10 0) (vec 0 10 0)) 20N 0.95))
          (drive ch (cable-chain link 18) (clamp post (axes (origin 0 0 0) (x 1 0 0) (z 0 0 1))) (clamp cart (axes (origin 0 0 0) (x 1 0 0) (z 0 0 1)))))
        (assembly (door (a 0)) (instance leaf block (at) (turn z a) (effort-limits -100N*mm 100N*mm)))
        (assembly root (instance x (axis (* 90 (sin (* 90deg/s t))))) (instance d (door (* 20 t (/ 1 1s)))))"#;
    let m = model(src);
    let of = |path: &str| m.effort_friction(m.actuators.iter().position(|a| a.path == path).unwrap()).unwrap_or_default();
    assert!(of("root/x/motor").ends_with(": root/x/motor, root/x/idler, root/x/cart, the cable chain root/x/ch"), "{}", of("root/x/motor"));
    assert!(of("root/d/leaf").ends_with(": root/d/leaf"), "{}", of("root/d/leaf"));
}

/// A belt drive that rides whole on a slide says nothing of the slide's friction, nor the slide of the belt's. An arm that carries a part its maker
/// rates is no motor its maker rates, whose own bearings are left out of what is said.
#[test]
fn what_carries_a_drive_does_not_rub_as_it_turns() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body wheel (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
        (body rotor (shape (cylinder-z 10 6)) (attr density 2.7g/cm3) (attr ratings (vec)))
        (body beam (shape (box 400 10 6)) (attr density 2.7g/cm3))
        (assembly arm (instance bar beam) (instance held rotor (at (move 0 0 20))))
        (assembly (gantry (y 0) (a 0))
          (instance beam beam (at (move 0 0 -20)) (slide y y) (effort-limits -4N 4N))
          (instance motor rotor (frame-of beam) (turn z a) (effort-limits -100N*mm 100N*mm))
          (instance idler wheel (at (move 200 0 0) (frame-of beam)) (turn z a))
          (relate motor idler (belt-drive 10 10 20N 0.95)))
        (assembly (swing (a 0)) (instance arm arm (at) (turn z a) (effort-limits -100N*mm 100N*mm)))
        (assembly root (instance g (gantry (* 5 (sin (* 90deg/s t))) (* 90 (sin (* 90deg/s t))))) (instance s (swing (* 20 t (/ 1 1s)))))"#;
    let m = model(src);
    let of = |path: &str| m.effort_friction(m.actuators.iter().position(|a| a.path == path).unwrap()).unwrap_or_default();
    for (motor, named) in [("root/g/motor", "root/g/idler"), ("root/g/beam", "root/g/beam"), ("root/s/arm", "root/s/arm")] {
        assert!(of(motor).ends_with(&format!(": {named}")), "{motor}: {}", of(motor));
    }
}
