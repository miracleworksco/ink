use super::*;

#[test]
fn a_round_s_triangle_is_bounded() {
    let src = "(def f (polygon (vec (vec 0.023 -0.054 0.37) (vec 0 0 0 0.006) (vec 0.55 -1.56) (vec 2 -2) (vec 2 2) (vec 0.1 2) (vec 0.1 -0.1))))";
    let v = interval_at(src, [1.0, 0.68]);
    assert!(v.hi < -0.8, "{v:?}");
}

#[test]
fn a_round_s_hold_is_rounded_out_at_its_exact_corners() {
    let src = "(def f (polygon (vec (vec 0 100000002.0) (vec 0 100000000.0 0 0.25) (vec 2 100000000.0) (vec 2 100000003.0) (vec -1 100000003.0) (vec -1 100000000.24999999) (vec -0.4 100000000.24999999) (vec -0.4 100000000.25000001) (vec -0.9 100000000.25000001) (vec -0.9 100000002.0))))";
    let v = interval_at(src, [-0.5, 100000000.25]);
    assert!(v.hi < 0.0, "{v:?}");
}

#[test]
fn two_arcs_whose_circles_round_alike_are_two_circles() {
    let src = "(def f (- (polygon (vec (vec 0 0 0.24876511400000006) (vec 1 0) (vec 1 1) (vec 0 1))) (polygon (vec (vec 0 0 0.24876511400000004) (vec 1 0) (vec 1 1) (vec 0 1)))))";
    let v = interval_at(src, [0.5, 0.0]);
    let truth = -(0.24876511400000006f64 - 0.24876511400000004) / 2.0;
    assert!(v.lo <= truth && truth <= v.hi, "{v:?} {truth}");
}

const TWO_ARC_NUMBERS: &str = "(def a (+ 0.5 (* 72057594037927936 (+ (warp (polygon (vec (vec 0 0 0.24876511400000004) (vec 1 0) (vec 1 1) (vec 0 1))) 0.5 0 0) 0.12438255700000002)))) (def b (+ 0.5 (* 72057594037927936 (+ (warp (polygon (vec (vec 0 0 0.24876511400000006) (vec 1 0) (vec 1 1) (vec 0 1))) 0.5 0 0) 0.12438255700000002)))) (def c (select a -1 1)) (def d (select b -1 1))";

#[test]
fn one_arc_number_twice_and_two_arc_numbers_key_apart() {
    let key = |f: &str| {
        let doc = load(&format!("{TWO_ARC_NUMBERS} (def f {f})")).unwrap_or_else(|e| panic!("{e:?}"));
        let fid = def_f(&doc);
        let mut fp = crate::graph::Fingerprint::default();
        doc.g.fingerprint(&[fid], &[], false, &mut fp);
        fp.value()
    };
    assert_ne!(key("(* c c)"), key("(* c d)"));
}

#[test]
fn a_select_between_two_arc_numbers_may_switch() {
    let t = tape_of(&format!("{TWO_ARC_NUMBERS} (def f (select (- x y) (+ x a) (+ x b)))"));
    let region = [ink_core::interval::I::new(-2.0, 2.0), ink_core::interval::I::point(0.0), ink_core::interval::I::point(0.0)];
    let mut choices = vec![crate::tape::BOTH; t.len()];
    crate::eval::eval_interval(&t, &at_rest(), region, Some(&mut choices));
    assert!(t.switches(&choices));
}

#[test]
fn a_select_of_an_arc_number_and_its_double_is_continuous() {
    let src = format!(
        "{TWO_ARC_NUMBERS} (def h (+ x (warp (polygon (vec (vec 0 0 0.24876511400000004) (vec 1 0) (vec 1 1) (vec 0 1))) 0.5 0 0))) (def j (* 2 h)) (def f (select (- h j) h j))"
    );
    let t = tape_of(&src);
    let region = [ink_core::interval::I::new(-1.0, 1.0), ink_core::interval::I::point(0.0), ink_core::interval::I::point(0.0)];
    let mut choices = vec![crate::tape::BOTH; t.len()];
    crate::eval::eval_interval(&t, &at_rest(), region, Some(&mut choices));
    assert!(!t.switches(&choices));
}

#[test]
fn an_arc_past_a_hull_line_over_a_pocket_keeps_its_segment() {
    let pts = "(vec (vec -6.5 -0.0 -0.71552) (vec 5.1456 3.9715 0.37636) (vec 6.4396 3.7179 -0.08405) (vec 7.7838 4.2218 0.0) (vec 7.8162 4.23 0.0) (vec 23.2851 9.0561 -0.50583) (vec 24.5829 8.1015 -0.03748) (vec 24.5717 7.9522 0.0) (vec 22.5925 -5.1567 -0.37098) (vec 21.4962 -6.1 0.0) (vec 9.3 -6.1 -0.41421) (vec 7.8 -4.6 0.0) (vec 7.8 -4.4665 0.34513) (vec 7.5717 -4.1752 -0.07135) (vec 6.4396 -3.7179 0.37636) (vec 5.1456 -3.9715 -0.71552))";
    let tape = tape_of(&format!("(def f (polygon {pts}))"));
    let v = crate::eval::eval_point(&tape, &at_rest(), [-0.3396011352538846, 5.392036247253436, 0.0]);
    assert!((v + 1.0973).abs() < 1e-3, "{v}");
}

#[test]
fn a_mesh_of_a_drafted_chamfer_lies_on_its_walls() {
    let (p, d, z0, z1) = mpm_plate();
    let src = format!("(max {} (- (abs z) {z1}))", drafted_src(&p, &d, z0, z1));
    let tape = std::sync::Arc::new(tape_of(&format!("(def f {src})")));
    let h = 0.05;
    let m = ink_kernel::mesh::mesh(&tape, &at_rest(), [-8.0, -52.5, -0.3], [-5.0, -50.5, 0.3], h);
    let w = drafted_walls(&p, &d);
    let dist = wall_distance(&w, z0, z1);
    assert!(m.verts.len() > 1000, "{} vertices", m.verts.len());
    let worst = m.verts.iter().map(|&[x, y, z]| dist(x, y, z).min((z.abs() - z1).abs())).fold(0.0, f64::max);
    assert!(worst <= h / 6.0, "a vertex {worst} from the plate's surface, at cells of {h}");
}

#[test]
fn a_drafted_wall_has_its_normal_on_it() {
    let src = "(polygon (vec (vec 23.7109 66.675) (vec 3.9751 66.675) (vec 3.9751 69.85) (vec 23.7109 69.85 -0.414214) (vec 28.1051 65.4558) (vec 28.1051 34.925) (vec 24.9301 34.925) (vec 24.9301 65.4558 0.414214)) (vec 0 -45 0 0 0 -45 0 0) -3.175 3.175)";
    let t = tape_of(&format!("(def f {src})"));
    let pts: Vec<[f64; 3]> = [10.0, 15.115, 20.0].iter().flat_map(|&x| [-2.5, 0.0, 2.667534].map(|z| [x, 66.675, z])).collect();
    for (p, g) in pts.iter().zip(crate::eval::eval_grads(&t, &at_rest(), &pts)) {
        assert!(g[0] == 0.0 && g[2] < -0.1 && g[1].abs() < 1e-9 && g[3].abs() < 1e-9, "on the wall at {p:?}: {g:?}");
    }
}

#[test]
fn a_drafted_profile_keeps_motion_small_beside_its_coordinates() {
    let x0 = 1e7;
    let src = format!("(polygon (vec (vec {x0} 0 0 1) (vec {} 0 0 1) (vec {} 10 0 1) (vec {x0} 10 0 1)) 45 0 0.000008)", x0 + 10.0, x0 + 10.0);
    let f = try_field(&src).unwrap_or_else(|e| panic!("refused: {}", e.message));
    let z = 6e-6;
    assert!(f([x0 + 10.0 + 3e-6, 5.0, z]) < 0.0, "3e-6 inside the moving right wall");
    assert!(f([x0 + 10.0 + 9e-6, 5.0, z]) > 0.0, "3e-6 outside the moving right wall");
    let (c, u) = ([x0 + 9.0 + z, 1.0 - z], std::f64::consts::FRAC_1_SQRT_2);
    assert!(f([c[0] + u * (1.0 - 4e-6), c[1] - u * (1.0 - 4e-6), z]) < 0.0, "4e-6 inside the moving round");
    assert!(f([c[0] + u * (1.0 + 4e-6), c[1] - u * (1.0 + 4e-6), z]) > 0.0, "4e-6 outside the moving round");
}

#[test]
fn a_drafted_shallow_arc_keeps_its_radius_growing() {
    let src = "(polygon (vec (vec -5 0 0.000000025) (vec 5 0) (vec 5 10) (vec -5 10)) (vec 45 0 0 0) 0 0.00005)";
    let f = try_field(src).unwrap_or_else(|e| panic!("refused: {}", e.message));
    let (z, bottom) = (2.5e-5, -1.25e-7 - 2.5e-5);
    assert!(f([0.0, -1.25e-5, z]) < 0.0, "1.26e-5 inside the drafted arc");
    assert!(f([0.0, bottom + 5e-6, z]) < 0.0, "5e-6 inside the drafted arc");
    assert!(f([0.0, bottom - 5e-6, z]) > 0.0, "5e-6 outside the drafted arc");
}

#[test]
fn a_drafted_profile_far_from_the_origin_is_read() {
    let e = load("(def f (polygon (vec (vec 1000000000000 0 0 1) (vec 1000000000010 0 0 1) (vec 1000000000010 10 0 1) (vec 1000000000000 10 0 1)) 45 0 0.5))");
    if let Ok(d) = e {
        let f = def_f(&d);
        let t = crate::tape::Tape::new(&d.g, f);
        let f = |p| crate::eval::eval_point(&t, &at_rest(), p);
        let x0 = 1e12;
        assert!(f([x0 + 10.125, 0.75, 0.25]) < 0.0 && f([x0 + 10.375, 0.75, 0.25]) > 0.0);
    }
    // Its sides meet at z = 0.25, where it closes on a ridge: built at the origin;
    // a trillion out, its corners are rounded farther than its allowance, so where
    // it closes is not known within it, and it is refused.
    for x in [1e12, 0.0] {
        let src = format!("(def f (polygon (vec (vec {x} 0) (vec {} 0) (vec {} 10) (vec {x} 10)) (vec 0 -45 0 -45) 0 0.5))", x + 0.5, x + 0.5);
        match load(&src) {
            Err(e) => assert!(x != 0.0 && e.message.contains("walls cross, at z = 0.2"), "{src}: {}", e.message),
            Ok(d) => {
                assert_eq!(x, 0.0);
                let t = crate::tape::Tape::new(&d.g, def_f(&d));
                let f = |p| crate::eval::eval_point(&t, &at_rest(), p);
                for (z, w) in [(0.0, 0.25), (0.1, 0.15), (0.2, 0.05)] {
                    assert!(f([0.25, 5.0, z]) < 0.0 && f([0.25 + w + 1e-3, 5.0, z]) > 0.0 && f([0.25 + w - 1e-3, 5.0, z]) < 0.0, "z = {z}");
                }
                assert!([0.25 + 1e-6, 0.3, 0.5, 2.0].iter().all(|&z| f([0.25, 5.0, z]) > 0.0), "past the ridge");
            }
        }
    }
    for x0 in [1e9, 1e10, 1e12] {
        let p = |dx: f64, dy: f64| format!("(vec {} {dy} 0 1)", x0 + dx);
        let src = format!("(def f (polygon (vec {} {} {} {}) 45 0 0.5))", p(0.0, 0.0), p(8.0, 6.0), p(2.0, 14.0), p(-6.0, 8.0));
        match load(&src) {
            Err(e) => assert!(e.message.contains("refused, not built unproven"), "{x0}: {}", e.message),
            Ok(d) => {
                let f = def_f(&d);
                let t = crate::tape::Tape::new(&d.g, f);
                let at = |dd: f64| crate::eval::eval_point(&t, &at_rest(), [x0 + 4.0 + 0.6 * dd, 3.0 - 0.8 * dd, 0.25]);
                assert!(at(0.24) < 0.0 && at(0.26) > 0.0, "{x0}: {} {}", at(0.24), at(0.26));
                assert!(crate::eval::eval_point(&t, &at_rest(), [x0 + 1.0, 7.0, 0.25]) < -3.0, "{x0}");
            }
        }
    }
}

#[test]
fn a_drafted_polygon_s_box_is_outward() {
    let w = walls::Walls::new(&[[0.0, 0.0, 0.0, 0.0], [10.0, 0.0, 0.0, 0.0], [10.0, 10.0, 0.0, 0.0], [0.0, 10.0, 0.0, 0.0]], &[0.0, 45f64.to_radians().tan(), 0.0, 0.0]).unwrap();
    let d = w.drafted(0.0, 0.1).unwrap();
    assert!(d.hi[0] > 10.1 && d.hi[0] < 10.1 + 1e-5 && d.lo[0] < 0.0 && d.lo[1] < 0.0 && d.hi[1] > 10.0, "{:?} {:?}", d.lo, d.hi);
}

#[test]
fn a_contact_s_identities_are_taken_only_where_lowering_keeps_them() {
    use curve::{kx, pk, xlin};
    let fixed = curve::touch(&pk([0.0, 0.0]), &kx(1.0), &pk([3.0, 1.0]), &kx(0.0), 1.0);
    assert!(fixed.1, "fixed circles fold");
    assert!(fixed.0.iter().all(|x| matches!(**x, curve::Ex::K(_))), "folded to constants: {:?}", fixed.0);
    let moving = curve::touch(&pk([0.0, 0.0]), &kx(1.0), &[xlin(3.0, 4.0), kx(1.0)], &kx(0.0), 1.0);
    assert!(!moving.1, "a moving point does not");
}

#[test]
fn a_drafted_arc_s_kite_holds_its_segment_at_every_height() {
    let p = [
        [3.817476960510768, 1.4132037021445196, 0.3988299480498855, 0.0],
        [0.2132427884221318, 4.46646300085881, 0.3183941415556502, 0.0],
        [-2.4973677977119135, 1.6286268469258767, 0.4700696716958046, 0.0],
        [-2.3981339470084455, -1.8865535235948039, -0.03400373223432407, 0.0],
        [1.8946033478533517, -3.3376178328806096, -0.13959255589737474, 0.0],
    ];
    let dr = [8.665801747981483, -8.165957131037231, 10.677595788435706, 10.519288390416126, -6.688330681847795];
    drafted_signs(&p, &dr, -1.142905790518473, 0.685698611180729, 24, "five arcs").unwrap();
}

#[test]
fn a_drafted_tab_keeps_its_depth_where_an_arc_runs_to_nothing() {
    let pts = [
        [6.5272, -3.0, 0.0, 0.0],
        [5.7299, -3.0, -0.21568, 0.0],
        [1.5581, -6.2772, 0.0, 0.0],
        [1.5355, -6.3352, -0.17783, 0.0],
        [-2.9299, -5.823, 0.0, 0.0],
        [-2.9299, -5.766, -0.25844, 0.0],
        [-6.4421, -0.575, 0.0, 0.0],
        [-8.8125, -0.575, 0.0, 0.0],
        [-8.8125, 0.575, 0.0, 0.0],
        [-6.4421, 0.575, -0.25844, 0.0],
        [-2.9299, 5.766, 0.0, 0.0],
        [-2.9299, 5.823, -0.17783, 0.0],
        [1.5355, 6.3352, 0.0, 0.0],
        [1.532, 6.2836, -0.21558, 0.0],
        [5.7299, 3.0, 0.0, 0.0],
        [6.5272, 3.0, 0.0, 0.0],
    ];
    let drafts: [f64; 16] = [0.0, -1.0, -0.778, 0.575, -1.0, -1.0, 0.0, 51.34, 0.0, -1.0, -1.0, 0.575, -0.778, -1.0, 0.0, 0.844];
    let w = drafted_walls(&pts, &drafts);
    let d = w.drafted(-1.35, 1.35).unwrap();
    let mut doc = load("(def f 0)").unwrap();
    let f = doc.walls_drafted(&d, &pts).unwrap();
    let t = crate::tape::Tape::new(&doc.g, f);
    let at = |p: [f64; 3]| crate::eval::eval_point(&t, &at_rest(), p);
    for z in [1.0, 1.16764, 1.2] {
        assert!((at([-8.0, 0.0, z]) + 0.575).abs() < 1e-6, "z = {z}: {}", at([-8.0, 0.0, z]));
    }
    assert!(at([-10.1725, 0.0, 1.15]) < -0.048, "{}", at([-10.1725, 0.0, 1.15]));
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut rnd = |a: f64, b: f64| rng.range(a, b);
    let pts: Vec<[f64; 3]> = (0..4000).map(|_| [rnd(-12.0, -5.0), rnd(-2.5, 2.5), rnd(0.8, 1.5)]).collect();
    for (p, g) in pts.iter().zip(crate::eval::eval_grads(&t, &at_rest(), &pts)) {
        assert!(g[1] * g[1] + g[2] * g[2] + g[3] * g[3] <= 1.0 + 1e-9, "{p:?}: {g:?}");
    }
    for _ in 0..4000 {
        let p = [rnd(-12.0, -5.0), rnd(-2.5, 2.5), rnd(0.8, 1.5)];
        let r = 10f64.powf(rnd(-4.0, 0.0));
        let q = [p[0] + rnd(-r, r), p[1] + rnd(-r, r), p[2] + rnd(-r, r)];
        let d = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt();
        assert!((at(p) - at(q)).abs() <= d * (1.0 + 1e-9) + 1e-12, "{p:?} {q:?}: {} {}", at(p), at(q));
    }
    for k in 0..=100 {
        let z = 0.8 + 0.006 * k as f64;
        assert!(at([-8.0, 0.0, z]) <= 0.0, "z = {z}: {}", at([-8.0, 0.0, z]));
    }
}
