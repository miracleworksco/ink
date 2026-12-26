//! What stands for a gear, a ring or a rack in a search is asked over one tooth; what else the shape has is still asked.
use super::*;

/// Whether `r` holds of the parts, to a micron, and what it is shown by.
fn asked_of(src: &str) -> (bool, Option<&'static str>) {
    let span = (0.0, 2.0);
    let mut v = view(&format!("(import \"std\")\n(t-span 0 2s)\n{src}"), span);
    v.scope_question().unwrap();
    v.set_motion(Some(span)).unwrap();
    let claim = v.doc.asserts[0].claim.clone();
    v.search_boxes = 1 << 20;
    let c = claims::check(&mut v, claim, None, ClaimOptions { accuracy: Some(1e-3), ..Default::default() }).unwrap();
    (c.status == Status::Holds, c.note)
}

/// A 20-tooth gear turned 120 degrees on a rack along x above it, each with something of its own.
fn on_rack(gear: &str, rack: &str, slide: &str) -> (bool, Option<&'static str>) {
    asked_of(&format!(
        "(def a (* 120 (- (/ t 2s) 0.5)))\n(def teeth (extrude-z (involute-gear-2d 20 1 20 0) 0 5))\n\
         (def row (extrude-z (warp (involute-rack-2d 1 20 0.3) (+ x (* 0.5 pi)) (neg y) z) 0 5))\n\
         (def bar (max row (- (abs x) 30) (- y 6)))\n\
         (body p (shape {gear}))\n(body r (shape {rack}))\n\
         (assembly root (instance p p (at) (turn z a)) (instance r r (at (move 0 10 0)) (slide x (neg (* {slide} (deg->rad a))))))\n\
         (require r (disjoint (shape-of root/p) (shape-of root/r)))"
    ))
}

#[test]
fn a_gear_on_a_rack_is_searched_over_one_tooth_and_what_else_they_have_over_the_motion() {
    const FLAT: &str = "(subtract teeth (max (cylinder-z 2.5 20) (- y 2)))";
    for (gear, rack) in [("teeth", "bar"), (FLAT, "(min (subtract bar (rod-x 1 -40 40 4 2.5)) (box-bounds 20 34 3 20 0 5))")] {
        let (holds, note) = on_rack(gear, rack, "10");
        assert!(holds && note.is_some_and(|n| n.contains("the rack's row of teeth")), "{gear} {rack}: {holds} {note:?}");
    }
    for (gear, rack) in [
        // A bump past the gear's tips, between two teeth of the rack, on its back at an end, and its last tooth alone, out of step.
        ("(min teeth (rotate-z (box-bounds 9 13 -0.5 0.5 1 4) 70))", "bar"),
        ("(min teeth (max (cylinder-z 12 2) (- 11 x)))", "bar"),
        ("teeth", "(min bar (box-bounds -0.3 0.3 -1.2 0 1 4))"),
        ("teeth", "(min (max row (- (abs x) 12) (- y 6)) (box-bounds 12 14 -3 3 0 5))"),
        ("teeth", "(max (move row 1.5 0 0) (- 9 x) (- x 11) (- y 6))"),
        ("teeth", "(max (move row 1.5 0 0) (- (abs x) 30) (- y 6))"),
    ] {
        let (holds, note) = on_rack(gear, rack, "10");
        assert!(!holds, "{gear} {rack}: {note:?}");
    }
    // Teeth that keep step for a pitch and not for the travel: a rack slid too far a turn, or not along its own row.
    for (rack, slide) in [("bar", "10.4"), ("(rotate-z bar 2)", "10")] {
        let (holds, note) = on_rack("teeth", rack, slide);
        assert!(!holds, "{rack} {slide}: {note:?}");
    }
    // Turned about a line that is not its own.
    let off = |by: &str| {
        asked_of(&format!(
            "(def a (* 120 (- (/ t 2s) 0.5)))\n(body p (shape (move (extrude-z (involute-gear-2d 20 1 20 0) 0 5) {by} 0 0)))\n\
             (body r (shape (max (extrude-z (warp (involute-rack-2d 1 20 0.3) (+ x (* 0.5 pi)) (neg y) z) 0 5) (- (abs x) 30) (- y 6))))\n\
             (assembly root (instance p p (at) (turn z a)) (instance r r (at (move 0 10 0)) (slide x (neg (* 10 (deg->rad a))))))\n\
             (require r (disjoint (shape-of root/p) (shape-of root/r)))"
        ))
    };
    assert!(off("0").0 && !off("0.4").0 && !off("0.05").1.is_some_and(|n| n.contains("the rack's row of teeth")));
    // Shapes and slides that are not themselves a tooth on, whether or not they clear.
    for (gear, rack, slide) in [
        ("(move teeth 0.05 0 0)", "bar", "10"),
        ("teeth", "(rotate-z bar 0.01)", "10"),
        ("teeth", "(max (extrude-z (let ((k (clamp (floor (/ x pi)) -9 9))) (box-bounds 1 2 -1 6 0 5)) 0 5) (- y 6))", "10"),
    ] {
        let (_, note) = on_rack(gear, rack, slide);
        assert!(!note.is_some_and(|n| n.contains("the rack's row of teeth")), "{gear} {rack} {slide}: {note:?}");
    }
}

/// A ring of 56 teeth with four lugs round its rim repeats four times a turn, and by its teeth without them.
#[test]
fn a_ring_with_lugs_is_searched_over_one_tooth() {
    let asked = |ring: &str| {
        asked_of(&format!(
            "(def s (* 180 (/ t 2s)))\n(def rim (min (circle-2d 31) (repeat-polar (move (circle-2d 2) 31 0 0) 4)))\n\
             (def teeth (max (extrude-z (involute-gear-2d -56 1 20 0.1) 0 5) (extrude-z rim 0 5)))\n(body ring (shape {ring}))\n\
             (body arm (shape (box-bounds 0 1 0 1 40 41)))\n(body p (shape (extrude-z (involute-gear-2d 20 1 20 0.1) 0 5)))\n\
             (assembly root (instance ring ring (at)) (instance arm arm (at) (turn z s))\n\
             (instance p p (at (move 18 0 0) (frame-of arm)) (turn z (mesh-turn -56 20 0 (neg s)))))\n\
             (require r (disjoint (shape-of root/ring) (shape-of root/p)))"
        ))
    };
    let (holds, note) = asked("teeth");
    assert!(holds && note.is_some_and(|n| n.contains("searched over one period") || n.contains("repeats about its own axis")), "{holds} {note:?}");
    let (holds, note) = asked("(min teeth (box-bounds 20 22 -1 1 1 4))");
    assert!(!holds, "a block in the planet's way: {note:?}");
}
