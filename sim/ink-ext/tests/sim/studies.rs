use super::*;
use ink_ext as ink;

#[test]
fn a_rate_case_has_only_its_modelled_force_and_torque() {
    use ink::lang::RunOpts;
    let src = r#"(gravity 0 0 0)
(body joint (shape (box 4 4 4)) (attr material "steel"))
(assembly root (instance lever joint (at) (turn z 0)))
(load wind root/lever (force 0 -10N 0))
(def wind (nth (reaction root/lever) 1))
(def beam (move (box 40 10 10) 20 0 0))
(study loaded (shape beam) (elastic (material aluminum-6061))
  (fix wall (- x 1) (move 0 0.1 0)) (gravity 0 0 -9.81m/s2)
  (load dead (force 0 -100N 0) (region (- 39 x)))
  (load tip (force 0 wind 0) (region (- 39 x)))
  (load face (pressure 0.01MPa) (region (- 39 x)))
  (load twist (torque (* 1mm wind) 0 0) (region (- 39 x))) (res 2))
(study unit (shape beam) (elastic (material aluminum-6061))
  (fix wall (- x 1))
  (load tip (force 0 1N 0) (region (- 39 x)))
  (load twist (torque 2N*mm 0 0) (region (- 39 x))) (res 2))"#;
    let (d, ctx) = doc_ctx(src);
    let mut view = ink::view::ModelView::new(d, ctx);
    let (ctx, _) = view.at_worst(Some("sim"), "loaded").unwrap().unwrap();
    let form = view.doc.ext_form(Some("sim"), "loaded").unwrap().form.clone();
    let opts = RunOpts::default();
    let (moments, rates) = form.run_with_rates(&mut view.doc, &[(ctx.clone(), opts)], &[&[0., 1., 0., 2., 0., 0.]]).unwrap();
    let reference = view.doc.ext_form(Some("sim"), "unit").unwrap().form.clone().run(&mut view.doc, &ctx, &opts).unwrap();
    let again = form.run(&mut view.doc, &ctx, &opts).unwrap();
    for metric in ["max-displacement", "max-stress", "min-safety-factor"] {
        let read = |r: &dyn ink::lang::Outcome| r.metric(metric).unwrap().value.unwrap();
        let (unit, want) = (read(rates[0].as_ref()), read(reference.as_ref()));
        assert!((unit / want - 1.0).abs() < 1e-8, "{metric}: rate {unit}, reference {want}");
        let moment = read(moments[0].as_ref());
        assert!((moment / unit - 1.0).abs() > 0.1, "{metric}: moment {moment}, rate {unit}");
        assert_eq!(read(again.as_ref()), moment);
    }
}

#[test]
fn balanced_loads_square_to_a_free_motion_do_not_hide_one_that_drives_it() {
    let study = |pin: &str, twist: bool| {
        format!(
            "(def plate (subtract (move (box 40 20 5) 5 0 0) (cylinder-z 5 10)))
(study s (shape plate) (elastic (E 70000MPa) (nu 0.3))
  (fix pin (- (len2 x y) 5.5) {pin}) {}
  (load up (force 0 0 1000N) (region (max (- 15 x) (+ z 2)))) (load down (force 0 0 -1000N) (region (max (- 15 x) (- 2 z)))) (res 1))",
            if twist { "(load side (force 0 1.5N 0) (region (- 15 x)))" } else { "" }
        )
    };
    let e = study_error(&study("(dofs normal)", true));
    assert!(e.contains("free to turn about the axis along (0, 0, 1)") && e.contains("(30 N mm"), "{e}");
    let s = solve(&study("(dofs normal)", false), "s", 1.0);
    assert!(s.report.warnings.iter().any(|w| w.contains("held at rest")), "{:?}", s.report.warnings);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_frictionless_seat_holds_the_surface_it_selects_however_its_region_is_written() {
    let study = |seat: &str| {
        format!(
            "(def plate (subtract (box 40 20 5) (cylinder-z 5 20)))
(study s (shape plate) (elastic (material steel)) (fix pin {seat} (dofs normal))
  (load axial (force 0 0 100N) (region (- 15 x))) (res 1))"
        )
    };
    let alike: Vec<f64> = ["(- (len2 x y) 5.5)", "(* 100 (- (len2 x y) 5.5))", "(max (- (len2 x y) 5.5) (- (abs z) 2.6))", "(max (* 100 (- (len2 x y) 5.5)) (- (abs z) 2.6))"]
        .iter()
        .map(|seat| {
            let s = solve(&study(seat), "s", 1.0);
            assert!((s.report.reactions[0].1[2] + 100.0).abs() < 1e-6, "{seat}: {:?}", s.report.reactions);
            s.report.energy
        })
        .collect();
    assert!(alike.iter().all(|e| (e / alike[0] - 1.0).abs() < 1e-9), "{alike:?}");
    let e = study_error(&study("(max (- (len2 x y) 5.5) (- (abs z) 2.4))"));
    assert!(e.contains("slide along (0, 0, 1)"), "{e}");
}

#[test]
fn a_moved_study_has_no_compliance() {
    let src = "(param w 10)
(study s (shape (box w 10 10)) (elastic (E 1000MPa) (nu 0))
  (fix base (+ z 4.5) (dofs z)) (fix press (- 4.5 z) (dofs z) (move 0 0 -0.01)) (res 2))
(study mixed (shape (box 10 10 10)) (elastic (E 1000MPa) (nu 0))
  (fix base (+ z 4.5) (dofs z)) (fix press (- 4.5 z) (dofs z) (move 0 0 -0.01)) (load up (force 0 0 10N) (region (- (abs z) 1))) (res 2))
(require stiff (compliance s < 1e-9N*mm))
(require below (compliance mixed < 0))";
    for (name, c) in checks(src) {
        assert_eq!(c.status, ink::claims::Status::Unknown, "{name}: {c:?}");
        let ink::claims::Evidence::Metric { measured, .. } = &c.evidence else { panic!("{name}: {c:?}") };
        assert!(measured.value.as_ref().is_err_and(|m| m.contains("reaction")), "{name}: {c:?}");
    }
}

#[test]
fn a_move_does_no_work_in_compliance() {
    let s = solve("(study s (shape (box 4 4 4)) (elastic (E 1000MPa) (nu 0.3)) (fix all -1 (move 1 1 1)))", "s", 1.0);
    assert!(s.report.energy.abs() < 1e-9, "compliance {}", s.report.energy);
    let s = solve("(study s (shape (box 10 10 10)) (elastic (E 1000MPa) (nu 0)) (fix base (+ z 4.5) (dofs z)) (fix press (- 4.5 z) (dofs z) (move 0 0 -0.01)))", "s", 0.5);
    assert!(s.report.energy.abs() < 1e-9 && (s.report.reactions[1].1[2] / -111.1 - 1.0).abs() < 0.01, "compliance {}, {:?}", s.report.energy, s.report.reactions);
}

#[test]
fn moves_are_refused_where_they_mean_nothing() {
    let bar = |physics: &str, fix: &str, extra: &str| {
        format!("(import \"std\")\n(study s (shape (box 20 4 4)) {physics}\n  (fix wall (+ x 9.5)) {fix}\n  (load tip (force 0 0 -1N) (region (- 9 x))) {extra})")
    };
    let elastic = "(elastic (E 1000MPa) (nu 0.3) (density 1000kg/m3))";
    let heat = "(heat (k 20W/m/K))";
    let moved = "(fix end (- 9.5 x) (dofs z) (move 0 0 -0.1))";
    for (physics, fix, extra, msg) in [
        (elastic, moved, "(modes 2)", "a modal study takes no loads"),
        (elastic, "", "(transient (duration 0.01s) (steps 2))", "applies to heat studies"),
        (heat, moved, "", "apply to elastic studies"),
    ] {
        let src =
            bar(physics, fix, extra).replace(if physics == heat { "(fix wall (+ x 9.5))" } else { "" }, if physics == heat { "(temperature wall (+ x 9.5) 20degC)" } else { "" });
        let src = if physics == heat { src.replace("(load tip (force 0 0 -1N) (region (- 9 x)))", "(source tip (power 1W) (region (- 9 x)))") } else { src };
        let e = ink::load_str(&src, "test", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{fix} {extra} loaded"));
        assert!(e.message.contains(msg), "{fix} {extra}: {e:?}");
    }
}

#[test]
fn a_study_field_reads_any_mode() {
    let field = |d: &ink::lang::Doc, name: &str, p: [f64; 3]| {
        let t = tape(d, name);
        let what = t.grids.first().and_then(|g| g.source()).map(|s| s.what.clone()).unwrap_or_default();
        (ink::eval::eval_point(&t, &d.ctx(&[], 0.0).unwrap(), p), what)
    };
    let vib = "(body beam (shape (box 100 10 10)) (attr density 7.85g/cm3))
(study vib (shape (shape-of beam)) (elastic (E 200000MPa) (nu 0.3) (density (by-body beam density)))
  (fix wall (+ x 49.5)) (modes 2) (res 1.5))
(def m1 (study-field vib displacement-y (mode 1)))
(def m2 (study-field vib displacement-y (mode 2)))
(def m2z (study-field vib displacement-z (mode 2)))
(def s2 (study-field vib von-mises (mode 2)))";
    let (mut d, ctx) = doc_ctx(vib);
    let (s, _, _) = sim::run_study(&mut d, &ctx, "vib", None, 1e-8).unwrap();
    let tip = [48.0, 0.0, 0.0];
    for (k, def) in [(1, "m1"), (2, "m2")] {
        let want = s.mode(k).unwrap().value_at(tip).unwrap()[1];
        let (got, what) = field(&d, def, tip);
        let hz = s.report.modes[k - 1].0;
        assert!((got - want).abs() < 1e-3, "mode {k}'s tip, y: {got} read, {want} the solution's");
        assert!(
            what.starts_with(&format!("study vib: displacement-y, mode {k}: "))
                && what.ends_with(" Hz, 1 mm peak")
                && (what.split(' ').nth(5).unwrap().parse::<f64>().unwrap() / hz - 1.0).abs() < 1e-3,
            "{what} ({hz} Hz)"
        );
    }
    let (y, z) = (field(&d, "m2", tip).0, field(&d, "m2z", tip).0);
    assert!((y.hypot(z) - 1.0).abs() < 0.1, "mode 2's tip moves 1 mm: {y}, {z}");
    assert!(field(&d, "s2", [-45.0, 0.0, 4.5]).0 > 0.0, "mode 2's stress at the wall");
    let e = format!("{:?}", load(&format!("{vib}\n(def m3 (study-field vib displacement-y (mode 3)))")).err().expect("no mode 3"));
    assert!(e.contains("has no mode 3") && e.contains("gives 2 vibration modes"), "{e}");
}

#[test]
fn by_body_takes_each_bodys_own_property_or_the_default() {
    let load = |attrs: [&str; 3], default: &str| {
        let bodies: String = attrs.iter().enumerate().map(|(i, a)| format!("(body s{i} (shape (move (sphere 1) {} 0 0)) {a})\n", 3 * i)).collect();
        let src = format!("(import \"std\")\n{bodies}(assembly root (instance a s0) (instance b s1) (instance c s2))\n(def e (by-body root E {default}))");
        ink::load_str(&src, "t", Path::new(ROOT)).map(|d| {
            let t = tape(&d, "e");
            [0.0, 3.0, 6.0].map(|x| ink::eval::eval_point(&t, &ink::eval::Ctx::new(0.0, vec![]), [x, 0.0, 0.0]))
        })
    };
    assert_eq!(load(["(attr E 10)", "(attr E 20)", ""], "99").unwrap(), [10.0, 20.0, 99.0]);
    assert_eq!(load(["", "(attr E 10)", "(attr E 20)"], "99").unwrap(), [99.0, 10.0, 20.0]);
    assert!(load(["(attr E 10)", "", "(attr E 20)"], "").is_err() && load(["", "(attr E 10)", "(attr E 20)"], "").is_err());
}

#[test]
fn study_keys_follow_content_not_names() {
    let a = "(param w 10) (param other 1)
(def blk (box 40 w 10)) (body b (shape blk))
(study s (shape (shape-of b)) (elastic (E 2000MPa) (nu 0.3)) (fix f (- x -19)) (load l (force 0 0 -1N) (region (- 19 x))))";
    let b = "(param w 10) (param other 1)
(body b (shape (box 40 w 10)))
(study renamed (shape (shape-of b)) (elastic (E 2000MPa) (nu 0.3)) (fix f (- x -19)) (load l (force 0 0 -1N) (region (- 19 x))))";
    let key = |src: &str, name: &str, ov: &[(String, ink::lang::Given)]| {
        let mut d = doc(src);
        let ctx = d.ctx(ov, 0.0).unwrap();
        sim::study_setup(&mut d, &ctx, name, None, 1e-9).unwrap().0.key(&ctx).unwrap().0
    };
    let k = key(a, "s", &[]);
    assert_eq!(k, key(b, "renamed", &[]));
    assert_ne!(k, key(a, "s", &[("w".into(), 11.0.into())]));
    assert_eq!(k, key(a, "s", &[("other".into(), 5.0.into())]));
}

#[test]
fn cached_studies_keep_which_load_is_which() {
    let study = |name: &str, upper: &str, lower: &str| {
        format!(
            "(study {name} (shape (shape-of bar)) (elastic (E 2000MPa) (nu 0.3))
  (fix wall (+ x 3)) (load upper {upper} (region (- 0.5 z))) (load lower {lower} (region (+ z 0.5))) (res 0.5))"
        )
    };
    let fixes = |name: &str, a: &str, b: &str| {
        format!(
            "(study {name} (shape (shape-of bar)) (elastic (E 2000MPa) (nu 0.3))
  (fix {a} (+ x 3)) (fix {b} (- 3 x)) (load push (force 0 0 -1N) (region (+ x 2))) (res 0.5))"
        )
    };
    let bar = "(body bar (shape (box 8 2 2)))";
    let lower = study("lower", "(force 0 0 0)", "(pressure 1MPa)");
    let after = fixes("after", "right", "left");
    let both = format!("{bar}\n{}\n{lower}\n{}\n{after}", study("upper", "(pressure 1MPa)", "(force 0 0 0)"), fixes("before", "left", "right"));
    let run = |d: &mut ink::lang::Doc, name: &str| {
        let ctx = d.ctx(&[], 0.0).unwrap();
        sim::run_study(d, &ctx, name, None, 1e-9).unwrap().0
    };
    let check = |d: &mut ink::lang::Doc| {
        let s = run(d, "lower");
        assert!(s.value_at([3.0, 0.0, 0.0]).unwrap()[2] > 0.1 && s.field_at_point([-1.0, 0.0, 0.75]).unwrap().0[0] < -10.0, "the pressure acts on 'upper'");
        let s = run(d, "after");
        let r = |n: &str| s.report.reactions.iter().find(|r| r.0 == n).unwrap().1[2];
        assert!(r("right") > 0.9 && r("left") < 0.1, "{:?}", s.report.reactions);
    };
    let mut d = doc(&both);
    run(&mut d, "upper");
    run(&mut d, "before");
    check(&mut d);
    let mut alone = doc(&format!("{bar}\n{lower}\n{after}"));
    check(&mut alone);
}

#[test]
fn thin_walls_bend_accurately() {
    let src = "(body beam (shape (move (box 100 10 4) 50 0 0)))
(study bend (shape (shape-of beam)) (elastic (E 2000MPa) (nu 0.3))
  (fix wall (- x 0.5)) (load tip (force 0 0 -1N) (region (- 99.5 x))))";
    let s = solve(src, "bend", 2.0);
    let (l, i) = (99.25f64, 10.0 * 64.0 / 12.0);
    let theory = l.powi(3) / (3.0 * 2000.0 * i);
    let got = -s.value_at([99.75, 0.0, 0.0]).unwrap()[2];
    assert!((got - theory).abs() < 0.05 * theory, "{got} vs {theory}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn internal_pressure_gives_lame_hoop_stress() {
    let src = "(def tube (max (- (abs (- (len2 x y) 20)) 1) (- (abs z) 5)))
(body vessel (shape tube))
(study press (shape (shape-of vessel)) (elastic (E 200000MPa) (nu 0.3))
  (fix ends (- 3 (abs z)) (dofs z))
  (fix nospin (max (- (abs x) 1) (- 18 y) (- (abs z) 1)) (dofs x))
  (fix noslide (max (- (abs y) 1) (- 18 x) (- (abs z) 1)) (dofs y))
  (load p (pressure 1MPa) (region (- (len2 x y) 20))))";
    let s = solve(src, "press", 0.5);
    let (sg, _, _) = s.field_at([0.0, -20.0, 0.0]).unwrap();
    assert!((sg[0] - 9.49).abs() < 0.05 * 9.49, "hoop {}", sg[0]);
    let ur: Vec<f64> = [0.0f64, 15.0, 30.0, 45.0, 60.0, 75.0]
        .map(|a| {
            let (c, sn) = (a.to_radians().cos(), a.to_radians().sin());
            let u = s.value_at([20.0 * c, 20.0 * sn, 0.0]).unwrap();
            u[0] * c + u[1] * sn
        })
        .to_vec();
    let (lo, hi) = ur.iter().fold((f64::INFINITY, 0.0f64), |(a, b), &u| (a.min(u), b.max(u)));
    assert!(hi - lo < 0.02 * hi, "radial growth by angle {ur:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn poissons_ratio_is_a_field() {
    let study = |nu: &str| {
        format!(
            "(def bar (max (- x 5) (neg x) (- y 5) (neg y) (- z 100) (neg z)))
(body b (shape bar))
(study pull (shape (shape-of b)) (elastic (E 1000MPa) (nu {nu}))
  (fix sx (- x 0.25) (dofs x))
  (fix sy (- y 0.25) (dofs y))
  (fix sz (- z 0.25) (dofs z))
  (load end (force 0 0 250N) (region (- 99.5 z))))"
        )
    };
    let contraction = |s: &sim::Solution, z: f64| s.value_at([5.0, 2.5, z]).unwrap()[0] - s.value_at([2.5, 2.5, z]).unwrap()[0];
    let mixed = solve(&study("(select (- z 50) 0.1 0.45)"), "pull", 1.0);
    for (z, nu) in [(25.0, 0.1), (75.0, 0.45)] {
        let alone = solve(&study(&nu.to_string()), "pull", 1.0);
        let (got, want) = (contraction(&mixed, z), contraction(&alone, z));
        assert!((got - want).abs() < 0.005 * want.abs(), "z {z}: {got} vs {want} for nu {nu} alone");
        let hand = -nu * 10.0 / 1000.0 * 2.5;
        assert!((got - hand).abs() < 0.06 * hand.abs(), "z {z}: {got} vs {hand} by hand");
    }
}

#[test]
fn stress_probes_read_the_point_not_the_cell() {
    let src = "(def beam (max (- x 60) (neg x) (- (abs y) 2) (- (abs z) 2)))
(body b (shape beam))
(study bend (shape (shape-of b)) (elastic (E 200000MPa) (nu 0.3))
  (fix wall (- x 0.5))
  (load tip (force 0 0 -10N) (region (- 59.5 x))))";
    let s = solve(src, "bend", 1.0);
    let m = 10.0 * 29.75;
    let i = 256.0 / 12.0;
    for z in [1.8f64, 1.2, -1.2, -1.8] {
        let (sg, _, _) = s.field_at_point([30.0, 0.3, z]).unwrap();
        let want = m * z / i;
        assert!((sg[0] - want).abs() < 0.06 * m * 2.0 / i, "z {z}: {} vs {want}", sg[0]);
    }
    let (a, _, _) = s.field_at([30.0, 0.3, 1.2]).unwrap();
    let (b, _, _) = s.field_at([30.0, 0.3, 1.8]).unwrap();
    assert_eq!(a[0], b[0]);
}

#[test]
fn torque_loads_twist_a_shaft() {
    let src = "(def rod (max (- (len2 x y) 5) (neg z) (- z 60)))
(body b (shape rod))
(study twist (shape (shape-of b)) (elastic (E 200000MPa) (nu 0.3))
  (fix base (- z 1))
  (load drive (torque 0 0 10000N*mm) (region (- 55 z))))";
    let s = solve(src, "twist", 0.5);
    let j = std::f64::consts::PI * 625.0 / 2.0;
    let g = 200000.0 / 2.6;
    let rate = 10000.0 / (g * j);
    let du = s.value_at([5.0, 0.0, 40.0]).unwrap()[1] - s.value_at([5.0, 0.0, 20.0]).unwrap()[1];
    assert!((du - rate * 20.0 * 5.0).abs() < 0.01 * rate * 100.0, "twist {du} vs {}", rate * 100.0);
    let (sg, _, _) = s.field_at_point([3.5, 0.0, 30.0]).unwrap();
    assert!((sg[4] - 10000.0 * 3.5 / j).abs() < 0.02 * 10000.0 * 3.5 / j, "shear {}", sg[4]);
    let r: f64 = s.report.reactions.iter().map(|(_, v)| v[0].abs() + v[1].abs() + v[2].abs()).sum();
    assert!(r < 1e-6 * 10000.0, "net reaction {r}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn normal_only_supports_slide_freely() {
    let src = "(def blk (move (box 10 10 20) 5 5 10))
(body b (shape (rotate-x blk 30)))
(study press (shape (shape-of b)) (elastic (E 1000MPa) (nu 0.3))
  (fix bottom (rotate-x (max (- z 0.3) (- (abs (- x 5)) 4.99) (- (abs (- y 5)) 4.99)) 30) (dofs normal))
  (fix symx (rotate-x (max (- x 0.3) (- (abs (- y 5)) 4.99) (- (abs (- z 10)) 9.99)) 30) (dofs normal))
  (fix symy (rotate-x (max (- y 0.3) (- (abs (- x 5)) 4.99) (- (abs (- z 10)) 9.99)) 30) (dofs normal))
  (load top (force 0 125N -216.506N) (region (rotate-x (- 19.7 z) 30))))";
    let s = solve(src, "press", 0.5);
    let (c, sn) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let w = [0.0, -sn, c];
    for p in [[5.0, -2.5, 12.0], [8.0, -4.0, 15.0], [2.0, 1.0, 6.0]] {
        let (sg, vm, _) = s.field_at_point(p).unwrap();
        let m = [[sg[0], sg[3], sg[5]], [sg[3], sg[1], sg[4]], [sg[5], sg[4], sg[2]]];
        let sww: f64 = (0..3).map(|i| (0..3).map(|j| w[i] * m[i][j] * w[j]).sum::<f64>()).sum();
        assert!((sww + 2.5).abs() < 0.05, "sigma along the axis at {p:?}: {sww}");
        assert!((vm - 2.5).abs() < 0.08, "uniaxial at {p:?}: von Mises {vm}");
    }
}

const SIMPLY_SUPPORTED: &str = "(body b (shape (move (box 210 10 10) 100 0 0)))
(study ss (shape (shape-of b)) (elastic (E 70000MPa) (nu 0.3))
  (fix pin (- (len2 x (+ z 5)) 1) (pivot (at 0 0 -5) (axis 0 1 0)))
  (fix roller (- (len2 (- x 200) (+ z 5)) 1) (dofs z) (pivot (at 200 0 -5) (axis 0 1 0)))
  (load mid (force 0 0 -100N) (region (- (abs (- x 100)) 1))))";

#[test]
fn directions_without_a_length_are_refused_in_supports() {
    let load = |src: String| ink::load_str(&format!("(import \"std\")\n{src}"), "test", Path::new(ROOT)).err().map(|e| e.message);
    let named = "(body bar (shape (box 100 10 10)))\n(study pull (shape (shape-of bar)) (elastic (E 1000MPa) (nu 0))\n  (fix wall (face bar (normal 0 0 0) (depth 0.5))) (load pull (force 1000N 0 0) (region (- x 49))))";
    for (src, msg) in [
        (SIMPLY_SUPPORTED.replacen("(axis 0 1 0)", "(axis 0 0 0)", 1), "a direction must be nonzero"),
        (SIMPLY_SUPPORTED.replacen("(dofs z)", "(dofs z) (slide 0 0 0)", 1), "a direction must be nonzero"),
        (named.to_string(), "normal must be non-zero"),
    ] {
        assert!(load(src.clone()).is_some_and(|m| m.contains(msg)), "{src}: {:?}", load(src.clone()));
    }
}

#[test]
fn balanced_loads_leave_a_mechanism_at_rest() {
    let src = "(body l (shape (subtract (move (box 110 12 6) 45 0 0) (cylinder-z 3 20))))
(study s (shape (shape-of l)) (elastic (E 70000MPa) (nu 0.3))
  (fix pin (- (len2 x y) 4.5) (pivot (at 0 0 0) (axis 0 0 1)))
  (load pull (force 100N 0 0) (region (- 95 x)))
  (res 1))";
    let s = solve(src, "s", 1.0);
    let w = &s.report.warnings;
    assert!(w.len() == 1 && ["(0, 0, 1)", "(0, 0, -1)"].iter().any(|a| w[0].contains(&format!("turn about the axis along {a} through (0, 0, 0)"))), "{w:?}");
    let (_, vm, _) = s.field_at_point([50.0, 0.0, 0.0]).unwrap();
    assert!((vm - 100.0 / 72.0).abs() < 0.02 * 100.0 / 72.0, "stress {vm}");
    let u = s.value_at([50.0, 0.0, 0.0]).unwrap();
    assert!(u[1].abs() < 0.01 * u[0], "no turn: {u:?}");
}

#[test]
fn claims_on_simulated_fields_are_numerical() {
    let src = "(def bar (move (box 20 4 4) 10 0 0))
(study s (shape bar) (elastic (E 2000MPa) (nu 0.3)) (fix wall (- x 0.5)) (load tip (force 0 0 -10N) (region (- 19.5 x))) (res 1))
(def stress (study-field s von-mises))
(def graded (max bar (- stress 1e9)))
(require inside-box (subset graded (box 100 100 100)))
(require plain (subset bar (box 100 100 100)))";
    let d = doc(src);
    let measured = |n: &str| d.asserts.iter().find(|a| a.name == n).is_some_and(|a| d.inexact_inputs(&d.claim_roots(&a.claim), &[]).any());
    assert!(measured("inside-box") && !measured("plain"));
}

#[test]
fn a_result_holds_its_boundary_value_outside_its_grid() {
    let src = "(def bracket (max (box 80 20 6) (neg (move (cylinder-z 4 10) 10 0 0))))
(study bend (shape bracket) (elastic (E 2000MPa) (nu 0.35))
  (fix wall (+ x 39.5)) (load tip (force 0 0 -40N) (region (- 38 x))) (res 1))
(def dz (study-field bend displacement-z))";
    let (d, ctx) = doc_ctx(src);
    let t = tape(&d, "dz");
    let at = |p: [f64; 3]| ink::eval::eval_point(&t, &ctx, p);
    let (_, hi) = t.grids[0].corners();
    let edge = at([hi[0], 0.0, 0.0]);
    assert!(edge < -5.0, "the tip bends down: {edge}");
    for x in [hi[0] + 3.0, hi[0] + 20.0, hi[0] + 200.0] {
        assert_eq!(at([x, 0.0, 0.0]), edge, "at x = {x}, {} past the grid", x - hi[0]);
    }
}

#[test]
fn materials_come_from_the_ir_library() {
    let petg = ink::materials::lookup("petg").unwrap();
    assert_eq!((petg["E"].as_f64(), petg["nu"].as_f64(), petg["name"].as_str()), (Some(1500.0), Some(0.38), Some("petg")));
    assert_eq!(ink::materials::lookup("stainless-304").unwrap()["yield"].as_f64(), Some(210.0));
    for m in ["glass", "cast-iron", "tungsten-carbide", "borosilicate-glass", "polystyrene", "tpu"] {
        assert!(ink::materials::lookup(m).unwrap().get("yield").is_none(), "{m}");
    }
    assert!(ink::materials::lookup("glass").unwrap().get("tensile").is_none());
    assert_eq!(ink::materials::lookup("glass").unwrap()["bending"].as_f64(), Some(45.0));
    for (spelling, name) in [("PETG", "petg"), ("al6061", "aluminum-6061"), ("stainless_304", "stainless-304"), ("PP", "polypropylene")] {
        assert_eq!(ink::materials::instead(spelling), Some(name), "{spelling}");
    }
    // A family's name chooses no grade.
    for none in ["unobtainium", "aluminium", "Stainless Steel"] {
        assert_eq!(ink::materials::instead(none), None, "{none}");
    }
    // An accepted alias is the material itself, not a spelling to correct.
    assert_eq!(ink::materials::lookup("acetal").unwrap()["canonical-name"].as_str(), Some("pom-c-tecaform-ah-stock"));
    assert_eq!(ink::materials::names().len(), 45);
    assert_eq!(ink::materials::fluids(), ["water-liquid-20c-1bar", "air-unspecified-reference", "oil-unspecified-reference"]);
    assert_eq!(ink::materials::lookup("water").unwrap()["viscosity"].as_f64(), Some(0.00100160));
}

#[test]
fn fix_options_are_checked() {
    let study = |fix: &str| {
        format!(
            "(import \"std\")\n(body bar (shape (move (box 20 1 4) 10 0 0)))\n(study s (shape (shape-of bar)) (elastic (material petg))\n  \
             (fix base (- x 0.5))\n  {fix}\n  (load pull (force 1N 0 0) (region (- 19.5 x))) (res 0.5))"
        )
    };
    for (fix, msg) in [
        ("(fix drive (- 19.5 x) (dofs y) (value 0.5))", "unknown fix option 'value'"),
        ("(fix drive (- 19.5 x) (dofs y) (dofs x))", "dofs given twice"),
        ("(fix drive (- 19.5 x) (dofs normal y))", "stands alone"),
        ("(fix drive (- 19.5 x) (dofs))", "at least one"),
        ("(fix drive (- 19.5 x) y)", "must be a list"),
        ("(fix drive (- 19.5 x) (pivot (axis 0 0 1)))", "pivot needs (at x y z)"),
        ("(fix drive (- 19.5 x) (pivot (at 0 0)))", "at takes three numbers"),
        ("(fix drive (- 19.5 x) (pivot (at 0 0 0) (spin 1)))", "pivot takes (at x y z)"),
        ("(fix drive (- 19.5 x) (slide 0 0 0))", "nonzero"),
        ("(fix drive (- 19.5 x) (move 1 0))", "three displacements"),
        ("(fix drive (- 19.5 x) (move 0 0 1) (move 0 0 1))", "move given twice"),
        ("(fix drive (- 19.5 x) (move 0 0 (* 1mm/s t)))", "not t"),
        ("(fix drive (- 19.5 x) (dofs y) (move 0.1 0 0))", "along x, which the fix's (dofs ...) leave free"),
        ("(fix drive (- 19.5 x) (push-only 0 0 1))", "unknown fix option 'push-only'"),
    ] {
        let e = ink::load_str(&study(fix), "test", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{fix} loaded"));
        assert!(e.message.contains(msg) && e.line == 5 && e.hint.as_deref().is_some_and(|h| h.contains("(dofs x y z)")), "{fix}: {e:?}");
    }
    let s = try_solve(&study("(fix drive (- 19.5 x) (dofs y))"), "s", None).unwrap();
    let ux = s.value_at([19.75, 0.0, 0.0]).unwrap()[0];
    let e_modulus = ink::materials::lookup("petg").unwrap()["E"].as_f64().unwrap();
    assert!((ux / (19.5 / (e_modulus * 4.0)) - 1.0).abs() < 0.1, "ux {ux}");
    let e = try_solve(&study("(fix drive (- 19.5 x) (dofs y) (slide 1 0 0))"), "s", None).err().unwrap();
    assert!(e.message.contains("moves nothing the fix holds"), "{e:?}");
}

#[test]
fn every_solve_is_the_same_at_any_thread_count() {
    type Run = Box<dyn Fn() -> String + Send + Sync>;
    let mut cases: Vec<(&str, Vec<usize>, usize, Run)> = Vec::new();
    for (name, src, study, res) in [
        ("a prescribed move in a sliver", SLIVER_END, "s", 0.5),
        (
            "an elastic mechanism",
            "(body l (shape (subtract (move (box 22 4 2) 9 0 0) (cylinder-z 1 6))))
(study s (shape (shape-of l)) (elastic (E 70000MPa) (nu 0.3))
  (fix pin (- (len2 x y) 1.8) (pivot (at 0 0 0) (axis 0 0 1)))
  (load pull (force 10N 0 0) (region (- 18 x))))",
            "s",
            0.5,
        ),
        (
            "a modal solve",
            "(body b (shape (box 20 4 3)))
(study vib (shape (shape-of b)) (elastic (E 200000MPa) (nu 0.3) (density 7850kg/m3))
  (fix wall (+ x 9.5)) (modes 2))",
            "vib",
            0.4,
        ),
        (
            "transient heat",
            "(body b (shape (box 20 4 3)))
(study warm (shape (shape-of b)) (heat (k 20W/m/K) (density 1000kg/m3) (capacity 1000J/kg/K))
  (temperature hot (+ x 9.5) 100degC)
  (transient (duration 10s) (steps 5) (initial 20degC)))",
            "warm",
            0.25,
        ),
    ] {
        cases.push((
            name,
            vec![2, 4],
            1,
            Box::new(move || {
                let (mut d, ctx) = doc_ctx(src);
                let (setup, _, _) = ink::sim::study_setup(&mut d, &ctx, study, Some(res), 1e-9).unwrap();
                let mut s = ink::sim::solve(&setup, &ctx).unwrap();
                assert!(s.report.converged && s.report.failure.is_none(), "{:?}", s.report);
                s.report.setup_ms = 0.0;
                s.report.solve_ms = 0.0;
                if let Some(b) = &mut s.report.buckle {
                    b.ms = 0.0;
                }
                serde_json::to_string(&s).unwrap()
            }),
        ));
    }

    std::thread::scope(|scope| {
        let runs: Vec<_> = cases
            .iter()
            .map(|(name, threads, times, run)| {
                (
                    name,
                    scope.spawn(move || {
                        let at = |n| rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap().install(run);
                        let one = at(1);
                        for &n in threads {
                            for _ in 0..*times {
                                assert!(at(n) == one, "{name}: the answer differs with {n} threads");
                            }
                        }
                    }),
                )
            })
            .collect();
        let failed: Vec<_> = runs.into_iter().filter_map(|(name, r)| r.join().is_err().then_some(*name)).collect();
        assert!(failed.is_empty(), "differs with the thread count: {failed:?}");
    });
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn numerical_claims_cover_only_the_scope_their_methods_evaluate() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    use ink::view::ModelView;
    let src = "(def h (- 2 (/ t 1s))) (def plate (box 4 4 h))
        (body p (shape plate))
        (study bend (shape plate) (elastic (E 1000MPa) (nu 0))
          (fix wall (+ x 1.5)) (load tip (force 0 0 -1N) (region (- 1.5 x))) (res 1))
        (require metric (max-displacement bend < 1))
        (require thick (min-thickness plate > 1.5))
        (require fixed (min-thickness (box 4 4 2) > 1.5))";
    let d = doc(src);
    let ctx = d.ctx(&[], 0.0).unwrap();
    let mut v = ModelView::new(d, ctx);
    let opts = ClaimOptions { res: Some(0.5), ..Default::default() };
    let r = run_asserts(&mut v, None, false, opts).unwrap();
    assert!(!r.asserts.is_empty() && r.asserts.iter().all(|a| a.check.status == ink::claims::Status::Holds), "{r:?}");
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let r = run_asserts(&mut v, None, false, opts).unwrap();
    let a = &r.asserts;
    assert!(a[0].check.status == Status::Unknown && a[0].check.motion.as_ref().is_some_and(|m| m.between.is_some() || !m.motion.undecided.is_empty()), "{:?}", a[0]);
    assert!(a[1].check.status == Status::Fails && a[1].check.accuracy.is_none(), "{:?}", a[1]);
    assert!(a[2].check.status == Status::Holds && a[2].check.accuracy.is_none(), "{:?}", a[2]);
    assert!(r.asserts.iter().all(|a| a.check.motion.as_ref().is_none_or(|m| !m.bound)));
    v.set_motion(None).unwrap();
    let ctx = v.doc.ctx(&[], 1.0).unwrap();
    let mut v = ModelView::new(v.doc, ctx);
    let r = run_asserts(&mut v, None, false, opts).unwrap();
    assert!(r.asserts[1].check.status == Status::Fails && r.asserts[1].check.accuracy.is_none(), "{:?}", r.asserts[1]);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn an_extension_run_is_kept_by_the_scope_its_inputs_had() {
    use ink::view::ModelView;
    let study = |t: f64| {
        let d = doc("(def plate (box 4 4 (- 2 (/ t 1s))))
            (study bend (shape plate) (elastic (E 1000MPa) (nu 0))
              (fix wall (+ x 1.5)) (load tip (force 0 0 -1N) (region (- 1.5 x))) (res .5))
            (require stiff (max-displacement bend < .02))");
        let ctx = d.ctx(&[], t).unwrap();
        ModelView::new(d, ctx)
    };
    let sag = |v: &mut ModelView| v.outcome(None, "bend", Default::default()).unwrap().metric("max-displacement").unwrap().value.unwrap();
    let (zero, one) = (sag(&mut study(0.0)), sag(&mut study(1.0)));
    let mut v = study(0.0);
    assert_eq!(sag(&mut v), zero);
    v.set_moment(1.0).unwrap();
    assert_eq!(sag(&mut v), one);
    let mut v = study(0.0);
    v.ctx.t_span = Some((0.0, 1.0));
    let at = ink::eval::Ctx { t: 1.0, t_span: None, ..v.ctx.clone() };
    assert_eq!(v.at_point(at, |v| sag(v)), one);
    v.ctx.t_span = None;
    assert_eq!(sag(&mut v), zero);
    let mut v = study(0.0);
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let over = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
    let last = ink::claims::run_asserts(&mut study(0.875), None, false, Default::default()).unwrap();
    assert!(zero < 0.02 && one > 0.02 && over.asserts[0].check.status == last.asserts[0].check.status, "{zero} {one} {:?}", over.asserts[0].check);
}

#[test]
fn an_empty_clause_is_an_error_at_it() {
    let src = "(study s ())";
    let e = ink::load_str(&format!("(import \"std\")\n{src}"), "t", Path::new(ROOT)).err().unwrap_or_else(|| panic!("{src} loaded"));
    assert_eq!(e.line, 2, "{src}: {e:?}");
}

const CTX: Ctx = Ctx::new(0.0, Vec::new());

fn field(src: &str, name: &str) -> (ink::lang::Doc, ink::tape::Tape) {
    let d = doc(src);
    let t = tape(&d, name);
    (d, t)
}

#[test]
fn study_results_are_fields() {
    let src = "(body bar (shape (box 100 10 10)))
(study pull (shape (shape-of bar)) (elastic (E 1000MPa) (nu 0))
  (fix wall (+ x 49.5)) (load pull (force 1000N 0 0) (region (- 49 x))) (res 1))
(def vm (study-field pull von-mises))
(def u (study-field pull displacement))
(def thick (- (+ (abs y) 0) (* 0.1 vm)))";
    let (d, vm) = field(src, "vm");
    let mut v = vec![0.0; 2];
    eval_points(&vm, &CTX, &[[0.0, 0.0, 0.0], [20.0, 2.0, -3.0]], &mut v);
    assert!(v.iter().all(|s| (s - 10.0).abs() < 0.2), "stress {v:?}");
    let u = tape(&d, "u");
    eval_points(&u, &CTX, &[[0.0, 0.0, 0.0], [40.0, 0.0, 0.0]], &mut v);
    assert!((v[0] - 0.4975).abs() < 0.015 && (v[1] - 0.8975).abs() < 0.015, "u {v:?}");
    let t = tape(&d, "thick");
    let r = ink::eval::eval_interval(&t, &CTX, [ink::interval::I::new(-10.0, 10.0), ink::interval::I::new(1.0, 2.0), ink::interval::I::new(-1.0, 1.0)], None);
    let pts: Vec<[f64; 3]> = (0..1000).map(|i| [-10.0 + 0.02 * i as f64, 1.0 + (i % 7) as f64 / 6.0, -1.0 + (i % 11) as f64 / 5.0]).collect();
    let mut s = vec![0.0; pts.len()];
    eval_points(&t, &CTX, &pts, &mut s);
    assert!(s.iter().all(|v| r.lo <= *v && *v <= r.hi), "{r:?} does not enclose samples");
}

#[test]
fn extension_forms_go_to_their_packages() {
    use ink::sim::Study;
    let src = "(param w 10)
(body bar (shape (box 100 w 10)))
(study pull (shape (shape-of bar)) (elastic (E 1000MPa) (nu 0))
  (fix wall (+ x 49.5)) (load pull (force 1000N 0 0) (region (- 49 x))))";
    let d = doc(src);
    let kept: Vec<(&str, &str)> = d.ext.iter().map(|e| (e.package, e.head)).collect();
    assert_eq!(kept, [("sim", "study")]);
    assert_eq!(d.forms::<Study>().count(), 1);
    assert!(d.form::<Study>("pull").is_some() && d.form::<Study>("bar").is_none());
    let e = ink::load_str("(stduy x)", "test", Path::new(ROOT)).err().unwrap();
    assert!(e.hint.as_deref().is_some_and(|h| h.contains("'study'")), "{e:?}");
    let e = ink::load_str(&format!("(import \"std\")\n{src}\n(def temp (study-field pull temperature))"), "test", Path::new(ROOT)).err().unwrap();
    assert!(words(&e.message).contains(&"temperature") && words(&e.message).contains(&"pull") && e.hint.as_deref().is_some_and(|h| h.contains("von-mises")), "{e:?}");
    let bad = "(def b 1) (study s (shape (shape-of bar)) (res -1) (elastic (E 1000MPa) (nu 0)) (fix wall (+ x 49.5)))";
    let e = ink::load_str(&format!("(import \"std\")\n{src}\n{bad}"), "test", Path::new(ROOT)).err().unwrap();
    assert!(["res", "-1"].iter().all(|w| words(&e.message).contains(w)), "{bad}: {e:?}");
    static CORE: ink::lang::Registry = ink::lang::Registry::new(&[]);
    let e = Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "test", Path::new(ROOT), &[]).err().unwrap();
    assert!(words(&e.message).contains(&"study"), "{e:?}");
}

#[test]
fn a_study_metric_it_does_not_give_or_of_no_study_is_an_error() {
    let bar = "(import \"std\")\n(body bar (shape (box 100 10 10)))
(study pull (shape (shape-of bar)) (elastic (E 1000MPa) (nu 0)) (fix wall (+ x 49.5)) (load pull (force 1000N 0 0) (region (- 49 x))))";
    let e = ink::load_str(&format!("{bar}\n(require f (min-frequency pull > 5Hz))"), "test", Path::new(ROOT)).err().unwrap();
    assert!(e.message.contains("study 'pull' does not give 'min-frequency'"), "{e:?}");
    assert!(e.hint.as_deref().is_some_and(|h| h.contains("(modes n)") && h.contains("max-stress")), "{e:?}");
    let e = ink::load_str(&format!("{bar}\n(require stiff (compliance push < 1))"), "test", Path::new(ROOT)).err().unwrap();
    assert!(words(&e.message).contains(&"push"), "{e:?}");
}

#[test]
fn a_vibration_study_answers_only_for_frequency_even_with_a_load() {
    for load in ["", "(load tip (force 0 0 -1N) (region (- 5 x)))"] {
        let bar = format!(
            r#"(import "std")
            (study press (shape (box 12 4 4)) (elastic (material aluminum-6061)) (fix wall (+ x 5)) {load} (modes 2) (res 1))"#
        );
        let ask = |claim: &str| ink::load_str(&format!("{bar}\n(require r ({claim}))"), "test", Path::new(ROOT));
        ask("min-frequency press > 1Hz").unwrap();
        for claim in ["min-safety-factor press > 1.5", "max-displacement press < 2", "max-stress press < 20MPa", "max-temperature press < 30degC", "compliance press < 1"] {
            let e = ask(claim).err().unwrap();
            assert!(e.message.contains("study 'press' does not give") && e.hint.as_deref().unwrap().ends_with("gives min-frequency"), "{claim}: {e:?}");
        }
    }
}

#[test]
fn a_field_cannot_settle_a_claim_without_a_physical_response() {
    let elastic = "(elastic (material aluminum-6061)) (fix wall (+ x 5))";
    let modes = format!("{elastic} (modes 2)");
    for (physics, field) in [
        (elastic, "displacement"),
        ("(heat (k 167W/m/K)) (convection air (+ x 5) (coefficient 25W/m2/K) (ambient 25degC))", "temperature"),
        (&modes, "displacement"),
        (&modes, "von-mises"),
        (&modes, "displacement (mode 2)"),
    ] {
        let src = format!(
            "(study s (shape (box 12 4 4)) {physics} (res 1))
            (require small (subset (box 2 2 2) (- (study-field s {field}) 1000)))"
        );
        let c = &checks(&src)[0].1;
        assert_eq!(c.status, ink::claims::Status::Unknown, "{field}: {c:?}");
    }
}

#[test]
fn a_force_wholly_on_the_clamp_does_not_load_the_bar() {
    for (wall, force, res) in [(29., 10, 1.), (29., 900, 1.5), (29.5, 300, 1.), (29.5, 300, 1.25), (29.25, 300, 1.)] {
        let bar = format!("(study press (shape (box 60 6 6)) (elastic (material aluminum-6061)) (fix wall (+ x {wall})) (res {res})");
        let region = if wall == 29. { "(- (abs (+ x 29.5)) 0.5)" } else { "(+ x 29.5)" };
        let load = format!("(load push (force 0 0 -{force}N) (region {region}))");
        for tip in ["", "(load tip (force 0 0 -1N) (region (- 29 x)))"] {
            let src = format!("{bar} {load} {tip}) (require stiff (max-displacement press < 1))");
            let c = &checks(&src)[0].1;
            assert_eq!(c.status, ink::claims::Status::Unknown, "{src}: {c:?}");
            let why = measured(c).unwrap_err();
            assert!(why.contains("push") && why.contains("inside a fix"), "{why}");
        }
    }
}

#[test]
fn a_load_on_the_clamp_cannot_hide_failure_under_the_remaining_load() {
    let src = "(study press (shape (box 60 6 6)) (elastic (material aluminum-6061))
      (fix wall (+ x 29)) (load push (force 0 0 -900N) (region (+ x 29)))
      (load tip (force 0 0 -1N) (region (- 29 x))) (res 1)) (require stiff (max-displacement press < 0.00001))";
    let c = &checks(src)[0].1;
    assert_eq!(c.status, ink::claims::Status::Fails, "{c:?}");
    assert!(metric_evidence(c).0.warnings.iter().any(|w| w.contains("900 N") && w.contains("remaining loads")), "{c:?}");
}

#[test]
fn the_same_curved_region_cannot_both_hold_and_load_a_part() {
    let src = "(study press (shape (box 60 6 6)) (elastic (material aluminum-6061))
      (fix wall (- (len3 (+ x 29) y z) 1)) (load push (force 0 0 -300N) (region (- (len3 (+ x 29) y z) 1)))
      (res 1)) (require stiff (max-displacement press < 1))";
    let c = &checks(src)[0].1;
    assert_eq!(c.status, ink::claims::Status::Unknown, "{c:?}");
    assert!(measured(c).unwrap_err().contains("push"), "{c:?}");
}

#[test]
fn pressure_on_a_clamped_patch_is_not_a_load_on_the_free_part() {
    for wall in ["(+ x 29 (* 0.1 y))", "(- (len3 (+ x 29.5) y z) 1)"] {
        let src = format!(
            "(study press (shape (box 60 6 6)) (elastic (material aluminum-6061))
          (fix wall {wall}) (load push (pressure 1MPa) (region {wall})) (res 1)) (require stiff (max-displacement press < 1))"
        );
        let c = &checks(&src)[0].1;
        assert_eq!(c.status, ink::claims::Status::Unknown, "{c:?}");
        assert!(measured(c).unwrap_err().contains("push"), "{c:?}");
    }
}

#[test]
fn two_fixes_on_the_same_half_cell_leave_the_other_half_loaded() {
    let src = "(study press (shape (box 60 6 6)) (elastic (material aluminum-6061))
      (fix a (+ x 28.5)) (fix b (+ x 28.5)) (load push (force 0 0 -90kN) (region (- (abs (+ x 28.5)) 0.5)))
      (load tip (force 0 0 -1N) (region (- 29 x))) (res 1)) (require r (max-displacement press < 0.02))";
    let c = &checks(src)[0].1;
    assert_eq!(c.status, ink::claims::Status::Fails, "{c:?}");
    assert!(!metric_evidence(c).0.warnings.iter().any(|w| w.contains("100% of it lies inside")), "{c:?}");
}

#[test]
fn unloaded_studies_cannot_settle_a_requirement() {
    let bar = "(study press (shape (box 12 4 4)) (elastic (material aluminum-6061)) (fix wall (+ x 5)) (res 1)";
    for load in ["", "(load tip (force 0 0 0N) (region (- 5 x)))", "(load up (force 0 0 1N) (region (- 5 x))) (load down (force 0 0 -1N) (region (- 5 x)))"] {
        let src = format!(
            "{bar} {load})
            (require safe (min-safety-factor press > 2))
            (require stiff (max-displacement press < 1))
            (require stable (min-buckling-factor press > 3))
            (require stress (max-stress press < 10MPa))"
        );
        for (_, c) in checks(&src) {
            assert_eq!(c.status, ink::claims::Status::Unknown, "{c:?}");
            assert!(measured(&c).unwrap_err().contains("study press has no load"), "{c:?}");
        }
    }
}

#[test]
fn cooling_needs_heat_or_a_temperature_difference() {
    for source in ["", "(source chip (power 0W) (region (- 5 x)))", "(source a (power 1W) (region (- 5 x))) (source b (power -1W) (region (- 5 x)))"] {
        let src = format!(
            "(study cooling (shape (box 12 4 4)) (heat (k 167W/m/K))
            (convection air (+ x 5) (coefficient 25W/m2/K) (ambient 25degC)) {source} (res 1))
            (require cool (max-temperature cooling < 60degC))"
        );
        let c = &checks(&src)[0].1;
        assert_eq!(c.status, ink::claims::Status::Unknown, "{c:?}");
        assert!(measured(c).unwrap_err().contains("study cooling has no heat source"), "{c:?}");
    }
}

#[test]
fn a_study_uses_the_bodys_material() {
    let src = r#"(body bar (shape (box 12 4 4)) (attr material "pla"))
        (study press (shape (shape-of bar)) (elastic) (fix wall (+ x 5))
          (load tip (force 0 0 1N) (region (- 5 x))) (res 1))
        (require stiff (max-displacement press < 1))"#;
    let named = |m: &str| src.replace("(elastic)", &format!("(elastic (material {m}))"));
    let error = load(&named("aluminum-6061")).err().unwrap().message;
    assert_eq!(error, "study press says aluminum-6061, but bar says pla");
    assert_eq!(solve(src, "press", 1.0).u, solve(&named("pla"), "press", 1.0).u);
    let c = &checks(&src.replace(r#"(attr material "pla")"#, ""))[0].1;
    assert_eq!(c.status, ink::claims::Status::Unknown, "{c:?}");
    assert!(measured(c).unwrap_err().contains("study press has no material"), "{c:?}");
}

#[test]
fn a_written_stiffness_does_not_borrow_the_bodys_strength() {
    let src = r#"(body bar (shape (box 12 4 4)) (attr material "aluminum-6061"))
        (study press (shape (shape-of bar)) (elastic (E 2300MPa) (nu 0.36))
          (fix wall (+ x 5)) (load tip (force 0 0 10N) (region (- 5 x))))
        (require safe (min-safety-factor press > 1.5))"#;
    let error = load(src).err().expect("no yield strength");
    assert!(error.message.contains("does not give 'min-safety-factor'"));
    assert!(error.hint.unwrap().contains("must also state its strength"));
}

#[test]
fn a_study_can_name_the_alloy_but_not_change_it() {
    let src = r#"(body bar (shape (box 12 4 4)) (attr material "aluminum"))
        (study press (shape (shape-of bar)) (elastic (material aluminum-6061))
          (fix wall (+ x 5)) (load tip (force 0 0 10N) (region (- 5 x))))"#;
    let sol = solve(src, "press", 1.);
    assert!(sol.report.warnings.iter().any(|w| w.contains("without naming the alloy") && w.contains("aluminum-6061")));
    assert!(load(&src.replace("\"aluminum\"", "\"aluminum-7075\"")).err().unwrap().message.contains("7075"));
}

#[test]
fn study_needs_a_load_in_the_actual_case() {
    for (setup, load) in [
        ("(param p 0MPa)", "(load face (pressure p) (region (- 5 x)))"),
        ("(param d 0mm)", "(fix end (- 5 x) (move 0 0 d))"),
        ("", "(load a (pressure 1MPa) (region (- 5 x))) (load b (pressure -1MPa) (region (- 5 x)))"),
        ("", "(load a (force 0 0 1N) (region (- 5 x))) (load b (force 0 0 -1N) (region (* 2 (- 5 x))))"),
        (
            r#"(gravity 0 0 0) (body joint (shape (box 4 4 4)) (attr material "steel"))
            (assembly root (instance lever joint (at) (turn z 0))) (def r (nth (reaction root/lever) 1))"#,
            "(load tip (force 0 r 0) (region (- 5 x)))",
        ),
    ] {
        let src = format!(
            "{setup} (study s (shape (box 12 4 4)) (elastic (material aluminum-6061))
            (fix wall (+ x 5)) {load} (res 1)) (require stiff (max-displacement s < 1))"
        );
        let c = &checks(&src)[0].1;
        assert_eq!(c.status, ink::claims::Status::Unknown, "{src} {c:?}");
        assert!(measured(c).unwrap_err().contains("study s has no load"), "{c:?}");
    }
}

#[test]
fn a_heat_source_must_act_during_the_study() {
    for heat in [
        "(temperature cold (- 5 x) temp)",
        "(temperature cold (- 5 x) (select (- x 100) 25degC 40degC))",
        "(source a (power (* 1W (select (- t 5s) 1 0))) (region (- 5 x)))
         (source b (power (* -1W (select (- t 5s) 1 0))) (region (- 5 x)))
         (transient (duration 10s) (steps 10) (initial 25degC))",
        "(source chip (power (select (- t 100s) 0W 10W)) (region (- 5 x))) (transient (duration 10s) (steps 5) (initial 25degC))",
    ] {
        let src = format!(
            "(param temp 25degC) (study s (shape (box 12 4 4)) (heat (material aluminum-6061))
            (convection air (+ x 5) (coefficient 25W/m2/K) (ambient 25degC)) {heat} (res 1)) (require cool (max-temperature s < 60degC))"
        );
        let c = &checks(&src)[0].1;
        assert!(measured(c).unwrap_err().contains("study s has no heat source"), "{c:?}");
    }
}

#[test]
fn study_material_follows_the_shape() {
    let src = r#"(body a (shape (box-bounds 0 6 -2 2 -2 2)) (attr material "aluminum-6061"))
        (body b (shape (box-bounds 6 12 -2 2 -2 2)) (attr material "pla"))
        (assembly root (instance a a) (instance b b))
        (def part (shape-of b))
        (study s (shape (shape-of root)) (elastic (material aluminum-6061))
          (fix wall (- x 1)) (load tip (force 0 0 -10N) (region (- 11 x))) (res 1))"#;
    for shape in ["(shape-of root)", "part"] {
        let err = load(&src.replace("(shape-of root)", shape)).err().expect("material conflict");
        assert!(err.message.contains("aluminum-6061") && err.message.contains("pla"), "{err:?}");
    }
    let implicit = src.replace("(material aluminum-6061)", "");
    assert!(solve_err(&implicit, None).contains("by-body"));
    assert!(solve_err(&implicit.replace("pla", "unobtainium"), None).contains("unobtainium"));
    assert!(solve_err(&implicit.replace(r#"(attr material "pla")"#, ""), None).contains("study s has no material"));
    solve(&implicit.replace("pla", "aluminum-6061"), "s", 1.);
}
