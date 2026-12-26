use super::*;

#[test]
fn published_mass_derives_density_at_the_defaults_and_the_moment() {
    let mut d = doc("(param w 20) (body b (shape (box w 10 (+ 10 (/ t 1s)))) (attr mass .0199kg))
        (assembly root (instance a b) (instance b b (at (move 40 0 0))))
        (require light (integral root (attr density) < 410))");
    let items = d.items("root").unwrap();
    for (w, time) in [(20.0, 0.0), (20.0, 5.0), (40.0, 5.0)] {
        let ctx = d.ctx(&[("w".into(), w.into())], time).unwrap();
        for it in &items {
            let (rho, why) = ink::materials::mass_density(&mut d, &format!("'{}'", it.label), &it.attrs, None).unwrap().unwrap();
            assert!(why.starts_with("published mass of 'b' over its volume") && why.contains("centroid"), "{why}");
            let density = eval_point(&Tape::new(&d.g, rho), &ctx, [0.0; 3]);
            let mass = density * w * 10.0 * (10.0 + time);
            assert!((mass / (19.9 * w / 20.0) - 1.0).abs() < 0.01, "{mass}");
            assert!(d.inexact_inputs(&[rho], &[]).any(), "measured volume must not become an exact density");
        }
    }
    for bad in ["-1", "x", "\"199\"", "2mm"] {
        assert!(ink::load_str(&format!("(import \"std\") (body b (shape (box 10 10 10)) (attr mass {bad}))"), "test", Path::new(ROOT)).is_err(), "{bad}");
    }
    for other in ["(attr density 1g/cm3)", "(attr material \"steel\")"] {
        assert!(ink::load_str(&format!("(import \"std\") (body b (shape (box 10 10 10)) (attr mass 199g) {other})"), "test", Path::new(ROOT)).is_err());
    }
    for (src, why) in [
        ("(body b (shape (box 10 10 10)) (attr mass 1.99g))", ""),
        ("(body b (shape (box 10 10 10)) (attr mass 199g))", "implies density at least"),
        ("(body h (shape (max (box 10 10 10) (abs x) (abs y) (abs z)))) (assembly root (attr mass 199g) (instance h h))", "positive finite volume"),
        (
            "(body s (shape (box 20 20 20)) (attr density 7.85g/cm3)) (body c (shape (move (box 5 5 5) 0 0 20)))
                         (assembly root (attr mass 63g) (instance s s) (instance c c))",
            "",
        ),
        ("(body b (shape x) (attr mass 199g))", "needs bounded bodies"),
        (
            "(body s (shape (box 20 20 20)) (attr density 7.85g/cm3)) (body c (shape (move (box 5 5 5) 0 0 20)))
                         (assembly root (attr mass 20g) (instance s s) (instance c c))",
            "more than its published 20 g",
        ),
    ] {
        let d = doc(src);
        let mut v = default_view(d);
        let failed = v.mass_refusals();
        let density = v.doc.published.last().unwrap().0;
        if why.is_empty() {
            assert!(failed.is_empty() && v.doc.unmeasured_param(density), "{src}: {failed:?}");
        } else {
            assert!(failed.len() == 1 && failed[0].1.message.contains(why), "{failed:?}");
        }
    }
}

#[test]
fn published_mass_volume_refines_to_its_numerical_accuracy() {
    let mut d = doc("(body ball (shape (sphere 10)) (attr mass 19.9g))
        (body ring (shape (subtract (cylinder-z 10 .1) (cylinder-z 9.9 1))) (attr mass 0.001g))");
    for (name, expected) in [("ball", 19.9 / (4.0 / 3.0 * PI * 1000.0)), ("ring", 0.001 / (PI * (100.0 - 9.9f64.powi(2)) * 0.1))] {
        let attrs = d.items(name).unwrap().remove(0).attrs;
        let (rho, why) = ink::materials::mass_density(&mut d, &format!("'{name}'"), &attrs, None).unwrap().unwrap();
        d.want(&[rho]);
        let density = d.scalar(rho, &d.ctx(&[], 0.0).unwrap());
        assert!((density / expected - 1.0).abs() < 0.01, "{name}: {density} vs {expected}");
        assert!(why.contains("measured to 2%"), "{why}");
    }
}

#[test]
fn numerical_claims_cover_only_the_scope_their_methods_evaluate() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let src = "(def h (- 2 (/ t 1s))) (def plate (box 4 4 h))
        (body p (shape plate))
        (require thick (min-thickness plate > 1.5))
        (require fixed (min-thickness (box 4 4 2) > 1.5))";
    let d = doc(src);
    let mut v = default_view(d);
    let opts = ClaimOptions { res: Some(0.5), ..Default::default() };
    let r = run_asserts(&mut v, None, false, opts).unwrap();
    assert!(!r.asserts.is_empty() && r.asserts.iter().all(|a| a.check.status == ink::claims::Status::Holds), "{r:?}");
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let r = run_asserts(&mut v, None, false, opts).unwrap();
    let a = &r.asserts;
    assert!(a[0].check.status == Status::Fails && a[0].check.accuracy.is_none(), "{:?}", a[0]);
    assert!(a[1].check.status == Status::Holds && a[1].check.accuracy.is_none(), "{:?}", a[1]);
    assert!(r.asserts.iter().all(|a| a.check.motion.as_ref().is_none_or(|m| !m.bound)));
    v.set_motion(None).unwrap();
    let ctx = v.doc.ctx(&[], 1.0).unwrap();
    let mut v = ModelView::new(v.doc, ctx);
    let r = run_asserts(&mut v, None, false, opts).unwrap();
    assert!(r.asserts[0].check.status == Status::Fails && r.asserts[0].check.accuracy.is_none(), "{:?}", r.asserts[0]);
}

#[test]
fn a_thickness_read_never_thinner_than_the_wall_decides_its_side_alone() {
    use ink::claims::{Evidence, Status};
    let r = check_doc(
        "(def plate (subtract (box 40 40 5) (move (cylinder-z 0.12 5) 1.0 1.3 0.5)))
        (require thin (min-thickness plate > 1))
        (require under (min-thickness plate < 1))
        (require near (min-thickness plate > 0.3))",
    );
    let estimate = |i: usize| match &r.asserts[i].check.evidence {
        Evidence::Metric { estimate, grid_error, measured, .. } => (estimate.clone().unwrap_or_default(), grid_error.is_some(), measured.value.clone().unwrap_or(f64::NAN)),
        e => panic!("{e:?}"),
    };
    for (i, status) in [(0, Status::Fails), (1, Status::Holds)] {
        let (how, gridded, x) = estimate(i);
        assert!(r.asserts[i].check.status == status && how.contains("no grid check") && !gridded && (0.5..1.0).contains(&x), "{:?}", r.asserts[i]);
    }
    let (how, gridded, _) = estimate(2);
    assert!(gridded || r.asserts[2].check.status == Status::Unknown, "{how}: {:?}", r.asserts[2]);
}

#[test]
fn a_translated_wall_does_not_read_thinner_than_it_is() {
    use ink::claims::Status;
    let r = check_doc(
        "(def wall (move (box 0.001 0.02 0.02) 100000 0 0))
        (require at-least (min-thickness wall >= 0.001) (res 0.0005))
        (require under (min-thickness wall < 0.001) (res 0.0005))
        (require wider-limit (min-thickness wall < 0.0011) (res 0.0005))",
    );
    assert_ne!(r.asserts[0].check.status, Status::Fails, "{:?}", r.asserts[0]);
    assert_ne!(r.asserts[1].check.status, Status::Holds, "{:?}", r.asserts[1]);
    assert_eq!(r.asserts[2].check.status, Status::Holds, "{:?}", r.asserts[2]);
}

#[test]
fn interior_seam_between_flush_boxes_does_not_shorten_wall_thickness() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let reads = [1.0 / 0.751, 1.0 / 1.551].map(|res| {
        let (mut v, wall) = view_of(&format!(
            "(def f (min (move (box 1 10 10) -0.5 0 0) (move (box 1 10 10) 0.5 0 0)))
             (require at-least (min-thickness f >= 2) (res {res}))
             (require under (min-thickness f < 2) (res {res}))"
        ));
        let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
        let read = v.thickness(wall, Some(res)).and_then(Result::ok).map(|(_, thickness, _)| thickness);
        (res, r.asserts[0].check.status, r.asserts[1].check.status, read)
    });
    assert!(reads.iter().all(|&(_, ge, lt, read)| ge != Status::Fails && lt != Status::Holds && read.is_none_or(|t| t >= 2.0)), "{reads:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the void count")]
fn cavities_are_counted_by_proof() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let d = doc("(param wall 3 (tol 0 0.5))
        (def outer (move (box 100 100 100) 0 0 50))
        (def opened (subtract outer (move (box 94 94 94) 0 0 50) (extrude-z (circle-2d 5) 96 101)))
        (def flush (subtract outer (move (box 94 94 94) 0 0 50) (warp (extrude-z (circle-2d 5) 97 101) x y (- (+ z 0.1) 0.1))))
        (def shared (subtract outer (move (box 94 94 94) 0 0 50) (extrude-z (circle-2d 5) 97 101)))
        (def skinned (min opened (extrude-z (circle-2d 6) 98.5 98.8)))
        (def big (min (subtract (move (box 200 200 200) 0 0 100) (move (box 190 190 190) 0 0 100) (extrude-z (circle-2d 10) 190 201))
                        (extrude-z (circle-2d 12) 196 196.3)))
        (def two (subtract (box 20 20 20) (move (box 6 16 16) -4 0 0) (move (box 6 16 16) 4 0 0)))
        (def slit (subtract (box 20 20 20) (box 12 12 12) (move (box 0.2 4 20) 0.5 0 10)))
        (require sealed-behind-skin (cavities skinned < 1))
        (require steep-empties (cavities (* 30 skinned) < 1))
        (require skin-between-centres (cavities big < 1))
        (require left-open (cavities opened < 1))
        (require two-voids (cavities two < 3))
        (require not-one (cavities two < 2))
        (require slit-at-res-1 (cavities slit < 1) (res 1))
        (require flush-mouth (cavities flush < 1))
        (def races (subtract (extrude-z (ring-2d 7 13) -2 2) (extrude-z (ring-2d 9.5 10.5) -3 3) (torus-z 10 2)))
        (require seated-balls (cavities (min races (pattern-polar (move (sphere 2) 10 0 0) 8)) < 1))
        (require ranged (cavities (subtract (box 20 20 20) (box (* 2 wall) 4 4)) < 1))
        (require unbounded (cavities (subtract (- z) (sphere 2)) < 1))
        (require flush-shared (cavities shared < 1))");
    let mut v = default_view(d);
    let spans = v.declared_spans().unwrap();
    v.set_param_spans(&spans).unwrap();
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let s: Vec<(&str, Status)> = r.asserts.iter().map(|a| (a.name.as_str(), a.check.status)).collect();
    use Status::{Fails, Holds, Unknown};
    let want = [Fails, Fails, Fails, Holds, Holds, Fails, Holds, Unknown, Holds, Unknown, Unknown, Holds];
    assert_eq!(s.iter().map(|x| x.1).collect::<Vec<_>>(), want, "{s:?}");
    assert!(r.asserts[..7].iter().all(|a| a.check.accuracy.is_some()) && r.asserts[4].check.holds_guaranteed(), "{:?}", r.asserts[4].check);
    let ink::claims::Evidence::Metric { measured, .. } = &r.asserts[7].check.evidence else { panic!("{:?}", r.asserts[7]) };
    assert!(measured.value == Ok(0.0) && measured.excluded.iter().any(|e| e.key == "undecided-cells" && e.value >= 1.0), "{measured:?}");
}

#[test]
fn a_void_count_is_to_its_accuracy() {
    use ink::claims::{Held, Status};
    let r = check_doc(
        "(def block (box 20 20 20))
        (def slit (subtract block (box 2 2 0.02)))
        (def void (subtract block (box 2 2 0.2)))
        (def stack (min (extrude-z (circle-2d 4.5) 0 14) (extrude-z (ring-2d 3 10) 0 10) (extrude-z (ring-2d 3 12) 10.0000001 14)))
        (require slit-set-aside (cavities slit < 1))
        (require slit-fine (cavities slit < 1) (accuracy 0.005))
        (require void-counts (cavities void < 1))
        (require apart (cavities stack < 1))
        (require sealed (cavities (min stack (extrude-z (ring-2d 9.5 12) 0 14)) < 1))",
    );
    let s: Vec<(&str, Status)> = r.asserts.iter().map(|a| (a.name.as_str(), a.check.status)).collect();
    use Status::{Fails, Holds};
    assert_eq!(s.iter().map(|x| x.1).collect::<Vec<_>>(), [Holds, Fails, Fails, Holds, Holds], "{s:?}");
    let aside = |k: usize| match r.asserts[k].check.held {
        Some(Held::SetAside { cells, at: Some(p) }) if cells > 0 => p,
        ref h => panic!("{}: {h:?}", r.asserts[k].name),
    };
    let (p, q) = (aside(0), aside(4));
    assert!(p[0].abs() <= 1.1 && p[1].abs() <= 1.1 && p[2].abs() <= 0.1, "{p:?}");
    assert!((q[2] - 10.0).abs() <= 0.1 && q[0].hypot(q[1]) >= 4.4, "{q:?}");
    assert!(matches!(r.asserts[3].check.held, Some(Held::Outright)), "{:?}", r.asserts[3].check);
    assert!(r.asserts[..2].iter().all(|a| a.check.accuracy.is_some()) && r.asserts[0].check.holds_guaranteed(), "{:?}", r.asserts[0].check);
}

#[test]
fn a_void_count_forecast_past_its_budget_stops_early() {
    let (mut v, f) = view_of(
        "(def holes (repeat-linear (repeat-linear (extrude-z (circle-2d 0.5) -1 2) 320 2.5 0 0) 320 0 2.5 0))
         (def f (subtract (move (box 800 800 1) 398.75 398.75 0.5) holes))",
    );
    let c = v.voids(f, None, 0.05).unwrap().unwrap();
    assert!(c.count().is_none() && c.ended == Some(ink::query::Ended::Limit) && c.cells < ink::voids::MAX_CELLS / 8, "{c:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the void count, its search or its budget")]
fn a_void_count_reads_its_forecast_past_an_eighth_of_its_budget() {
    let (mut v, f) = view_of(
        "(def inner (subtract (extrude-z (ring-2d 6.35 9.5) -3.97 3.97) (torus-z 10.3 2.1)))
         (def outer (subtract (extrude-z (ring-2d 11.1 14.29) -3.97 3.97) (torus-z 10.3 2.1)))
         (def balls (pattern-polar (move (sphere 2) 10.3 0 0) 9))
         (def f (place (min inner outer balls) (at (rot -0.591451463 0.54806052 0.591451463 122.549184089))))",
    );
    let c = v.voids(f, None, 0.05).unwrap().unwrap();
    assert_eq!(c.count(), Some(0), "{c:?}");
}

#[test]
fn a_void_count_follows_each_terms_air_round_a_face_written_twice() {
    let gear = "(def gap (polygon (vec (vec 9.8 -1.95 0.09) (vec 8.6 -1.3 0.015) (vec 8.6 1.3 0.09) (vec 9.8 1.95) (vec 11 2.2) (vec 11 -2.2))))
        (def pag (polygon (vec (vec 11 -2.2) (vec 11 2.2) (vec 9.8 1.95 -0.09) (vec 8.6 1.3 -0.015) (vec 8.6 -1.3 -0.09) (vec 9.8 -1.95))))
        (fn outline (p) (move (rotate-z (subtract (circle-2d 10) (repeat-polar p 8)) -36.17707) -31.529459 49.040149 0))
        (def ring (place (revolve-z (polygon (vec (vec 5 -1) (vec 10 -1) (vec 10 3) (vec 5 3)))) (at (rot-z 86.559609) (move -31.529459 49.040149 0))))
        (def cut (max (extrude-z (subtract (outline pag) (move (circle-2d 5) -31.529459 49.040149 0)) -1 3) ring))
        (def g (subtract (extrude-z (outline gap) 0 10) cut))";
    let c = count_voids(&format!("{gear} (def f g)"), 0.05);
    assert!(c.count() == Some(0) && c.cells < ink::voids::MAX_CELLS / 20, "{c:?}");
    for (r, z) in [(0.2, 3.26), (0.12, 3.25)] {
        let c = count_voids(&format!("{gear} (def f (subtract g (move (sphere {r}) -22.493171 46.84117 {z})))"), 0.05);
        assert_eq!(c.count(), Some(1), "{r} at {z}: {c:?}");
    }
}

#[test]
fn a_void_count_shows_air_across_a_flush_mouth() {
    let count = |hole: &str| count_voids(&format!("(def f (subtract (box 20 20 20) (box 14 14 14) (warp {hole} x y (- (+ z y) y))))"), 0.05);
    let c = count("(extrude-z (circle-2d 2) 7 11)");
    assert_eq!(c.count(), Some(0), "{c:?}");
    let c = count("(extrude-z (circle-2d 0.05) 7 11)");
    assert_eq!(c.count(), Some(0), "{c:?}");
    let c = count("(extrude-z (circle-2d 2) 7.000000001 11)");
    assert!(c.at_most != Some(0), "{c:?}");
}

#[test]
fn a_void_count_reads_a_bore_flush_with_faces_turned_about_the_cubes_diagonal() {
    let (mut v, f) = view_of(
        "(def turned (at (rot 0.57735 0.57735 0.57735 120)))
         (def f (subtract (place (box 20 20 20) turned) (place (box 14 14 14) turned)
                          (place (extrude-z (circle-2d 2) 7 10) (at (rot -0.57735 -0.57735 -0.57735 120)))))",
    );
    let c = v.voids(f, None, 0.05).unwrap().unwrap();
    assert_eq!(c.count(), Some(0), "{c:?}");
}

#[test]
fn a_void_deeper_than_the_accuracy_is_shown_about_a_point_up_its_field() {
    let count = |r: f64| count_voids(&format!("(def f (subtract (box 20 20 20) (move (sphere {r}) 0.3 -0.2 0.1)))"), 0.05);
    let c = count(0.1);
    assert_eq!(c.count(), Some(1), "{c:?}");
    let c = count(0.05);
    assert!(c.count().is_none() && c.at_most == Some(1), "{c:?}");
    let c = count_voids("(def f (max (* 100000 (box 4 4 4)) (neg (* (move (sphere 0.1) 1.88 0 0) (exp (* 100 (- x 1.88)))))))", 0.05);
    assert!(c.at_least <= 1 && c.at_most.is_none_or(|m| m >= 1), "{c:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the void count")]
fn a_void_count_shows_the_air_along_a_converted_gears_faces_written_twice_is_one() {
    let gap = "(vec (vec 13.234471 -2.6325 0.094426) (vec 11.570888 -1.710949 0.015472) (vec 11.654552 -0.992069 0.094426) (vec 13.48531 -0.477196 0.008843) (vec 13.49375 0 0.094426) (vec 11.682346 0.579295 0.015472) (vec 11.624156 1.300683 0.094426) (vec 13.319289 2.162827 0.008843) (vec 13.234471 2.6325) (vec 15.071466 2.997901) (vec 15.071466 -2.997901))";
    let pag = "(vec (vec 13.234471 2.6325 -0.008843) (vec 13.319289 2.162827 -0.094426) (vec 11.624156 1.300683 -0.015472) (vec 11.682346 0.579295 -0.094426) (vec 13.49375 0 -0.008843) (vec 13.48531 -0.477196 -0.094426) (vec 11.654552 -0.992069 -0.015472) (vec 11.570888 -1.710949 -0.094426) (vec 13.234471 -2.6325) (vec 15.071466 -2.997901) (vec 15.071466 2.997901))";
    let (mut v, f) = view_of(&format!(
        "(fn outline (p) (move (rotate-z (subtract (circle-2d 13.49375) (repeat-polar (polygon p) 32)) -36.17707) -31.529459 49.040149 0))
         (def bored (subtract (outline {pag}) (move (circle-2d 6.6675) -31.529459 49.040149 0)))
         (def f (subtract (extrude-z (subtract (outline {gap}) (polygon (vec (vec -31.379231 54.537358) (vec -26.693622 51.658652) (vec -26.84385 46.161443) (vec -31.679687 43.54294) (vec -36.365295 46.421645) (vec -36.215068 51.918854)))) 130.5179 146.3929)
            (max (extrude-z bored 130.5179 137.1854) (place (revolve-z (polygon (vec (vec 13.49375 133.6929) (vec 13.49375 130.5179) (vec 6.6675 130.5179) (vec 6.6675 137.1854) (vec 10.16 137.1854) (vec 10.16 133.6929)))) (at (rot-z 86.559609) (move -31.529459 49.040149 0))))
            (max (extrude-z bored 139.7254 146.3929) (place (revolve-z (polygon (vec (vec 13.49375 146.3929) (vec 6.6675 146.3929) (vec 6.6675 139.7254) (vec 10.16 139.7254) (vec 10.16 143.2179) (vec 13.49375 143.2179)))) (at (rot-z -70.940391) (move -31.529459 49.040149 0))))))"
    ));
    let c = v.voids(f, None, 0.05).unwrap().unwrap();
    assert!(c.count() == Some(0) && c.cells < 350_000, "{c:?}");
}

#[test]
fn a_void_count_decides_a_nm_film_open_on_both_sides_and_keeps_thin_walls_sealed() {
    use ink::claims::{Held, Status};
    let film = "(def rot-frame (at (rot 0.548060435 -0.591451503 -0.591451503 122.549191634) (move -2.3 -30.4 50.7)))
        (def part (place (subtract (box 20 20 20) (move (box 10 10 30) 4.99999 0 0)) rot-frame))
        (def part-with-void (subtract part (place (move (sphere 0.12) -5 0 0) rot-frame)))";
    let c = count_voids(&format!("{film} (def f part)"), 0.05);
    assert!(c.count() == Some(0) && c.thin > 0, "{c:?}");
    let c = count_voids(&format!("{film} (def f part-with-void)"), 0.05);
    assert_eq!(c.count(), Some(1), "{c:?}");

    let c = count_voids("(def f (subtract (box 4 4 4) (move (box 0.3 0.3 0.3) 1.84 0 0)))", 0.05);
    assert_eq!(c.count(), Some(1), "0.01 mm outer wall must still seal 0.3 mm void: {c:?}");
    let c = count_voids("(def f (subtract (box 4 4 4) (move (box 0.3 0.3 0.3) -0.155 0 0) (move (box 0.3 0.3 0.3) 0.155 0 0)))", 0.05);
    assert_eq!(c.count(), Some(2), "0.01 mm interior wall must keep two voids separate: {c:?}");

    let c = count_voids(&format!("{film} (def f (subtract part (place (move (box 0.3 0.3 0.3) 9.84 7 0) rot-frame)))"), 0.05);
    assert_eq!(c.count(), Some(1), "rotated 0.01 mm outer wall must still seal 0.3 mm cavity: {c:?}");
    let c = count_voids(
        &format!("{film} (def f (subtract part (place (move (box 0.3 0.3 0.3) 9.84 7 -0.155) rot-frame) (place (move (box 0.3 0.3 0.3) 9.84 7 0.155) rot-frame)))"),
        0.05,
    );
    assert_eq!(c.count(), Some(2), "rotated 0.01 mm wall must keep two 0.3 mm cavities separate: {c:?}");
    let c = count_voids(&format!("{film} (def f (subtract part (place (move (box 0.3 0.3 0.3) 9.84999 7 0) rot-frame)))"), 0.05);
    assert!(c.count() != Some(0) && c.at_most != Some(0), "cavity behind rotated 10 nm film must never be ruled out as 0: {c:?}");

    let c = count_voids("(def f (subtract (box 0.004 0.004 0.004) (move (box 0.0003 0.0003 0.0003) 0.00184 0 0)))", 5e-5);
    assert_eq!(c.count(), Some(1), "micro-scale 0.01 um wall must still seal 0.3 um void: {c:?}");
    let c = count_voids(
        "(def rf (at (rot 0.548060435 -0.591451503 -0.591451503 122.549191634)))
         (def f (place (subtract (box 0.02 0.02 0.02) (move (box 0.01 0.01 0.03) 0.00499999 0 0)) rf))",
        5e-5,
    );
    assert!(c.count() == Some(0) && c.thin > 0, "micro-scale 10 pm film open on both sides: {c:?}");

    let r = check_doc(&format!(
        "{film}
         (def part-borderline (subtract part (place (move (sphere 0.05) -5 0 0) rot-frame)))
         (require no-voids (cavities part < 1))
         (require bounded-voids (cavities part-borderline < 2))"
    ));
    for a in &r.asserts {
        assert_eq!(a.check.status, Status::Holds, "{}: {:?}", a.name, a.check);
        assert!(matches!(a.check.held, Some(Held::SetAside { cells, .. }) if cells > 0), "{}: {:?}", a.name, a.check);
        if a.name == "bounded-voids" {
            let ink::claims::Evidence::Metric { measured, .. } = &a.check.evidence else {
                panic!("expected Metric evidence for bounded-voids: {:?}", a.check);
            };
            assert!(matches!(measured.value, Ok(0.0)), "{}: {:?}", a.name, measured);
            assert!(measured.excluded.iter().any(|e| e.key == "undecided-cells" && e.value == 1.0), "bounded-voids must have measured interval [0, 1] (lo != hi): {:?}", measured);
        }
        let j = ink::lang::answer::check_json(&a.check, &[]);
        assert_eq!(j["held"], "to the accuracy", "{}: {j}", a.name);
        assert_eq!(j["set_aside"]["what"], "cells holding no deep point of an uncounted void (within the accuracy of material, outside, or counted groups)", "{}: {j}", a.name);
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the void count")]
fn a_void_count_decides_wheel_mount_a_in_train_frame_has_no_voids() {
    let (mut v, f) = view_of(
        "(def mount (subtract (place (extrude-z (max (subtract (polygon (vec (vec 28.6315 28.575) (vec 41.3315 28.575) (vec 41.3315 -28.575) (vec 28.6315 -28.575) (vec -4.574399 -7.060078 -0.543632) (vec -4.574399 7.060078))) (move (circle-2d 4.7879) 0 0 0) (polygon (vec (vec 37.5215 -10.792178 -0.594584) (vec 30.463414 -14.629177) (vec 13.806882 -3.836999 -0.543632) (vec 13.806882 3.836999) (vec 30.463414 14.629177 -0.594584) (vec 37.5215 10.792178)))) (move (subtract (polygon (vec (vec 41.3315 28.043637) (vec 41.3315 -28.043637) (vec 28.788595 -28.043637) (vec -4.285463 -6.614137 -0.543632) (vec -4.285463 6.614137) (vec 28.788595 28.043637)) (vec 0 45 45 45 45 45) -0.738637 0.531363) (move (circle-2d 4.7879) 0 0 0) (polygon (vec (vec 30.174478 15.075117 -0.144727) (vec 32.9495 15.895541 -0.414214) (vec 38.052863 10.792178) (vec 38.052863 -10.792178 -0.594584) (vec 30.174478 -15.075117) (vec 13.517946 -4.282939 -0.543632) (vec 13.517946 4.282939)) -45 -0.738637 0.531363)) 0 0 -7.198863) (move (subtract (polygon (vec (vec 41.3315 27.94) (vec 41.3315 -27.94) (vec 28.819235 -27.94) (vec -4.229109 -6.527161 -0.543632) (vec -4.229109 6.527161) (vec 28.819235 27.94)) (vec 0 -45 -45 -45 -45 -45) -0.635 0.635) (move (circle-2d 4.7879) 0 0 0) (polygon (vec (vec 32.9495 -15.999178 0.414214) (vec 38.1565 -10.792178) (vec 38.1565 10.792178 0.594584) (vec 30.118124 15.162094) (vec 13.461592 4.369915 0.543632) (vec 13.461592 -4.369915) (vec 30.118124 -15.162094 0.144727)) 45 -0.635 0.635)) 0 0 7.3025)) -9.1567 7.9375) (at (rot 0.57735 0.57735 0.57735 120)))
          (subtract (place (extrude-z (subtract (polygon (vec (vec 41.3315 27.305) (vec 41.3315 -27.305) (vec 29.00697 -27.305) (vec -3.883819 -5.994245 -0.543632) (vec -3.883819 5.994245) (vec 29.00697 27.305))) (move (circle-2d 6.35) 0 0 0) (polygon (vec (vec 13.116303 4.902832 0.543632) (vec 13.116303 -4.902832) (vec 29.772834 -15.69501 0.594584) (vec 38.7915 -10.792178) (vec 38.7915 10.792178 0.594584) (vec 29.772834 15.69501)))) -9.1567 -7.730226) (at (rot 0.57735 0.57735 0.57735 120)))
          (min (subtract (place (revolve-z (polygon (vec (vec 0 -7.730226) (vec 0.4445 -7.9375) (vec 11.533333 -7.9375) (vec 11.533333 -7.730226)))) (at (rot -0.255992 0.932167 -0.255992 94.021324) (move 0 9.237654 -0.763746)))
          (place (extrude-z (polygon (vec (vec 3.347301 -10.679466 -0.019446) (vec 2.594682 -10.191826))) -7.9375 -7.730226) (at (rot 0.57735 0.57735 0.57735 120))) (place (extrude-z (polygon (vec (vec -0.88671 -6.287785 -0.299482) (vec 0.157987 6.348034 -0.987636) (vec 0 -6.35 -0.035039))) -7.9375 -7.730226) (at (rot 0.57735 0.57735 0.57735 120))) (place (extrude-z (polygon (vec (vec 13.116303 -4.902832 -0.543632) (vec 13.116303 4.902832) (vec 17.219498 7.561393 -0.393615) (vec 18.106855 -8.136334))) -7.9375 -7.730226) (at (rot 0.57735 0.57735 0.57735 120))) (place (revolve-z (polygon (vec (vec 0.4445 -7.9375) (vec 0 -7.9375) (vec -1.4445 -7.9375) (vec -1.4445 -7.730226) (vec 0 -7.730226)))) (at (rot 0.57735 0.57735 0.57735 120) (move 0 9.237654 0.763746))))
          (place (extrude-z (polygon (vec (vec 41.3315 27.305) (vec 41.3315 -27.305) (vec 29.00697 -27.305) (vec 3.347301 -10.679466 0.368804) (vec 18.106855 -8.136334) (vec 29.772834 -15.69501 0.594584) (vec 38.7915 -10.792178) (vec 38.7915 10.792178 0.594584) (vec 29.772834 15.69501) (vec 17.219498 7.561393 0.443785) (vec 0.157987 6.348034 0.006221) (vec 0 6.35 0.932295) (vec -0.88671 -6.287785 0.114882) (vec 2.594682 -10.191826) (vec -3.883819 -5.994245 -0.543632) (vec -3.883819 5.994245) (vec 29.00697 27.305))) -7.9375 -7.730226) (at (rot 0.57735 0.57735 0.57735 120))))) (min (place (extrude-z (move (circle-2d 3.2639) 20.32 0 0) 25.4565 41.3315) (at (rot -0.57735 -0.57735 -0.57735 120)))
          (max (slab-x -6.497667 6.497667) (slab-y 5.750122 27.266777) (slab-z 13.742299 27.69804) (half-space 0 1 0 25.4565) (half-space 0 -0.543763 0.839239 8.41248) (half-space -1 0 0 5.3975) (half-space 1 0 0 5.3975) (min (place (circle-2d 5.3975) (at (rot -0.57735 -0.57735 -0.57735 120) (move 0 0 20.32))) (half-space 0 0 -1 -20.32)))) (min (place (extrude-z (move (circle-2d 3.2639) -20.32 0 0) 25.4565 41.3315) (at (rot -0.57735 -0.57735 -0.57735 120)))
          (max (slab-x -6.497655 6.497655) (slab-y 5.750112 27.266767) (slab-z -27.698028 -13.742311) (half-space 0 1 0 25.4565) (half-space 0 -0.543763 -0.839239 8.41248) (half-space 1 0 0 5.3975) (half-space -1 0 0 5.3975) (min (place (circle-2d 5.3975) (at (rot -0.57735 -0.57735 -0.57735 120) (move 0 0 -20.32))) (half-space 0 0 1 -20.32))))))
         (def f (place mount (at (rot 0.548060435 -0.591451503 -0.591451503 122.549191634) (move -2.3177 -30.389 50.7435))))",
    );
    let c = v.voids(f, None, 0.05).unwrap().unwrap();
    assert!(c.count() == Some(0) && c.thin > 0, "{c:?}");
}

#[test]
fn a_void_count_shows_a_thin_slit_leads_out() {
    let stack = "(min (extrude-z (circle-2d 4.5) 0 14) (extrude-z (ring-2d 3 10) 0 10) (extrude-z (ring-2d 3 12) 10.0000001 14))";
    let c = count_voids(&format!("(def f {stack})"), 0.0);
    assert!(c.count() == Some(0) && c.cells < ink::voids::MAX_CELLS / 100, "{c:?}");
    let c = count_voids(&format!("(def f (min {stack} (extrude-z (ring-2d 9.5 12) 0 14)))"), 0.0);
    assert!(c.count().is_none() && c.at_most != Some(0), "{c:?}");
}

#[test]
fn a_void_count_slides_each_terms_air_off_a_flush_face() {
    let (mut v, f) = view_of(
        "(def block (place (box 20 20 20) (at (rot 1 2 3 17))))
         (def cut (place (move (box 30 30 10) 0 0 5) (at (rot 1 2 3 10) (rot 1 2 3 7))))
         (def f (subtract block cut))",
    );
    let c = v.voids(f, None, 0.05).unwrap().unwrap();
    assert_eq!(c.count(), Some(0), "{c:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the void count")]
fn a_void_count_halves_one_way_out_through_thin_air() {
    let (mut v, f) = view_of(
        "(def slit (subtract (box 10 10 10) (box 6 6 6) (move (box 0.06 2 10) 0.25 0 5)))
         (def grooved (subtract slit (move (repeat-linear (box 10.2 0.06 0.06) 20 0 0.2 0) 0 -1.9 5)))
         (def f (place grooved (at (rot 1 2 3 17))))",
    );
    let c = v.voids(f, None, 0.05).unwrap().unwrap();
    assert!(c.count() == Some(0) && c.cells < ink::voids::MAX_CELLS / 5, "{c:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the void count, its search or its budget")]
fn a_void_count_is_the_same_on_any_threads_and_says_its_budget_stopped_it() {
    let d = doc("(def flush (subtract (move (box 100 100 100) 0 0 50) (move (box 94 94 94) 0 0 50) (warp (extrude-z (circle-2d 5) 97 101) x y (- (+ z 0.1) 0.1))))");
    let ink::lang::Value::Field(f, _) = *d.def("flush").unwrap() else { panic!("a field") };
    let mut v = default_view(d);
    let (lo, hi, _) = v.bounds(f).unwrap();
    let (tape, ctx) = (v.clipped(f), v.ctx.clone());
    let h = ink::query::max_extent(lo, hi) / ink::view::COMPONENT_CELLS;
    let count = |threads: usize| rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| ink::voids::voids(&tape, &ctx, lo, hi, h, 0.0));
    let (one, all) = (count(1), count(8));
    assert_eq!(format!("{one:?}"), format!("{all:?}"));
    assert!(one.count().is_none() && one.ended == Some(ink::query::Ended::Limit) && one.undecided.is_some_and(|(a, b)| a >= one.finest && b > a), "{one:?}");
    let (what, decide) = one.why_undecided().unwrap();
    assert!(what.contains("budget") && decide.contains("a finer res will not help"), "{what} / {decide}");
}

#[test]
fn a_box_over_a_motion_is_not_a_moments_found_before() {
    let d = doc("(body belt (shape (box (+ 2 (* 20 (/ t 1s))) 2 2)))
        (body post (shape (move (box 2 2 2) 8 0 0)))
        (assembly root (instance belt belt) (instance post post))");
    let mut v = default_view(d);
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let items = v.doc.items("root").unwrap();
    let f = v.doc.placed_field(&items[0]);
    let moment = v.bounds(f).unwrap();
    let [belt, post]: [ink::motion::ItemBox; 2] = ink::motion::item_boxes(&mut v, &items[..2]).try_into().unwrap();
    let (candidates, apart, _) = ink::lang::pairs::candidate_pairs(&[belt.0, post.0], &[belt.1, post.1], &[belt.2.clone(), post.2.clone()], &[]).unwrap();
    assert!(moment.1[0] < 1.2 && belt.1 && belt.0.is_some_and(|b| b.1[0] >= 11.0) && candidates == vec![(0, 1)] && apart == 0, "{moment:?} {belt:?} {candidates:?}");
    assert_eq!(v.bounds(f), Some(moment));
}

#[test]
fn a_mass_is_settled_only_where_its_bounds_show_it() {
    for (src, mass) in [("(+ .00001 (select (max (- (abs x) .15) (- (abs y) 40) (- (abs z) 40)) .01 0))", 29.2), ("(select (- (abs x) .15) .001 0)", 3.0)] {
        let (mut v, f) = view_of(&format!("(def f (box 100 100 100)) (def rho {src})"));
        let ink::lang::Value::Field(rho, _) = *v.doc.def("rho").unwrap() else { panic!("rho is a field") };
        let m = v.moments(f, Some(rho), None).unwrap();
        assert!(m.lo[0] <= mass && mass <= m.hi[0] && (!m.settled || m.error(0) <= query::ACCURACY * m.sums[0]), "{src}: {m:?}");
        assert!(m.settled || m.unsettled().is_some());
    }
}

#[test]
fn a_toothed_rim_is_proven_with_its_moments() {
    let (d, t) = tape_of("(max (extrude-z (gt-pulley-teeth-2d 20 2 0) -3 3) (- 2.5 (len2 x y)))");
    let (t, ctx) = (Arc::new(t), d.ctx(&[], 0.0).unwrap());
    let (lo, hi, _) = query::bounds(&t, &ctx, [-20.0; 3], [20.0; 3]).unwrap();
    let m = query::integrate(&t, &[None], true, &ctx, lo, hi, query::Until::Moments(query::ACCURACY));
    assert!(m.settled && m.sampled.is_none() && m.error(0) <= query::ACCURACY * m.sums[0], "{m:?}");
    for k in 0..2 {
        let ends = [m.lo[k + 1] / m.lo[0], m.lo[k + 1] / m.hi[0], m.hi[k + 1] / m.lo[0], m.hi[k + 1] / m.hi[0]];
        let (l, h) = ends.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), &e| (l.min(e), h.max(e)));
        assert!(l + m.about[k] <= 0.0 && 0.0 <= h + m.about[k] && h - l < 0.2, "{k}: {l} {h}");
    }
}

#[test]
fn single_solid_counts_material_to_accuracy() {
    use ink::claims::Status::{Fails, Holds, Unknown};
    let r = check_doc(
        "(def b (box 4 4 4))
         (def pair (min b (move b 6 0 0)))
         (def chip (min b (move (box 1 1 0.02) 4 0 0)))
         (require split (single-solid pair > 0))
         (require joined (single-solid (min pair (box 10 1 1)) > 0))
         (require hollow (single-solid (subtract b (box 2 2 2)) > 0))
         (require flush (single-solid (min b (move b 4 0 0)) > 0))
         (require edge (single-solid (min b (move b 4 4 0)) > 0))
         (require point (single-solid (min b (move b 4 4 4)) > 0))
         (require zero-bridge (single-solid (min pair (max 0 (box 10 1 1))) > 0))
         (require empty-part (single-solid (subtract b b) > 0))
         (require thin (single-solid chip > 0))
         (require finer (single-solid chip > 0) (accuracy 0.005))
         (require almost (single-solid (min b (move b 4.000001 0 0)) > 0) (res 1))
         (require jump (single-solid (max b (select (neg (abs x)) -1 1)) > 0) (res 1))
         (require unbounded (single-solid x > 0))
         (require planar (single-solid (circle-2d 2) > 0))",
    );
    let expected = [Fails, Holds, Holds, Holds, Fails, Fails, Fails, Fails, Holds, Fails, Unknown, Unknown, Unknown, Unknown];
    assert_eq!(r.asserts.len(), expected.len());
    for (a, status) in r.asserts.iter().zip(expected) {
        assert_eq!(a.check.status, status, "{}: {:?}", a.name, a.check);
        assert_eq!(a.check.accuracy.is_some(), status != Unknown, "{}", a.name);
    }
    assert!(matches!(r.asserts[8].check.held, Some(ink::claims::Held::ToAccuracy { .. })));
}
