//! Overhang support at the 45-degree limit: a support between the tested directions, a lookdown
//! handed from one part of a union to another, curved faces at tight accuracy, and faces one
//! degree past the limit, turned off the axes or concave.

use super::check_doc;
use ink::claims::Status::{self, Fails, Holds};

fn overhangs(defs: &str, part: &str, accuracy: f64) -> Status {
    check_doc(&format!("{defs} (require r (empty (overhangs {part} 0 45 1)) (accuracy {accuracy}))")).asserts.remove(0).check.status
}

/// A wall and a shelf on a gusset whose underside rises at slope k, flush against it.
const GUSSET: &str = "(fn gusset (k) (min (move (box 2 10 8) -1 0 4) (max (move (box 6 10 6) 3 0 5) (- (* k x) (- z 2)))))";

#[test]
fn leaning_column_holds_between_its_faces() {
    // Its only support runs along both pairs of faces at once, between the tested directions.
    let column = "(def leaning (warp (extrude-z (rect-2d 0.3 0.3) 0 8) (- x (* 0.7 z (cos (deg->rad 22.5)))) (- y (* 0.7 z (sin (deg->rad 22.5)))) z))";
    assert_eq!(overhangs(column, "leaning", 0.1), Holds);
}

#[test]
fn gusset_holds_where_its_lookdown_passes_into_the_wall() {
    // At 45 degrees, square or turned 30 degrees, and at 44 degrees past vertical turned: every
    // point's lookdown leaves the gusset for the wall where its own path meets it.
    assert_eq!(overhangs(GUSSET, "(gusset 1)", 0.01), Holds);
    assert_eq!(overhangs(GUSSET, "(rotate-z (gusset 1) 30)", 0.01), Holds);
    assert_eq!(overhangs(GUSSET, "(rotate-z (gusset (tan (deg->rad 46))) 30)", 0.01), Holds);
    // Its underside 46 degrees past vertical.
    assert_eq!(overhangs(GUSSET, "(rotate-z (gusset (tan (deg->rad 44))) 30)", 0.01), Fails);
}

#[test]
fn faces_one_degree_past_the_limit_fail_turned_or_concave() {
    let face = "(fn face (k) (rotate-z (max (move (box 10 10 6) 0 0 3) (- x (* k z) 1)) 30))";
    assert_eq!(overhangs(face, "(face 1)", 0.001), Holds);
    assert_eq!(overhangs(face, "(face (tan (deg->rad 46)))", 0.01), Fails);
    let countersink = "(def countersunk (max (box 40 20 12) (neg (move (min (extrude-z (circle-2d 3) -1 13) (+ (circle-2d 5) (* z (tan (deg->rad 46))))) 10 0 0))))";
    assert_eq!(overhangs(countersink, "countersunk", 0.01), Fails);
}

#[test]
fn slender_cone_at_the_limit_holds_to_tight_accuracy() {
    // Its face curves sharply across each lookdown: 0.5 mm across at the bed.
    assert_eq!(overhangs("(def cone (max (- (circle-2d 0.5) z) (slab-z 0 1)))", "cone", 0.01), Holds);
}
