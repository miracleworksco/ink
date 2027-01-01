use super::*;

mod apart;
mod chains;
mod frames;
mod riding;
mod scopes;
mod spun;
mod stands;

#[test]
fn outer_placements_exclude_shapes_nested_in_a_corner() {
    let mut doc = load("");
    let at = doc.identity();
    let g = &mut doc.g;
    let (x, y, one) = (g.var(Var::X), g.var(Var::Y), g.constant(1.0));
    let shared = g.add(x, y);
    let edge = g.sub(shared, one);
    let corner = g.corner_reach(edge, y, one, one);
    let named = g.tag("sibling", shared);
    let placed = |shape| (shape, crate::Placed { shape, at });
    assert_eq!(outer_placements(g, vec![placed(shared), placed(corner)]), [placed(corner)]);
    let all = vec![placed(shared), placed(edge), placed(corner), placed(named)];
    assert_eq!(outer_placements(g, all), [placed(corner), placed(named)]);
}

pub(super) fn load(src: &str) -> crate::Doc {
    static CORE: crate::Registry = crate::Registry::new(&[]);
    crate::Doc::load_str_in(&CORE, src, "t", std::path::Path::new("."), &[]).unwrap()
}

pub(super) fn view(src: &str, span: (f64, f64)) -> ModelView {
    let doc = load(src);
    let (ctx, _) = doc.ctx_at(&[], span.0).unwrap();
    ModelView::new(doc, ctx)
}

pub(super) fn field(v: &ModelView, name: &str) -> u32 {
    let crate::Value::Field(f, _) = v.doc.def(name).unwrap().clone() else { panic!("{name} is no field") };
    f
}

/// The model's asserts, checked with t ranged over its span.
pub(super) fn asserted(src: &str) -> Vec<claims::AssertResult> {
    let mut v = view(src, (0.0, 1.0));
    v.set_motion(v.doc.t_span).unwrap();
    claims::run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts
}

/// A solve of param 0, named, read along t or not, and its value at a moment.
#[derive(Clone)]
pub(super) struct Solve(pub(super) &'static str, pub(super) bool, pub(super) fn(f64) -> f64);

impl crate::Form for Solve {
    fn name(&self) -> &str {
        self.0
    }
    fn provider(&self, _: &crate::Doc) -> Option<std::sync::Arc<dyn crate::ParamProvider>> {
        Some(std::sync::Arc::new(self.clone()))
    }
}

impl crate::ParamProvider for Solve {
    fn name(&self) -> &str {
        self.0
    }
    fn owns(&self) -> &[usize] {
        &[0]
    }
    fn uses_t(&self) -> bool {
        self.1
    }
    fn provide(&self, params: &mut [f64], t: f64) -> Result<Option<String>, crate::Refused> {
        params[0] = (self.2)(t);
        Ok(None)
    }
}

/// A view of src with t ranged over 0..1, the param probed given by the solve.
pub(super) fn solved(src: &str, probed: &str, solve: Option<Solve>) -> ModelView {
    let mut doc = load(src);
    if let Some(solve) = solve {
        let form = crate::parse(&format!("(probe {probed})")).unwrap().remove(0);
        doc.keep_form("probe", "probe", &form, std::sync::Arc::new(solve), crate::Reads::default()).unwrap();
    }
    let (ctx, _) = doc.ctx_at(&[], 0.0).unwrap();
    let mut v = ModelView::new(doc, ctx);
    v.set_motion(Some((0.0, 1.0))).unwrap();
    v
}

fn tooth(src: &str) -> Option<f64> {
    let mut v = view(src, (0.0, 1.0));
    let (a, b) = (field(&v, "sa"), field(&v, "sb"));
    let k = v.t_param();
    let d = drive(&mut v, &Claim::Disjoint(a, b), &[a, b], (0.0, 1.0), k, None)?;
    Some(10.0 * (d.window.1 - d.window.0) / d.travel)
}

#[test]
fn a_drive_repeats_by_the_teeth_it_turns() {
    let head = "(import \"std\")\n(t-span 0 1s)\n(def drive (* 3600 (square (/ t 1s))))\n\
                (fn gear (n) (extrude-z (involute-gear-2d n 1 20 0.05) 0 5))\n\
                (body g12 (shape (gear 12)))\n(body g15 (shape (gear 15)))\n(body g45 (shape (gear 45)))\n(body post (shape (box 2 2 5)))\n";
    let near = |got: Option<f64>, want: f64| matches!(got, Some(w) if (w - want).abs() < 1e-9 * want);
    let post = format!("{head}(assembly root (instance g g12 (at) (turn z drive)) (instance p post (at (move 9 0 2.5))))\n(def sa (shape-of root/g))\n(def sb (shape-of root/p))");
    assert!(near(tooth(&post), 1.0 / 12.0), "{:?}", tooth(&post));
    let pair = format!(
        "{head}(assembly root (instance p g15 (at) (turn z drive)) (instance w g45 (at (move (mesh-distance 15 45 1) 0 0)) (turn z (mesh-turn 15 45 0 drive))))\n\
         (def sa (shape-of root/p))\n(def sb (shape-of root/w))"
    );
    assert!(near(tooth(&pair), 1.0 / 15.0), "{:?}", tooth(&pair));
    let authored = pair.replace("(mesh-turn 15 45 0 drive)", "(* (/ -1 3) drive)");
    assert!(near(tooth(&authored), 1.0 / 15.0), "{:?}", tooth(&authored));
    let arm = format!(
        "{head}(assembly geared (instance g g12) (instance a post (at (move 0 8 2.5))))\n\
         (assembly root (instance g geared (at) (turn z drive)) (instance p post (at (move 9 0 2.5))))\n\
         (def sa (shape-of root/g))\n(def sb (shape-of root/p))"
    );
    assert!(near(tooth(&arm), 1.0), "{:?}", tooth(&arm));
    let tilted = format!(
        "{head}(assembly root (instance g g12 (at (rot-x 10)) (turn z drive)) (instance p post (at (move 9 0 2.5))))\n(def sa (shape-of root/g))\n(def sb (shape-of root/p))"
    );
    assert!(near(tooth(&tilted), 1.0 / 12.0), "{:?}", tooth(&tilted));
    let off = format!("{head}(assembly root (instance g g12 (at) (turn x drive)) (instance p post (at (move 9 0 2.5))))\n(def sa (shape-of root/g))\n(def sb (shape-of root/p))");
    assert!(near(tooth(&off), 1.0), "{:?}", tooth(&off));
    // A fold whose pitch is worked out from a param is a fold of a number at the param's value.
    let folded = "(import \"std\")\n(t-span 0 1s)\n(param blades 7)\n(def sector (/ (* 2 pi) blades))\n\
                  (def off (- (mod (+ (atan2 y x) (* 0.5 sector)) sector) (* 0.5 sector)))\n\
                  (body fan (shape (max (- (abs (* (len2 x y) off)) 0.3) (- (len2 x y) 9) (- (abs z) 2))))\n(body post (shape (box 2 2 5)))\n\
                  (assembly root (instance g fan (at) (turn z (* 360 (/ t 1s)))) (instance p post (at (move 12 0 2.5))))\n(def sa (shape-of root/g))\n(def sb (shape-of root/p))";
    assert!(near(tooth(folded), 10.0 / 7.0), "{:?}", tooth(folded));
    let mut v = view("(t-span 0 1s)\n(def a (* 3600000000 (square (/ t 1s))))\n(def f (+ (sin (deg->rad a)) (cos (deg->rad a))))", (0.0, 1.0));
    let (f, k) = (field(&v, "f"), v.t_param());
    let d = drive(&mut v, &Claim::Empty(f), &[f], (0.0, 1.0), k, None).expect("a drive");
    assert!((1e7 * (d.window.1 - d.window.0) / d.travel - 1.0).abs() < 1e-9, "{:?}", d.window);
    let mut v = view(
        "(t-span 0 1s)\n(def a (* 3600000000 (square (/ t 1s))))\n(def b (* 1000000000 (+ (sin a) (cos (deg->rad a)))))\n\
         (def f (sin (deg->rad b)))",
        (0.0, 1.0),
    );
    let (f, k) = (field(&v, "f"), v.t_param());
    let d = drive(&mut v, &Claim::Empty(f), &[f], (0.0, 1.0), k, None).expect("a drive");
    assert!(d.window.1 - d.window.0 < 1e-6 * d.travel, "{:?}", d.window);
}

/// 2 pi / 21 as a float overruns the circle: the fold has no turn symmetry and its
/// drive no period short of a whole turn. Its cover repeats by a blade, and the
/// claim, asked of it first, is shown over one blade's turn.
#[test]
fn a_fold_that_overruns_the_circle_repeats_by_a_blade_in_its_cover() {
    let src = "(import \"std\")\n(t-span 0 1s)\n(param blades 21)\n(def sector (/ (* 2 pi) blades))\n\
               (def off (- (mod (+ (atan2 y x) (* 0.5 sector)) sector) (* 0.5 sector)))\n\
               (body fan (shape (max (- (abs (* (len2 x y) off)) 0.3) (- (len2 x y) 9) (- (abs z) 2))))\n(body post (shape (box 2 2 5)))\n\
               (assembly root (instance g fan (at) (turn z (* 360 (/ t 1s)))) (instance p post (at (move 12 0 2.5))))\n(def sa (shape-of root/g))\n(def sb (shape-of root/p))";
    assert!(tooth(src).is_none_or(|w| w > 9.99), "{:?}", tooth(src));
    let mut v = view(src, (0.0, 1.0));
    let claim = Claim::Disjoint(field(&v, "sa"), field(&v, "sb"));
    let (cover, covers) = covered(&mut v, &claim).expect("a cover");
    let k = v.t_param();
    // Read as it is, the cover is a shape with no turn symmetry; placed as a cover, one
    // of the fold's.
    assert!(drive(&mut v, &cover, &cover.fields(), (0.0, 1.0), k, None).is_none_or(|d| d.window.1 - d.window.0 > 0.99 * d.travel));
    v.covers = covers;
    let d = drive(&mut v, &cover, &cover.fields(), (0.0, 1.0), k, None).expect("a drive");
    v.covers.clear();
    assert!((21.0 * (d.window.1 - d.window.0) / d.travel - 1.0).abs() < 1e-9 && d.slack > 0.0 && d.slack < 1e-12, "{:?} {}", d.window, d.slack);
    let Ok(Ranged::Decided(c)) = ranged(&mut v, &claim, None, (0.0, 1.0), ClaimOptions::default(), None) else { panic!("decided") };
    assert!(c.status == Status::Holds && c.note == Some(DRIVE), "{c:?}");
}

#[test]
fn an_integer_pitch_shortens_an_authored_drive_over_ten_seconds() {
    let span = (0.0, 10.0);
    for rate in [360, 1000] {
        let mut v = view(&format!("(import \"std\")\n(t-span 0 10s)\n(def d (* {rate} (/ t 1s)))\n(def r (mod d 3))"), span);
        let (r, d, k) = (field(&v, "r"), field(&v, "d"), v.t_param());
        let dr = drive(&mut v, &Claim::Empty(r), &[r], span, k, Some(d)).expect("an exact three-unit period");
        assert_eq!(dr.node, d);
        assert_eq!(dr.range, (0.0, 10.0 * f64::from(rate)));
        assert!(dr.window.0 == 0.0 && (3.0..=3.0_f64.next_up()).contains(&dr.window.1));
    }
}

#[test]
fn a_drive_is_found_in_a_few_readings() {
    let n = 4096;
    let src: String = std::iter::once("(t-span 0 1s)\n(def a0 (/ t 1s))\n".to_string()).chain((1..=n).map(|i| format!("(def a{i} (+ a{} 1))\n", i - 1))).collect();
    let mut v = view(&src, (0.0, 1.0));
    let (f, k) = (field(&v, &format!("a{n}")), v.t_param());
    let tries = tries(&v, &[f], k).expect("t is read");
    assert!(tries.len() <= 2, "{} readings", tries.len());
    assert!(drive(&mut v, &Claim::Empty(f), &[f], (0.0, 1.0), k, None).is_none());
}

#[test]
fn a_drive_repeats_at_the_authored_gear_ratios() {
    let span = (0.0, 1.0);
    let mut v = view(
        "(t-span 0 1s)\n(def d (* 36000 (square (/ t 1s))))\n\
         (def a (sin (deg->rad (* (/ 1 3) d))))\n(def b (cos (deg->rad (* (/ 1 6) d))))\n(def f (+ a b))",
        span,
    );
    let f = field(&v, "f");
    let k = v.t_param();
    let d = drive(&mut v, &Claim::Empty(f), &[f], span, k, None).expect("a common period for the two ratios");
    assert!((2160.0..=2160.0 + 1e-10).contains(&(d.window.1 - d.window.0)), "{:?}", d.window);

    let opts = ClaimOptions { in_pieces: true, ..ClaimOptions::default() };
    let Ranged::Decided(c) = ranged_whole(&mut v, &Claim::Value(f, Cmp::Ge, 0.5), None, span, opts, None).unwrap() else { panic!("no scalar counterexample recovered") };
    let Evidence::ValueSpan(p) = c.evidence else { panic!("{c:?}") };
    assert!(c.status == Status::Fails && p.witness_bounds.is_some_and(|b| b.hi < 0.5), "{p:?}");
    assert!(p.witness.is_some_and(|(at, _)| (0.0..=1.0).contains(&at.t) && at.params.contains(&(k, at.t))));
}

#[test]
fn a_periodic_drive_witness_is_confirmed_at_a_moment() {
    let scene = |drive| {
        format!(
            "(import \"std\")\n(t-span 0 1s)\n(def d {drive})\n\
             (body mover (shape (move (sphere 1) 10 0 0)))\n\
             (body post (shape (sphere 1)))\n\
             (assembly root (instance a mover (at) (turn z d)) (instance b post (at (move 0 10 0))))\n\
             (def sa (shape-of root/a))\n(def sb (shape-of root/b))"
        )
    };
    let span = (0.0, 1.0);
    let opts = ClaimOptions { in_pieces: true, ..ClaimOptions::default() };
    let mut v = view(&scene("(* 36000 (square (/ t 1s)))"), span);
    let (a, b) = (field(&v, "sa"), field(&v, "sb"));
    let claim = Claim::Disjoint(a, b);
    let Ranged::Decided(c) = ranged_whole(&mut v, &claim, None, span, opts, None).unwrap() else { panic!("the drive must recover the overlap") };
    assert!(c.status == Status::Fails && c.accuracy.is_some(), "{c:?}");
    let k = v.t_param();
    let t = witness_t(&c.evidence, k).expect("real witness moment");
    assert!((0.04..0.06).contains(&t), "{t}");

    let mut v = view(&scene("(* 92160 (square (/ t 1s)))"), span);
    let claim = Claim::Disjoint(field(&v, "sa"), field(&v, "sb"));
    let opts_beside = ClaimOptions { beside: true, ..ClaimOptions::default() };
    let asked = over_span(&mut v, claim, None, span, opts_beside, None).unwrap();
    assert!(matches!(asked, Asked::Wait(..)), "expected a drive search beside other claims");
    let c = asked.wait(&mut v).unwrap();
    assert!(c.status == Status::Fails && c.accuracy.is_some(), "{c:?}");
    let t = witness_t(&c.evidence, v.t_param()).expect("real witness moment");
    assert!((0.025..0.04).contains(&t), "{t}");

    let mut v = view(&scene("(select (- (/ t 1s) 0.5) 0 3600)"), span);
    let claim = Claim::Disjoint(field(&v, "sa"), field(&v, "sb"));
    let roots = v.doc.claim_roots(&claim);
    let k = v.t_param();
    let d = drive(&mut v, &claim, &roots, span, k, None).expect("one period of the drive");
    assert_ne!(d.node, v.doc.g.var(Var::T));
    assert!(!matches!(ranged_whole(&mut v, &claim, None, span, opts, None).unwrap(), Ranged::Decided(c) if c.status == Status::Fails));
    let claim = Claim::Overlaps(field(&v, "sa"), field(&v, "sb"));
    for opts in [opts, ClaimOptions::default()] {
        assert!(!matches!(ranged_whole(&mut v, &claim, None, span, opts, None).unwrap(), Ranged::Decided(c) if c.status == Status::Holds));
    }
}

/// A mesh is searched over one tooth though a flat in one gear's bore and holes in the other's web repeat by no tooth. What
/// is drawn so is never clear for that: teeth out of phase, a boss in their way. A pin in one of those holes is, which what
/// repeats of the gear would fill; and whether teeth reach each other is asked of the gears as they are.
#[test]
fn a_mesh_is_searched_over_one_tooth_whatever_its_gears_carry() {
    let span = (0.0, 2.0);
    let mesh = |phase: &str, boss: &str, claim: &str| {
        let src = format!(
            "(import \"std\")\n(t-span 0 2s)\n(def a (* 450 (/ t 2s)))\n\
             (def bore (max (extrude-z (circle-2d 2.55) -1 11) (- y 2.05)))\n\
             (def web (extrude-z (repeat-polar (move (circle-2d 2.25) 11.3 0 0) 4) -1 20))\n\
             (body p (shape (subtract (min (extrude-z (involute-gear-2d 17 1 20 0.1) 0 10) {boss}) bore)))\n\
             (body w (shape (subtract (extrude-z (involute-gear-2d 85 1 20 0.1) 1 9) web)))\n(body pin (shape (cylinder-z 2 6)))\n\
             (assembly root (instance p p (at) (turn z a)) (instance w w (at (move 51 0 0)) (turn z (+ {phase} (mesh-turn 17 85 0 a))))\n\
             (instance pin pin (at (move 11.3 0 5) (frame-of w))))\n(require r ({claim}))"
        );
        let mut v = view(&src, span);
        let claim = v.doc.asserts[0].claim.clone();
        let parts = stand::repeating_parts(&mut v, &claim);
        let Ranged::Decided(c) = ranged_as_read(&mut v, &claim, None, span, ClaimOptions { accuracy: Some(1e-3), goes_on: true, ..ClaimOptions::default() }, None).unwrap() else {
            return (parts, None);
        };
        (parts, Some((c.status, c.held == Some(claims::Held::Outright), c.note)))
    };
    let far = "(cylinder-z 4 14)";
    let (parts, said) = mesh("0", far, "disjoint (shape-of root/p) (shape-of root/w)");
    assert!(parts.is_some_and(|(p, both)| both && p.len() == 1), "each gear with its collar, less its cuts");
    assert_eq!(said, Some((Status::Holds, true, Some(search::PARTS))));
    for (phase, boss) in [("4", far), ("0", "(box-bounds 8 14 -1 1 4 6)")] {
        let said = mesh(phase, boss, "disjoint (shape-of root/p) (shape-of root/w)").1;
        assert!(said.is_none_or(|(s, ..)| s != Status::Holds), "{phase} {boss}: {said:?}");
    }
    let said = mesh("0", far, "disjoint (shape-of root/pin) (shape-of root/w)").1;
    assert!(said.is_some_and(|(s, _, note)| s == Status::Holds && note != Some(search::PARTS)), "{said:?}");
    assert!(mesh("0", far, "overlaps (shape-of root/p) (shape-of root/w)").0.is_none());
}

#[test]
fn a_drive_overlap_reports_a_world_moment() {
    let span = (0.2, 1.0);
    let mut v = view(
        "(import \"std\")\n(t-span 0.2s 1s)\n(def d (* 36000 (square (/ t 1s))))\n\
         (def a (move (sphere 2) (sin (deg->rad d)) 0 0))\n(def b (sphere 1))",
        span,
    );
    let claim = Claim::Overlaps(field(&v, "a"), field(&v, "b"));
    let k = v.t_param();
    let d = drive(&mut v, &claim, &claim.fields(), span, k, None).expect("a drive window");
    assert!(d.window.0 > span.1, "{:?}", d.window);
    let opts = ClaimOptions { in_pieces: true, ..ClaimOptions::default() };
    let Ranged::Decided(c) = ranged_whole(&mut v, &claim, None, span, opts, None).unwrap() else { panic!("the drive must confirm the overlap") };
    assert_eq!(c.status, Status::Holds, "{c:?}");
    let t = witness_t(&c.evidence, k).expect("real witness moment");
    assert!((span.0..=span.1).contains(&t), "{t}");
}

#[test]
fn a_point_claim_falls_back_to_time_from_a_drive_witness() {
    let span = (0.0, 1.0);
    let mut v = view(
        "(import \"std\")\n(t-span 0 1s)\n(def d (* 36000 (square (/ t 1s))))\n\
         (body mover (shape (move (sphere 1) 10 0 0)))\n\
         (assembly root (instance a mover (at) (turn z d)))\n\
         (def pt (probe 0 10 0))\n(require inside (overlaps (shape-of root/a) pt))",
        span,
    );
    let claim = v.doc.asserts[0].claim.clone();
    assert!(matches!(claim, Claim::Point { inside: true, .. }));
    let k = v.t_param();
    let d = drive(&mut v, &claim, &claim.fields(), span, k, None).expect("a drive window");
    assert_ne!(d.node, v.doc.g.var(Var::T));
    let Ranged::Decided(c) = ranged_whole(&mut v, &claim, None, span, ClaimOptions::default(), None).unwrap() else { panic!("the time search must find the point outside") };
    assert_eq!(c.status, Status::Fails, "{c:?}");
    let Evidence::ValueSpan(p) = c.evidence else { panic!("{c:?}") };
    assert!(p.witness_bounds.is_some_and(|b| b.lo > 0.0), "{p:?}");
    assert!(p.witness.is_some_and(|(at, _)| (span.0..=span.1).contains(&at.t)));
}

fn witnesses(v: &mut ModelView, claim: Claim, span: (f64, f64), y: V3) -> (Option<Evidence>, Option<Evidence>) {
    use ink_kernel::query::Verdict;
    use ink_kernel::ranged::Proof;
    let (_, world, _) = moving_frame(v, &claim, span, None).expect("a moving frame");
    let k = v.t_param();
    let accuracy = claims::claim_accuracy(v, &claim, None);
    let fr = Frame::new(v, &claim, world, k, span, accuracy, 0.0).expect("a frame for the pair");
    let proof = Proof { verdict: Verdict::Disproven { witness: y, t: 0.0, value: -0.1, params: vec![] }, res: 0.05, tol: 0.05, exact: false, loose: Vec::new(), deepest: None };
    let pair = Evidence::ClearanceSearch { verdict: Verdict::Disproven { witness: y, t: 0.0, value: 0.0, params: vec![] }, pair: Some((y, y)), res: 0.05 };
    (fr.confirmed(v, Evidence::Empty(proof)), fr.confirmed(v, pair))
}

#[test]
fn a_charged_frame_does_not_confirm_a_positive_gap_as_zero_clearance_failure() {
    use ink_kernel::query::Verdict;
    let span = (0.0, 1.0);
    let mut v = view(
        "(import \"std\")\n(t-span 0 1s)\n(def a (sphere 1))\n\
         (def b (move (sphere 1) (+ 2.001 (* 0.005 (/ t 1s))) 0 0))",
        span,
    );
    let (a, b) = (field(&v, "a"), field(&v, "b"));
    let k = v.t_param();
    let world = [Var::X, Var::Y, Var::Z].map(|axis| v.doc.g.var(axis));
    let p = [0.9999, 0.0, 0.0];
    let q = [1.0011, 0.0, 0.0];
    let evidence = Evidence::ClearanceSearch {
        verdict: Verdict::Disproven { witness: p, t: 0.0, value: ink_kernel::query::distance_up(p, q), params: vec![(k, 0.0)] },
        pair: Some((p, q)),
        res: 0.001,
    };
    let frame = Frame::new(&mut v, &Claim::Clearance(a, b, 0.0), world, k, span, 0.01, 0.005).unwrap();
    assert!(frame.confirmed(&v, evidence.clone()).is_none());
    let frame = Frame::new(&mut v, &Claim::Clearance(a, b, 0.01), world, k, span, 0.01, 0.005).unwrap();
    assert!(frame.confirmed(&v, evidence).is_some());
}

#[test]
fn a_frame_witness_is_reported_only_where_the_world_shows_it() {
    let far = "(import \"std\")\n(t-span 0 1s)\n(body a (shape (move (sphere 0.25) 1 0 0)))\n(body b (shape (move (sphere 0.25) 1.1 0 0)))\n\
               (assembly root (instance a a (at (move (+ 1e16 (* 0.001 (/ t 1s))) 0 0))) (instance b b (at (move (+ 1e16 (* 0.001 (/ t 1s))) 0 0))))\n\
               (def sa (shape-of root/a))\n(def sb (shape-of root/b))";
    let mut v = view(far, (0.0, 1.0));
    let (a, b) = (field(&v, "sa"), field(&v, "sb"));
    let (e, p) = witnesses(&mut v, Claim::Disjoint(a, b), (0.0, 1.0), [1.05, 0.0, 0.0]);
    assert!(e.is_none() && p.is_none(), "{e:?} {p:?}");
    let (_, p) = witnesses(&mut v, Claim::Clearance(a, b, 0.5), (0.0, 1.0), [1.05, 0.0, 0.0]);
    assert!(p.is_none(), "{p:?}");

    let turned = "(import \"std\")\n(t-span 0.25s 1s)\n(body a (shape (move (sphere 1) 10 0 0)))\n(body b (shape (move (sphere 1) 10.5 0 0)))\n\
                  (assembly root (instance a a (at (rot-z (* 360 (/ t 1s))))) (instance b b (at (rot-z (* 360 (/ t 1s))))))\n\
                  (def sa (shape-of root/a))\n(def sb (shape-of root/b))";
    let mut v = view(turned, (0.25, 1.0));
    let (a, b) = (field(&v, "sa"), field(&v, "sb"));
    let k = v.t_param();
    let (e, p) = witnesses(&mut v, Claim::Disjoint(a, b), (0.25, 1.0), [10.25, 0.0, 0.0]);
    let Some(Evidence::Empty(ink_kernel::ranged::Proof { verdict: ink_kernel::query::Verdict::Disproven { witness, t, params, .. }, .. })) = e else { panic!("{e:?}") };
    assert!(t == 0.25 && params.contains(&(k, 0.25)) && witness[0].abs() < 1e-9 && (witness[1] - 10.25).abs() < 1e-9, "{witness:?} at {t}, {params:?}");
    let Some(Evidence::ClearanceSearch { pair: Some((p, q)), verdict: ink_kernel::query::Verdict::Disproven { t, .. }, .. }) = p else { panic!("{p:?}") };
    assert!(t == 0.25 && p == q && (p[1] - 10.25).abs() < 1e-9, "{p:?} {q:?} at {t}");
}

#[test]
fn a_sampled_failure_is_a_guarantee_only_once_its_own_claim_fails_at_the_moment() {
    let mut v = view("(def far (- (+ 1e16 (/ t 1s)) 1e16))\n(def near t)", (0.01, 0.02));
    v.set_moment(0.015625).unwrap();
    let sampled = |x: f64| Check { accuracy: Some(1e-6), ..checked(Status::Fails, Evidence::Value(x)) };
    let opts = ClaimOptions::default();
    let (far, near) = (field(&v, "far"), field(&v, "near"));
    let c = certified(&mut v, &Claim::Value(far, Cmp::Gt, 0.001), None, sampled(0.0), opts);
    assert!(c.status == Status::Fails && c.accuracy.is_none(), "{c:?}");
    let c = certified(&mut v, &Claim::Value(near, Cmp::Gt, 0.02), None, sampled(0.015625), opts);
    assert!(c.accuracy == Some(1e-6), "{c:?}");
}

#[test]
fn continuous_mesh_over_a_long_rack_stroke() {
    let src = r#"(import "std")
(t-span 0 1s)
(def shift (* 40 (- (/ t 1s) 0.5)))
(body rack (shape (min (subtract (cylinder-x 18 96) (cylinder-x 15.95 150))
                       (max (move (extrude-z (involute-rack-2d 1.25 20 .05) -4 4) 0 23 0)
                            (box-bounds -48 48 17 26 -4 4)))))
(body wheel (shape (subtract (extrude-z (involute-gear-2d 20 1.25 20 .05) -3.75 3.75) (cylinder-z 2.525 12))))
(assembly root
  (instance r rack (at) (slide x shift))
  (instance w wheel (at (move 0 35.5 0)) (turn z (+ 9 (rad->deg (/ shift 12.5))))))
(def sa (shape-of root/w))
(def sb (shape-of root/r))
"#;
    let span = (0.0, 1.0);
    let mut v = view(src, span);
    let claim = Claim::Disjoint(field(&v, "sa"), field(&v, "sb"));
    v.search_boxes = ink_kernel::query::BOXES / 8;
    let opts = ClaimOptions { res: Some(0.03), accuracy: Some(0.05), ..Default::default() };
    let Ranged::Decided(c) = ranged_exact_only(&mut v, &claim, span, opts).unwrap() else { panic!("the full stroke must settle in one search") };
    assert!(c.status == Status::Holds && c.motion.as_ref().is_some_and(|m| m.ranged), "{c:?}");
}

#[test]
fn a_planets_spin_must_track_the_carrier_to_repeat() {
    let span = (0.0, 2.0);
    let model = r#"(import "std")
(t-span 0 2s)
(def angle (* 30rpm t))
(body wheel (shape (extrude-z (involute-gear-2d 24 2 20 .1) -5 5)))
(assembly root
  (instance sun wheel)
  (instance planet wheel (at (move (* 48 (cos angle)) (* 48 (sin angle)) 0))
    (turn z (* SCALE (mesh-turn 24 24 angle 0)))))
(def sa (shape-of root/sun))
(def sb (shape-of root/planet))
"#;
    let period = |scale: &str| {
        let mut v = view(&model.replace("SCALE", scale), span);
        let (a, b, k) = (field(&v, "sa"), field(&v, "sb"), v.t_param());
        drive(&mut v, &Claim::Disjoint(a, b), &[a, b], span, k, None)
    };
    let d = period("1").expect("one tooth stands for the orbit");
    assert!((span.1 / 24.0..span.1 / 23.0).contains(&d.window.1) && d.slack > 0.0 && d.slack < 0.1);
    // The nearest whole ratio is still two, but the extra rotation accumulates.
    assert!(period("1.001").is_none());
}

#[test]
fn a_chain_must_stay_inside_with_every_link_and_its_allowance() {
    let span = (0., 1.);
    let src = r#"(import "std")
        (t-span 0 1s)
        (param lift 0)
        (def route (roller-chain-path 10 12 12 60))
        (def shift (* 120 (/ t 1s)))
        (body link (shape (cylinder-z 2 4)))
        (body pin (shape (cylinder-z 1 6)))
        (assembly chain
            (instance a link (path-link-at route shift 10))
            (instance b pin (at (path-link-at route (- shift 10) 10) (move 0 0 lift))))
        (assembly root (instance loop chain (at (rot-x 90))))
        (require fits (within (shape-of root/loop) (-200 -4 -200) (200 4 200)))
        (require proud (within (shape-of root/loop) (-200 -2.5 -200) (200 2.5 200)))"#;
    let mut v = view(src, span);
    v.set_motion(Some(span)).unwrap();
    let fits = v.doc.asserts[0].claim.clone();
    let proud = v.doc.asserts[1].claim.clone();
    let k = v.doc.param_index("lift").unwrap();
    v.doc.allowances.push((k, 0.1));
    let c = rollers::clear(&mut v, &fits, span).expect("the whole chain fits");
    assert_eq!(c.held, Some(claims::Held::Outright));
    assert!(c.motion.unwrap().ranged);
    assert!(rollers::clear(&mut v, &proud, span).is_none());
    v.doc.allowances[0].1 = 2.;
    assert!(rollers::clear(&mut v, &fits, span).is_none());

    // The pin fits at both endpoints, but rises through the slab halfway.
    let mut v = view(&src.replace("(move 0 0 lift)", "(move 0 0 (* 2 (sin (* pi (/ t 1s)))))"), span);
    v.set_motion(Some(span)).unwrap();
    let fits = v.doc.asserts[0].claim.clone();
    assert!(rollers::clear(&mut v, &fits, span).is_none());
}

#[test]
fn a_roller_pair_subset_needs_strict_clearance_outside_the_wheel() {
    let span = (0., 1.);
    let run = |profile| {
        let mut v = view(
            &format!(
                r#"(import "std")
            (t-span 0 1s)
            (def route (roller-chain-path 10 12 12 60))
            (def rim (- (len2 x y) (+ 8 (cos (* 12 (atan2 x y))))))
            (body wheel (shape {profile}))
            (body pin (shape (box .4 .4 .4)))
            (assembly root
                (instance w wheel (at (rot-z (* 360 (/ t 1s)))))
                (instance p pin (path-link-at route (* 60 (/ t 1s)) 10)))
            (require clear (subset (shape-of root/p) (neg (shape-of root/w))))"#
            ),
            span,
        );
        v.set_motion(Some(span)).unwrap();
        let claim = v.doc.asserts[0].claim.clone();
        rollers::clear(&mut v, &claim, span).is_some()
    };
    assert!(run("(max rim (slab-z -2 2))"));
    // Same negative material, zero rather than positive everywhere else.
    assert!(!run("(min 0 (max rim (slab-z -2 2)))"));
}

#[test]
fn a_belt_tooth_crosses_a_change_of_pitch_with_its_probe() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (def route (vec (vec 0 0 14.323945 1) (vec 97.20386 0 19.098593 1)))
        (def P (belt-loop-path route))
        (def shift (- (* 600 (square (/ t 1s))) 80))
        (def s (sync-belt-around-station htd-5m route 60 shift))
        (body belt (shape (sync-belt-around htd-5m route 60 9 shift))
                   (frame tooth (path-link-at P s 5)))
        (body hub (shape (cylinder-z 10 10)))
        (assembly root
            (instance band belt (at (rot-x 90)))
            (instance pulley hub (at (rot-x 90)) (turn z (* 4 shift))))
        (def probe-shape (move (box .2 .2 .2) 2.5 1.6 0))
        (require mesh (subset (place probe-shape (frame-of root/band tooth))
                              (max (shape-of root/band) (neg (shape-of root/pulley)))))"#;
    let ok = &asserted(src)[0].check;
    assert!(ok.holds_guaranteed() && ok.motion.as_ref().unwrap().ranged && ok.note.is_some_and(|s| s.contains("each probe")), "{ok:?}");
    let bad = &asserted(&src.replace("2.5 1.6 0", "2.5 3.5 0"))[0].check;
    assert_eq!(bad.status, Status::Fails, "{bad:?}");
}

#[test]
fn a_tilting_pin_must_fit_the_entire_opening() {
    let span = (0., 1.);
    let src = r#"(import "std")
        (t-span 0 1s)
        (param offset 0)
        (def phase (* 2 pi (/ t 1s)))
        (def travel (* 100 (cos phase)))
        (def tilt (* 15 (sin phase)))
        (def a (deg->rad tilt))
        (def axis (vec (sin a) 0 (cos a)))
        (def pivot (+ (vec travel 0 0) (* 380 axis)))
        (body pin (shape (move (cylinder-z 3.575 14) 0 0 -6.5)))
        (body socket (shape (subtract (sphere 10)
            (min (sphere 6.54) (max z (- (len2 x y) (- 3.8 (* .325 z))))))))
        (assembly root
            (instance p pin (at (move (+ travel offset) 0 0)))
            (instance s socket (at (move 0 0 -380) (axes (origin pivot) (x 0 1 0) (z axis)))))
        (require fits (disjoint (shape-of root/p) (shape-of root/s)))"#;
    let run = |src: &str, allowance: f64| {
        let mut v = view(src, span);
        v.set_motion(Some(span)).unwrap();
        let claim = v.doc.asserts[0].claim.clone();
        if allowance > 0. {
            v.doc.allowances.push((v.doc.param_index("offset").unwrap(), allowance));
        }
        (v, claim)
    };
    let (mut v, claim) = run(src, 0.);
    let c = over_span(&mut v, claim, None, span, ClaimOptions::default(), None).unwrap().wait(&mut v).unwrap();
    assert_eq!(c.held, Some(claims::Held::Outright));
    assert!(c.motion.unwrap().ranged);

    // All 17 sampled poses fit. At 1/32 s the neck tilts into the lip.
    let bad = src.replace("15 (sin phase)", "30 (sin (* 8 phase))");
    let mut pose = view(&bad, span);
    pose.set_moment(1. / 32.).unwrap();
    let hit = pose.doc.asserts[0].claim.clone();
    assert_eq!(claims::check(&mut pose, hit, None, ClaimOptions::default()).unwrap().status, Status::Fails);
    for (model, allowance) in [
        (bad, 0.),
        (src.replace("(sphere 6.54)", "(sphere 1)"), 0.),
        (src.replace("(len2 x y)", "(len2 x (* 2 y))"), 0.),
        (src.replace("travel offset", "travel 2"), 0.),
        (src.to_owned(), 2.),
    ] {
        let (mut v, claim) = run(&model, allowance);
        assert!(sockets::clear(&mut v, &claim, span).is_none(), "{model}");
    }
}

/// The OSH Cut stage's velocity identities: a belt's speed
/// against a wheel's through its ratio and back took 2.57 million pieces of the span
/// each, every run, where one reading of the sum term by term shows what cancels.
#[test]
fn a_speed_and_the_same_speed_through_a_ratio_cancel_over_the_whole_span() {
    let stage = |claims: &str| {
        format!(
            "(import \"std\")\n(t-span 0 10s)\n(def stroke 200) (def pitch 2) (def teeth 20)\n\
             (fn advance (time) (* 0.5 stroke (- 1 (cos (* pi (/ time 5s))))))\n\
             (fn station (time) (neg (advance time)))\n(def travel (advance t))\n(def shift (station t))\n\
             (fn degrees (s) (* 360 (/ s (* teeth pitch))))\n(def angle (+ 90 (degrees (station t))))\n{claims}"
        )
    };
    let pieces = |a: &claims::AssertResult| match &a.check.evidence {
        Evidence::ValueSpan(s) => s.pieces,
        other => panic!("{}: {other:?}", a.name),
    };
    let held = asserted(&stage(
        "(require drive (value (abs (+ (diff travel t) (* (diff angle t) (/ (* pitch teeth) 360)))) < 1e-9))\n\
         (require belt (value (abs (+ (diff travel t) (diff shift t))) < 1e-9))\n\
         (require halves (value (abs (- (* 0.5 (+ travel travel)) travel)) < 1e-9))\n\
         (require thirds (value (abs (- (/ (* 3 travel) 3) travel)) < 1e-9))",
    ));
    for a in &held {
        assert!(a.check.holds_guaranteed() && pieces(a) == 1, "{}: {:?}", a.name, a.check);
    }
    // What does not cancel is still found: a ratio off by one part in ten million, a speed over its cap.
    let failed = asserted(&stage(
        "(require slip (value (abs (+ (diff travel t) (* 1.0000001 (diff shift t)))) < 1e-9))\n\
         (require ratio (value (abs (+ (diff travel t) (* (diff angle t) (/ (* pitch 21) 360)))) < 1e-9))\n\
         (require cap (value (abs (diff travel t)) < 62))",
    ));
    for a in &failed {
        assert_eq!(a.check.status, Status::Fails, "{}: {:?}", a.name, a.check);
    }
}

/// Terms cancel only between numbers: a logarithm at 0 is no number, and twice it
/// less itself twice is not shown to be 0 by reading the sum.
#[test]
fn a_term_without_finite_bounds_cancels_nothing() {
    let src = "(import \"std\")\n(t-span 0 1s)\n(def u (/ t 1s))\n\
               (def wild (abs (- (+ (ln u) (ln u)) (* 2 (ln u)))))\n\
               (def tame (abs (- (+ (ln (+ u 1)) (ln (+ u 1))) (* 2 (ln (+ u 1))))))\n";
    let mut v = view(src, (0.0, 1.0));
    v.ctx.t_span = Some((0.0, 1.0));
    let (wild, tame) = (field(&v, "wild"), field(&v, "tame"));
    assert!(combined::value_range(&v, wild).is_none_or(|r| !(r.hi < 1e-9)), "{:?}", combined::value_range(&v, wild));
    assert!(combined::value_range(&v, tame).is_some_and(|r| r.lo >= 0.0 && r.hi < 1e-9), "{:?}", combined::value_range(&v, tame));
}

/// Fixed arithmetic has the same meaning at a point and across a range.
#[test]
fn a_ranged_value_reads_its_fixed_numbers_as_they_are_written() {
    let src = "(param big 1e16)\n(param u 0.5)\n(require one (value (+ (- (+ big 1) big) (* 0.01 u)) < 0.5))\n\
               (require lower (value (+ (- (+ big 1) big) (* 0.01 u)) > 0.5))";
    let mut v = view(src, (0.0, 1.0));
    let claim = v.doc.asserts[0].claim.clone();
    let at_point = claims::decide(&mut v, claim.clone(), ClaimOptions::default()).unwrap();
    assert_eq!(at_point.status, Status::Fails, "1 + 0.005 is not under 0.5: {at_point:?}");
    let u = v.doc.param_index("u").unwrap() as u32;
    v.ctx.p_spans = v.ctx.p_spans.clone().with_band(u, (0.0, 1.0));
    let ranged = claims::decide(&mut v, claim, ClaimOptions::default()).unwrap();
    assert_eq!(ranged.status, Status::Fails, "nor is 1 + 0.01 u, for u in 0..1: {ranged:?}");
    let lower = v.doc.asserts[1].claim.clone();
    assert!(claims::decide(&mut v, lower, ClaimOptions::default()).unwrap().holds_guaranteed());
}
