use super::*;

const SPAN: (f64, f64) = (0.0, 1.0);

/// A wheel 8 mm in radius with one tooth reaching `sqrt(10² + 0.5²)`, turning by `drive` beside a post `gap` mm past a
/// 10.02 mm radius, both on one tilted, shifted frame; `ask` is what is claimed of `wheel` and `post`.
fn scene(drive: &str, gap: f64, ask: &str) -> ModelView {
    let x = 10.02 + gap + 1.0;
    let src = format!(
        "(import \"std\")\n(t-span 0 1s)\n(def d {drive})\n(def slack (ranged -0.5 0.5 0))\n\
         (body wheel (shape (min (cylinder-z 8 4) (move (box 10 1 4) 5 0 0))))\n\
         (body post (shape (box 2 2 4)))\n\
         (assembly pair (instance wheel wheel (at) (turn z d)) (instance post post (at (move {x} 0 0))))\n\
         (assembly root (instance it pair (at (rot-x 30) (move 40 -7 3))))\n\
         (def wheel-in (shape-of root/it/wheel))\n(def post-in (shape-of root/it/post))\n(def asked {ask})"
    );
    view(&src, SPAN)
}

fn spun(v: &mut ModelView, gap: f64) -> Option<Check> {
    let (a, b) = (field(v, "asked"), field(v, "post-in"));
    let claim = if gap > 0.0 { Claim::Clearance(a, b, gap) } else { Claim::Disjoint(a, b) };
    as_spun(v, &claim, SPAN, ClaimOptions::default()).unwrap()
}

/// A drive no fold or period of the wheel's shortens.
const DRIVE: &str = "(* 700deg (+ (/ t 1s) (sin (* 200deg/s t))))";

#[test]
fn a_wheel_clear_of_all_its_turn_sweeps_is_clear_at_every_moment() {
    let mut v = scene(DRIVE, 1.0, "wheel-in");
    for gap in [0.0, 0.9] {
        let c = spun(&mut v, gap).expect("the round solid is clear");
        assert!(c.status == Status::Holds && c.holds_guaranteed() && c.motion.as_ref().is_some_and(|m| m.ranged), "{c:?}");
    }
}

/// What the round solid cannot show is never a yes: a gap the tooth breaks, a post it strikes, one it only nears.
#[test]
fn a_tooth_that_comes_too_near_is_never_a_yes() {
    for (gap, asked) in [(1.0, 1.1), (-0.5, 0.0), (0.2, 0.3)] {
        assert!(spun(&mut scene(DRIVE, gap, "wheel-in"), asked).is_none(), "post {gap} past the tooth, {asked} asked");
    }
    // The tooth is at the post at one moment alone.
    let mut v = scene("(* 360deg (/ t 1s) 0.99)", -0.5, "(rotate-x (move wheel-in 0 0 0) 0)");
    let claim = Claim::Disjoint(field(&v, "wheel-in"), field(&v, "post-in"));
    let c = claims::check(
        &mut {
            v.set_motion(Some(SPAN)).unwrap();
            v
        },
        claim,
        None,
        ClaimOptions::default(),
    )
    .unwrap();
    assert_eq!(c.status, Status::Fails, "{c:?}");
}

/// One that is carried round as it turns, or whose axis leans over, sweeps more than its round solid.
#[test]
fn only_a_wheel_that_turns_in_place_is_asked_as_round() {
    // The last turns in place, about an axis of its own away from the assembly's.
    let moving = [("(turn z d)", "(at) (slide x (* 5mm (/ t 1s)))", false), ("(turn x d)", "(at)", false), ("(turn z d)", "(at (move 3 0 0))", true)];
    for (turn, carried, round) in moving {
        let src = format!(
            "(import \"std\")\n(t-span 0 1s)\n(def d {DRIVE})\n(body wheel (shape (min (cylinder-z 8 4) (move (box 10 1 4) 5 0 0))))\n\
             (body post (shape (box 2 2 4)))\n(assembly spindle (instance wheel wheel (at) {turn}))\n\
             (assembly root (instance it spindle {carried}) (instance post post (at (move 30 0 0))))\n\
             (def asked (shape-of root/it/wheel))\n(def post-in (shape-of root/post))"
        );
        assert_eq!(spun(&mut view(&src, SPAN), 0.5).is_some(), round, "{turn} {carried}");
    }
}

/// Cut from a disc, a wheel leaves what its teeth do not reach, and that strikes a post the round solid would have
/// cleared away. Joined to a still hub it is still material added.
#[test]
fn a_wheel_cut_from_another_shape_is_not_asked_as_round() {
    let disc = "(place (cylinder-z 9.5 4) (at (rot-x 30) (move 40 -7 3)))";
    let mut v = scene(DRIVE, -1.5, &format!("(max {disc} (neg wheel-in))"));
    assert!(spun(&mut v, 0.0).is_none(), "the disc's rim is at the post whenever the tooth is not");
    let hub = "(place (cylinder-z 9.5 4) (at (rot-x 30) (move 40 -7 3)))";
    assert!(spun(&mut scene(DRIVE, 1.0, &format!("(min {hub} wheel-in)")), 0.0).is_some());
}

/// A placed part moved is that part at the place it is moved to: the same solid, its motion still known.
#[test]
fn a_moved_part_keeps_what_is_known_of_its_motion() {
    let mut v = scene(DRIVE, 1.0, "(move wheel-in slack 0.25 0)");
    let k = v.doc.params.iter().position(|p| p.name.contains("slack")).expect("the ranged slack");
    let (moved, own) = (field(&v, "asked"), field(&v, "wheel-in"));
    let placed = v.doc.placements();
    let within = v.doc.g.reachable(&[moved]);
    assert!(placed.iter().any(|(w, p)| within.contains(w) && v.doc.g.depends_on_t(p.at.r[0][0])), "its place is known");
    let (moved, own) = (Tape::new(&v.doc.g, moved), Tape::new(&v.doc.g, own));
    for i in 0..200 {
        let [x, y, z, s, t] = [0.137, 0.271, 0.389, 0.533, 0.719].map(|step| (f64::from(i) * step).fract());
        let mut at = v.ctx.clone();
        (at.t, at.params[k]) = (t, s - 0.5);
        let p = [30.0 + 24.0 * x, -18.0 + 22.0 * y, -6.0 + 18.0 * z];
        let there = ink_core::eval::eval_point(&own, &at, [p[0] - (s - 0.5), p[1] - 0.25, p[2]]);
        let here = ink_core::eval::eval_point(&moved, &at, p);
        assert!((here - there).abs() < 1e-9, "{p:?} at {t}: {here} and {there}");
    }
    assert!(spun(&mut v, 0.3).is_some(), "clear over all its slack");
    assert!(spun(&mut v, 0.6).is_none(), "0.5 mm of slack leaves about 0.5");
}

/// Every solid point of a wheel is in its round solid: the very tip of a tooth, a tooth far thinner than a slice of the
/// height wherever it lies in one, a taper, and a wheel known to
/// be up to 0.3 mm larger than it is drawn.
#[test]
fn a_round_solid_holds_all_of_its_wheel() {
    let body = |shape: &str| format!("(import \"std\")\n(def wheel {shape})");
    let hull = |v: &mut ModelView, wheel: u32| {
        let round = super::super::spun::round(v, wheel).expect("a round solid");
        Tape::new(&v.doc.g, round)
    };
    let holds = |v: &ModelView, tape: &Tape, wheel: u32, at: &Ctx, p: V3| {
        assert!(ink_core::eval::eval_point(&Tape::new(&v.doc.g, wheel), at, p) < 0.0, "{p:?} is not of the wheel");
        assert!(ink_core::eval::eval_point(tape, at, p) < 0.0, "{p:?} is outside its round solid");
    };
    let mut v = view(&body("(min (cylinder-z 8 4) (move (box 10 1 4) 5 0 0))"), SPAN);
    let wheel = field(&v, "wheel");
    let tape = hull(&mut v, wheel);
    for z in [-1.999_999, 0.0, 1.999_999] {
        holds(&v, &tape, wheel, &v.ctx.clone(), [9.999_999, 0.499_999, z]);
    }
    for k in 0..40 {
        let z = -1.95 + 3.9 * f64::from(k) / 39.0;
        let mut v = view(&body(&format!("(min (cylinder-z 8 4) (move (box 10 1 0.04) 5 0 {z}))")), SPAN);
        let wheel = field(&v, "wheel");
        let tape = hull(&mut v, wheel);
        holds(&v, &tape, wheel, &v.ctx.clone(), [9.999, 0.0, z]);
    }
    let mut v = view(&body("(max (- (sqrt (+ (* x x) (* y y))) (+ 9 (* 0.6 z))) (- (abs z) 2))"), SPAN);
    let wheel = field(&v, "wheel");
    let tape = hull(&mut v, wheel);
    for k in 0..640 {
        let z = -1.99 + 3.98 * f64::from(k) / 639.0;
        holds(&v, &tape, wheel, &v.ctx.clone(), [9.0 + 0.6 * z - 1e-6, 0.0, z]);
    }
    let mut doc = load(&body("(min (cylinder-z 8 4) (move (box 10 1 4) 5 0 0))"));
    let zero = doc.g.constant(0.0);
    doc.allowed(zero, 0.3, "how large it may be");
    let k = doc.allowances[0].0;
    let (ctx, _) = doc.ctx_at(&[], 0.0).unwrap();
    let mut v = ModelView::new(doc, ctx);
    let (wheel, more) = (field(&v, "wheel"), v.doc.g.var(Var::Param(k as u32)));
    let wheel = v.doc.g.sub(wheel, more);
    let tape = hull(&mut v, wheel);
    let mut at = v.ctx.clone();
    at.params[k] = 0.3;
    holds(&v, &tape, wheel, &at, [10.29, 0.0, 0.0]);
}

/// A frame that swells as it turns keeps its axis and its place, and is no turn: what it holds reaches out and back.
#[test]
fn a_wheel_that_swells_as_it_turns_is_not_asked_as_round() {
    let mut v = scene(DRIVE, 1.0, "wheel-in");
    let wheel = v.doc.placement_of(field(&v, "wheel-in")).or_else(|| v.doc.placements().into_iter().find(|(_, p)| v.doc.g.depends_on_t(p.at.r[0][0])).map(|p| p.1));
    let wheel = wheel.expect("the wheel's place");
    assert!(super::super::spun::spins(&v, &wheel, SPAN));
    let g = &mut v.doc.g;
    let t = g.var(Var::T);
    let (one, half) = (g.constant(1.0), g.constant(0.5));
    let grown = g.mul(half, t);
    let grown = g.add(one, grown);
    let r = wheel.at.r.map(|[x, y, z]| [g.mul(grown, x), g.mul(grown, y), z]);
    assert!(!super::super::spun::spins(&v, &crate::Placed { at: Xf { r, ..wheel.at }, ..wheel }, SPAN));
}

/// What is solved for at each moment shows no t where it is read, and a wheel sized by it is not one shape.
#[test]
fn a_wheel_solved_along_t_is_not_asked_as_round() {
    let there: fn(f64) -> f64 = |t| if (t - 0.37).abs() < 0.2 { 10.0 } else { 0.0 };
    for (shape, at) in [("(cylinder-z (+ 3 q) 4)", "(at)"), ("(cylinder-z 3 4)", "(at (move q 0 0))")] {
        let src = format!(
            "(import \"std\")\n(param q 0)\n(t-span 0 1s)\n(def d {DRIVE})\n(body wheel (shape (min {shape} (move (box 1 1 1) 1 0 0))))\n\
             (body post (shape (box 2 2 2)))\n(assembly spindle (instance wheel wheel (at) (turn z d)))\n\
             (assembly root (instance it spindle {at}) (instance post post (at (move 10 0 0))))\n\
             (def asked (shape-of root/it/wheel))\n(def post-in (shape-of root/post))"
        );
        let mut v = solved(&src, "q", Some(Solve("probe", true, there)));
        assert!(spun(&mut v, 0.0).is_none(), "{shape} {at}");
    }
}
