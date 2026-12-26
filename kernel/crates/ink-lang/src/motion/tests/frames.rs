//! Claims asked in a frame that rides a moving instance, and the charge it takes.

use super::*;

#[test]
fn a_mirror_preserves_distances_but_is_not_a_turn() {
    let mut g = ink_core::graph::Graph::new();
    let (z, o, m) = (g.constant(0.0), g.constant(1.0), g.constant(-1.0));
    let t = g.var(Var::T);
    let scope = Ctx { t_span: Some((-1.0, 1.0)), ..Ctx::new(0.0, vec![]) };
    let mut xf = Xf { r: [[m, z, z], [z, o, z], [z, z, o]], t: [t, z, z] };
    assert!(xf.preserves_distances(&g, &scope));
    assert!(Isometry::over(&g, &xf.r, &xf.t, &scope).is_none());
    xf.r[0][1] = t; // shear, still determinant -1 and orthogonal at the midpoint
    assert!(!xf.preserves_distances(&g, &scope));
    xf.r[0][1] = z;
    xf.t[0] = g.bin(BinOp::Div, o, t);
    assert!(!xf.preserves_distances(&g, &scope));
}

#[test]
fn a_reflected_frame_cancels_only_the_shared_motion() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (def d (- (* 8 (/ t 1s)) 4))
        (body block (shape (box 2 2 2)))
        (assembly pair (instance a block) (instance b block (at) (slide x d)))
        (assembly root (instance p pair (at (mirror-x) (move 50 0 0)) (turn z (* 80deg/s t))))
        (def socket (move (cylinder-z 3 2) 50 0 0))
        (def a (shape-of root/p/a))
        (def b (shape-of root/p/b))"#;
    let span = (0.0, 1.0);
    let mut v = view(src, span);
    let (a, b) = (field(&v, "a"), field(&v, "b"));
    let socket = field(&v, "socket");
    assert!(exact_moving_frame(&mut v, &Claim::Disjoint(a, socket), span, Some(0.05)).is_none(), "keep the stationary socket in world coordinates");
    let claim = Claim::Disjoint(a, b);
    let (map, _, charge) = exact_moving_frame(&mut v, &claim, span, Some(0.05)).expect("a reflected frame");
    assert_eq!(charge, 0.0);
    let mapped = [a, b].map(|s| v.doc.g.replace(s, &map));
    assert_eq!(mapped.into_iter().filter(|&s| v.doc.g.depends_on_t(s)).count(), 1);
    let Ranged::Decided(c) = ranged_exact_only(&mut v, &claim, span, ClaimOptions::default()).unwrap() else { panic!("missed interior collision") };
    assert_eq!(c.status, Status::Fails);
    assert!(c.accuracy.is_some());
    // The point of deepest overlap must be on both parts at the reported pose.
    let Evidence::Empty(p) = &c.evidence else { panic!("{c:?}") };
    let (point, value) = p.deepest.expect("a deeper point");
    let t = c.motion.as_ref().unwrap().motion.t.unwrap();
    v.set_moment(t).unwrap();
    let world = v.doc.g.max(a, b);
    let actual = ink_core::eval::eval_point(&Tape::new(&v.doc.g, world), &v.ctx, point);
    assert!(actual < 0. && (actual - value).abs() < 1e-9, "{point:?} at {t}: {actual} vs {value}");
}

#[test]
fn a_loop_closed_joint_is_searched_about_its_pivot() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/motion/loop-closed-pin.ink")).unwrap();
    let src = format!(
        "{src}\n(def pin (max (shape-of root/rocker rocker-pin) (slab-z 11 15)))\n(def in-eye (shape-of root/coupler eye))\n(def in-far (shape-of root/long far-eye))\n\
         (def coupler-w (shape-of root/coupler))\n(def rocker-w (shape-of root/rocker))\n(def with-wall (min (shape-of root/coupler eye) (move (box 1 1 1) 100 0 0)))"
    );
    let mut v = view(&src, (0.0, 1.0));
    let [pin, in_eye, in_far, coupler, rocker, with_wall] = ["pin", "in-eye", "in-far", "coupler-w", "rocker-w", "with-wall"].map(|n| field(&v, n));
    let charge = |v: &mut ModelView, c: Claim| moving_frame(v, &c, (0.0, 1.0), Some(0.05)).expect("a moving frame").2;
    let seated = charge(&mut v, Claim::Subset(pin, in_eye));
    assert!(seated > 0.0 && seated < 1e-3, "{seated}");
    let clear = charge(&mut v, Claim::Clearance(coupler, rocker, 0.05));
    assert!(clear > 0.0 && clear < 2e-3, "{clear}");
    let far = charge(&mut v, Claim::Subset(pin, in_far));
    assert!(far > 0.0 && far < 1e-3, "{far}");
    assert_eq!(charge(&mut v, Claim::Disjoint(pin, with_wall)), 0.0);
    assert_eq!(charge(&mut v, Claim::Subset(pin, in_eye)), seated);
}

#[test]
fn a_charged_hold_is_never_outright() {
    let src = "(import \"std\")\n(t-span 0 1s)\n(body a (shape (cylinder-z 1 2)))\n(body b (shape (cylinder-z 1 2)))\n\
               (def shift (- 2.01 (* 0.02 (cos (deg->rad (* 360 (/ t 1s)))))))\n\
               (assembly root (instance a a (at (rot-z (* 360 (/ t 1s))))) (instance b b (at (rot-z (* 720 (/ t 1s))) (move shift 0 0) (rot-z (* 360 (/ t 1s))))))\n\
               (require apart (disjoint (shape-of root/a) (shape-of root/b)))";
    let gears = "(import \"std\")\n(t-span 0 1s)\n(def drive (* 3600 (square (/ t 1s))))\n(fn gear (n) (extrude-z (involute-gear-2d n 1 20 0.05) 0 5))\n\
                 (body g15 (shape (gear 15)))\n(body g45 (shape (gear 45)))\n\
                 (assembly root (instance p g15 (at) (turn z drive)) (instance w g45 (at (move (+ 2 (mesh-distance 15 45 1)) 0 0)) (turn z (mesh-turn 15 45 0 drive))))\n\
                 (require apart (disjoint (shape-of root/p) (shape-of root/w)))";
    for src in [src, gears] {
        let c = asserted(src).remove(0).check;
        assert!(c.holds_guaranteed() && matches!(c.held, Some(claims::Held::ToAccuracy { .. })), "{c:?}");
    }
    let mut v = view(src, (0.0, 1.0));
    v.set_motion(v.doc.t_span).unwrap();
    let (items, target) = (v.doc.items("root").unwrap(), v.doc.target("root"));
    let plan = crate::interfere::plan(&mut v, items, target.as_ref(), None, Some(0.05)).unwrap();
    let pairs = plan.run(&mut v, None, &|_| None).unwrap();
    let crate::interfere::Answer::Moving { check } = &pairs[0].answer else { panic!("a moving pair") };
    assert!(check.holds_guaranteed() && matches!(check.held, Some(claims::Held::ToAccuracy { .. })), "{check:?}");
}

#[test]
fn cad_roller_clear_and_far_are_proven_and_hits_fails() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/motion/cad-roller.ink")).unwrap();
    let mut v = view(
        &format!("{src}\n(def tube (shape-of root/s/l/tube))\n(def far-tube (shape-of root/f/l/tube))\n(def post-c (shape-of root/clear))\n(def post-f (shape-of root/far-clear))"),
        (0.0, 1.0),
    );
    let [tube, far_tube, post_c, post_f] = ["tube", "far-tube", "post-c", "post-f"].map(|n| field(&v, n));
    let (_, _, c_near) = moving_frame(&mut v, &Claim::Disjoint(tube, post_c), (0.0, 1.0), Some(0.1)).expect("clear frame");
    let (_, _, c_far) = moving_frame(&mut v, &Claim::Disjoint(far_tube, post_f), (0.0, 1.0), Some(0.1)).expect("far frame");
    assert!(c_near > 3e-4 && c_near < 1e-3, "clear charge {c_near}");
    assert!(c_far > 0.02 && c_far < 0.025, "far charge {c_far}");

    let r = asserted(&src);
    assert_eq!(r.len(), 3);
    let by: std::collections::HashMap<&str, &Check> = r.iter().map(|a| (a.name.as_str(), &a.check)).collect();
    for name in ["clear", "far"] {
        let c = by[name];
        assert!(c.holds_guaranteed(), "{name}: {c:?}");
        assert!(matches!(c.held, Some(claims::Held::ToAccuracy { .. })), "{name} must not hold outright: {c:?}");
        assert!(c.motion.as_ref().is_some_and(|m| m.ranged), "{name} should be proven with t ranged: {c:?}");
    }
    let hits = by["hits"];
    assert!(hits.status == Status::Fails && hits.accuracy.is_some(), "hits: {hits:?}");
}

#[test]
fn eccentric_or_tilted_collision_never_falsely_holds() {
    let ecc = r#"(import "std")
(t-span 0 1s)
(body roller (shape (cylinder-z 12 30)))
(body post (shape (cylinder-z 0.5 40)))
(assembly line (instance tube roller (at (move 0.15 0 0))))
(assembly root
  (instance l line (at) (turn z (* 3600deg/s t)))
  (instance p post (at (move 12.55 0 0))))
(require strict (disjoint (shape-of root/l/tube) (shape-of root/p)) (accuracy 0.05))
"#;
    let r = asserted(ecc);
    assert_ne!(r[0].check.status, Status::Holds, "{:?}", r[0].check);

    let ecc_deep = ecc.replace("12.55", "12.50");
    let r = asserted(&ecc_deep);
    assert_eq!(r[0].check.status, Status::Fails, "{:?}", r[0].check);

    let ecc_sub_tol = ecc.replace("0.15", "0.08").replace("12.55", "12.25").replace("(accuracy 0.05)", "(accuracy 0.10)");
    let r = asserted(&ecc_sub_tol);
    assert_eq!(r[0].check.status, Status::Fails, "{:?}", r[0].check);

    let tilted = r#"(import "std")
(t-span 0 1s)
(body roller (shape (cylinder-z 10 200)))
(body post (shape (move (cylinder-z 0.5 10) 0 10.55 95)))
(assembly line (instance tube roller (at (rot 1 0 0 0.15))))
(assembly root
  (instance l line (at) (turn z (* 3600deg/s t)))
  (instance p post))
(require hit (disjoint (shape-of root/l/tube) (shape-of root/p)) (accuracy 0.05))
"#;
    let r = asserted(tilted);
    assert_eq!(r[0].check.status, Status::Fails, "{:?}", r[0].check);
}

#[test]
fn non_orthogonal_matrix_is_rejected_or_soundly_charged() {
    let mut v = view("(import \"std\")\n(t-span 0 1s)\n(body b (shape (cylinder-z 10 20)))", (0.0, 1.0));
    let f = v.doc.body("b").unwrap().shape;
    let over = Ctx { t_span: Some((0.0, 1.0)), ..v.ctx.clone() };
    let t_var = v.doc.g.var(Var::T);
    let k = v.doc.g.constant(std::f64::consts::TAU);
    let a = v.doc.g.mul(k, t_var);
    let (c, s, z, o) = (v.doc.g.un(UnOp::Cos, a), v.doc.g.un(UnOp::Sin, a), v.doc.g.constant(0.0), v.doc.g.constant(1.0));
    let ns = v.doc.g.neg(s);
    let ideal = Xf { r: [[c, ns, z], [s, c, z], [z, z, o]], t: [z, z, z] };
    let mat_mul_const = |g: &mut ink_core::graph::Graph, r: [[u32; 3]; 3], m: [[f64; 3]; 3]| -> [[u32; 3]; 3] {
        std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let mut acc = g.constant(0.0);
                for kk in 0..3 {
                    let mc = g.constant(m[kk][j]);
                    let p = g.bin_real(BinOp::Mul, r[i][kk], mc);
                    acc = g.bin_real(BinOp::Add, acc, p);
                }
                acc
            })
        })
    };
    let sheared = Xf { r: mat_mul_const(&mut v.doc.g, ideal.r, [[1.0, 0.05, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]), t: [z, z, z] };
    assert!(placement_error(&mut v, f, None, &sheared, &ideal, &over, 0.1).is_none());
    let scaled_big = Xf { r: mat_mul_const(&mut v.doc.g, ideal.r, [[2.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]), t: [z, z, z] };
    assert!(placement_error(&mut v, f, None, &scaled_big, &ideal, &over, 100.0).is_none());
    let reflected = Xf { r: mat_mul_const(&mut v.doc.g, ideal.r, [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]), t: [z, z, z] };
    assert!(placement_error(&mut v, f, None, &reflected, &ideal, &over, 100.0).is_none());
    let eps_scale = 1.0002f64;
    let scaled_tiny = Xf { r: mat_mul_const(&mut v.doc.g, ideal.r, [[eps_scale, 0.0, 0.0], [0.0, eps_scale, 0.0], [0.0, 0.0, eps_scale]]), t: [z, z, z] };
    let delta = placement_error(&mut v, f, None, &scaled_tiny, &ideal, &over, 0.1).expect("tiny scale certified");
    let true_disp = (10.0f64 * 10.0 + 10.0 * 10.0 + 10.0 * 10.0).sqrt() * (1.0 - 1.0 / eps_scale);
    assert!(delta >= true_disp && delta < 0.05, "delta {delta} vs true {true_disp}");
}

#[test]
fn unbounded_body_never_gets_fabricated_charge() {
    let unbounded = r#"(import "std")
(t-span 0 1s)
(body inf-cyl (shape (- (len2 x y) 12)))
(body fin-cyl (shape (cylinder-z 12 30)))
(body post (shape (cylinder-z 0.5 40)))
(assembly line (instance tube inf-cyl (at (move 0.001 0 0) (rot 1 0 0 0.001))))
(assembly root
  (instance l line (at) (turn z (* 3600deg/s t)))
  (instance p post (at (move 20 0 0))))
(def sa (shape-of root/l/tube))
(def sb (shape-of root/p))
"#;
    let mut v = view(unbounded, (0.0, 1.0));
    let (a, b) = (field(&v, "sa"), field(&v, "sb"));
    let (map, _, c) = moving_frame(&mut v, &Claim::Disjoint(a, b), (0.0, 1.0), Some(0.1)).expect("exact full frame of spinning tube");
    assert_eq!(c, 0.0, "unbounded body must never get a fabricated placement charge");
    let mapped_b = v.doc.g.replace(b, &map);
    assert!(v.doc.g.depends_on(mapped_b, |x| x == Var::T), "unbounded cylinder must not snap to static in world frame");
    let over = Ctx { t_span: Some((0.0, 1.0)), ..v.ctx.clone() };
    let ideal = v.doc.identity();
    let offset = Xf { r: ideal.r, t: [v.doc.g.constant(0.001), v.doc.g.constant(0.0), v.doc.g.constant(0.0)] };
    let inf_f = v.doc.body("inf-cyl").unwrap().shape;
    let fin_f = v.doc.body("fin-cyl").unwrap().shape;
    assert!(placement_error(&mut v, inf_f, None, &offset, &ideal, &over, 0.1).is_none());
    let delta = placement_error(&mut v, fin_f, None, &offset, &ideal, &over, 0.1).expect("bounded cylinder certifies");
    assert!((0.001..0.01).contains(&delta), "delta {delta}");
}

#[test]
fn large_tilt_declines_and_cad_arm_and_arbitrary_phase_roller_hold() {
    let big_tilt = r#"(import "std")
(t-span 0 1s)
(body roller (shape (cylinder-z 12 30)))
(body post (shape (cylinder-z 0.5 40)))
(assembly line (instance tube roller (at (rot 1 0 0 2))))
(assembly root
  (instance l line (at) (turn z (* 3600deg/s t)))
  (instance p post (at (move 20 0 0))))
(def sa (shape-of root/l/tube))
(def sb (shape-of root/p))
"#;
    let mut v = view(big_tilt, (0.0, 1.0));
    let (a, b) = (field(&v, "sa"), field(&v, "sb"));
    let (map_tight, _, c_tight) = moving_frame(&mut v, &Claim::Disjoint(a, b), (0.0, 1.0), Some(0.1)).expect("exact full frame of tilted roller");
    assert_eq!(c_tight, 0.0, "large tilt must not snap when charge >= tol");
    let mapped_b = v.doc.g.replace(b, &map_tight);
    assert!(v.doc.g.depends_on(mapped_b, |x| x == Var::T), "declined tilt must leave post moving in roller frame");
    let (map_loose, _, c_loose) = moving_frame(&mut v, &Claim::Disjoint(a, b), (0.0, 1.0), Some(1.0)).expect("same tilt certifies when tol > error");
    assert!(c_loose > 0.5 && c_loose < 1.0, "charge {c_loose}");
    let mapped_a = v.doc.g.replace(a, &map_loose);
    let mapped_b = v.doc.g.replace(b, &map_loose);
    assert!(!v.doc.g.depends_on(mapped_a, |x| x == Var::T) && !v.doc.g.depends_on(mapped_b, |x| x == Var::T), "certified tilt must eliminate motion");

    let riding = r#"(import "std")
(t-span 0 1s)
(body a (shape (move (box 4 4 4) 100 0 0)))
(body b (shape (move (box 4 4 4) 100 4.02 0)))
(assembly arm (instance a a) (instance b b))
(assembly wrist (instance w arm (at (rot 0.57735 0.57735 0.577351 120) (move 50 0 0)) (turn z (* 36000deg/s t))))
(assembly root (instance s wrist (at) (turn z (* 60deg/s t))))
(def sa (shape-of root/s/w/a))
(def sb (shape-of root/s/w/b))
(require clear (disjoint (shape-of root/s/w/a) (shape-of root/s/w/b)) (accuracy 0.02))
"#;
    let mut v = view(riding, (0.0, 1.0));
    let (ra, rb) = (field(&v, "sa"), field(&v, "sb"));
    assert!(
        matches!(ranged_exact_only(&mut v, &Claim::Disjoint(ra, rb), (0.0, 1.0), ClaimOptions { accuracy: Some(0.02), ..Default::default() }).unwrap(), Ranged::Left(..)),
        "riding case must genuinely defeat exact/world ranged search before exercising charged near-rigid framing"
    );
    let r = asserted(riding);
    let c = &r[0].check;
    assert!(c.holds_guaranteed() && c.motion.as_ref().is_some_and(|m| m.ranged), "{c:?}");
    assert!(matches!(c.held, Some(claims::Held::ToAccuracy { .. })), "charged CAD arm must not hold outright: {c:?}");

    let arb_phase = r#"(import "std")
(t-span 0 1s)
(body roller (shape (place (subtract (cylinder-z 12 30) (cylinder-z 10 31)) (at (rot 0.57735 0.57735 0.57735 120)))))
(body post (shape (cylinder-z 0.5 40)))
(assembly line (instance tube roller (at (rot 0.684791 -0.249244 0.684791 152.009109))))
(assembly swing (instance l line (at (move 100 0 0)) (turn z (* 3600deg/s t))))
(assembly root
  (instance s swing (at) (turn z (* 60deg/s t)))
  (instance p post (at (move 97.860871 56.5 0))))
(require clear (disjoint (shape-of root/s/l/tube) (shape-of root/p)) (accuracy 0.1))
"#;
    let r = asserted(arb_phase);
    assert!(r[0].check.holds_guaranteed() && r[0].check.motion.as_ref().is_some_and(|m| m.ranged), "{:?}", r[0].check);
}

#[test]
fn cad_roller_tight_accuracy_collision_proves_fails() {
    let src = r#"(import "std")
(t-span 0 1s)
(body roller (shape (place (move (cylinder-z 12.0 30.0) -50.4 16.1 0) (at (rot 0.57735 0.57735 0.57735 120)))))
(body post (shape (cylinder-z 0.5 60)))
(assembly line (instance tube roller (at (move 0 50.44 -16.1) (rot 0.57735 0.57735 0.577351 240))))
(assembly swing (instance l line (at (move 100 0 0)) (turn z (* 3600.0deg/s t))))
(assembly root
  (instance s swing (at) (turn z (* 60.0deg/s t)))
  (instance p post (at (move 107.43097684642163 33.46102314673485 0))))
(def sa (shape-of root/s/l/tube))
(def sb (shape-of root/p))
(require c (disjoint (shape-of root/s/l/tube) (shape-of root/p)) (accuracy 0.001))
"#;
    let mut v = view(src, (0.0, 1.0));
    let (a, b) = (field(&v, "sa"), field(&v, "sb"));
    assert!(moving_frame(&mut v, &Claim::Disjoint(a, b), (0.0, 1.0), Some(0.001)).is_none(), "no synthetic frame beats world motion when eccentricity >= tol");

    let r = asserted(src);
    let c = &r[0].check;
    assert_eq!(c.status, Status::Fails, "{c:?}");
    assert!(c.accuracy.is_some() && c.motion.as_ref().is_some_and(|m| m.ranged), "expected proven ranged failure: {c:?}");
}

#[test]
fn cad_rotated_arm_riding_boxes_prove_outright_and_near_frame_has_tiny_charge() {
    let src = r#"(import "std")
(t-span 0 1s)
(body a (shape (box 4 4 4)))
(body b (shape (move (box 4 4 4) 4.01 0 0)))
(assembly arm (instance a a) (instance b b))
(assembly root (instance s arm (at (rot 0.57735 0.57735 0.5775 120) (move 50 0 0)) (turn z (* 60deg/s t))))
(def sa (shape-of root/s/a))
(def sb (shape-of root/s/b))
(require c01 (disjoint (shape-of root/s/a) (shape-of root/s/b)) (accuracy 0.1))
(require c001 (disjoint (shape-of root/s/a) (shape-of root/s/b)) (accuracy 0.01))
"#;
    let mut v = view(src, (0.0, 1.0));
    let (a, b) = (field(&v, "sa"), field(&v, "sb"));
    assert!(exact_moving_frame(&mut v, &Claim::Disjoint(a, b), (0.0, 1.0), Some(0.01)).is_none());
    for tol in [0.1, 0.01] {
        let r = ranged_exact_only(&mut v, &Claim::Disjoint(a, b), (0.0, 1.0), ClaimOptions { accuracy: Some(tol), ..Default::default() }).unwrap();
        let Ranged::Decided(c) = r else { panic!("exact/world ranged should settle at tol {tol}") };
        assert!(matches!(c.held, Some(claims::Held::Outright)), "tol {tol}: {c:?}");
    }
    let (_, _, charge) = moving_frame(&mut v, &Claim::Disjoint(a, b), (0.0, 1.0), Some(0.01)).expect("projected CAD arm frame");
    assert!(charge > 0.0 && charge < 1e-6, "expected tiny whole-span charge, got {charge}");

    let r = asserted(src);
    assert_eq!(r.len(), 2);
    for a in &r {
        let c = &a.check;
        assert!(c.holds_guaranteed() && c.motion.as_ref().is_some_and(|m| m.ranged), "{}: {c:?}", a.name);
        assert!(matches!(c.held, Some(claims::Held::Outright)), "{} must hold outright: {c:?}", a.name);
    }
}

#[test]
fn nested_cad_arm_proves_outright_and_never_overflows_2mib_stack() {
    let nested_w0 = r#"(import "std")
(t-span 0 1s)
(body a (shape (move (box 4 4 4) 20 0 0)))
(body b (shape (move (box 4 4 4) 27.0 0 0)))
(body p (shape (cylinder-z 1 80)))
(assembly inner (instance a a))
(assembly outer (instance i inner (at (rot 0.57735 0.57735 0.5775 120)) (turn z (* 720deg/s t))) (instance b b))
(assembly root (instance s outer (at (rot 0.57735 0.57735 0.5775 120) (move 50 0 0)) (turn z (* 60deg/s t)))
  (instance p p (at (move 72.61535390454438 7.524443153164712 0))))
(def sa (shape-of root/s/i/a))
(def sp (shape-of root/p))
(require w0 (disjoint (shape-of root/s/i/a) (shape-of root/p)) (accuracy 0.1))
"#;
    let nested_io = r#"(import "std")
(t-span 0 1s)
(body a (shape (move (box 4 4 4) 20 0 0)))
(body b (shape (move (box 4 4 4) 24.01 0 0)))
(assembly inner (instance a a))
(assembly outer (instance i inner (at (rot 0.57735 0.57735 0.5775 120)) (turn z (* 720deg/s t))) (instance b b))
(assembly root (instance s outer (at (rot 0.57735 0.57735 0.5775 120) (move 50 0 0)) (turn z (* 60deg/s t))))
(def sa (shape-of root/s/i/a))
(def sb (shape-of root/s/b))
(require io (disjoint (shape-of root/s/i/a) (shape-of root/s/b)) (accuracy 0.1))
"#;

    let handle = std::thread::Builder::new()
        .name("nested-cad-2mib".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            for (label, src) in [("w0", nested_w0), ("io", nested_io)] {
                let r = asserted(src);
                assert_eq!(r.len(), 1);
                let c = &r[0].check;
                assert!(c.holds_guaranteed() && c.motion.as_ref().is_some_and(|m| m.ranged), "{label}: {c:?}");
                assert!(matches!(c.held, Some(claims::Held::Outright)), "{label} must hold outright: {c:?}");
            }
            let mut v = view(nested_w0, (0.0, 1.0));
            let (a, p) = (field(&v, "sa"), field(&v, "sp"));
            let _ = moving_frame(&mut v, &Claim::Disjoint(a, p), (0.0, 1.0), Some(0.1));

            let mut v = view(nested_io, (0.0, 1.0));
            let (a, b) = (field(&v, "sa"), field(&v, "sb"));
            let _ = moving_frame(&mut v, &Claim::Disjoint(a, b), (0.0, 1.0), Some(0.1));
        })
        .expect("spawn 2 MiB stack thread");
    handle.join().expect("nested CAD arm must not overflow 2 MiB stack");
}

#[test]
fn an_assembly_within_a_still_box_is_asked_in_the_world_and_proven_outright() {
    use ink_kernel::query::Verdict;
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/motion/slide-within-a-box.ink")).unwrap();
    let span = (0.0, 1.0);
    let src = format!(
        "{src}\n(def whole (shape-of root))\n(def room (move (box 209.5 46 32.01) 103.75 0 13.995))\n\
         (def sled (shape-of root/carriage))\n(def block (shape-of root/carriage/block))\n(def dial (shape-of root/carriage/dial))"
    );
    let mut v = view(&src, span);
    let [whole, room, sled, block, dial] = ["whole", "room", "sled", "block", "dial"].map(|n| field(&v, n));
    // The carriage's frame would set the box and every fixed part sweeping: the world is taken.
    assert!(exact_moving_frame(&mut v, &Claim::Subset(whole, room), span, Some(0.05)).is_none());
    // Where a frame moves no more than the world does, it is still taken: the carriage
    // alone in its own frame, and two of its parts, which stand still there.
    assert!(exact_moving_frame(&mut v, &Claim::Subset(sled, room), span, Some(0.05)).is_some());
    let (map, _, charge) = exact_moving_frame(&mut v, &Claim::Disjoint(block, dial), span, Some(0.05)).expect("the carriage's frame");
    let still = [block, dial].map(|s| v.doc.g.replace(s, &map));
    assert!(charge == 0.0 && still.iter().all(|&s| !v.doc.g.depends_on(s, |x| x == Var::T)));

    let r = asserted(&src);
    let by: std::collections::HashMap<&str, &Check> = r.iter().map(|a| (a.name.as_str(), &a.check)).collect();
    let inside = by["inside"];
    assert!(inside.status == Status::Holds && inside.held == Some(claims::Held::Outright), "{inside:?}");
    assert!(inside.motion.as_ref().is_some_and(|m| m.ranged), "proven with t ranged: {inside:?}");
    // Each no rests on a point of the assembly outside the box, read at a moment it is out.
    let out = |name: &str| {
        let c = by[name];
        assert!(c.status == Status::Fails && c.accuracy.is_some(), "{name}: {c:?}");
        let Evidence::Empty(ink_kernel::ranged::Proof { verdict: Verdict::Disproven { witness, .. }, .. }) = c.evidence else { panic!("{name}: {c:?}") };
        (witness, c.motion.as_ref().and_then(|m| m.motion.t))
    };
    let (w, _) = out("thumb-out");
    assert!(w[0] > 207.5 && w[0] <= 208.0 + 1e-9, "{w:?}");
    let (w, t) = out("dial-out");
    let t = t.expect("a moment");
    assert!(w[0] > 176.0 && w[1] < -18.0 && t > 0.98, "{w:?} at {t}");
    assert!(w[0] <= 30.0 + 140.0 * t + 8.0 + 1e-9, "on the dial at {t}: {w:?}");
    let (w, _) = out("bulge-out");
    assert!(w[1] > 20.3 && (w[0] - 100.0).abs() < 2.0, "{w:?}");
}

#[test]
fn a_yoke_sliding_along_a_turning_screw_clears_the_shaft_but_hits_a_collar() {
    let span = (0.0, 1.0);
    let check = |shape: &str| {
        let src = format!(
            r#"(import "std")
            (t-span 0 1s)
            (def travel (* 540 (cos (deg->rad (+ 4.5 (* 40.5 (/ t 1s)))))))
            (def spin (* 90 (- travel (* 540 (cos (deg->rad 45))))))
            (body yoke (shape (subtract (box-bounds 12.5 22.5 -25 25 20 80) (rod-x 8 10 25 0 42))))
            (def shaft (subtract (extrude-z (circle-2d 6) 54 340) (move (box 2 2 700) 6 0 0)))
            (body screw (shape {shape}))
            (assembly root
              (instance yk yoke (at) (slide x travel))
              (instance s screw (axes (origin 291 0 42) (x 0 1 0) (z 1 0 0)) (turn z spin)))
            (def bracket (shape-of root/yk))
            (def spindle (shape-of root/s))"#
        );
        let mut v = view(&src, span);
        let claim = Claim::Disjoint(field(&v, "bracket"), field(&v, "spindle"));
        let opts = ClaimOptions { accuracy: Some(0.05), ..Default::default() };
        let Ranged::Decided(c) = ranged_exact_only(&mut v, &claim, span, opts).unwrap() else { panic!("unresolved stroke for {shape}") };
        assert!(c.motion.as_ref().is_some_and(|m| m.ranged), "{c:?}");
        c
    };
    let clear = check("shaft");
    assert_eq!(clear.status, Status::Holds, "{clear:?}");
    // In shaft coordinates the yoke starts at 119.83 at the penultimate
    // sample, and ends at 113.34 at the last. Only the interval hits.
    let hit = check("(min shaft (extrude-z (circle-2d 10) 116 118))");
    assert_eq!(hit.status, Status::Fails, "{hit:?}");
    let t = hit.motion.unwrap().motion.t.unwrap();
    assert!(15.0 / 16.0 < t && t < 1.0, "{t}");
}

#[test]
fn rotating_axisymmetric_outer_hex_bore_bearing_in_tight_plate_proves_ranged() {
    let span = (0.0, 1.0);
    // Bearing with axisymmetric outer cylinder (r = 14.275) and rotating hex bore (af = 12.7),
    // seated inside a static plate bore with 0.05 mm radial clearance (r = 14.325).
    let scene = |plate_bore_r: f64, pin_r: f64| {
        format!(
            "(import \"std\")\n\
             (t-span 0s 1s)\n\
             (def theta (* 360 (/ t 1s)))\n\
             (body plate (shape (subtract (box 60 60 6) (circle-2d {plate_bore_r}))))\n\
             (body brg (shape (subtract (extrude-z (circle-2d 14.275) -4 4) (hexagon-2d 12.7))))\n\
             (body pin (shape (move (extrude-z (circle-2d {pin_r}) -4 4) 6.6 0 0)))\n\
             (assembly root\n\
               (instance p plate (at (rot-x 90)))\n\
               (instance b brg (at (rot-z (+ 30 theta)) (rot-x -90)))\n\
               (instance k pin (at (rot-x -90))))\n\
             (def plate-s (shape-of root/p))\n\
             (def brg-s (shape-of root/b))\n\
             (def pin-s (shape-of root/k))"
        )
    };

    // 1. Disjoint by 0.05 mm: world frame with split_about keeps plate and outer ring static -> proves ranged Holds.
    let mut v = view(&scene(14.325, 0.2), span);
    let claim = Claim::Disjoint(field(&v, "plate-s"), field(&v, "brg-s"));
    let Ranged::Decided(c) = ranged(&mut v, &claim, None, span, ClaimOptions::default(), None).unwrap() else {
        panic!("0.05 mm tight bearing clearance must decide with t ranged");
    };
    assert_eq!(c.status, Status::Holds, "{c:?}");
    assert!(c.motion.as_ref().is_some_and(|m| m.ranged), "must be ranged: {c:?}");

    // 2. Overlapping outer ring by 0.15 mm (> 0.05 mm default accuracy): must fail (zero false positives).
    let mut v = view(&scene(14.125, 0.2), span);
    let claim = Claim::Disjoint(field(&v, "plate-s"), field(&v, "brg-s"));
    let c = over_span(&mut v, claim, None, span, ClaimOptions::default(), None).unwrap().wait(&mut v).unwrap();
    assert_eq!(c.status, Status::Fails, "0.15 mm overlap must fail: {c:?}");

    // 3. Static pin at r = 6.6 mm (inside circumradius 12.7/sqrt(3) = 7.33 mm of hex bore,
    //    outside inradius 6.35 mm): swept hex flat hits the pin as the bearing rotates -> must fail!
    let mut v = view(&scene(14.325, 0.2), span);
    let claim = Claim::Disjoint(field(&v, "pin-s"), field(&v, "brg-s"));
    let c = over_span(&mut v, claim, None, span, ClaimOptions::default(), None).unwrap().wait(&mut v).unwrap();
    assert_eq!(c.status, Status::Fails, "pin struck by rotating hex bore must fail: {c:?}");
}

#[test]
fn co_rotating_phase_offset_parts_prove_ranged_in_exact_still_frame() {
    let span = (0.0, 1.0);
    let scene = |shaft_af: f64| {
        format!(
            "(import \"std\")\n\
             (t-span 0s 1s)\n\
             (def theta (* 160 (/ t 1s)))\n\
             (body pulley (shape (subtract (extrude-z (circle-2d 20) 0 10) (rotate-z (hexagon-2d 12.8) 30))))\n\
             (body shaft (shape (extrude-z (hexagon-2d {shaft_af}) -5 15)))\n\
             (assembly root\n\
               (instance pul pulley (at (rot-z (+ 12.5 theta)) (rot-x -90)))\n\
               (instance sh shaft (at (rot-z (+ 42.5 theta)) (rot-x -90))))\n\
             (def pul-s (shape-of root/pul))\n\
             (def sh-s (shape-of root/sh))"
        )
    };
    // Disjoint by 0.05 mm on every hex flat, with constant 30 deg phase offset between pulley & shaft.
    let mut v = view(&scene(12.7), span);
    let claim = Claim::Disjoint(field(&v, "pul-s"), field(&v, "sh-s"));
    let c = over_span(&mut v, claim, None, span, ClaimOptions::default(), None).unwrap().wait(&mut v).unwrap();
    assert_eq!(c.status, Status::Holds, "{c:?}");
    assert!(c.motion.as_ref().is_some_and(|m| m.ranged), "co-rotating pair must prove ranged: {c:?}");

    // Overlapping hex shaft (0.15 mm per flat > 0.05 mm default accuracy) must fail.
    let mut v = view(&scene(13.1), span);
    let claim = Claim::Disjoint(field(&v, "pul-s"), field(&v, "sh-s"));
    let c = over_span(&mut v, claim, None, span, ClaimOptions::default(), None).unwrap().wait(&mut v).unwrap();
    assert_eq!(c.status, Status::Fails, "overlapping co-rotating pair must fail: {c:?}");
}

#[test]
fn rolling_along_a_bore_keeps_the_tread_round_and_the_lug_moving() {
    let span = (0.0, 1.0);
    let check = |shape: &str, angle: &str| {
        let src = format!(
            r#"(import "std")
            (t-span 0 1s)
            (def u (/ t 1s))
            (def wall (subtract (cylinder-z 110 1400) (cylinder-z 100 1500)))
            (def tread (subtract (cylinder-z 20 12) (move (cylinder-x 2 16) 5 0 0)))
            (body roller (shape {shape}))
            (assembly root
              (instance wheel roller (at (rot-x -90) (move (- (sqrt (- 10000 36)) 20) 0 (* 300 u)) (rot-z 120))
                (turn z {angle})))
            (def wheel-s (shape-of root/wheel))"#
        );
        let mut v = view(&src, span);
        let claim = Claim::Disjoint(field(&v, "wall"), field(&v, "wheel-s"));
        let opts = ClaimOptions { accuracy: Some(0.05), ..Default::default() };
        let Ranged::Decided(c) = ranged_exact_only(&mut v, &claim, span, opts).unwrap() else { panic!("unresolved rolling contact for {shape}") };
        assert!(c.motion.as_ref().is_some_and(|m| m.ranged), "{c:?}");
        c
    };
    // Both tread edges graze the bore throughout the stroke, despite the off-centre cut.
    let clear = check("tread", "(rad->deg (* 15 u))");
    assert_eq!(clear.status, Status::Holds, "{clear:?}");
    // Two turns phased so the lug clears the wall at all 17 measured
    // moments (at least 22.5 degrees off radial), but hits between them.
    let hit = check("(min tread (move (sphere 1) 20 0 0))", "(- (* 720 u) 22.5)");
    assert_eq!(hit.status, Status::Fails, "{hit:?}");
    let t = hit.motion.unwrap().motion.t.unwrap();
    assert!(0.0 < t && t < 1.0 && (16.0 * t).fract() != 0.0, "{t}");
}

#[test]
fn a_bearing_carried_with_a_spinning_wheel_keeps_its_balls_still() {
    // The outermost ball reaches r = 4.25 + 0.75. At r = 5 it just fits
    // the round seat, regardless of the angle of the square wheel.
    let scene = |bore: f64| {
        format!(
            r#"(import "std")
(t-span 0 1s)
(def travel (* 50 (/ t 1s)))
(body bearing (shape (min (cylinder-z 3 2) (pattern-polar (move (sphere 0.75) 4.25 0 0) 8))))
(body wheel (shape (subtract (box 14 14 8.5) (cylinder-z {bore} 12))))
(assembly root
  (instance b bearing (at (move 0 travel 2.25)))
  (instance w wheel (at (move 0 travel 0)) (turn z (* 1440deg/s t))))
(def balls (shape-of root/b))
(def wheel-s (shape-of root/w))"#
        )
    };
    let span = (0.0, 1.0);
    let opts = ClaimOptions { accuracy: Some(0.05), ..Default::default() };
    for (bore, want) in [(5.0, Status::Holds), (4.75, Status::Fails)] {
        let mut v = view(&scene(bore), span);
        let (a, b) = (field(&v, "balls"), field(&v, "wheel-s"));
        v.search_boxes = 1 << 14;
        for claim in [Claim::Disjoint(a, b), Claim::Disjoint(b, a)] {
            let Ranged::Decided(c) = ranged_exact_only(&mut v, &claim, span, opts).unwrap() else { panic!("whole turn undecided at bore {bore}") };
            assert_eq!(c.status, want, "{c:?}");
            assert_eq!(c.accuracy, Some(0.05));
        }
    }
}

#[test]
fn rolling_contact_must_survive_the_entire_tread_allowance() {
    let span = (0.0, 1.0);
    let check = |radius: f64, allowance: f64| {
        let src = format!(
            r#"(import "std")
            (t-span 0 1s)
            (param r {radius})
            (def wall (subtract (cylinder-z 110 1400) (cylinder-z 100 1500)))
            (body roller (shape (subtract (cylinder-z r 12) (move (cylinder-x 2 16) 5 0 0))))
            (assembly root
              (instance wheel roller (at (rot-x -90) (move (- (sqrt (- 10000 36)) 20) 0 (* 300mm/s t)))
                (turn z (rad->deg (* 15 (/ t 1s))))))
            (def wheel-s (shape-of root/wheel))"#
        );
        let mut v = view(&src, span);
        let k = v.doc.param_index("r").unwrap();
        v.doc.allowances.push((k, allowance));
        let claim = Claim::Touches(field(&v, "wheel-s"), field(&v, "wall"));
        let opts = ClaimOptions { accuracy: Some(0.05), ..Default::default() };
        match ranged_exact_only(&mut v, &claim, span, opts).unwrap() {
            Ranged::Decided(c) => {
                assert!(c.motion.as_ref().is_some_and(|m| m.ranged) && c.accuracy == Some(0.05), "{c:?}");
                c.status
            }
            _ => Status::Unknown,
        }
    };
    assert_eq!(check(20.0, 0.00001), Status::Holds);
    assert_eq!(check(19.5, 0.00001), Status::Fails);
    assert_eq!(check(20.5, 0.00001), Status::Fails);
    // The nominal wheel touches, the smallest misses, and the largest penetrates.
    assert_eq!(check(20.0, 0.5), Status::Unknown);
    // Even without penetration, contact is lost at the small end of this band.
    assert_eq!(check(19.96, 0.02), Status::Unknown);
}

#[test]
fn comoving_pairs_under_two_drives_with_mounted_pan_cancel_time_and_catch_clashes() {
    let scene = |cam_z: f64| {
        format!(
            r#"(import "std")
(t-span 0 4s)
(def p (* 45deg (sin (* 90deg/s t))))
(def q (* 30deg (sin (* 180deg/s t))))

(body pcase (shape (box 10 10 10)) (frame mount (at (rot-x 180))))
(body pout (shape (cylinder-z 2 10)) (frame output (at (move 0 0 16.95))))
(assembly (pan-drive (angle 0))
  (instance case pcase)
  (instance output pout (at (move 10.05 0 0)) (turn z angle) (speed-limits -570deg/s 570deg/s))
  (frame mount (frame-of case mount))
  (frame output (frame-of output output)))

(body tcase (shape (box 10 10 10)) (frame mount (at (rot-x 180))))
(body tout (shape (cylinder-z 2 10)) (frame output (at (move 0 0 14.0))))
(assembly (tilt-drive (angle 0))
  (instance case tcase)
  (instance output tout (at (move 6.25 0 0)) (turn z angle) (speed-limits -570deg/s 570deg/s))
  (frame mount (frame-of case mount))
  (frame output (frame-of output output)))

(body yoke
  (shape (subtract (move (box 40 40 40) 0 0 20) (move (box 24 25 20) 0 10 25)))
  (frame seat (at (rot-x -90) (move 0 20 25))))

(body cradle
  (shape (move (box 30 30 5) 0 0 2.5))
  (frame cam (at (move 1.3 2.7 {cam_z}))))

(body camera
  (shape (move (box 20 20 15) 0 0 7.5)))

(assembly root
  (instance ps (pan-drive p) (at (move -10.05 0 40)) mount)
  (instance yoke yoke (frame-of ps output))
  (instance ts (tilt-drive q) (frame-of yoke seat) mount)
  (instance cradle cradle (frame-of ts output))
  (instance camera camera (frame-of cradle cam)))

(def y-s (shape-of root/yoke))
(def tc-s (shape-of root/ts/case))
(def cr-s (shape-of root/cradle))
(def cm-s (shape-of root/camera))
(require yoke-case (disjoint (shape-of root/yoke) (shape-of root/ts/case)))
(require cradle-cam (disjoint (shape-of root/cradle) (shape-of root/camera)))"#
        )
    };
    let span = (0.0, 4.0);
    let src = scene(5.0);
    let mut v = view(&src, span);
    for (label, na, nb) in [("yoke-ts", "y-s", "tc-s"), ("cradle-cam", "cr-s", "cm-s")] {
        let (a, b) = (field(&v, na), field(&v, nb));
        let (map, _, charge) = exact_moving_frame(&mut v, &Claim::Disjoint(a, b), span, Some(0.05)).expect(label);
        assert_eq!(charge, 0.0, "{label}");
        let (ma, mb) = (v.doc.g.replace(a, &map), v.doc.g.replace(b, &map));
        assert!(!v.doc.g.depends_on_t(ma), "{label} a still reads t");
        assert!(!v.doc.g.depends_on_t(mb), "{label} b still reads t");
    }
    let checks: std::collections::HashMap<String, Check> = asserted(&src).into_iter().map(|a| (a.name, a.check)).collect();
    for name in ["yoke-case", "cradle-cam"] {
        let c = &checks[name];
        assert!(c.holds_guaranteed(), "{name}: {c:?}");
        assert_eq!(c.held, Some(claims::Held::Outright), "{name}: {c:?}");
        assert!(c.ranged.is_empty(), "{name} should not search over t: {c:?}");
    }
    // Control: camera overlapping cradle by 0.2 mm must fail (never falsely hold).
    let clash: std::collections::HashMap<String, Check> = asserted(&scene(4.8)).into_iter().map(|a| (a.name, a.check)).collect();
    assert_eq!(clash["cradle-cam"].status, Status::Fails, "{:?}", clash["cradle-cam"]);
}
