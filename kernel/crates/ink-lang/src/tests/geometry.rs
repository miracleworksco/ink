use super::*;

#[test]
fn constant_turns_and_their_inverse_store_their_enclosures() {
    let src = "(body b (shape x)) (assembly root (instance a b (at (rot 0 0 1 30) (move 0 1 0))))";
    let mut d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let at = d.assembly("root").unwrap().instances[0].at;
    let inverse = d.inverse(&at);
    for (node, exact) in [(at.r[1][0], 0.5), (inverse.t[0], -0.5)] {
        let (_, bound) = d.g.enclosed_constant(node).expect("a constant coefficient");
        assert_eq!(bound, ink_core::interval::I::point(exact));
    }
    let src = "(body b (shape x)) (assembly root (instance a b (at (rot-z 45) (move 1 1 0))))";
    let mut d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let at = d.assembly("root").unwrap().instances[0].at;
    let inverse = d.inverse(&at);
    let (_, bound) = d.g.enclosed_constant(inverse.t[0]).unwrap();
    let lower = -std::f64::consts::SQRT_2;
    assert!(bound.contains(lower) && bound.contains(lower.next_up()), "{bound:?}");
    let other = d.g.constant(17.0);
    for coefficient in turn_sin_cos(&mut d.g, other) {
        let (point, bound) = d.g.enclosed_constant(coefficient).unwrap();
        assert!(bound.lo < bound.hi && bound.contains(point));
    }
    let quarter = d.g.constant(90.0);
    assert_eq!(turn_sin_cos(&mut d.g, quarter).map(|n| d.g.as_const(n)), [Some(1.0), Some(0.0)]);
}

#[test]
fn a_turn_keeps_its_axis_exact() {
    let src = "(body b (shape (- x 1))) (assembly root (instance a b (at (move 0 0 5)) (turn z (* 360deg/s t))))";
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let at = d.assembly("root").unwrap().instances[0].at;
    let c = |e: NodeId| d.g.as_const(e);
    assert_eq!([at.r[2][2], at.r[0][2], at.r[1][2], at.r[2][0], at.r[2][1]].map(c), [Some(1.0), Some(0.0), Some(0.0), Some(0.0), Some(0.0)]);
    assert_eq!(at.t.map(c), [Some(0.0), Some(0.0), Some(5.0)]);
}

#[test]
fn polygon_allowances_are_numbered_in_the_order_built() {
    let src = "(fn tri (w) (polygon (vec (vec 0 0) (vec w 0) (vec w 40))))\n(def a (tri 60))\n(def b (min (tri 30) (tri 20) (tri 10)))\n(def c (tri 60))";
    let d = Doc::load_str_in(&CORE, src, "test", Path::new("."), &[]).unwrap();
    let names: Vec<&str> = d.allowances.iter().map(|a| d.params[a.0].name.as_str()).collect();
    let want: Vec<String> = (0..names.len()).map(|i| format!("polygon allowance {i}")).collect();
    assert!(names.len() >= 5 && names == want, "{names:?}");
}

#[test]
fn a_typical_strength_tagged_after_a_first_ask_is_found() {
    let mut d = Doc::load_str_in(&CORE, "(def a 1)", "test", Path::new("."), &[]).unwrap();
    let one = d.g.constant(1.0);
    let other = d.g.tag("a construction", one);
    assert!(d.inexact_inputs(&[other], &[]).typical.is_empty());
    let typical = d.g.tag("typical strength: steel yield (typical)", one);
    assert_eq!(d.inexact_inputs(&[typical], &[]).typical, vec!["steel yield (typical)".to_string()]);
    assert!(d.inexact_inputs(&[other], &[]).typical.is_empty());
}

#[test]
fn the_turns_that_swap_axes_are_the_cubes_24_read_exactly() {
    let rodrigues = |a: [f64; 3], deg: f64| -> [[f64; 3]; 3] {
        let n = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
        let u = a.map(|c| c / n);
        let (s, c) = deg.to_radians().sin_cos();
        let k = [[0.0, -u[2], u[1]], [u[2], 0.0, -u[0]], [-u[1], u[0], 0.0]];
        std::array::from_fn(|i| std::array::from_fn(|j| if i == j { c } else { 0.0 } + s * k[i][j] + (1.0 - c) * u[i] * u[j]))
    };
    let mut seen = std::collections::BTreeSet::new();
    let signs = [-1.0, 0.0, 1.0];
    for (x, y, z) in (0..27).map(|i| (signs[i / 9], signs[i / 3 % 3], signs[i % 3])) {
        let n = [x, y, z].iter().filter(|&&c| c != 0.0).count();
        if n == 0 {
            continue;
        }
        let step = [90, 180, 120][n - 1];
        for scale in [1.0, 0.57735, 3.0] {
            for k in (-720 / step)..=(720 / step) {
                let deg = (k * step) as f64;
                let m = transform::axis_swap([Some(x * scale), Some(y * scale), Some(z * scale)], Some(deg)).unwrap_or_else(|| panic!("({x} {y} {z}) {deg}"));
                let f = rodrigues([x, y, z], deg);
                for i in 0..3 {
                    for j in 0..3 {
                        assert!([0.0, 1.0, -1.0].contains(&m[i][j]) && (m[i][j] - f[i][j]).abs() < 1e-15, "({x} {y} {z}) {deg}: {m:?} vs {f:?}");
                        let dot: f64 = (0..3).map(|k| m[k][i] * m[k][j]).sum();
                        assert_eq!(dot, if i == j { 1.0 } else { 0.0 });
                    }
                }
                let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
                assert_eq!(det, 1.0);
                seen.insert(m.map(|r| r.map(|e| e as i8)));
            }
        }
    }
    assert_eq!(seen.len(), 24);
    for (axis, deg) in [
        ([1.0, 1.0, 1.0], 60.0),
        ([1.0, 1.0, 1.0], 119.999999),
        ([0.57735, 0.57735, 0.577351], 120.0),
        ([1.0, 1.0, 0.0], 90.0),
        ([1.0, 2.0, 0.0], 180.0),
        ([1.0, 0.0, 0.0], 45.0),
        ([1.0, 0.0, 0.0], f64::INFINITY),
        ([0.0, 0.0, 0.0], 90.0),
    ] {
        assert_eq!(transform::axis_swap(axis.map(Some), Some(deg)), None, "{axis:?} {deg}");
    }
    assert_eq!(transform::axis_swap([Some(1.0), None, Some(1.0)], Some(180.0)), None);
    assert_eq!(transform::axis_swap([Some(1.0); 3], None), None);
}

#[test]
fn a_turn_about_the_cubes_diagonal_permutes_the_axes_exactly() {
    let src = "(body b (shape x))
               (assembly root (instance a b (at (rot 0.57735 0.57735 0.57735 120)))
                              (instance c b (at (rot 0.57735 0.57735 0.57735 120) (rot -0.57735 -0.57735 -0.57735 120))))";
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let root = d.assembly("root").unwrap();
    let c = |e: NodeId| d.g.as_const(e);
    let turned = root.instances[0].at.r.map(|row| row.map(c));
    assert_eq!(turned, [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]].map(|row| row.map(Some)));
    let back = root.instances[1].at.r.map(|row| row.map(c));
    assert_eq!(back, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|row| row.map(Some)));
    let src = "(def a (place (- x 3) (at (rot 1 1 1 120))))
               (def b (place (- z 3) (at (rot -1 -1 -1 120))))";
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let field = |name: &str| match d.def(name) {
        Some(Value::Field(f, _)) => match d.g.nodes[*f as usize] {
            crate::graph::Node::Tag(_, f) => f,
            other => panic!("{name}: {other:?}"),
        },
        _ => panic!("{name} is a field"),
    };
    assert_eq!(field("a"), field("b"));
}

#[test]
fn inline_frame_of_offsets_and_mirrored_instances_work() {
    let src = r#"(import "std")
(body part (shape (box-bounds 2 10 -2 2 0 4))
  (attr density 2.7g/cm3)
  (frame mount (face-at +x 10 0 2)))
(assembly right-sub
  (instance p part)
  (frame shifted (frame-of p mount (rot-z 90) (move 0 0 5))))
(assembly root
  (instance r right-sub)
  (instance l right-sub (at (mirror-x)))
  (frame r-tip (frame-of r shifted))
  (frame l-tip (frame-of l shifted))
  (frame l-rh (right-handed (frame-of l shifted)))
  (frame p-off (frame-of r (move 3 4 5))))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let root = d.assembly("root").unwrap();
    let frame = |name: &str| root.frames.iter().find(|(n, _)| n == name).unwrap().1;
    let c = |e: NodeId| d.g.as_const(e).unwrap();
    // mount is at (10, 0, 2) with +z -> +x; moving 5 along its local +z lands at (15, 0, 2)
    let r_tip = frame("r-tip");
    assert_eq!(r_tip.t.map(c), [15.0, 0.0, 2.0]);
    // mirrored across x=0: origin at (-15, 0, 2), det = -1
    let l_tip = frame("l-tip");
    assert_eq!(l_tip.t.map(c), [-15.0, 0.0, 2.0]);
    let r_mat = l_tip.r.map(|row| row.map(c));
    let det = r_mat[0][0] * (r_mat[1][1] * r_mat[2][2] - r_mat[1][2] * r_mat[2][1]) - r_mat[0][1] * (r_mat[1][0] * r_mat[2][2] - r_mat[1][2] * r_mat[2][0])
        + r_mat[0][2] * (r_mat[1][0] * r_mat[2][1] - r_mat[1][1] * r_mat[2][0]);
    assert!((det + 1.0).abs() < 1e-12, "mirrored det = {det}");
    // right-handed restores det = +1 at the same origin
    let l_rh = frame("l-rh");
    assert_eq!(l_rh.t.map(c), [-15.0, 0.0, 2.0]);
    let rh_mat = l_rh.r.map(|row| row.map(c));
    let rh_det = rh_mat[0][0] * (rh_mat[1][1] * rh_mat[2][2] - rh_mat[1][2] * rh_mat[2][1]) - rh_mat[0][1] * (rh_mat[1][0] * rh_mat[2][2] - rh_mat[1][2] * rh_mat[2][0])
        + rh_mat[0][2] * (rh_mat[1][0] * rh_mat[2][1] - rh_mat[1][1] * rh_mat[2][0]);
    assert!((rh_det - 1.0).abs() < 1e-12, "right-handed det = {rh_det}");
    // (frame-of r (move 3 4 5)) without named frame offsets r's placement directly
    assert_eq!(frame("p-off").t.map(c), [3.0, 4.0, 5.0]);
    // mirror step rejects unexpected arguments
    let bad = "(body b (shape x)) (assembly root (instance a b (at (mirror-x 1))))";
    assert!(Doc::load_str_in(&CORE, bad, "t", Path::new("."), &[]).err().unwrap().message.contains("takes no arguments"));
}

#[test]
fn relate_accepts_named_frames_with_inline_offsets() {
    let src = r#"(import "std")
(body a (shape (box 10 10 10)) (frame tie (at (move 5 0 0))))
(body b (shape (box 10 10 10)) (frame tie (at (move -5 0 0))))
(assembly root
  (instance ia a (at (move 0 0 0)))
  (instance ib b (at (move 40 0 0)))
  (relate (ia tie (move 2 0 0)) (ib tie (move -3 0 0))
    (lambda (fa fb sa sb)
      (relation span (claim dist (distance (get fa "origin") (get fb "origin")) 25 25 (accuracy 1e-6))))))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let (ctx, _) = d.ctx_at(&[], 0.0).unwrap();
    let mut v = crate::view::ModelView::new(d, ctx);
    let r = crate::claims::run_asserts(&mut v, None, false, crate::claims::ClaimOptions::default()).unwrap();
    assert_eq!(r.asserts.len(), 1);
    assert_eq!(r.asserts[0].check.status, crate::claims::Status::Holds, "{:?}", r.asserts[0]);
}

#[test]
fn std_cad_bolted_joint_and_schematic_helpers_work_with_native_imperial_units() {
    let src = r#"(import "std")
(t-span 0 1s)
(def hole-r 0.1005in)
(def holes (vec (hole-frame +y 1in 0.25in 1in) (hole-frame +y 3in 0.25in 1in)))
(def bolt-len (fastener-pick-length 0.5in 0.18in (vec 0.5in 0.75in 1in 1.25in) 0.08in))
(def plate-shape (drill-holes (box-bounds 0 4in -0.25in 0.25in 0 2in) holes hole-r 1in))
(def gusset-shape (gusset-y (vec (vec 0 0) (vec 2in 0) (vec 2in 1in 0 0.1in) (vec 0 2in)) 0.25in 0.375in))
(def angle-shape (angle-at (vec 0 -0.25in 0) (vec 1 0 0) (vec 0 0 1) 1in 1in 0.125in 2in))
(body plate (shape plate-shape) (attr material "aluminum-6061"))
(body gusset (shape gusset-shape) (attr material "aluminum-6061"))
(body angle (shape angle-shape) (attr material "aluminum-6061"))
(body bolt (shape (schematic-bolt 0.19in bolt-len 0.18in 0.1in)) (attr material "steel") (frame seat (at (rot-x 180))))
(body nut (shape (schematic-nut 0.375in 0.18in 0.095in)) (attr material "steel") (frame seat (at (rot-x 180))))
(body g1 (shape (schematic-gear 1in 0.25in 0.25in)) (attr material "steel"))
(body g2 (shape (schematic-gear 2in 0.25in 0.25in)) (attr material "steel"))
(body belt (shape (schematic-belt-run (vec 0 0) 1in (vec 6in 0) 1.5in 0.1in 0.5in)) (attr material "petg"))
(body rope (shape (cascade-rope-visual (vec 0 -0.75in 0) (vec 0 0 10in) (vec 1 0 0) 0.75in (vec 0 0.75in 2in) 0.08in)) (attr material "nylon-pa12"))
(assembly root
  (instance p plate)
  (instance g gusset)
  (instance a angle)
  (for i (range (len holes))
    (instance b-$i bolt (nth holes i) seat)
    (instance n-$i nut (nut-frame (frame-of b-$i seat) 0.5in (/ 1in 32)) seat))
  (instance gear1 g1 (at (move 0 10in 0)) (turn z (* 90deg/s t)))
  (instance gear2 g2 (at (move (gear-pair-distance 1in 2in) 10in 0)) (turn z (gear-pair-turn 1in 2in (* 90deg/s t))))
  (instance b belt (at (move 0 20in 0)))
  (instance r rope (at (move 0 30in 0))))
(require picked-length (value (abs (- bolt-len 1in)) <= 0.001mm))
(require bolt-clears-plate (clearance (shape-of root/p) (shape-of root/b-0 shank) 0.004in))
(require rope-bounded (within (shape-of root/r) (-1in 28in -1in) (1in 32in 12in)))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let (ctx, _) = d.ctx_at(&[], 0.0).unwrap();
    let mut v = crate::view::ModelView::new(d, ctx);
    let r = crate::claims::run_asserts(&mut v, None, false, crate::claims::ClaimOptions::default()).unwrap();
    for a in &r.asserts {
        assert_eq!(a.check.status, crate::claims::Status::Holds, "{a:?}");
    }
}

#[test]
fn frc_box_tubing_opposing_mates_and_bolt_pattern_work_end_to_end() {
    let src = r#"(import "std")
(def gusset-th 0.125in)
(def bolt-grip (+ 1in gusset-th))
(def pitch (/ 1in 32))
(def joint-stack
  (fastener-stack
    (map (lambda (p) (hole-frame +z (nth p 0) (nth p 1) gusset-th))
         (vec (vec -0.5in -0.5in) (vec 0.5in -0.5in)
              (vec -0.5in 0.5in)  (vec 0.5in 0.5in)
              (vec 1.5in -0.5in)  (vec 1.5in 0.5in)))
    bolt-grip 0.1005in pitch))

(body tube-2x1-125
  (shape (box-tube-2x1 12in 0.125in "grid"))
  (attr material "aluminum-6061")
  (frame base (tube-face-frame 2in 1in 12in "base"))
  (frame end-0 (tube-face-frame 2in 1in 12in "end-0"))
  (frame end-1 (tube-face-frame 2in 1in 12in "end-1"))
  (frame +x (tube-face-frame 2in 1in 12in "+x"))
  (frame -x (tube-face-frame 2in 1in 12in "-x"))
  (frame front (tube-face-frame 2in 1in 12in "front"))
  (frame back (tube-face-frame 2in 1in 12in "back")))
(body tube-2x1-cross
  (shape (box-tube-2x1 6in 0.125in "grid"))
  (attr material "aluminum-6061")
  (frame end-0 (tube-face-frame 2in 1in 6in "end-0"))
  (frame end-1 (tube-face-frame 2in 1in 6in "end-1"))
  (frame front (tube-face-frame 2in 1in 6in "front")))
(body tube-1x1-0625
  (shape (box-tube-1x1 4in 0.0625in "grid" 0.201in 0.5in 0.09375in))
  (attr material "aluminum-6061"))
(body tube-wide-only (shape (box-tube-2x1 3in 0.125in "wide")) (attr material "aluminum-6061"))
(body tube-narrow-only (shape (box-tube-2x1 3in 0.125in "narrow")) (attr material "aluminum-6061"))
(body tube-none (shape (box-tube-2x1 3in 0.125in "none")) (attr material "aluminum-6061"))

(body gusset
  (shape (stack-drill (gusset-z (vec (vec -1in -1in) (vec 2in -1in) (vec 2in 1in) (vec -1in 1in)) 0 gusset-th) joint-stack))
  (attr material "aluminum-6061")
  (frame back (flip-z)))

(body bolt
  (shape (schematic-bolt 0.190in 1.5in 0.156in 0.12in))
  (attr material "steel")
  (frame seat (flip-z)))

(body nylock
  (shape (min
    (schematic-nut 0.375in 0.187in 0.098in)
    (tag nylon-insert (extrude-z (ring-2d 0.088in 0.12in) 0.12in 0.187in))))
  (attr material "steel")
  (frame seat (flip-z)))

(assembly root
  (instance upright tube-2x1-125)
  (instance crossbar tube-2x1-cross (mate-face (tube-hole-frame (frame-of upright) 2in 1in "+x" 9)) end-0)
  (instance g gusset (mate-face (tube-hole-frame (frame-of upright) 2in 1in "front" 9)) back)
  (bolt-pattern j (stack-at joint-stack (frame-of g))
    (bolt bolt)
    (nut nylock))
  (frame flipped-z (flip-z (frame-of upright front)))
  (frame flipped-x (flip-x (frame-of upright front)))
  (frame flipped-y (flip-y (frame-of upright front)))
  (frame gapped (mate-face (frame-of upright front) 90 0.5mm)))

; Tube geometry: solid wall metal, hollow interior, wide & narrow hole centres clear.
(require upright-wall-metal (subset (probe 0.94in 0 0.2in) (shape-of root/upright)))
(require upright-hollow (disjoint (shape-of root/upright) (probe 0 0 0.2in)))
(require upright-wide-hole-0 (disjoint (shape-of root/upright) (probe -0.5in 0.44in 0.5in)))
(require upright-narrow-hole-0 (disjoint (shape-of root/upright) (probe 0.94in 0 0.5in)))
(require wide-only-narrow-solid (subset (probe 0.94in 0 0.5in) (shape-of tube-wide-only)))
(require narrow-only-wide-solid (subset (probe 0 0.44in 0.5in) (shape-of tube-narrow-only)))
(require unperforated-solid (subset (probe 0 0.44in 0.5in) (shape-of tube-none)))
(require tube-1x1-hole-clear (disjoint (shape-of tube-1x1-0625) (probe 0 0.47in 0.5in)))
(require tube-1x1-wall-metal (subset (probe 0.47in 0 0.2in) (shape-of tube-1x1-0625)))
; Bolts clear both upright and crossbar holes and the gusset.
(require bolt-0-clears-upright (clearance (shape-of root/upright) (shape-of root/j-bolt-0 shank) 0.002in))
(require bolt-4-clears-crossbar (clearance (shape-of root/crossbar) (shape-of root/j-bolt-4 shank) 0.002in))
(require bolt-0-clears-gusset (clearance (shape-of root/g) (shape-of root/j-bolt-0 shank) 0.004in))
; Nut sits flush on back face y = -0.5in, pointing outward -y.
(require nut-0-seat-y (value (abs (- (nth (get (frame-of root/j-nut-0 seat) "origin") 1) -0.5in)) <= 0.001mm))
(require nut-4-seat-x (value (abs (- (nth (get (frame-of root/j-nut-4 seat) "origin") 0) 1.5in)) <= 0.001mm))
(require nut-0-clears-upright (disjoint (shape-of root/upright) (place (probe 0.14in 0 0.05in) (frame-of root/j-nut-0))))
; Mated crossbar end-0 sits at x = +1in, extending to x = +7in, coplanar front at y = +0.5in.
(require crossbar-end-1-x (value (abs (- (nth (get (frame-of root/crossbar end-1) "origin") 0) 7in)) <= 0.001mm))
(require crossbar-front-y (value (abs (- (nth (get (frame-of root/crossbar front) "origin") 1) 0.5in)) <= 0.001mm))
; flip-z opposes normal (+y -> -y), flip-x opposes normal and flips x, flip-y keeps normal (+y).
(require flip-z-normal (value (dot (get (frame-of root flipped-z) "z") (vec 0 -1 0)) >= 0.999999))
(require flip-x-normal (value (dot (get (frame-of root flipped-x) "z") (vec 0 -1 0)) >= 0.999999))
(require flip-y-normal (value (dot (get (frame-of root flipped-y) "z") (vec 0 1 0)) >= 0.999999))
; mate-face shifts outward along parent +z (world +y) by gap dz = 0.5mm.
(require mate-gap-y (value (abs (- (nth (get (frame-of root gapped) "origin") 1) (+ 0.5in 0.5mm))) <= 0.001mm))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let root = d.assembly("root").expect("root assembly");
    // 3 structural parts + 6 bolts + 6 nuts = 15 instances, 6 automatic nylock contact zones.
    assert_eq!(root.instances.len(), 15, "instances: {:?}", root.instances.iter().map(|i| &i.name).collect::<Vec<_>>());
    assert_eq!(root.relations.len(), 6, "expected 6 automatic nylock contacts");
    assert!(root.relations.iter().all(|r| r.zone.is_some()));
    let (ctx, _) = d.ctx_at(&[], 0.0).unwrap();
    let mut v = crate::view::ModelView::new(d, ctx);
    let r = crate::claims::run_asserts(&mut v, None, false, crate::claims::ClaimOptions::default()).unwrap();
    for a in &r.asserts {
        assert_eq!(a.check.status, crate::claims::Status::Holds, "{a:?}");
    }
}

#[test]
fn a_shallow_sweep_does_not_reappear_across_its_circle() {
    let src = r#"(import "std")
      (fn band (r a w)
        (let ((up (vec 0 0 1)) (arc (path-arc (vec 0 0 0) up r (vec 1 0 0) a))
              (s (nth arc 1)) (p (path-piece-start arc)) (q (+ p (path-piece-move arc s))))
          (path-sweep (rect-2d w 1)
            (path (vec (path-line (- p (path-piece-tangent arc 0)) p)
                       arc (path-line q (+ q (path-piece-tangent arc s)))) up))))
      (body bend (shape (band 16 0.01 1)))
      (body tiny (shape (band 0.15 0.01 0.075)))
      (body thick (shape (band 1 0.01 1.8)))
      (body wrap (shape (band 16 (* -1.5 pi) 1)))"#;
    let d = Doc::load_str_in(&CORE, src, "test", Path::new("."), &[]).unwrap();
    let at = |tape: &Tape, r: f64, a: f64| eval_point(tape, &Ctx::new(0., vec![]), [r * a.cos(), r * a.sin(), 0.]);
    for (name, r) in [("bend", 16.), ("tiny", 0.15), ("thick", 0.12)] {
        let band = Tape::new(&d.g, d.body(name).unwrap().shape);
        for a in [0., 0.005, 0.01] {
            assert!(at(&band, r, a) < 0. && at(&band, -r, a) > 0., "{name} at {a}");
        }
    }
    // A turn past half a circle really does reach behind its middle radius.
    assert!(at(&Tape::new(&d.g, d.body("wrap").unwrap().shape), 16., -0.3) < 0.);
}

/// std's standard belt profiles need no import: each closed belt rests on std's pulleys of its kind (its land
/// on their tip circles, no point deeper than the accuracy), its teeth in their grooves (inside their tips); turned
/// half a tooth, a pulley clashes with it.
#[test]
fn std_belt_profiles_seat_on_std_pulleys() {
    for (b, p, ta, tb, teeth, rim) in
        [("gt2-3mm", 3, 16, 36, 60, "gt-pulley-teeth-2d"), ("htd-5m", 5, 18, 60, 80, "htd-pulley-teeth-2d"), ("htd-3m", 3, 15, 60, 100, "htd-pulley-teeth-2d")]
    {
        let src = format!(
            "(import \"std\")\n(def c (sync-belt-center-distance {p} {ta} {tb} {teeth}))\n\
             (body belt (shape (sync-belt {b} {ta} {tb} c 9 0)))\n\
             (body a (shape (extrude-z ({rim} {ta} {p} 0) -6 6)))\n(body b (shape (extrude-z ({rim} {tb} {p} 0) -6 6)))\n\
             (assembly root (instance belt belt) (instance a a (at (rot-z (sync-belt-phase-a {p} {ta} {tb} c))))\n\
               (instance b b (at (rot-z (sync-belt-phase-b {p} {ta} {tb} c)) (move c 0 0)))\n\
               (instance off a (at (rot-z (+ (sync-belt-phase-a {p} {ta} {tb} c) (/ 180 {ta}))))))\n\
             (require rests-on-a (touches (shape-of root/belt) (shape-of root/a)))\n(require rests-on-b (touches (shape-of root/belt) (shape-of root/b)))\n\
             (require a-seated (overlaps (shape-of root/belt) (cylinder-z (- (sync-pitch-r {p} {ta}) (get {b} \"pitch-line-differential\") 0.2) 4)))\n\
             (require half-a-tooth-off-clashes (overlaps (shape-of root/belt) (shape-of root/off)))"
        );
        let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{b}: {e:?}"));
        let (ctx, _) = d.ctx_at(&[], 0.0).unwrap();
        let mut v = crate::view::ModelView::new(d, ctx);
        let r = crate::claims::run_asserts(&mut v, None, false, crate::claims::ClaimOptions::default()).unwrap();
        for a in &r.asserts {
            assert_eq!(a.check.status, crate::claims::Status::Holds, "{b}: {a:?}");
        }
    }
}

#[test]
fn a_generated_instance_and_a_written_one_cannot_share_a_name_in_either_order() {
    let pattern = "(bolt-pattern j (vec (at)) (bolt pin))";
    let written = "(instance j-bolt-0 pin)";
    for (first, second, message) in [(pattern, written, "instance name 'j-bolt-0' is invalid or duplicated"), (written, pattern, "instance name 'j-bolt-0' is duplicated")] {
        let src = format!("(body pin (shape x))\n(assembly root\n{first}\n{second})");
        let err = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).err().unwrap();
        assert_eq!((err.line, err.message.as_str()), (4, message));
    }
}

#[test]
fn bolt_pattern_reads_an_unwritten_pitch_from_its_fasteners_records() {
    let dir = Scratch::new("bolt-pattern-pitch");
    let put = |f: &str, t: &str| std::fs::write(dir.join(f), t).unwrap();
    // A family's members (ISO's "p") and a part with its record beside it (ASME's "pitch").
    put(
        "screw.ink",
        "(import \"std\")\n(members spec)\n(body part (shape (cylinder-z 2 20)) (frame seat (flip-z)))\n(assembly root (instance part part) (frame seat (frame-of part seat)))",
    );
    put(
        "families.json",
        r#"{"screw": {"record": {"dimensions": {"p": 0.8}}, "members": {"M5": {}, "M6": {"dimensions": {"p": 1.0}}, "square": {"family":"carriage-bolt"}, "slot": {"family":"t-slot-bolt"}}}}"#,
    );
    put("nut.ink", "(import \"std\")\n(def spec (read-json \"nut.json\"))\n(body part (shape (box 8 8 4)) (frame seat (flip-z)))");
    let hexagon = |tag: &str| {
        put(
            "hex.ink",
            &format!(
                "(import \"std\")\n(def spec (read-json \"nut.json\"))\n(body part (shape (min (tag {tag} (extrude-z (hexagon-2d 8) 0 4)) (cylinder-z 2 20))) (frame seat (flip-z)))"
            ),
        );
    };
    hexagon("across-flats");
    put("nut.json", r#"{"dimensions": {"pitch": 0.8}}"#);
    let load = |clauses: &str| {
        let src = format!(
            "(import \"std\")\n(import \"M5.ink\" as m5)\n(import \"M6.ink\" as m6)\n(param grip 6.4)\n(import \"square.ink\" as sq)\n(import \"slot.ink\" as sl)\n(import \"nut.ink\" as n)\n(import \"hex.ink\" as h)\n(assembly root {clauses})"
        );
        Doc::load_str_in(&CORE, &src, "t", &dir, &[])
    };
    let one = |grip: &str| format!("(bolt-pattern j (vec (at (move 0 0 3))) (bolt m5.root) (nut n.part {grip}))");
    let placed = |d: &Doc, name: &str| {
        let at = d.assembly("root").unwrap().instances.iter().find(|i| i.name == name).unwrap().at;
        let ctx = Ctx::new(0.0, vec![]);
        at.r.iter().flatten().chain(&at.t).map(|&n| d.scalar(n, &ctx)).collect::<Vec<_>>()
    };
    // Eight full turns and a quarter turn. The nut stays aligned to the frame.
    let read = load(&one("6.6")).unwrap();
    let written = load(&one("6.6 0.8")).unwrap();
    let other = load(&one("6.6 1")).unwrap();
    let bolt = |d: &Doc| placed(d, "j-bolt-0");
    let nut = |d: &Doc| placed(d, "j-nut-0");
    assert_eq!(bolt(&read), bolt(&written));
    assert_eq!(nut(&read), nut(&other));
    let b = bolt(&read);
    assert!(bolt(&other).iter().zip(&b).any(|(x, y)| (x - y).abs() > 1e-3), "a written pitch is kept");
    assert!(b[0].abs() < 1e-12 && (b[3] - 1.).abs() < 1e-12, "{b:?}");
    assert_eq!(&nut(&read)[..9], &nut(&load(&one("7.6")).unwrap())[..9]);
    // A captive head keeps the same frame instead. The nut faces
    // the other way, so its local quarter turn is negative in world z.
    let held = load(&one("6.6").replace("(bolt m5.root)", "(bolt m5.root) (held bolt)")).unwrap();
    let keyed = load(&one("6.6").replace("m5.root", "sq.part")).unwrap();
    assert_eq!(bolt(&held), bolt(&keyed));
    assert_eq!(nut(&held), nut(&keyed));
    let slot = load(&one("6.6").replace("m5.root", "sl.part")).unwrap();
    assert_eq!((bolt(&held), nut(&held)), (bolt(&slot), nut(&slot)));
    assert_eq!(bolt(&held)[0], 1.);
    assert!((nut(&held)[3] + 1.).abs() < 1e-12);
    // A stack giving the fasteners' pitch places them; one giving another (its #10-32 default) is refused.
    load("(bolt-pattern j (fastener-stack (vec (at (move 0 0 3))) 7.3 3 0.8) (bolt m5.root) (nut n.part))").unwrap_or_else(|e| panic!("{e:?}"));
    let e = load("(bolt-pattern j (fastener-stack (vec (at (move 0 0 3))) 7.3 3) (bolt m5.root) (nut n.part))").err().unwrap();
    assert!(e.message.contains("fastener-stack's thread pitch is 0.79375 mm") && e.message.contains("fasteners' is 0.8 mm"), "{e:?}");
    // A nut not of the bolt's thread is refused, unless a pitch is written.
    let e = load("(bolt-pattern j (vec (at (move 0 0 3))) (bolt m6.root) (nut n.part 7.3))").err().unwrap();
    assert!(e.message.contains("'m6.root' has a 1 mm thread pitch and 'n.part' 0.8 mm: they do not mate"), "{e:?}");
    load("(bolt-pattern j (vec (at (move 0 0 3))) (bolt m6.root) (nut n.part 7.3 1))").unwrap_or_else(|e| panic!("{e:?}"));
    // So does a head with corners, as a pocket may hold it, unless the nut is said to be held.
    let hex = |grip: &str, more: &str| load(&format!("(bolt-pattern j (vec (at (move 0 0 3))) (bolt h.part) (nut n.part {grip}){more})"));
    for tag in ["wrench-flats", "across-flats"] {
        hexagon(tag);
        let cornered = hex("6.6", "").unwrap();
        assert_eq!((bolt(&cornered), nut(&cornered)), (bolt(&held), nut(&held)), "{tag}");
    }
    let trapped = hex("6.6", " (held nut)").unwrap();
    assert_eq!((bolt(&trapped), nut(&trapped)), (bolt(&read), nut(&read)));
    let both = hex("6.6", " (held bolt) (held nut)").err().unwrap();
    assert!(both.message.contains("the bolt and nut are both held"), "{both:?}");
    put("nut.json", r#"{"family":"extrusion-nut","geometry":{"pitch":0.8,"thread-diameter":5}}"#);
    let slotted = hex("6.6", "").unwrap();
    assert_eq!(nut(&slotted), nut(&read), "a nut in a slot stays, and the hex bolt turns");
    let locked = |grip| load(&one(grip).replace("m5.root", "sq.part"));
    let match_grip = locked("6.4").unwrap();
    assert_eq!((bolt(&match_grip)[0], nut(&match_grip)[0]), (1., 1.));
    let miss = locked("6.6").err().unwrap();
    assert!(miss.message.contains("grip misses the thread by 0.200000 mm"), "{miss:?}");
    let variable = locked("grip").unwrap();
    let check = |g: f64| variable.ctx(&[("grip".into(), g.into())], 0.);
    check(6.4).unwrap();
    assert!(check(6.5).err().unwrap().contains("grip misses the thread by 0.100000 mm"));
}

#[test]
fn bolt_pattern_supports_explicit_frames_nylock_and_tapped_contact() {
    let src = r#"(import "std")
(body plate
  (shape (drill-holes (box-bounds -1in 1in -0.5in 0.5in 0 3in)
                      (tube-hole-frames (at) 2in 1in "front" (vec 0 2)) 0.1in 1in))
  (attr material "aluminum-6061"))
(body bolt
  (shape (schematic-bolt 0.19in 1.5in 0.15in 0.1in))
  (attr material "steel")
  (frame seat (flip-z)))
(body nut
  (shape (min (schematic-nut 0.375in 0.18in 0.098in)
              (tag nylon-insert (extrude-z (ring-2d 0.085in 0.12in) 0.1in 0.18in))))
  (attr material "steel")
  (frame seat (flip-z)))
(assembly root
  (instance p plate)
  (bolt-pattern through (tube-hole-frames (frame-of p) 2in 1in "front" (vec 0 2))
    (bolt bolt)
    (nut nut 1in (/ 1in 32))
    (nylock 0.15mm))
  (bolt-pattern tapped (vec (tube-hole-frame (frame-of p) 2in 1in "front" 1))
    (bolt bolt)
    (contact p (shape-of bolt shank))))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let root = d.assembly("root").expect("root assembly");
    // 1 plate + 2 through-bolts + 2 nuts + 1 tapped bolt = 6 instances, 3 contact zones.
    assert_eq!(root.instances.len(), 6);
    assert_eq!(root.relations.len(), 3);
    assert_eq!(root.relations[0].a, "through-nut-0");
    assert_eq!(root.relations[0].b, "through-bolt-0");
    assert_eq!(root.relations[2].a, "tapped-bolt-0");
    assert_eq!(root.relations[2].b, "p");

    // Combining `(nut nylock)` + `(contact TARGET ZONE)` must emit BOTH the automatic nylock
    // nut-bolt contact AND the bolt-target contact.
    let combined_src = r#"(import "std")
(body plate (shape (box-bounds -1in 1in -0.5in 0.5in 0 3in)))
(body bolt (shape (schematic-bolt 0.19in 1.5in 0.15in 0.1in)) (frame seat (flip-z)))
(body nut
  (shape (min (schematic-nut 0.375in 0.18in 0.098in)
              (tag nylon-insert (extrude-z (ring-2d 0.085in 0.12in) 0.1in 0.18in))))
  (frame seat (flip-z)))
(assembly root
  (instance p plate)
  (bolt-pattern combo (vec (tube-hole-frame (frame-of p) 2in 1in "front" 1))
    (bolt bolt)
    (nut nut 1in (/ 1in 32))
    (contact p (shape-of bolt shank))))"#;
    let d2 = Doc::load_str_in(&CORE, combined_src, "combo", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let r2 = d2.assembly("root").expect("root");
    assert_eq!(r2.relations.len(), 2, "expected both auto nylock and target contacts");
    assert_eq!((r2.relations[0].a.as_str(), r2.relations[0].b.as_str()), ("combo-nut-0", "combo-bolt-0"));
    assert_eq!((r2.relations[1].a.as_str(), r2.relations[1].b.as_str()), ("combo-bolt-0", "p"));
}

#[test]
fn repeated_bounds_follow_the_field_inputs_and_body_names_stop_at_named_children() {
    let src = r#"(import "std") (param width 20) (body child (shape (box width 10 10))) (body outer (shape (shape-of child)))"#;
    let mut d = Doc::load_str_in(&CORE, src, "boxes.ink", Path::new("."), &[]).unwrap();
    let f = parse("(bounds (shape-of child))").unwrap().remove(0);
    let mut measure = |width: f64| {
        d.overrides = vec![("width".into(), width.into())];
        let value = d.eval_services("bounds", &f, &f.list().unwrap()[1..], &mut Vec::new()).unwrap();
        (format!("{value:?}"), d.load_boxes.len())
    };
    let (small, count) = measure(20.0);
    assert_eq!(measure(20.0), (small.clone(), count));
    let (big, more) = measure(40.0);
    assert_ne!(small, big);
    assert_eq!(more, count + 1);
    let reach = parse("(profile-reach (- (len2 x y) width))").unwrap().remove(0);
    let mut reaches = |width: f64| {
        d.overrides = vec![("width".into(), width.into())];
        let Ok(Value::Field(r, _)) = d.eval_services("profile-reach", &reach, &reach.list().unwrap()[1..], &mut Vec::new()) else { panic!("no reach") };
        (d.g.as_const(r).unwrap(), d.load_reaches.len())
    };
    let (small, big) = (reaches(20.0), reaches(40.0));
    assert!((20.0..20.1).contains(&small.0) && (40.0..40.2).contains(&big.0), "{small:?} {big:?}");
    assert_eq!((reaches(20.0), reaches(40.0)), ((small.0, 2), (big.0, 2)));
    let shape = d.body("outer").unwrap().shape;
    let named = d.named_parts("outer", shape);
    assert_eq!(named.iter().map(|&t| d.g.tag_names[t as usize].as_str()).collect::<Vec<_>>(), ["child"]);
}

#[test]
fn batched_bounds_keep_distinct_inputs_and_match_single_queries() {
    let src = r#"(import "std") (param w 12) (param h 12)
        (body a (shape (box w 10 10))) (body b (shape (box h 10 10))) (body c (shape (box 30 10 10)))"#;
    let d = Doc::load_str_in(&CORE, src, "batch.ink", Path::new("."), &[]).unwrap();
    let shapes: Vec<_> = d.bodies.iter().map(|b| b.shape).collect();
    for width in [12.0, 20.0] {
        let ctx = d.ctx(&[("w".into(), width.into())], 0.0).unwrap();
        let mut single = crate::view::ModelView::new(d.clone(), ctx.clone());
        let mut batch = crate::view::ModelView::new(d.clone(), ctx);
        batch.bounds_all(&shapes);
        for &shape in &shapes {
            assert_eq!(batch.reach(shape), single.reach(shape));
            assert_eq!(batch.bounds(shape), single.bounds(shape));
        }
    }
}

#[test]
fn cable_routing_turns_the_ribbon_to_match_the_second_socket() {
    let source = r##"(import "std")
      (def a (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)))
      (def b (cable-port (vec 50 0 0) (vec -1 0 0) 4 (vec 0 0 1)))
      (def route (route-path a b (move (box 1 20 20) 25 0 0) 1 .5 5))
      (def again (route-path a b (move (box 1 20 20) 25 0 0) 1 .5 5))
      (def flex (ribbon-cable a b inf 8 .4 .5 5 "#DFD6C7"))
      (def power (wire-bundle a b inf 2.5 .8 .35 8 (vec "#C82D26")))
      (body lead (shape (cable-shape power)))
      (body ribbon (shape (cable-shape flex)))"##;
    let d = Doc::load_str_in(&CORE, source, "test", Path::new("."), &[]).unwrap();
    let (Some(Value::Vec(route)), Some(Value::Vec(again))) = (d.def("route"), d.def("again")) else { panic!("missing paths") };
    assert!(Arc::ptr_eq(route, again));
    // The wire must end at the measured cut planes, even on a one-piece route.
    let wire = Tape::new(&d.g, d.body("lead").unwrap().shape);
    for x in [0., 50.] {
        assert_eq!(eval_point(&wire, &Ctx::new(0., vec![]), [x, 0., 0.]), 0.);
    }
    let tape = Tape::new(&d.g, d.body("ribbon").unwrap().shape);
    let inside = |p| eval_point(&tape, &Ctx::new(0., vec![]), p) < 0.;
    assert!(inside([0.1, 3., 0.]) && !inside([0.1, 0., 3.]));
    assert!(inside([25., 2., 2.]) && !inside([25., 2., -2.]));
    assert!(inside([49.9, 0., 3.]) && !inside([49.9, 3., 0.]));
    assert!(!inside([50.01, 0., 0.]));
    // Each 4 mm lead sits flat in its connector: a corner 0.05 mm in from
    // the edge stays inside through the lead and leaves once the twist
    // starts. Twisting along the whole 50 mm run turns it 7 degrees here.
    let corners = |x: f64, flip: bool| [[3.95, 0.15], [3.95, -0.15], [-3.95, 0.15], [-3.95, -0.15]].map(|[w, h]| if flip { [x, h, w] } else { [x, w, h] });
    for (x, flip) in [(0.1, false), (3.9, false), (46.1, true), (49.9, true)] {
        assert!(corners(x, flip).into_iter().all(inside), "lead twisted at x = {x}");
    }
    for (x, flip) in [(8., false), (42., true)] {
        assert!(!corners(x, flip).into_iter().all(inside), "the ribbon does not twist between the leads at x = {x}");
    }
    // With no straight between its leads a turned ribbon has nowhere to twist.
    let short = source.replace("(vec 50 0 0) (vec -1 0 0)", "(vec 8 0 0) (vec -1 0 0)").replace("(move (box 1 20 20) 25 0 0)", "inf");
    let Err(e) = Doc::load_str_in(&CORE, &short, "test", Path::new("."), &[]) else { panic!("a ribbon all lead turned anyway") };
    assert!(e.message.contains("needs a straight between its leads"), "{}", e.message);
    for bad in [source.replace("inf", "(sphere 5)"), source.replace("8 .4", "12 .4"), source.replace("(vec 0 1 0)", "(vec 1 0 0)")] {
        assert!(Doc::load_str_in(&CORE, &bad, "test", Path::new("."), &[]).is_err());
    }
}

#[test]
fn a_bought_cable_is_cut_to_its_length_between_turned_ports() {
    // The far socket is turned about all three axes and its row rolled.
    let ports = r##"(import "std")
      (def a (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)))
      (def b (port-at (at (rot-z 25) (rot-y -105) (rot-x 30) (move 90 25 30)) 4))
      (def colors (vec "#C82D26" "#1E2024" "#1E2024" "#1E2024" "#F5F2EA"))"##;
    let jumper = |options: &str| {
        let src = format!("{ports}\n(def loom (wire-bundle a b inf 1.25 .43 .2 10 colors {options}))\n(def cuts (cut-lengths loom))");
        Doc::load_str_in(&CORE, &src, "test", Path::new("."), &[])
    };
    let load = |options: &str| {
        let src = format!(
            r##"{ports}
      (def loom (wire-bundle a b inf 1.25 .43 .2 10 colors {options}))
      (def flex (ribbon-cable a b inf 12 .2 .5 10 "#DFD6C7" {options}))
      (def cuts (concat (cut-lengths flex) (cut-lengths loom)))
      (def rise (nth (path-point (nth (cable-paths flex) 0) 75) 2))
      (body ribbon (shape (cable-shape flex)))
      (body wires (shape (cable-shape loom)))"##
        );
        Doc::load_str_in(&CORE, &src, "test", Path::new("."), &[])
    };
    let number = |d: &Doc, v: &Value| match v {
        Value::Field(n, _) => d.g.as_const(*n).unwrap(),
        _ => panic!("not a number"),
    };
    for (options, up) in [("(length 150)", true), ("(vec 0 0 -1) (length 150mm)", false)] {
        let d = load(options).unwrap_or_else(|e| panic!("{e:?}"));
        let Some(Value::Vec(cuts)) = d.def("cuts") else { panic!("no cuts") };
        assert_eq!(cuts.len(), 6);
        for c in cuts.iter() {
            assert!((number(&d, c) - 150.).abs() < 1e-6, "cut {}", number(&d, c));
        }
        // The slack bows toward the bias: up by default, down when asked.
        let rise = number(&d, d.def("rise").unwrap());
        assert!(if up { rise > 15. } else { rise < -15. }, "{options}: middle at z {rise}");
        let tape = Tape::new(&d.g, d.body("ribbon").unwrap().shape);
        assert!(eval_point(&tape, &Ctx::new(0., vec![]), [0.1, 0., 0.]) < 0.);
    }
    // Too short: the error names a length that lays out, past the 98.1 mm
    // between the pins. Found bowing toward the bias, it is the shortest
    // that does: a little less may still bow another way, never needs more.
    let needs = |e: &InkError| -> f64 { e.message.rsplit("needs ").next().unwrap().trim_end_matches(" mm").parse().unwrap_or_else(|_| panic!("{}", e.message)) };
    let Err(e) = jumper("(length 90)") else { panic!("90 mm is too short to reach") };
    assert!(e.message.starts_with("cable length 90.0 mm is too short: the shortest clear route found needs "), "{}", e.message);
    let n = needs(&e);
    assert!((98.1..150.).contains(&n), "{n}");
    let d = jumper(&format!("(length {n})")).unwrap_or_else(|e| panic!("{n} mm should lay out: {e:?}"));
    assert!(d.def("cuts").is_some());
    if let Err(e) = jumper(&format!("(length {})", n - 0.2)) {
        assert!(e.message.contains("is too short") && needs(&e) <= n, "{}", e.message);
    }
    for bad in ["(length 150) (length 160)", "(length 0)", "(vec 0 0 1) (vec 0 1 0)"] {
        assert!(load(bad).is_err(), "{bad}");
    }
}
