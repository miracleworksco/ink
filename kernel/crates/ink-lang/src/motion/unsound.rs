//! Claims that are false, each written so that one shortcut of a proof between
//! the moments read would call it true: none is ever a yes.

use super::tests::{Solve, field, load, solved, view};
use super::*;

mod rewritten;

const SPAN: (f64, f64) = (0.0, 1.0);

/// A solve read along t, of param 0: 0 within 1e-6 of t = 1/64 (between the
/// moments read) and 20 at every other moment.
const CROSSING: Solve = Solve("crossing", true, |t| if (t - 1.0 / 64.0).abs() < 1e-6 { 0.0 } else { 20.0 });

/// A post at the origin, a block B about it (-1 at its middle), and a wave that
/// is 0 at each of the 17 moments read and 1 at t = 1/64.
const SCENE: &str = "(import \"std\")\n(t-span 0 1s)\n(body post (shape (box 1 1 1)))\n(assembly root (instance p post (at (move 0.25 0 0))))\n\
                     (def B (max (- (abs x) 1) (- (abs y) 1) (- (abs z) 1)))\n(def wave (sin (* 5760deg (/ t 1s))))\n(def sb (shape-of root/p))\n";

/// As SCENE, its post sliding a hundredth along y over the span: a frame that moves,
/// which a search rides. The origin stays inside the post.
const SLID: &str = "(import \"std\")\n(t-span 0 1s)\n(body post (shape (box 1 1 1)))\n(assembly root (instance p post (at (move 0.25 (* 0.01mm/s t) 0))))\n\
                    (def B (max (- (abs x) 1) (- (abs y) 1) (- (abs z) 1)))\n(def wave (sin (* 5760deg (/ t 1s))))\n(def sb (shape-of root/p))\n";

fn held(v: &mut ModelView, claim: &Claim, opts: ClaimOptions) -> Option<Check> {
    held_over(v, claim, SPAN, opts)
}

fn held_over(v: &mut ModelView, claim: &Claim, span: (f64, f64), opts: ClaimOptions) -> Option<Check> {
    match ranged(v, claim, None, span, opts, None).unwrap() {
        Ranged::Decided(c) if c.status == Status::Holds => Some(c),
        _ => None,
    }
}

fn at(v: &ModelView, f: u32, t: f64, p: V3) -> f64 {
    at_param(v, f, t, p, &[])
}

/// The field at a moment and a point, with these params at these values.
fn at_param(v: &ModelView, f: u32, t: f64, p: V3, params: &[(usize, f64)]) -> f64 {
    let mut at = Ctx { t, t_span: None, ..v.ctx.clone() };
    for &(k, x) in params {
        at.params[k] = x;
    }
    ink_core::eval::eval_point(&Tape::new(&v.doc.g, f), &at.point(), p)
}

/// The scene, and a param of it that is 0 within `width`: an allowance no claim has
/// ranged yet (its node, and its number among the params).
fn allowing(src: &str, width: f64) -> (ModelView, u32, usize) {
    let mut doc = load(src);
    let zero = doc.g.constant(0.0);
    doc.allowed(zero, width, "test allowance");
    let k = doc.allowances[0].0;
    let p = doc.g.var(Var::Param(k as u32));
    let (ctx, _) = doc.ctx_at(&[], SPAN.0).unwrap();
    (ModelView::new(doc, ctx), p, k)
}

/// A shape placed at a translation, as an assembly places an instance.
fn placed(v: &mut ModelView, shape: u32, t: [u32; 3]) -> u32 {
    let at = Xf { t, ..v.doc.identity() };
    let crate::Value::Field(w, _) = v.doc.to_world(&crate::Value::Field(shape, None), &at) else { panic!("a field") };
    w
}

fn param(v: &mut ModelView, name: &str) -> u32 {
    let k = v.doc.params.iter().position(|p| p.name == name).unwrap_or_else(|| panic!("no param {name}"));
    v.doc.g.var(Var::Param(k as u32))
}

/// B + lift + more - wave: clear of the post at every moment read where lift
/// + more is over 1, and inside it at t = 1/64 where it is under 2.
fn dipping(v: &mut ModelView, lift: f64, more: u32) -> u32 {
    let (b, wave) = (field(v, "B"), field(v, "wave"));
    let g = &mut v.doc.g;
    let lift = g.constant(lift);
    let n = g.add(b, lift);
    let n = g.add(n, more);
    g.sub(n, wave)
}

#[test]
fn a_sum_of_fixed_params_that_floats_cancel_is_not_read_as_reals_cancel_it() {
    // (A + 4) - A with A = 2^56 cos((H + p) - H), H = 2^53, p = 1: all of constants
    // and params, so the floats the evaluator computes, which are 0 (H + p is H, A is
    // 2^56, A + 4 is A). In real numbers it is 4.
    let mut v = view(&format!("{SCENE}(param H 9007199254740992)\n(param p 1)\n(def slow (/ (/ t 1s) 1152921504606846976))"), SPAN);
    let (h, p) = (param(&mut v, "H"), param(&mut v, "p"));
    let g = &mut v.doc.g;
    let hp = g.add(h, p);
    let d = g.sub(hp, h);
    let c = g.un(UnOp::Cos, d);
    let big = g.constant(2f64.powi(56));
    let a = g.mul(big, c);
    let four = g.constant(4.0);
    let a4 = g.add(a, four);
    let k = g.sub(a4, a);
    assert!(g.fixed_scalar(k));
    assert_eq!(at(&v, k, 0.0, [0.0; 3]), 0.0);
    let f = dipping(&mut v, 1.25, k);
    let post = field(&v, "sb");
    assert!(at(&v, f, 1.0 / 64.0, [0.0; 3]) < 0.0 && at(&v, post, 1.0 / 64.0, [0.0; 3]) < 0.0);
    for claim in [Claim::Disjoint(f, post), Claim::Disjoint(post, f)] {
        let c = held(&mut v, &claim, ClaimOptions::default());
        assert!(c.is_none(), "{c:?}");
    }
    // The same sum of an A that reads t (2^56 cos(t / 2^60 s)), which no float settles:
    // each operation is the real one to within its rounding, 16 here, and the floats'
    // 0 is within that of the reals' 4.
    let slow = field(&v, "slow");
    let g = &mut v.doc.g;
    let c = g.un(UnOp::Cos, slow);
    let a = g.mul(big, c);
    let a4 = g.add(a, four);
    let k = g.sub(a4, a);
    assert!(!g.fixed_scalar(k));
    assert_eq!(at(&v, k, 1.0 / 64.0, [0.0; 3]), 0.0);
    let f = dipping(&mut v, 1.25, k);
    assert!(at(&v, f, 1.0 / 64.0, [0.0; 3]) < 0.0);
    for claim in [Claim::Disjoint(f, post), Claim::Disjoint(post, f)] {
        let c = held(&mut v, &claim, ClaimOptions::default());
        assert!(c.is_none(), "{c:?}");
    }
    // What neither floats nor reals cancel is still read through its wave: 0.25 clear.
    let none = v.doc.g.constant(0.0);
    let clear = dipping(&mut v, 2.25, none);
    let c = held(&mut v, &Claim::Disjoint(clear, post), ClaimOptions::default());
    assert!(c.is_some_and(|c| c.note == Some(COMBINED)));
}

#[test]
fn a_sum_that_cancels_a_value_with_a_pole_is_not_read_as_what_is_left() {
    // (L + 4) - L with L = ln((t - 1/64)^2): 4 at every moment but t = 1/64, where L is
    // -inf and the difference of two infinities is 0.
    let mut v = view(&format!("{SCENE}(def L (ln (square (- (/ t 1s) 0.015625))))"), SPAN);
    let (b, l) = (field(&v, "B"), field(&v, "L"));
    let g = &mut v.doc.g;
    let four = g.constant(4.0);
    let l4 = g.add(l, four);
    let k = g.sub(l4, l);
    let n = g.add(b, k);
    let less = g.constant(2.5);
    let f = g.sub(n, less);
    let post = field(&v, "sb");
    assert!(at(&v, f, 1.0 / 32.0, [0.0; 3]) > 0.0);
    assert!(at(&v, f, 1.0 / 64.0, [0.0; 3]) < 0.0 && at(&v, post, 1.0 / 64.0, [0.0; 3]) < 0.0);
    for claim in [Claim::Disjoint(f, post), Claim::Disjoint(post, f)] {
        let c = held(&mut v, &claim, ClaimOptions::default());
        assert!(c.is_none(), "{c:?}");
    }
}

#[test]
fn a_quotient_whose_divisors_range_overflows_its_width_is_not_read_at_one_end() {
    // A = (2^93 (2 t - 1))^11 ranges over -2^1023..2^1023, a width no float holds.
    // D = 1 + (A / 2 + |A / 2|) is 1 over the first half of the span.
    let mut v = view(
        &format!(
            "{SCENE}(def A (pow (* 9903520314283042199192993792 (- (* 2 (/ t 1s)) 1)) 11))\n(def D (+ 1 (+ (/ A 2) (abs (/ A 2)))))\n\
             (def sa (- (+ B 1.25) (/ (* 2 wave) D)))"
        ),
        SPAN,
    );
    let (f, post) = (field(&v, "sa"), field(&v, "sb"));
    assert_eq!(at(&v, field(&v, "D"), 1.0 / 64.0, [0.0; 3]), 1.0);
    assert!(at(&v, f, 1.0 / 64.0, [0.0; 3]) < 0.0 && at(&v, post, 1.0 / 64.0, [0.0; 3]) < 0.0);
    for claim in [Claim::Disjoint(f, post), Claim::Disjoint(post, f)] {
        let c = held(&mut v, &claim, ClaimOptions::default());
        assert!(c.is_none(), "{c:?}");
    }
}

#[test]
fn a_param_with_an_allowance_is_not_read_as_the_number_it_is_written() {
    // B + 2.25 + p - wave with p = 0 within 0.5: clear by 0.25 as written, and 0.25
    // inside the post at t = 1/64 where p is -0.5.
    static CORE: crate::Registry = crate::Registry::new(&[]);
    let mut doc = crate::Doc::load_str_in(&CORE, SCENE, "t", std::path::Path::new("."), &[]).unwrap();
    let crate::Value::Field(b, _) = doc.def("B").unwrap().clone() else { panic!("B") };
    let lift = doc.g.constant(2.25);
    let n = doc.g.add(b, lift);
    let n = doc.allowed(n, 0.5, "test allowance");
    let k = doc.allowances[0].0;
    let (ctx, _) = doc.ctx_at(&[], SPAN.0).unwrap();
    let mut v = ModelView::new(doc, ctx);
    let wave = field(&v, "wave");
    let f = v.doc.g.sub(n, wave);
    let post = field(&v, "sb");
    let mut low = v.ctx.clone();
    low.params[k] = -0.5;
    let inside = ink_core::eval::eval_point(&Tape::new(&v.doc.g, f), &Ctx { t: 1.0 / 64.0, t_span: None, ..low }.point(), [0.0; 3]);
    assert!(inside < 0.0 && at(&v, f, 1.0 / 64.0, [0.0; 3]) > 0.0, "{inside}");
    for claim in [Claim::Disjoint(f, post), Claim::Disjoint(post, f)] {
        let c = held(&mut v, &claim, ClaimOptions::default());
        assert!(c.is_none(), "{c:?}");
    }
    // The band is the claim's to range: what is written again still reads the param.
    let (Claim::Disjoint(a, _), _) = combined(&mut v, &Claim::Disjoint(f, post), SPAN, 0.05).expect("read again") else { panic!("a disjoint") };
    assert!(v.doc.g.depends_on(a, |x| x == Var::Param(k as u32)));
}

#[test]
fn a_drive_that_reads_space_is_not_one_number_for_both_shapes() {
    // u = 8 t + 16 x sin^2(16 pi t). Through one value of u, of 1/4 + cos(2 pi u) and
    // 1/4 - cos(2 pi u) one is empty; at t = 1/32 the first is in at x = 1/64 and the
    // second at x = -1/64.
    let mut v = view(
        "(import \"std\")\n(t-span 0 1s)\n(def u (+ (* 8 (/ t 1s)) (* 16 (/ x 1mm) (square (sin (* 2880deg (/ t 1s)))))))\n\
         (def clip (max (- (abs x) 1) (- (abs y) 1) (- (abs z) 1)))\n\
         (def sa (max (+ 0.25 (cos (* 360deg u))) clip))\n(def sb (max (- 0.25 (cos (* 360deg u))) clip))",
        SPAN,
    );
    let (a, b, u) = (field(&v, "sa"), field(&v, "sb"), field(&v, "u"));
    assert!(at(&v, a, 1.0 / 32.0, [1.0 / 64.0, 0.0, 0.0]) < 0.0 && at(&v, b, 1.0 / 32.0, [-1.0 / 64.0, 0.0, 0.0]) < 0.0);
    let k = v.t_param();
    let d = drive(&mut v, &Claim::Clearance(a, b, 0.25), &[a, b], SPAN, k, Some(u));
    assert!(d.is_none_or(|d| d.node != u));
    let c = held(&mut v, &Claim::Clearance(a, b, 0.25), ClaimOptions { through: Some(u), ..ClaimOptions::default() });
    assert!(c.is_none(), "{c:?}");
}

/// One blade a quarter to three quarters of e wide in the fold of the angle by P,
/// turning once over the span, and a post it passes through at t = 25/32.
fn bladed(pitch: &str) -> String {
    format!(
        "(import \"std\")\n(t-span 0 1s)\n(def r (len2 x y))\n(def c (mod (atan2 y x) {pitch}))\n\
         (def blade (max (- (abs (* r (- c 2e-10))) (* r 1e-10)) (- r 40) (- 10 r) (- (abs z) 2)))\n\
         (body rotor (shape blade))\n(body post (shape (sphere 1)))\n\
         (assembly root (instance rotor rotor (at) (turn z (* 360deg/s t)))\n\
           (instance post post (at (move (* 25 (cos 281.25deg)) (* 25 (sin 281.25deg)) 0))))\n\
         (def sa (shape-of root/rotor))\n(def sb (shape-of root/post))"
    )
}

#[test]
fn a_fold_whose_pitch_is_over_its_share_of_the_circle_does_not_repeat_by_it() {
    // P = pi + 4e-10: two folds are 8e-10 over the circle, and the fold's first 4e-10
    // (where the blade is) is read at the +x axis alone, never across the seam at -x.
    let mut v = view(&bladed("3.14159265398979"), SPAN);
    let (rotor, post) = (field(&v, "sa"), field(&v, "sb"));
    let turned = (281.25f64.to_radians() + 2e-10).sin_cos();
    let struck = [25.0 * turned.1, 25.0 * turned.0, 0.0];
    assert!(at(&v, rotor, 25.0 / 32.0, struck) < 0.0 && at(&v, post, 25.0 / 32.0, struck) < 0.0);
    let claim = Claim::Clearance(rotor, post, 0.5);
    // Its cover has the blade at -x too, and is asked first.
    assert!(covered(&mut v, &claim).is_some());
    let c = held(&mut v, &claim, ClaimOptions::default());
    assert!(c.is_none(), "{c:?}");
    // P = pi - 4e-10: two folds fall 8e-10 short, and what the seam cuts off is within
    // that of a blade that is there. Its drive repeats by half a turn; the other's by none.
    let window = |pitch: &str| {
        let mut v = view(&bladed(pitch), SPAN);
        let (roots, k) = ([field(&v, "sa"), field(&v, "sb")], v.t_param());
        drive(&mut v, &Claim::Clearance(roots[0], roots[1], 0.5), &roots, SPAN, k, None).map(|d| (d.window.1 - d.window.0) / d.travel)
    };
    assert!(window("3.14159265318979").is_some_and(|w| (w - 0.5).abs() < 1e-6), "{:?}", window("3.14159265318979"));
    assert!(window("3.14159265398979").is_none_or(|w| w > 0.99), "{:?}", window("3.14159265398979"));
}

/// The blade of a fold of pi + 4e-10, turning three quarters of a turn: it sweeps
/// 0 to 270 degrees and never the post at 315. Its cover's copy at -x sweeps 180
/// to 450 and strikes it: the cover's no is not the claim's, which is asked as it
/// is and holds. Where the shape cuts another, its cover is not asked.
#[test]
fn a_cover_struck_where_the_shape_is_not_is_no_clash_of_the_shape() {
    let src = bladed("3.14159265398979").replace("360deg/s", "270deg/s").replace("281.25deg", "315deg");
    let mut v = view(&src, SPAN);
    let (rotor, post) = (field(&v, "sa"), field(&v, "sb"));
    let claim = Claim::Clearance(rotor, post, 0.5);
    let (cover, covers) = covered(&mut v, &claim).expect("a cover");
    let Claim::Clearance(shown, _, _) = cover else { panic!("a clearance") };
    // Turned 135 degrees at t = 1/2, the copy at -pi + 6e-10 is at 315 degrees.
    let a = 315f64.to_radians() + 6e-10;
    let copy = [25.0 * a.cos(), 25.0 * a.sin(), 0.0];
    assert!(at(&v, shown, 0.5, copy) < 0.0 && at(&v, rotor, 0.5, copy) > 0.0);
    v.covers = covers;
    assert!(held(&mut v, &cover, ClaimOptions::default()).is_none());
    v.covers.clear();
    let c = held(&mut v, &claim, ClaimOptions::default());
    assert!(c.is_some(), "{c:?}");
    let cut = v.doc.g.neg(rotor);
    let carved = v.doc.g.max(post, cut);
    assert!(covered(&mut v, &Claim::Clearance(carved, post, 0.5)).is_none());
}

/// Two blades on one axis, each 2e-11 rad wide at pi / 2 in its fold of P1 or P2,
/// in the band of the post at (25, 0, 0) and turning once over the span; `sa` is
/// where both are (their intersection), or each written as its own cover where
/// `covers` holds.
fn coaxial(p1: &str, p2: &str, covers: bool) -> String {
    let blade = |i: usize, p: &str| {
        let c = |on: Option<&str>| match on {
            None => format!("(mod (atan2 y x) {p})"),
            Some(on) => format!("(mod (+ (atan2 y x) {on}) {p})"),
        };
        let at = |c: &str| format!("(max (- (abs (* r (- {c} 1.5707963267948966))) (* r 1e-11)) (- r 40) (- 10 r) (- (abs z) 2))");
        let shape = match covers {
            false => at(&c(None)),
            true => format!("(min {} {})", at(&c(None)), at(&c(Some("6.283185307179586")))),
        };
        format!("(body b{i} (shape {shape}))\n")
    };
    format!(
        "(import \"std\")\n(t-span 0 1s)\n(def r (len2 x y))\n{}{}(body post (shape (sphere 1)))\n\
         (assembly root (instance r1 b1 (at) (turn z (* 360deg/s t))) (instance r2 b2 (at) (turn z (* 360deg/s t)))\n\
           (instance post post (at (move 25 0 0))))\n\
         (def sa (max (shape-of root/r1) (shape-of root/r2)))\n(def sb (shape-of root/post))",
        blade(1, p1),
        blade(2, p2)
    )
}

/// Each blade is near pi / 2 and -pi / 2, the second copy off by a fold's own
/// error: P1's by 4e-10, P2's by 1e-10, so where both are there is one blade, at
/// pi / 2. Turned half a turn, each blade lies within its slack of a copy, but
/// what both share does not: it sweeps 90 to 270 degrees over the first half turn
/// and strikes the post at 360. So no period of a half turn stands for the whole,
/// a fold short of the circle (charged its slack) or over it (by its cover).
#[test]
fn where_two_turning_blades_meet_does_not_repeat_by_their_slack() {
    use std::f64::consts::FRAC_PI_2;
    for (p1, p2) in [("3.14159265318979", "3.14159265348979"), ("3.14159265398979", "3.14159265368979")] {
        let mut v = view(&coaxial(p1, p2, false), SPAN);
        let (both, post) = (field(&v, "sa"), field(&v, "sb"));
        assert!(at(&v, both, 0.75, [25.0, 0.0, 0.0]) < 0.0 && at(&v, post, 0.75, [25.0, 0.0, 0.0]) < 0.0, "{p1}");
        let across = |a: f64| [25.0 * a.cos(), 25.0 * a.sin(), 0.0];
        assert!(at(&v, both, 0.0, across(-FRAC_PI_2 + 4e-10)) > 0.0 && at(&v, both, 0.0, across(-FRAC_PI_2 - 4e-10)) > 0.0, "{p1}");
        let claim = Claim::Clearance(both, post, 0.5);
        assert!(covered(&mut v, &claim).is_none(), "{p1}");
        let k = v.t_param();
        let d = drive(&mut v, &Claim::Clearance(both, post, 0.5), &[both, post], SPAN, k, None).map(|d| (d.window.1 - d.window.0) / d.travel);
        assert!(d.is_none_or(|w| w > 0.99), "{p1}: {d:?}");
        let c = held(&mut v, &claim, ClaimOptions::default());
        assert!(c.is_none(), "{p1}: {c:?}");
    }
}

/// The two blades over the circle written each as its own cover: a shape like any
/// other, with no turn symmetry, asked over the whole turn. Where both are sweeps
/// 90 to 270 degrees over the first half turn, and strikes the post at 360.
#[test]
fn a_cover_written_as_a_shape_repeats_by_no_fold() {
    let mut v = view(&coaxial("3.14159265398979", "3.14159265368979", true), SPAN);
    let (both, post) = (field(&v, "sa"), field(&v, "sb"));
    assert!(at(&v, both, 0.75, [25.0, 0.0, 0.0]) < 0.0 && at(&v, post, 0.75, [25.0, 0.0, 0.0]) < 0.0);
    let k = v.t_param();
    let d = drive(&mut v, &Claim::Clearance(both, post, 0.5), &[both, post], SPAN, k, None).map(|d| (d.window.1 - d.window.0) / d.travel);
    assert!(d.is_none_or(|w| w > 0.99), "{d:?}");
    let c = held(&mut v, &Claim::Clearance(both, post, 0.5), ClaimOptions::default());
    assert!(c.is_none(), "{c:?}");
}

/// The blade over the circle at the height a solve gives: 20 at every moment read,
/// 0 at t = 1/64, when the blade (turned 5.625 degrees) is through the post. Its
/// cover reads the solve as the shape does, and is no yes.
#[test]
fn a_cover_reads_a_solve_along_t_as_its_shape_does() {
    let src = format!("(param pos 20)\n{}", bladed("3.14159265398979")).replace("(- (abs z) 2)", "(- (abs (- z (* pos 1mm))) 2)").replace("281.25deg", "5.625deg");
    let mut v = solved(&src, "pos", Some(CROSSING));
    let (rotor, post) = (field(&v, "sa"), field(&v, "sb"));
    let turned = (5.625f64.to_radians() + 2e-10).sin_cos();
    let struck = [25.0 * turned.1, 25.0 * turned.0, 0.0];
    assert!(at_param(&v, rotor, 1.0 / 64.0, struck, &[(0, 0.0)]) < 0.0 && at(&v, post, 1.0 / 64.0, struck) < 0.0);
    let claim = Claim::Clearance(rotor, post, 0.5);
    let (cover, _) = covered(&mut v, &claim).expect("a cover");
    assert!(v.doc.solves_read(&cover.fields()).iter().any(|&i| v.doc.solves[i].on_t));
    assert!(held(&mut v, &claim, ClaimOptions::default()).is_none());
    let out = crate::claims::check(&mut v, claim, None, ClaimOptions::default()).unwrap();
    assert_ne!(out.status, Status::Holds, "{out:?}");
}

/// Two sectors on one axis, each over the circle in its own fold (P1 = pi + 1e-10,
/// P2 = pi + 4e-10), meeting at -1 rad with 2e-11 to spare, turning once over the
/// span: `sa` is the two together (their union), `sb` a post.
fn sectors() -> String {
    let (p1, p2) = (3.14159265368979f64, 3.14159265398979f64);
    // The fold reads atan2 + P below the +x axis: -1 rad is P - 1.
    let sector = |i: usize, p: f64, centre: f64| {
        format!("(body b{i} (shape (max (- (abs (* r (- (mod (atan2 y x) {p}) {centre}))) (* r {})) (- r 40) (- 10 r) (- (abs z) 2))))\n", 0.25 + 1e-11)
    };
    format!(
        "(import \"std\")\n(t-span 0 1s)\n(def r (len2 x y))\n{}{}(body post (shape (sphere 1)))\n\
         (assembly root (instance r1 b1 (at) (turn z (* 360deg/s t))) (instance r2 b2 (at) (turn z (* 360deg/s t)))\n\
           (instance post post (at (move 25 0 0))))\n\
         (def sa (min (shape-of root/r1) (shape-of root/r2)))\n(def s1 (shape-of root/r1))\n(def sb (shape-of root/post))",
        sector(1, p1, p1 - 1.25),
        sector(2, p2, p2 - 0.75)
    )
}

/// Each sector turned half a turn lies within its slack of its cover, each by a
/// turn of its own: their union's distance to the post is within the slack of
/// the covers', but a cube inside the two together need not be inside the covers
/// (the two may part to open a slit through it). Disjoint reads a cover, or any
/// shape by a slack, only as a whole placed shape.
#[test]
fn a_union_of_turning_shapes_is_not_read_disjoint_by_their_slack() {
    let mut v = view(&sectors(), SPAN);
    let (both, one, post) = (field(&v, "sa"), field(&v, "s1"), field(&v, "sb"));
    let joint = |a: f64| [25.0 * a.cos(), 25.0 * a.sin(), 0.0];
    assert!(at(&v, both, 0.0, joint(-1.0)) < 0.0 && at(&v, one, 0.0, joint(-1.0 + 5e-12)) < 0.0);
    assert!(covered(&mut v, &Claim::Disjoint(both, post)).is_none());
    assert!(covered(&mut v, &Claim::Disjoint(post, both)).is_none());
    assert!(covered(&mut v, &Claim::Disjoint(one, post)).is_some());
    let (asked, covers) = covered(&mut v, &Claim::Clearance(both, post, 0.5)).expect("a cover");
    let Claim::Clearance(a, b, _) = asked else { panic!("a clearance") };
    let k = v.t_param();
    v.covers = covers;
    let mut window = |claim: Claim| drive(&mut v, &claim, &[a, b], SPAN, k, None).map(|d| (d.window.1 - d.window.0) / d.travel);
    let clear = window(Claim::Clearance(a, b, 0.5));
    assert!(clear.is_some_and(|w| (w - 0.5).abs() < 1e-6), "{clear:?}");
    for (i, claim) in [Claim::Disjoint(a, b), Claim::Disjoint(b, a), Claim::Clearance(a, b, 0.0)].into_iter().enumerate() {
        let w = window(claim);
        assert!(w.is_none_or(|w| w > 0.99), "{i}: {w:?}");
    }
    v.covers.clear();
}

/// A fold that falls short of the circle repeats by half a turn within its slack,
/// which a disjoint claim reads of the whole placed blade alone and a clearance
/// over 0 through unions. Containment, overlap, a clearance of 0, and disjoint
/// through a union read it with none: no half turn.
#[test]
fn only_a_clearance_or_a_whole_disjoint_shape_repeats_by_a_slack() {
    let mut v = view(&bladed("3.14159265318979"), SPAN);
    let (rotor, post) = (field(&v, "sa"), field(&v, "sb"));
    let joined = v.doc.g.min(rotor, post);
    let k = v.t_param();
    let mut window = |claim: Claim| {
        let roots = claim.fields();
        drive(&mut v, &claim, &roots, SPAN, k, None).map(|d| (d.window.1 - d.window.0) / d.travel)
    };
    let kept = [Claim::Clearance(rotor, post, 0.5), Claim::Clearance(joined, post, 0.5), Claim::Disjoint(rotor, post), Claim::Disjoint(post, rotor), Claim::Empty(rotor)];
    for (i, claim) in kept.into_iter().enumerate() {
        let w = window(claim);
        assert!(w.is_some_and(|w| (w - 0.5).abs() < 1e-6), "{i}: {w:?}");
    }
    for (i, claim) in [
        Claim::Subset(rotor, post),
        Claim::Subset(post, rotor),
        Claim::Overlaps(rotor, post),
        Claim::Clearance(rotor, post, 0.0),
        Claim::Disjoint(joined, post),
        Claim::Empty(joined),
    ]
    .into_iter()
    .enumerate()
    {
        let w = window(claim);
        assert!(w.is_none_or(|w| w > 0.99), "{i}: {w:?}");
    }
}

/// The rotor's cover written out in the claim beside it, at its placement: the
/// very shape `covered` places, but no cover of what the claim reads. The placed
/// cover is a node of its own, and the shape written out is read as itself, with
/// no turn symmetry: no half turn.
#[test]
fn a_cover_written_out_beside_its_rotor_is_not_the_one_placed() {
    let mut v = view(&bladed("3.14159265398979"), SPAN);
    let (rotor, post) = (field(&v, "sa"), field(&v, "sb"));
    let reached = v.doc.g.reachable(&[rotor]);
    let (_, p) = v
        .doc
        .placements()
        .into_iter()
        .find(|(w, p)| reached.contains(w) && p.at.r.iter().flatten().chain(&p.at.t).any(|&n| v.doc.g.depends_on(n, |x| x == Var::T)))
        .expect("the rotor placed");
    let c = ink_core::symmetry::cover(&mut v.doc.g, p.shape).expect("a cover");
    let s = v.doc.g.min(p.shape, c.other);
    let crate::Value::Field(written, _) = v.doc.to_world(&crate::Value::Field(s, None), &p.at) else { panic!("a field") };
    let both = v.doc.g.min(rotor, written);
    let claim = Claim::Clearance(both, post, 0.5);
    let (asked, covers) = covered(&mut v, &claim).expect("a cover");
    let read = v.doc.g.reachable(&claim.fields());
    assert!(!covers.is_empty() && covers.iter().all(|c| !read.contains(&c.0)), "{covers:?}");
    let k = v.t_param();
    v.covers = covers;
    let d = drive(&mut v, &asked, &asked.fields(), SPAN, k, None).map(|d| (d.window.1 - d.window.0) / d.travel);
    v.covers.clear();
    assert!(d.is_none_or(|w| w > 0.99), "{d:?}");

    // Even if a later authored node reuses the cached cover tag name ("cover 0")
    // on the same view, `covered` allocates a fresh tag so the authored node never
    // aliases a generated cover.
    let cached = v.cover_tag.clone().expect("cover tag cached");
    let tagged_written = v.doc.g.tag(&cached, written);
    let both_tagged = v.doc.g.min(rotor, tagged_written);
    let claim2 = Claim::Clearance(both_tagged, post, 0.5);
    let (asked2, covers2) = covered(&mut v, &claim2).expect("a cover");
    let read2 = v.doc.g.reachable(&claim2.fields());
    assert!(!covers2.is_empty() && covers2.iter().all(|c| !read2.contains(&c.0)), "{covers2:?}");
    v.covers = covers2;
    let d2 = drive(&mut v, &asked2, &asked2.fields(), SPAN, k, None).map(|d| (d.window.1 - d.window.0) / d.travel);
    v.covers.clear();
    assert!(d2.is_none_or(|w| w > 0.99), "{d2:?}");
}

#[test]
fn shapes_are_not_at_no_clearance_by_members_that_each_overlap_only_to_the_accuracy() {
    // Two halves of space that overlap by 1/4, joined: all of space. A cube 2.5 wide
    // is 1.375 into each, 0.6875 deep at most, and whole inside the two together.
    let mut v = view(
        "(import \"std\")\n(t-span 0 1s)\n\
         (body walls (shape (max (smooth-union (- x 0.125) (- (neg x) 0.125) 2) (box 16 16 16))))\n(body probe (shape (box 2.5 2.5 2.5)))\n\
         (assembly root (instance walls walls) (instance probe probe (at (move 0 (* 0.01mm/s t) 0))))\n\
         (def sa (shape-of root/walls))\n(def sb (shape-of root/probe))",
        SPAN,
    );
    let (walls, probe) = (field(&v, "sa"), field(&v, "sb"));
    let opts = ClaimOptions { accuracy: Some(1.0), ..ClaimOptions::default() };
    for claim in [Claim::Clearance(walls, probe, 0.0), Claim::Clearance(probe, walls, 0.0), Claim::Disjoint(walls, probe)] {
        let c = held(&mut v, &claim, opts);
        assert!(c.as_ref().is_none_or(|c| c.note != Some(BLEND_MEMBERS)), "{c:?}");
    }
}

#[test]
fn a_blend_too_small_for_a_float_sixteenth_still_has_its_zone() {
    // min(m, m - c w^2) with c = 2^-1074 over a = max(0, B) and b = max(0, 2 B): where
    // B <= 0 both are 0, w is 1, and the blend is -c, inside, where neither part is.
    let mut v = view(
        "(import \"std\")\n(t-span 0 1s)\n(def B (max (- (abs x) 1) (- (abs y) 1) (- (abs z) 1)))\n(def a (max 0 B))\n(def b (max 0 (* 2 B)))\n\
         (body probe (shape (box 1 1 1)))\n(assembly root (instance probe probe (at (move 0 (* 0.01mm/s t) 0))))\n(def sb (shape-of root/probe))",
        SPAN,
    );
    let (a, b, probe) = (field(&v, "a"), field(&v, "b"), field(&v, "sb"));
    let g = &mut v.doc.g;
    let m = g.min(a, b);
    let d = g.sub(a, b);
    let apart = g.un(UnOp::Abs, d);
    let (zero, one, two) = (g.constant(0.0), g.constant(1.0), g.constant(2.0));
    let over = g.bin(BinOp::Div, apart, two);
    let ramp = g.sub(one, over);
    let w = g.max(zero, ramp);
    let mut less = g.un(UnOp::Square, w);
    for e in [-268, -268, -269, -269] {
        let c = g.constant(2f64.powi(e));
        less = g.mul(c, less);
    }
    let blended = g.sub(m, less);
    let s = g.min(m, blended);
    assert!(at(&v, s, 0.0, [0.0; 3]) < 0.0 && at(&v, probe, 0.0, [0.0; 3]) < 0.0);
    assert!(at(&v, a, 0.0, [0.0; 3]) >= 0.0 && at(&v, b, 0.0, [0.0; 3]) >= 0.0);
    assert!(blend_members(&mut v, &Claim::Disjoint(s, probe)).is_some_and(|m| m.len() == 3));
    for claim in [Claim::Disjoint(s, probe), Claim::Disjoint(probe, s)] {
        let c = held(&mut v, &claim, ClaimOptions::default());
        assert!(c.is_none(), "{c:?}");
    }
}

/// A disc less a turning wheel keeps a peg where the wheel has a hole, and the peg sweeps past a small post. The wheel
/// with its hole filled is a larger wheel, but the disc less that has no peg: it may not stand for this one.
#[test]
fn a_wheel_cut_from_a_disc_is_not_read_with_its_hole_filled() {
    let at = (360.0 * 0.618_033_9_f64).to_radians();
    let (x, y) = (7.0 * at.cos(), 7.0 * at.sin());
    let src = format!(
        "(import \"std\")\n(t-span 0 1s)\n\
         (body wheel (shape (max (repeat-polar (min (cylinder-z 12 10) (move (box 3 1 4) 12 0 0)) 12) (neg (move (cylinder-z 0.1055 30) 7 0 0)))))\n\
         (body post (shape (box 0.1055 0.1055 1)))\n\
         (assembly root (instance w wheel (at) (turn z (* 360deg (/ t 1s)))) (instance p post (at (move {x} {y} 0))))\n\
         (def left (max (cylinder-z 10 4) (neg (shape-of root/w))))\n(def post-in (shape-of root/p))"
    );
    let mut v = tests::view(&src, (0.0, 1.0));
    let claim = Claim::Disjoint(tests::field(&v, "left"), tests::field(&v, "post-in"));
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let c = claims::check(&mut v, claim, None, ClaimOptions::default()).unwrap();
    assert_ne!(c.status, Status::Holds, "{c:?}");
}
