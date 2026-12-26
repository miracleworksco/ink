//! Force and moment balances, including offset joints, skipped samples and
//! overflowing sums. Each reaction and its error band must use the same origin.

use crate::REGISTRY;
use ink_claims::{Claims, Design, Tool, about};
use ink_effort::Effort;
use ink_lang::view::ModelView;
use std::path::Path;

#[track_caller]
fn balanced(name: &str, src: &str) -> (usize, usize) {
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&file, src).unwrap();
    let view = ModelView::load_in(&REGISTRY, &file, &[], 0.0).unwrap_or_else(|e| panic!("{name} failed to load with {}", e.message));
    let view = std::cell::RefCell::new(view);
    let effort = Effort::new(&view, "root").unwrap();
    assert!(effort.books().is_empty(), "no books before the run");
    assert!(!effort.steps().is_empty(), "the run");
    assert_eq!(effort.books(), Vec::<String>::new());
    let (forces, moments) = effort.balanced();
    assert!(effort.books().is_empty());
    assert_eq!(effort.balanced(), (2 * forces, 2 * moments));
    (forces, moments)
}

#[test]
fn a_keyed_rotor_spun_up_off_the_origin_balances_its_books() {
    // A steel rotor, 30 mm across, its 4 mm keyway taking its centre a little off its axis (a NEO's: 0.139 mm).
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body rotor (shape (subtract (cylinder-z 15 60) (move (box 4 4 60) 0 14.5 0))) (attr density 7.85g/cm3))
        (assembly (spin (a 0)) (instance r rotor (at (move 300 200 0)) (turn z a) (effort-limits -4000N*mm 4000N*mm)))
        (assembly root (instance s (spin (* 9000deg/s2 t t))))"#;
    let (forces, moments) = balanced("keyed-rotor-books.ink", src);
    assert!(forces > 0 && moments > 0, "books balanced: {forces} forces, {moments} moments");
}

/// A 1 kg slider on a prismatic joint 1 m off the world's x-axis, driven as x = 1000 t^4 mm.
/// About the world origin, a central-diff dL/dt (stride 2h) leaves an error of order (2h)^2 L''' scaled
/// by the 1 m arm, while m a (stride h) is nearly exact: subtracting them past the stencil leaked about
/// 1.6e-4 N mm of false torque at t = 0.5 s, past the ~1e-6 N mm tolerance. Taking each stencil about the
/// joint origin from the start puts the body on the axis, so L (and its derivative) are zero exactly.
#[test]
fn a_translated_slider_balances_its_moments_about_the_joint_origin() {
    // Position in mm, t in s, so (t/1s)^4 is dimensionless; the result wears the leading 1000 mm.
    // The slider's box is sized so 1 kg lands at a steel-plausible density (~1 g/cm^3 bounds check).
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body slider (shape (box 200 100 50)) (attr mass 1000g))
        (assembly (glide (pos 0)) (instance c slider (at (move 0 1000 0)) (slide x pos) (effort-limits -100N 100N)))
        (assembly root (instance g (glide (* 1000mm (square (/ t 1s)) (square (/ t 1s))))))"#;
    let (forces, moments) = balanced("translated-slider-books.ink", src);
    assert!(forces > 0 && moments > 0, "books balanced: {forces} forces, {moments} moments");
}

/// The 1 N tip load acts 150 mm from the joint. With a single load, shifting
/// the total moment to the joint gives the same result as using its lever arm.
#[test]
fn an_offset_arm_with_a_tip_load_balances_its_moment_books() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body link (shape (box 300 20 20)) (attr density 2.7g/cm3) (frame tip (at (move 150 0 0))))
        (assembly (arm (a 0)) (instance link link (at (move 0 1000 0)) (turn z a) (effort-limits -5000N*mm 5000N*mm)))
        (assembly root (instance a (arm 0)))
        (load weight root/a/link (force 0 0 -1N) (at (frame-of root/a/link tip)))"#;
    let (_, moments) = balanced("offset-arm-tip-load-books.ink", src);
    assert!(moments > 0, "books balanced: moments {moments}");
}

/// A lossy belt-drive placed far from the world's origin: its efficiency puts a paired friction with a
/// nonzero force at each pulley. `fr.moment` is summed about the world origin, so the rest of the books'
/// terms (all about the joint origin) leave an `about × fr.force` false moment at every offset joint
/// unless the sum shifts it. Drag on the output makes the friction big enough to show past the band.
#[test]
fn an_offset_lossy_belt_balances_its_moment_books() {
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 0.01s)
        (body shaft (shape (cylinder-z 6 20)) (attr density 7.85g/cm3) (attr spin-inertia 1000g*mm2))
        (assembly (drive (q 0))
          (instance a shaft (at (move 500 300 0)) (turn z q) (effort-limits -10000N*mm 10000N*mm))
          (instance b shaft (at (move 600 300 0)) (turn z q))
          (relate a b (belt-drive 6 6 50N 0.5)))
        (assembly root (instance d (drive (* 3600deg/s t))))
        (load drag root/d/b (torque 0 0 -100N*mm))"#;
    let (_, moments) = balanced("offset-lossy-belt-books.ink", src);
    assert!(moments > 0, "books balanced: moments {moments}");
}

/// The load acts on the rigid subassembly. Its force must be included wherever
/// its moment is, even though the carried bodies have longer paths.
#[test]
fn an_offset_joint_with_a_subassembly_load_balances_its_force_books() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body arm (shape (box 300 20 20)) (attr density 2.7g/cm3))
        (body tip (shape (sphere 10)) (attr density 7.8g/cm3))
        (assembly link (instance a arm) (instance t tip (at (move 150 0 0))))
        (assembly (swing (q 0)) (instance l link (at (move 0 1000 0)) (turn z q) (effort-limits -5000N*mm 5000N*mm)))
        (assembly root (instance s (swing 0)))
        (load subassembly root/s/l (force 0 0 -1N))"#;
    let (forces, _) = balanced("offset-arm-subassembly-books.ink", src);
    assert!(forces > 0, "books balanced: forces {forces}");
}

fn joint_view(name: &str, assembly: &str, t: f64) -> ModelView {
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.ink"));
    std::fs::write(&file, format!("(import \"std\") (gravity 0 0 0)\n{assembly}")).unwrap();
    ModelView::load_in(&REGISTRY, &file, &[], t).unwrap_or_else(|e| panic!("{}", e.message))
}

fn joint_books(name: &str, assembly: &str, t: f64) -> (usize, usize) {
    let view = std::cell::RefCell::new(joint_view(name, assembly, t));
    let effort = Effort::new(&view, "root").unwrap();
    let moment = effort.at(0).expect("the first instant");
    let joint = &effort.loaded()[0].0;
    let design = Design::default();
    let mut claims = Claims::new(&design, &[]);
    let solved = ["force", "torque"].into_iter().find_map(|what| moment.ask(&about(what, joint), &mut claims)).unwrap();
    assert!(solved.value.is_some(), "{name}: {solved:?}");
    assert_eq!(effort.books(), Vec::<String>::new(), "{name}");
    effort.balanced()
}

fn check_joint_at(name: &str, assembly: &str, t: f64) {
    assert_eq!(joint_books(name, assembly, t), (1, 1), "the joint at t = {t}");
}

#[test]
fn swerve_ballast_accelerating_above_its_slide_balances_just_after_startup() {
    // At 0.27 ms the ballast needs 3 N along x, 200 mm above the slide (600 N mm about y).
    // The former nested differences reached 0.3 ms back, into the standstill.
    check_joint_at(
        "ballast-startup",
        r#"(body ballast (shape (move (box 100 100 100) 0 0 200)) (attr mass 1kg))
        (assembly (corner (x 0)) (instance m ballast (at) (slide x x) (effort-limits -100N 100N)))
        (assembly root (instance c (corner (trapezoid-position t 3000mm/s2 3000mm/s 5000mm))))"#,
        0.00027,
    );
}

#[test]
fn swerve_idler_accelerating_at_high_speed_balances_its_axial_moment() {
    // A centred symmetric idler needs the same Izz * alpha at every speed.
    check_joint_at(
        "idler-spin",
        r#"(body gear (shape (cylinder-z 25 8)) (attr mass 100g))
        (assembly (train (a 0)) (instance idler gear (at) (turn z a) (effort-limits -1000N*mm 1000N*mm)))
        (assembly root (instance m (train (* 30000deg/s2 t t))))"#,
        1.0,
    );
}

fn idler(angle: &str) -> String {
    format!(
        "(body gear (shape (cylinder-z 25 8)) (attr mass 100g))
         (assembly (train (a 0)) (instance idler gear (at) (turn z a) (effort-limits -1000N*mm 1000N*mm)))
         (assembly root (instance m (train {angle})))"
    )
}

fn slider(position: &str, offset: f64) -> String {
    format!(
        "(body mass (shape (box 100 100 100)) (attr mass 1kg))
         (assembly load (instance ballast mass (at (move 0 0 {offset}))))
         (assembly (guide (q 0)) (instance carriage load (at) (slide x q) (effort-limits -100N 100N)))
         (assembly root (instance g (guide {position})))"
    )
}

#[test]
fn a_slider_moving_between_stationary_samples_is_skipped() {
    // All five sampled velocities vanish, but the half-step displacement is 0.00002 mm.
    let position = "(* 0.00001mm (- 1 (cos (* 360deg (/ t 0.0001s)))))";
    assert_eq!(joint_books("undersampled-slider", &slider(position, 0.0), 0.0), (0, 0));
}

#[test]
fn a_pose_jump_with_zero_branch_velocities_is_skipped() {
    assert_eq!(joint_books("angle-jump", &idler("(select t 0deg 90deg)"), 0.0), (0, 0));
    assert_eq!(joint_books("position-jump", &slider("(select t 0mm 100mm)", 0.0), 0.0), (0, 0));
}

#[test]
fn a_pose_jump_on_a_fast_spinning_idler_is_skipped() {
    let spin = "(* 55000rad/s t)";
    assert_eq!(joint_books("steady-fast-idler", &idler(spin), 0.0), (1, 1));
    assert_eq!(joint_books("steady-fast-idler-30deg", &idler(&format!("(+ 30deg {spin})")), 0.0), (1, 1));
    let jump = format!("(+ {spin} (select t 0deg 90deg))");
    assert_eq!(joint_books("spinning-angle-jump", &idler(&jump), 0.0), (0, 0));
    // A much smaller jump and its return both fall between successive momentum samples.
    let pulse = format!("(+ {spin} (select (- t 0.00001s) 0deg (select (- t 0.00002s) 0.000001deg 0deg)))");
    assert_eq!(joint_books("spinning-angle-pulse", &idler(&pulse), 0.0), (0, 0));
}

#[test]
fn a_fast_spin_does_not_hide_an_undersampled_perpendicular_wobble() {
    let rates = |name, spin, tilt| {
        let src = format!(
            "(body ball (shape (sphere 25)) (attr mass 100g))
             (assembly (rotor (w 0)) (instance ball ball (at) (turn x w)))
             (assembly (drive (a 0) (w 0)) (instance rotor (rotor w) (at) (turn z a)))
             (assembly root (instance m (drive (* {spin}rad/s t) {tilt})))"
        );
        let mut view = joint_view(name, &src, 0.0);
        let run = ink_dynamics::read_kinematic(&mut view, "root", None).unwrap();
        let r = run.model.reactions.iter().position(|r| r.path == "root/m/rotor").unwrap();
        run.model.carried_momentum_rates(r, 0.0, [0.0; 3], None)
    };
    // A steady world-Z spin with a tilted body frame resolves even beyond a full turn per half-step.
    assert!(rates("steady-tilted-sphere", 150000, "30deg")[1].is_some());
    // All five angular momenta agree, but the ball tilts 0.002 rad at the half-steps.
    // At t = 0 its transverse torque is (2/5) m r² times the wobble acceleration, about 98,700 N mm.
    let wobble = "(* 0.001rad (- 1 (cos (* 360deg (/ t 0.0001s)))))";
    assert_eq!(rates("spinning-wobble", 55000, wobble), [None; 2]);
}

#[test]
fn matching_one_sided_secants_must_also_agree_at_half_the_step() {
    let phase = "(/ t 0.0001s)";
    // At zero the full-step slopes agree, but read sin(1) times the true acceleration.
    let cosine = format!("(* 0.00001rad (- 1 (cos (* 1rad {phase}))))");
    // All three full-step velocities vanish, while the half-step slope reads 3/4 of the true acceleration.
    let quartic = format!("(* 0.00001rad (- (* 0.5 (square {phase})) (* 0.25 (square (square {phase})))))");
    for (name, angle) in [("cosine", cosine), ("quartic", quartic)] {
        assert_eq!(joint_books(name, &idler(&angle), 0.0), (1, 0));
    }
}

#[test]
fn an_interior_acceleration_kink_is_skipped_and_span_ends_use_only_the_inside() {
    let angle = "(* (select t 500rad 510rad) (square (/ t 1s)))";
    assert_eq!(joint_books("acceleration-join", &idler(angle), 0.0), (1, 0));

    // Both endpoints belong to the quadratic branch; immediately outside either endpoint the pose jumps.
    let bounded = "(select t 90deg (select (- 0.01s t) 90deg (* 510rad (square (/ t 1s)))))";
    let span = Some((0.0, 0.01));
    let mut view = joint_view("inside-span", &format!("(t-span 0 0.01s)\n{}", idler(bounded)), 0.0);
    let run = ink_dynamics::read_kinematic(&mut view, "root", span).unwrap();
    let r = run.model.reactions.iter().position(|r| r.path == "root/m/idler").unwrap();
    for t in [0.0, 0.01] {
        let [Some(_), Some(torque)] = run.model.carried_momentum_rates(r, t, [0.0; 3], span) else { panic!("endpoint {t} skipped") };
        let held = run.model.at(t).reactions[r].moment[2];
        assert!(held > 0.0 && (torque[2] - held).abs() < 1e-6, "endpoint {t}: {} vs {held}", torque[2]);
    }
}

#[test]
fn a_trapezoid_stopping_at_the_span_end_skips_the_acceleration_jump() {
    // Braking at 1 m/s² until 3 s, then stopped. The endpoint velocity agrees on both branches.
    let motion = slider("(trapezoid-position t 1m/s2 1m/s 2m)", 200.0);
    let span = Some((0.0, 3.0));
    let mut view = joint_view("trapezoid-stop", &format!("(t-span 0 3s)\n{motion}"), 0.0);
    let run = ink_dynamics::read_kinematic(&mut view, "root", span).unwrap();
    let r = run.model.reactions.iter().position(|r| r.path == "root/g/carriage").unwrap();
    let rates = |t| run.model.carried_momentum_rates(r, t, [0.0; 3], span);
    let [Some(force), Some(moment)] = rates(2.99) else { panic!("braking skipped") };
    assert!((force[0] + 1.0).abs() < 1e-6 && (moment[1] + 200.0).abs() < 1e-6);
    assert_eq!(rates(3.0), [None; 2]);
}

#[test]
fn a_fast_slider_scales_its_momentum_before_the_cross_product() {
    let src = slider("(* 1e306mm/s t)", 200.0);
    check_joint_at("fast-slider", &src, 0.0);
    let mut view = joint_view("scaled-momentum", &src, 0.0);
    let run = ink_dynamics::read_kinematic(&mut view, "root", None).unwrap();
    let r = run.model.reactions.iter().position(|r| r.path.ends_with("/carriage")).unwrap();
    let p = run.model.carried_momentum(r, 0.0, [0.0; 3]).unwrap();
    assert!((p[1] / 2e305 - 1.0).abs() < 1e-12, "{p:?}");
    // At a longer arm even the converted angular momentum overflows. Only the force check is finite.
    assert_eq!(joint_books("nonfinite-momentum", &slider("(* 1e306mm/s t)", 1e6), 0.0), (1, 0));
}

#[test]
fn a_nonfinite_load_sum_is_never_counted_as_checked() {
    let moving = slider("(* 1mm/s t)", 0.0);
    let loaded = |load: &str| format!("{moving}\n(load a root/g/carriage/ballast {load})\n(load b root/g/carriage/ballast {load})");
    // Each load and each sampled momentum is finite, but the transverse force sum overflows.
    let (forces, _) = joint_books("nonfinite-force-sum", &loaded("(force 0 1e308N 0)"), 0.0);
    assert_eq!(forces, 0);
    // With pure applied torques, the force balance still runs.
    assert_eq!(joint_books("nonfinite-moment-sum", &loaded("(torque 0 0 1e308N*mm)"), 0.0), (1, 0));
}
