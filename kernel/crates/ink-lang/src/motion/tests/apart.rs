use super::*;

const SPAN: (f64, f64) = (0.0, 1.0);

/// A bar along a machine: a block that stands, two that ride a carriage 40 mm along it, one that rides a lift of its
/// own, each `gap` off the bar at its nearest but the lift, whose block comes down to `low`.
fn machine(gap: f64, low: f64) -> ModelView {
    view(
        &format!(
            "(import \"std\")\n(t-span 0 1s)\n(def along (* 40mm (/ t 1s)))\n(def down (* 20mm (square (- 1 (/ t 1s)))))\n\
             (body bar (shape (box 200 4 4)))\n(body block (shape (box 10 10 10)))\n\
             (assembly carriage (instance near block (at (move 0 {y} 0))) (instance far block (at (move 0 -{y} 0))))\n\
             (assembly root (instance bar bar) (instance foot block (at (move -60 0 -{y})))\n\
               (instance carriage carriage (at) (slide x along)) (instance lift block (at (move -40 0 {z})) (slide z down)))\n\
             (def bar-in (shape-of root/bar))\n(def rest (min (shape-of root/foot) (shape-of root/carriage) (shape-of root/lift)))",
            y = 7.0 + gap,
            z = 7.0 + low
        ),
        SPAN,
    )
}

fn split(v: &mut ModelView, gap: f64) -> Option<Check> {
    let (a, b) = (field(v, "bar-in"), field(v, "rest"));
    v.set_motion(Some(SPAN)).unwrap();
    let claim = if gap > 0.0 { Claim::Clearance(a, b, gap) } else { Claim::Disjoint(a, b) };
    super::super::apart::by_motion(v, &claim, SPAN, ClaimOptions::default()).unwrap()
}

#[test]
fn what_moves_together_is_asked_together() {
    let mut v = machine(1.0, 1.0);
    let rest = field(&v, "rest");
    // The foot, the carriage's two blocks as one, and the lift.
    assert_eq!(super::super::apart::groups(&mut v, rest).len(), 3);
    for gap in [0.0, 0.8] {
        let c = split(&mut v, gap).expect("every group is clear");
        assert!(c.status == Status::Holds && c.holds_guaranteed() && c.motion.as_ref().is_some_and(|m| m.ranged), "{c:?}");
    }
    // One thing beside one thing has nothing to be split.
    let (a, one) = (field(&v, "bar-in"), v.doc.g.constant(1.0));
    assert!(super::super::apart::by_motion(&mut v, &Claim::Disjoint(a, one), SPAN, ClaimOptions::default()).unwrap().is_none());
}

/// A group that is not clear is never a yes for the whole: one that strikes the bar at a single moment, one nearer than
/// asked, and one that only sinks in as far as the accuracy lets it.
#[test]
fn one_group_that_is_not_clear_is_never_a_yes() {
    let c = split(&mut machine(1.0, -1.0), 0.0).expect("the lift's clash is the whole's");
    assert!(c.status == Status::Fails && c.accuracy.is_some(), "{c:?}");
    assert!(split(&mut machine(1.0, 0.5), 0.8).is_none_or(|c| c.status == Status::Fails));
    assert!(split(&mut machine(1.0, -0.02), 0.0).is_none_or(|c| c.status != Status::Holds));
}

/// Two blocks 0.04 mm into the bar from either side are each apart from it to the accuracy of 0.05, and hold 0.08 mm of
/// it between them.
#[test]
fn groups_apart_only_to_the_accuracy_are_not_the_whole_apart() {
    let src = "(import \"std\")\n(t-span 0 1s)\n(body thin (shape (box 40 40 0.08)))\n(body block (shape (box 10 10 10)))\n\
               (assembly root (instance thin thin) (instance up block (at (move 0 0 5)) (slide x (* 5mm (/ t 1s))))\n\
                 (instance under block (at (move 0 0 -5)) (slide y (* 5mm (/ t 1s)))))\n\
               (def bar-in (shape-of root/thin))\n(def rest (min (shape-of root/up) (shape-of root/under)))";
    assert!(split(&mut view(src, SPAN), 0.0).is_none());
}

#[test]
fn a_moving_member_must_miss_the_grown_box_for_the_whole_span() {
    for (gap, low, clear) in [(2.0, 2.0, true), (2.0, 0.5, false), (0.5, 2.0, false)] {
        let mut v = machine(gap, low);
        let (a, b) = (field(&v, "bar-in"), field(&v, "rest"));
        v.set_motion(Some(SPAN)).unwrap();
        for (a, b) in [(a, b), (b, a)] {
            let c = super::super::apart::distant(&mut v, &Claim::Clearance(a, b, 1.), SPAN, ClaimOptions::default()).unwrap();
            assert_eq!(c.is_some_and(|c| c.holds_guaranteed() && c.motion.is_some_and(|m| m.ranged)), clear);
        }
    }
}

#[test]
fn distant_members_leave_the_foot_to_check_and_must_miss_even_at_the_limit() {
    let clear = |shape: &str, joint: &str, foot: f64, allowance: f64, gap: f64| {
        let src = format!(
            "(import \"std\")\n(t-span 0 1s)\n(def T (/ t 1s))\n(param p 0)\n\
             (body bar (shape (box 200 4 4))) (body foot (shape (box 5 5 5))) (body arm (shape {shape}))\n\
             (assembly root (instance bar bar) (instance foot foot (at (move 0 0 -{foot}))) (instance arm arm {joint}))\n\
             (def bar-in (shape-of root/bar)) (def rest (min (shape-of root/foot) (shape-of root/arm)))"
        );
        let mut v = view(&src, SPAN);
        if allowance > 0. {
            v.doc.allowances.push((v.doc.param_index("p").unwrap(), allowance));
        }
        let (a, b) = (field(&v, "bar-in"), field(&v, "rest"));
        v.set_motion(Some(SPAN)).unwrap();
        super::super::apart::distant(&mut v, &Claim::Clearance(a, b, gap), SPAN, ClaimOptions::default()).unwrap().is_some()
    };

    // The far corner dips to 50 - hypot(40, 1) - 2 from the bar between the endpoints.
    let arm = "(move (box 40 2 2) 20 0 0)";
    let turn = "(at (move 0 0 50)) (turn y (* 720 T))";
    assert!(clear(arm, turn, 60., 0., 2.));
    assert!(!clear(arm, turn, 60., 0., 8.));
    // At T = 5/8 the growing arm points down, leaving only 13.4375 mm. It has no fixed box to sweep.
    assert!(!clear("(move (box (+ 1 (* 45 T)) 2 2) 20 0 0)", turn, 60., 0., 14.));
    assert!(!clear(arm, turn, 5., 0., 1.));

    // The orbiting block dips to height - hypot(31, 31). The wide sweep
    // reaches the gap in both cases, the finer one only in the second.
    let block = "(move (box 2 2 2) 30 0 30)";
    assert!(clear(block, "(at (move 0 0 49)) (turn y (* 360 T))", 60., 0., 2.));
    assert!(!clear(block, "(at (move 0 0 47.6)) (turn y (* 360 T))", 60., 0., 2.));

    let block = "(move (box 10 10 10) 0 0 p)";
    let slide = "(at (move 0 0 8.5)) (slide z (* 20mm (square (- 1 T))))";
    assert!(clear(block, slide, 60., 0.01, 1.));
    assert!(!clear(block, slide, 60., 1., 1.));
}
