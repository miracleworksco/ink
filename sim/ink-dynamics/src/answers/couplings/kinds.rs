use super::super::{READ, claims_at_moment, model, near, reacting, turned, values_at};
use super::{COUPLED_SCREW, frictions_do_their_loss};
use ink_lang::claims::Status;

#[test]
fn a_belt_drives_pull_on_its_shafts_by_hand() {
    let src = |t0: &str, drag: f64, eff: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (import "../tests/fixtures/dynamics/bearing.ink" as brg)
            (body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
            (body disc (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
            (body shaft (shape (move (cylinder-z 4 120) 0 0 60)) (attr density 7.85g/cm3))
            (assembly (motor (a 0))
              (instance rotor rotor (at) (turn z a) (effort-limits -4000N*mm 4000N*mm))
              (instance pulley disc (at (move 0 0 110) (frame-of rotor))))
            (assembly spindle (instance shaft shaft) (instance pulley disc (at (move 0 0 110))))
            (assembly (drive (a 0))
              (instance m (motor a))
              (instance b1 brg.bearing (at (move 100 0 10)))
              (instance b2 brg.bearing (at (move 100 0 70)))
              (instance s spindle (at (move 100 0 0)) (turn z a))
              (relate m/pulley s/pulley (belt-drive 10 10 {t0} {eff})))
            (assembly root (instance d (drive (* 360 (/ t 1s)))))
            (load drag root/d/s (torque 0 0 {}N*mm))
            (def sh (reaction root/d/s (by root/d/b1 root/d/b2)))
            (def m (reaction root/d/m/rotor (at)))
            (def spans (tension root/d/m/pulley root/d/s/pulley))
            (require b1 (value (nth (nth sh 0) 0) > -1e9N))
            (require b2 (value (nth (nth sh 1) 0) > -1e9N))
            (require across (value (abs (nth (nth sh 1) 1)) > -1e9N))
            (require motor-pull (value (nth m 0) > -1e9N))
            (require motor-torque (value (nth m 5) > -1e9N*mm))
            (require tight (value (max (nth spans 0) (nth spans 1)) > -1e9N))
            (require slack (value (min (nth spans 0) (nth spans 1)) > -1e9N))"#,
            -drag
        )
    };
    let check = |t0: &str, drag: f64, tight: f64, slack: f64| {
        let of = values_at(&src(t0, drag, "0.9"), 0.25);
        let pull = tight + slack;
        near(of("tight"), tight, 1e-9, "the tight span's tension");
        near(of("slack"), slack, 1e-9, "the slack span's");
        near(of("b2"), pull * 100.0 / 60.0, 1e-9, "the far bearing");
        near(of("b1"), pull - pull * 100.0 / 60.0, 1e-9, "the near bearing");
        let couple = drag * (1.0 / 0.9 - 1.0) / 100.0;
        near(of("across"), couple * 100.0 / 60.0, 1e-9, "across the belt's line: the loss's couple");
        near(of("motor-pull"), -pull, 1e-9, "the motor's shaft holds the belt's pull");
        near(of("motor-torque"), drag / 0.9, 1e-9, "the motor's joint passes the drag over the efficiency");
    };
    check("100N", 1000.0, 150.0, 50.0);
    check("(held 100N)", 1000.0, 200.0, 100.0);
    check("100N", 3000.0, 300.0, 0.0);
    frictions_do_their_loss(&src("100N", 1000.0, "0.9"), 0.25);
    let c = claims_at_moment(&src("100N", 1000.0, "0.9"), 0.25);
    let effort = c.iter().find(|x| x.0 == "effort-limits:root/d/m/rotor").unwrap();
    near(4000.0 - effort.3, 1000.0 / 0.9, READ * (1000.0 / 0.9), "the effort, the drag over the belt's efficiency");
    let c = claims_at_moment(&src("100N", 1000.0, ""), 0.25);
    let effort = c.iter().find(|x| x.0 == "effort-limits:root/d/m/rotor").unwrap();
    assert!(effort.1 == Status::Unknown && effort.2.contains("gives no efficiency, so its loss is unknown"), "{effort:?}");
    assert!(c.iter().filter(|x| x.0 != effort.0).all(|x| x.1 == Status::Unknown && x.2.contains("gives no efficiency")), "{c:?}");
}

/// By hand (AGMA, ISO 6336): Ft = 2000 / 40 = 50 N, Fr = Ft tan 20 = 18.1985 N, shared 3 : 1 by the bearings;
/// the frame holds 1000 (1 / 0.98 - 1) = 20.408 N mm as a couple across the shafts 60 mm apart.
#[test]
fn a_spur_gear_pairs_bearings_by_hand() {
    let src_on = |drag: f64, pinion: &str, wheel: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (import "../tests/fixtures/dynamics/bearing.ink" as brg)
            (fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
            (body pinion (shape {pinion}) (attr density 7.85g/cm3))
            (body wheel (shape {wheel}) (attr density 7.85g/cm3))
            (body shaft (shape (move (cylinder-z 4 80) 0 0 40)) (attr density 7.85g/cm3))
            (assembly spindle (instance shaft shaft) (instance wheel wheel (at (move 0 0 25))))
            (assembly (pair (a 0))
              (instance p pinion (at (move 0 0 25)) (turn z a) (effort-limits -2000N*mm 2000N*mm))
              (instance b1 brg.bearing (at (move 60 0 10)))
              (instance b2 brg.bearing (at (move 60 0 70)))
              (instance s spindle (at (move 60 0 0)) (turn z (mesh-turn 20 40 0 a)))
              (relate p s/wheel (gear-mesh 20 40 2 20 0 0.98)))
            (assembly root (instance g (pair (* -360 (/ t 1s)))))
            (load drag root/g/s (torque 0 0 {drag}N*mm))
            (def sh (reaction root/g/s (by root/g/b1 root/g/b2)))
            (require b1x (value (nth (nth sh 0) 0) > -1e9N))
            (require b1y (value (nth (nth sh 0) 1) > -1e9N))
            (require b2x (value (nth (nth sh 1) 0) > -1e9N))
            (require b2y (value (nth (nth sh 1) 1) > -1e9N))
            (require tooth (value (max (nth (tension root/g/p root/g/s/wheel) 0) (nth (tension root/g/p root/g/s/wheel) 1)) > -1e9N))
            (require idle (value (min (nth (tension root/g/p root/g/s/wheel) 0) (nth (tension root/g/p root/g/s/wheel) 1)) > -1e9N))"#
        )
    };
    let src = |drag: f64| src_on(drag, "(gear 20)", "(gear 40)");
    let (ft, fr) = (50.0, 50.0 * 20f64.to_radians().tan());
    let of = values_at(&src(-2000.0), 0.25);
    let split = 50.0 * 0.25 / 60.0;
    near(of("b1x") + of("b2x"), -fr, 1e-9, "the separating force, carried by the bearings");
    let ft = ft + 1000.0 * (1.0 / 0.98 - 1.0) / 60.0;
    near(of("b1y") + of("b2y"), ft, 1e-9, "the tangential force, and the loss's couple");
    near(of("b1x"), -0.75 * fr, split, "the near bearing's share of the separating force");
    near(of("b2x"), -0.25 * fr, split, "the far bearing's");
    near(of("b1y"), 0.75 * ft, split, "the near bearing's share of the tangential force");
    near(of("b2y"), 0.25 * ft, split, "the far bearing's");
    let stacked = values_at(&src_on(-2000.0, "(min (gear 20) (move (gear 30) 0 0 10))", "(gear 40)"), 0.25);
    near(stacked("b1y"), 0.75 * ft, split, "a compound pinion: the near bearing's share, at its 20-tooth stage's face");
    near(stacked("b2y"), 0.25 * ft, split, "the far bearing's");
    let hub = "(min (gear 20) (move (subtract (cylinder-z 17.2 20) (cylinder-z 4 30)) 0 0 15))";
    let hubbed = values_at(&src_on(-2000.0, hub, "(move (subtract (extrude-z (involute-gear-2d 40 2 20 0) -10 10) (cylinder-z 4 30)) 0 0 5)"), 0.25);
    near(hubbed("b1y"), 0.75 * ft, split, "a hubbed pinion under a wider wheel: the near bearing's share, at its teeth");
    near(hubbed("b2y"), 0.25 * ft, split, "the far bearing's");
    near(of("tooth"), 50.0 / 20f64.to_radians().cos(), 1e-9, "the tooth force along the line of action: what the wheel needs");
    near(of("idle"), 0.0, 1e-9, "the idle flank");
    let effort = |drag: f64| {
        let c = claims_at_moment(&src(drag), 0.25);
        let e = c.into_iter().find(|x| x.0 == "effort-limits:root/g/p").unwrap();
        if e.3 < 2000.0 { 2000.0 - e.3 } else { e.3 - 2000.0 }
    };
    near(effort(-2000.0).abs(), 1000.0 / 0.98, READ * (1000.0 / 0.98), "driving: the ideal 1000 N mm over the efficiency");
    near(effort(2000.0).abs(), 1000.0 * 0.98, READ * (1000.0 * 0.98), "driven back: the ideal times it");
    frictions_do_their_loss(&src(-2000.0), 0.25);
    frictions_do_their_loss(&src(2000.0), 0.25);
}

/// By hand (AGMA 2003): Rm = 1.5 x 45 / (2 sin 71.565) - 5 = 30.5756, Ft = 2000 / (Rm sin 71.565) = 68.9499 N,
/// radial Ft tan 20 cos d and axial Ft tan 20 sin d (d the pitch angle): the pinion's 23.8079 and 7.9360.
#[test]
fn a_bevel_pairs_forces_by_hand() {
    let pair = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (fn bevel (n d) (max (straight-bevel-gear n 1.5 20 0 (rad->deg d) 25.576 35.576) (- (len3 x y z) 40)))
        (body pinion (shape (bevel 15 (atan2 15 45))) (attr density 7.85g/cm3))
        (body wheel (shape (bevel 45 (atan2 45 15))) (attr density 7.85g/cm3))
        (assembly (pair (a 0))
          (instance p pinion (at) (turn z a) (effort-limits -2000N*mm 2000N*mm))
          (instance w wheel (at (rot-y 90)) (turn z (/ (* -15 a) 45)))
          (relate p w (bevel-mesh 15 45 1.5 10 20 0 0.98)))
        (assembly root (instance g (pair (* 360 (/ t 1s)))))
        (load drag root/g/w (torque -2000N*mm 0 0))"#;
    let of = values_at(
        &format!(
            r#"{pair}
            (require tooth (value (max (nth (tension root/g/p root/g/w) 0) (nth (tension root/g/p root/g/w) 1)) > -1e9N))
            (require idle (value (min (nth (tension root/g/p root/g/w) 0) (nth (tension root/g/p root/g/w) 1)) > -1e9N))
            (def rp (reaction root/g/p))
            (def rw (reaction root/g/w))
            (require px (value (nth rp 0) > -1e9N)) (require py (value (nth rp 1) > -1e9N)) (require pz (value (nth rp 2) > -1e9N))
            (require wx (value (nth rw 0) > -1e9N)) (require wz (value (nth rw 2) > -1e9N))"#
        ),
        0.0,
    );
    let (dp, dw) = (15f64.atan2(45.0), 45f64.atan2(15.0));
    let rm = 1.5 * 45.0 / (2.0 * dw.sin()) - 5.0;
    let ft = 2000.0 / (rm * dw.sin());
    let fr = ft * 20f64.to_radians().tan();
    let (ft, fr) = (0.98 * ft, 0.98 * fr);
    near(of("tooth"), ft / 20f64.to_radians().cos(), 1e-9, "the tooth force along the line of action");
    near(of("idle"), 0.0, 1e-9, "the idle flank");
    near(of("py"), ft, 2e-5, "the pinion's tangential force");
    near(of("px"), -fr * dp.cos(), 2e-5, "the pinion's radial force, from the wheel");
    near(of("pz"), fr * dp.sin(), 2e-5, "the pinion's axial force, away from its apex");
    near(of("wx"), fr * dw.cos(), 2e-5, "the wheel's radial force (its frame's x is the world's -z)");
    near(of("wz"), fr * dw.sin(), 2e-5, "the wheel's axial force, away from its apex");
    let e = claims_at_moment(pair, 0.25).into_iter().find(|x| x.0 == "effort-limits:root/g/p").unwrap();
    near(2000.0 - e.3, 2000.0 / 3.0 * 0.98, READ * (2000.0 / 3.0 * 0.98), "driven back: the ideal 666.667 N mm times the efficiency");
    frictions_do_their_loss(pair, 0.25);
}

/// By hand: the rack slides steadily under a 400 N load, so its teeth carry 400 N along it whichever way power passes,
/// parting the pair by 400 tan 20 = 145.588 N. Driving the pinion, its motor holds back 400 x 10 x 0.98 = 3920 N mm;
/// driven, it takes 4000 / 0.98.
#[test]
fn a_rack_and_pinions_force_by_hand() {
    let src = |dir: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body pinion (shape (subtract (extrude-z (involute-gear-2d 20 1 20 0) -4 4) (cylinder-z 2 20))) (attr density 7.85g/cm3))
            (body rack (shape (max (extrude-z (involute-rack-2d 1 20 0) -4 4) (slab-x -60 60) (- -4 y))) (attr density 7.85g/cm3))
            (assembly (pair (a 0))
              (instance p pinion (at (move 0 10 0)) (turn z a) (effort-limits -9000N*mm 9000N*mm))
              (instance r rack (at) (slide x (* {dir} (/ (* pi 20) 360) a)))
              (relate p r (rack-mesh 20 1 20 0 0.98)))
            (assembly root (instance g (pair (* 90 (/ t 1s)))))
            (load drag root/g/r (force 400N 0 0))
            (require tooth (value (max (nth (tension root/g/p root/g/r) 0) (nth (tension root/g/p root/g/r) 1)) > -1e9N))
            (def rp (reaction root/g/p))
            (require px (value (nth rp 0) > -1e9N)) (require py (value (nth rp 1) > -1e9N))"#
        )
    };
    let of = values_at(&src("1"), 0.0);
    near(of("tooth"), 400.0 / 20f64.to_radians().cos(), 1e-9, "the tooth force along the line of action");
    near(of("px"), -400.0, 1e-9, "the pinion's force along the rack: the tooth's");
    near(of("py"), -400.0 * 20f64.to_radians().tan(), 1e-9, "the parting force, the pinion held from the rack");
    let driven = values_at(&src("1").replace("(force 400N 0 0)", "(force -400N 0 0)"), 0.0);
    near(driven("tooth"), 400.0 / 20f64.to_radians().cos(), 1e-9, "driven by the pinion, the same tooth force");
    let e = claims_at_moment(&src("1"), 0.25).into_iter().find(|x| x.0 == "effort-limits:root/g/p").unwrap();
    near(9000.0 - e.3, 4000.0 * 0.98, READ * (4000.0 * 0.98), "driven back: the ideal 4000 N mm times the efficiency");
    frictions_do_their_loss(&src("1"), 0.25);
    let wrong = claims_at_moment(&src("-1"), 0.0).into_iter().find(|x| x.0 == "tooth").unwrap();
    assert!(wrong.1 == Status::Unknown && wrong.2.contains("does not match the joints' motion"), "{wrong:?}");
}

/// By hand (Rexroth's Mta): raising, 200 x 8 / (2 pi 0.4) = 636.620 N mm; lowering, 0.3 x ideal = 76.394;
/// E 0.35 back-drives at 2 - 1 / 0.35 = -0.857, self-locking: -218.270 N mm.
#[test]
fn a_lead_screws_thrust_by_hand() {
    let src = |lift: &str, screw: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (import "../tests/fixtures/dynamics/thrust-bearing.ink" as th)
            (body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
            (body screw (shape (move (cylinder-z 4 200) 0 0 100)) (attr density 7.85g/cm3))
            (body block (shape (box 40 40 20)) (attr density 2.7g/cm3))
            (assembly (lift (a 0))
              (instance rotor rotor (at (move 0 0 -40)) (turn z a) (effort-limits -2000N*mm 2000N*mm))
              {screw}
              (instance thrust th.bearing (at (move 0 0 -20)))
              (instance c block (at (move 0 0 100)) (slide z (* 8 (/ a 360))))
              (relate screw c (lead-screw 8 0.4 0.3)))
            (assembly root (instance l (lift {lift})))
            (load weight root/l/c (force 0 0 -200N))
            (require bearing (value (nth (nth (reaction root/l/rotor (by root/l/thrust)) 0) 2) > -1e9N))
            (require shaft (value (nth (reaction root/l/rotor) 2) > -1e9N))
            (require torque (value (nth (reaction root/l/rotor) 5) > -1e9N*mm))
            (require guide (value (nth (reaction root/l/c) 5) > -1e9N*mm))
            (require slide (value (nth (reaction root/l/c) 2) > -1e9N))
            (require thrust (value (nth (tension root/l/screw root/l/c) 0) > -1e9N))
            (require pull (value (nth (tension root/l/screw root/l/c) 1) > -1e9N))"#
        )
    };
    let on_rotor = "(instance screw screw (frame-of rotor))";
    let c = claims_at_moment(&turned(&src("(* 360 (/ t 1s))", on_rotor)), 0.5);
    let of = |n: &str| c.iter().find(|x| x.0 == n).unwrap_or_else(|| panic!("no claim {n}: {c:?}")).3;
    let ideal = 200.0 * 8.0 / (2.0 * std::f64::consts::PI);
    near(of("bearing"), 200.0, 1e-9, "the thrust bearing's share");
    near(of("shaft"), 200.0, 1e-9, "the screw's thrust on the motor's shaft");
    near(of("torque"), ideal / 0.4, 1e-9, "the motor's shaft passes its drive torque");
    near(of("guide"), -ideal / 0.4, 1e-9, "the nut's guide holds the thread's torque, its friction with it");
    near(of("slide"), 0.0, 1e-9, "the slide passes nothing");
    near(of("thrust"), 200.0, 1e-9, "the screw's thrust, its push line's tension");
    near(of("pull"), 0.0, 1e-9, "its pull line slack");
    near(2000.0 - of("effort-limits:root/l/rotor"), ideal / 0.4, READ * (ideal / 0.4).abs(), "raising: Rexroth's drive torque");
    let down = claims_at_moment(&turned(&src("(* -360 (/ t 1s))", on_rotor)), 0.5);
    let at = |c: &[(String, Status, String, f64)], n: &str| c.iter().find(|x| x.0 == n).unwrap_or_else(|| panic!("no claim {n}: {c:?}")).3;
    near(2000.0 - at(&down, "effort-limits:root/l/rotor"), ideal * 0.3, READ * ideal * 0.3, "lowering: its back efficiency times the ideal");
    near(at(&down, "thrust"), 200.0, 1e-9, "lowering: the thrust is still the load");
    near(at(&down, "bearing"), 200.0, 1e-9, "and the thrust bearing carries it");
    near(at(&down, "guide"), -ideal * 0.3, 1e-9, "lowering: the guide holds what the screw passes back");
    let locking = claims_at_moment(&turned(&src("(* -360 (/ t 1s))", on_rotor).replace("(lead-screw 8 0.4 0.3)", "(lead-screw 8 0.35)")), 0.5);
    near(
        at(&locking, "effort-limits:root/l/rotor") - 2000.0,
        ideal * (2.0 - 1.0 / 0.35),
        READ * (ideal * (2.0 - 1.0 / 0.35)).abs(),
        "lowering a self-locking screw: the motor drives it down",
    );
    near(at(&locking, "guide"), -ideal * (2.0 - 1.0 / 0.35), 1e-9, "and the guide holds that the other way");
    for (lift, screw) in [("(* 360 (/ t 1s))", "(lead-screw 8 0.4 0.3)"), ("(* -360 (/ t 1s))", "(lead-screw 8 0.4 0.3)"), ("(* -360 (/ t 1s))", "(lead-screw 8 0.35)")] {
        frictions_do_their_loss(&src(lift, on_rotor).replace("(lead-screw 8 0.4 0.3)", screw), 0.5);
    }
    let signed = claims_at_moment(&src("(* 360 (/ t 1s))", on_rotor).replace("(slide z (* 8 (/ a 360)))", "(slide z (* -8 (/ a 360)))"), 0.5);
    let b = signed.iter().find(|x| x.0 == "guide").unwrap();
    assert!(b.1 == Status::Unknown && b.2.contains("separates its parts") && b.2.contains("does not match the joints' motion"), "{b:?}");
    let own = claims_at_moment(&src("(* 360 (/ t 1s))", "(instance screw screw (at (move 0 0 -40)) (turn z a))"), 0.5);
    let b = own.iter().find(|x| x.0 == "guide").unwrap();
    assert!(b.1 == Status::Unknown && b.2.contains("the balance of root/l/screw along its motion is not met by the couplings"), "{b:?}");
}

#[test]
fn a_coupled_screws_nut_carries_its_thrust() {
    let src = format!(
        r#"{COUPLED_SCREW}
        (def s (reaction root/x/c (by root/x/c root/x/n)))
        (def r (reaction root/x/c (frame-of root/x/c)))
        (require thrust (value (nth (nth s 1) 2) > -1e9N))
        (require pitch (value (nth (nth s 0) 4) > -1e9N*mm))
        (require pull (value (max (nth (tension root/x/sc root/x/n) 0) (nth (tension root/x/sc root/x/n) 1)) > -1e9N))
        (require fx (value (nth r 0) > -1e9N))
        (require my (value (nth r 4) > -1e9N*mm))"#
    );
    let read = claims_at_moment(&turned(&src), 0.25);
    let of = |n: &str| read.iter().find(|x| x.0 == n).unwrap_or_else(|| panic!("no claim {n}: {read:?}")).3;
    assert!(of("pull") > 4.0, "the thrust {}", of("pull"));
    near(of("thrust").abs(), of("pull"), 1e-9 * of("pull"), "the nut's share: the screw's thrust");
    near(of("fx"), 0.0, 1e-9 * of("pull"), "the slide passes nothing: the screw does");
    near(of("pitch"), of("my"), 1e-9 * of("my").abs(), "the guide's pitch: the reaction left, the thrust's line in it");
}

#[test]
fn couplings_the_motion_does_not_fix_are_refused() {
    let drive = |turn: &str, limits: &str, twin: bool| {
        let second = if twin {
            "(instance pa2 pa (at (move 0 0 20) (frame-of m))) (instance s2 pb (at (move 0 0 20) (frame-of s))) (relate pa2 s2 (belt-drive 10 20 100N 0.95))"
        } else {
            ""
        };
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body rotor (shape (cylinder-z 4 30)) (attr density 1g/cm3))
            (body pa (shape (cylinder-z 10 6)) (attr density 1g/cm3))
            (body pb (shape (cylinder-z 20 6)) (attr density 1g/cm3))
            (assembly (drive (a 0))
              (instance m rotor (at) (turn z a) (effort-limits {limits}))
              (instance pa pa (at (frame-of m)))
              (instance s pb (at (move 100 0 0)) (turn z (* {turn} a)))
              (relate pa s (belt-drive 10 20 100N 0.95)) {second})
            (assembly root (instance d (drive (* 360 (/ t 1s)))))
            (load drag root/d/s (torque 0 0 -1000N*mm))
            (require t (value (nth (tension root/d/pa root/d/s) 0) > 0))"#
        )
    };
    let t = |src: String| claims_at_moment(&src, 0.25).into_iter().find(|x| x.0 == "t").unwrap();
    let open = t(drive("0.5", "-2000N*mm 2000N*mm", false));
    assert!(open.1 == Status::Holds && (open.3 - 125.0).abs() < READ * 125.0, "the open belt, locked: 100 + 50 / 2: {open:?}");
    let crossed = t(drive("-0.5", "-2000N*mm 2000N*mm", false));
    assert!(crossed.1 == Status::Unknown && crossed.2.contains("separates its parts") && crossed.2.contains("crossed belt"), "{crossed:?}");
    let twin = t(drive("0.5", "-2000N*mm 2000N*mm", true));
    assert!(twin.1 == Status::Unknown && twin.2.contains("couplings in parallel") && twin.2.contains("stiffness"), "{twin:?}");
    let required = model(&drive("0.5", "-2000N*mm 2000N*mm", false)).at(0.25).effort[0];
    assert!((required - 500.0 / 0.95).abs() < 1e-9);
    let fixed = required.next_up();
    let rounded = t(drive("0.5", &format!("{fixed}N*mm {fixed}N*mm"), false));
    assert!(rounded.1 == Status::Holds && (rounded.3 - 125.0).abs() < READ * 125.0, "{rounded:?}");
    let unpowered = t(drive("0.5", "0 0", false));
    assert!(unpowered.1 == Status::Unknown && unpowered.2.contains("different from its fixed rating of 0"), "{unpowered:?}");
}

#[test]
fn a_tension_rests_on_its_own_trains_balances() {
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body rotor (shape (cylinder-z 4 30)) (attr density 1g/cm3))
        (body pa (shape (cylinder-z 10 6)) (attr density 1g/cm3))
        (body pb (shape (cylinder-z 20 6)) (attr density 1g/cm3))
        (assembly (drive (a 0))
          (instance m rotor (at) (turn z a) (effort-limits -2000N*mm 2000N*mm))
          (instance pa pa (at (frame-of m)))
          (instance s pb (at (move 100 0 0)) (turn z (* 0.5 a)))
          (relate pa s (belt-drive 10 20 100N 0.95)))
        (assembly (stuck (a 0))
          (instance m rotor (at) (turn z a) (effort-limits 0N*mm 0N*mm))
          (instance pa pa (at (frame-of m)))
          (instance s pb (at (move 100 0 0)) (turn z (* 0.5 a)))
          (relate pa s (belt-drive 10 20 100N 0.95)))
        (assembly root (instance d (drive (* 360 (/ t 1s)))) (instance k (stuck (* 360 (/ t 1s))) (at (move 0 500 0))))
        (load drag root/d/s (torque 0 0 -1000N*mm))
        (load drag2 root/k/s (torque 0 0 -1000N*mm))
        (require free (value (nth (tension root/d/pa root/d/s) 0) > 0))
        (require free-shaft (value (nth (reaction root/d/m (at)) 0) < 0))
        (require stuck (value (nth (tension root/k/pa root/k/s) 0) > 0))
        (require stuck-shaft (value (nth (reaction root/k/m (at)) 0) < 0))"#;
    let c = claims_at_moment(src, 0.25);
    let of = |n: &str| c.iter().find(|x| x.0 == n).unwrap_or_else(|| panic!("no claim {n}: {c:?}"));
    let free = of("free");
    assert!(free.1 == Status::Holds && (free.3 - 125.0).abs() < READ * 125.0, "{free:?}");
    let shaft = of("free-shaft");
    assert!(shaft.1 == Status::Holds && (shaft.3 + 200.0 * (1.0f64 - 0.01).sqrt()).abs() < READ * 200.0, "{shaft:?}");
    for n in ["stuck", "stuck-shaft"] {
        let x = of(n);
        assert!(x.1 == Status::Unknown && x.2.contains("root/k/m") && x.2.contains("fixed rating of 0"), "{x:?}");
    }
}

#[test]
fn a_tension_names_what_its_balances_leave_out() {
    let m = reacting(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
        (def a 100) (def b 400) (def c 300) (def o4 350)
        (body crank (shape (move (box 100 4 4) 50 0 0)) (attr density 1g/cm3))
        (body coupler (shape (move (box 400 4 4) 200 0 0)) (attr density 1g/cm3))
        (body rocker (shape (move (box 300 4 4) 150 0 0)) (attr density 1g/cm3))
        (body rotor (shape (cylinder-z 4 10)) (attr density 1g/cm3))
        (body pul (shape (cylinder-z 10 4)) (attr density 1g/cm3))
        (fn ax (p) (* a (cos (deg->rad p))))
        (fn ay (p) (* a (sin (deg->rad p))))
        (fn ee (p) (sqrt (+ (square (- o4 (ax p))) (square (ay p)))))
        (fn th3 (p) (+ (atan2 (neg (ay p)) (- o4 (ax p))) (acos (/ (- (+ (* b b) (square (ee p))) (* c c)) (* 2 b (ee p))))))
        (fn bx (p) (+ (ax p) (* b (cos (th3 p)))))
        (fn by (p) (+ (ay p) (* b (sin (th3 p)))))
        (assembly (fourbar (p 0))
          (instance m rotor (at (move -200 0 0)) (turn z p) (effort-limits -1e6N*mm 1e6N*mm))
          (instance mp pul (at (frame-of m)))
          (instance crank crank (at) (turn z p))
          (instance cp pul (at (frame-of crank)))
          (instance coupler coupler (at (rot-z (rad->deg (th3 p))) (move (ax p) (ay p) 0)))
          (instance rocker rocker (at (rot-z (rad->deg (atan2 (by p) (- (bx p) o4)))) (move o4 0 0)))
          (relate mp cp (belt-drive 10 10 50N 0.98)))
        (assembly root (instance f (fourbar (* (rad->deg 10) (/ t 1s)))))"#,
        &["root/f/crank"],
        true,
    )
    .unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(m.unseparated, ["root/f/coupler", "root/f/rocker"], "what the crank's balance leaves out");
    assert_eq!(m.reactions[0].moves_with, ["root/f/coupler", "root/f/rocker"], "and the crank's reaction");
}

const UNKNOWN_BELT: &str = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
(body wheel (shape (box 20 20 5)) (attr density 2.7g/cm3))
(assembly (pair (a 0) (b 0))
  (instance motor wheel (at) (turn z a) (effort-limits -500N*mm 500N*mm))
  (instance out wheel (at (move 100 0 0)) (turn z (/ a 2)))
  (relate motor out (belt-drive 10 20 "unknown"))
  (instance other wheel (at (move 0 200 0)) (turn z b) (effort-limits -500N*mm 500N*mm))
  (instance driven wheel (at (move 100 200 0)) (turn z (/ b 2)))
  (relate other driven (belt-drive 10 20 50N 0.8)))
(assembly root (instance p (pair (* 360deg/s t) (* 180deg/s t))))
(load drag root/p/out (torque 0 0 -200N*mm))
(load brake root/p/driven (torque 0 0 -200N*mm))"#;

#[test]
fn unknown_pretension_refuses_only_its_train_even_at_rest() {
    for drive in ["0", "360", "-360"] {
        let src = UNKNOWN_BELT.replace("360deg/s", &format!("{drive}deg/s"));
        let model = reacting(&src, &["root/p/motor", "root/p/out", "root/p/other"], false).unwrap();
        let m = model.at(0.5);
        let missing = |why: String| assert!(why.contains("pretension") && why.contains("root/p/motor~root/p/out"), "{why}");
        missing(model.point_effort(0, 0.5, 0.0).unwrap_err().why);
        missing(model.refusal_lossless(0, &m).unwrap());
        assert_eq!(model.effort_within(0, &m, 0.0), None);
        assert!(m.effort[0].is_nan() && m.margin(0).is_nan() && m.f[0].is_nan());
        assert!(m.tensions[..2].iter().all(|t| t.is_nan()));
        assert!(model.tightest(0, &m).is_nan());
        assert!(model.coupled_on("root/p/motor", &m).is_none());
        missing(model.tension_refusal_strict(&m, 0).unwrap());
        missing(model.pull("root/p/out", &m).unwrap().unwrap_err());
        missing(model.effort_bound(0, (0.0, 1.0)).unwrap_err());
        for r in [0, 1] {
            assert!(m.reactions[r].force.iter().chain(&m.reactions[r].moment).all(|x| x.is_nan()));
            missing(model.reaction_refusal(r, &m).unwrap());
            assert!(model.coupling_pull(r, &m).is_none());
            assert!(model.carried_moment(r, &m, [0.0; 3], [0.0; 3]).is_none());
        }
        // A 2:1 reduction and 80% efficiency give 200 / 2 / 0.8 N mm. The spans differ by 200 / 20 N.
        near(model.point_effort(1, 0.5, 0.0).unwrap().effort, 125.0, 1e-9, "independent motor");
        let (bound, _) = model.effort_bound(1, (0.0, 1.0)).unwrap();
        assert!(bound.lo > 124.99 && bound.lo <= 125.0 && bound.hi >= 125.0 && bound.hi < 125.01, "{bound:?}");
        near(model.pull("root/p/driven", &m).unwrap().unwrap().0, 55.0, 1e-9, "independent tight span");
        assert_eq!(model.reaction_refusal(2, &m), None);
        assert!(model.coupling_pull(2, &m).is_some());
    }
}

#[test]
fn unknown_pretension_keeps_the_open_belts_virtual_work() {
    let crossed = reacting(&UNKNOWN_BELT.replace("(/ a 2)", "(/ a -2)"), &["root/p/motor"], false).unwrap();
    let m = crossed.at(0.0);
    let mismatch = "does not match the joints' motion";
    assert!(crossed.tension_refusal(&m, 0).unwrap().contains(mismatch));
    assert!(crossed.refusal_lossless(0, &m).unwrap().contains(mismatch));
    for why in [crossed.point_effort(0, 0.0, 0.0).unwrap_err(), crossed.reaction_refused(0, &m).unwrap(), crossed.reaction_refused_lossless(0, &m).unwrap()] {
        assert!(why.open.is_none() && why.why.contains(mismatch), "{why:?}");
    }
}

#[test]
fn an_independent_installation_that_can_invalidate_the_whole_solve_prevents_a_proof() {
    let m = model(&UNKNOWN_BELT.replace(r#""unknown""#, "(- 50N (* 100N (/ t 1s))) 1"));
    near(m.point_effort(1, 0.0, 0.0).unwrap().effort, 125.0, 1e-9, "before the installation becomes invalid");
    assert!(m.point_effort(1, 0.75, 0.0).unwrap_err().why.contains("pretension"));
    assert!(m.effort_bound(1, (0.0, 1.0)).is_err());
}

#[test]
fn an_independent_loss_overflow_prevents_a_proof() {
    let src = UNKNOWN_BELT.replace(r#""unknown""#, "50N 1e-307").replace("drag root/p/out (torque 0 0 -200N*mm)", "drag root/p/out (torque 0 0 (* -200N*mm (/ t 1s)))");
    let m = model(&src);
    near(m.point_effort(1, 0.0, 0.0).unwrap().effort, 125.0, 1e-9, "before the other drive takes load");
    let why = m.point_effort(1, 0.75, 0.0).unwrap_err().why;
    assert!(why.contains("loss"), "{why}");
    assert!(m.effort_bound(1, (0.0, 1.0)).is_err());
}

#[test]
fn unknown_pretension_keeps_invalid_motion_through_a_static_rollback() {
    let src = UNKNOWN_BELT.replace("(/ a 2)", "(/ a -2)").replace(
        "(assembly root",
        r#"(body tag (shape (box 1 1 1)))
(assembly held (instance post wheel) (instance tag tag (at (move 0 0 20))))
(assembly root
  (instance base wheel (at (move 0 600 0)))
  (instance h held (at (move 50 600 0)) (slide x 0))
  (relate base h/post (pin-link (get (frame-of base) "origin") (get (frame-of h/post) "origin")))"#,
    );
    let crossed = model(&src);
    let m = crossed.at(0.0);
    assert!(m.coupling.as_deref().unwrap().contains("no mass"));
    let why = crossed.pull("root/p/out", &m).unwrap().unwrap_err();
    assert!(why.contains("does not match the joints' motion"), "{why}");
}

#[test]
fn unknown_pretension_reaches_the_shaft_driving_the_belt_but_zero_is_a_known_installation() {
    let src = UNKNOWN_BELT.replace("(relate motor out", "(instance shaft wheel (at) (turn z a)) (relate motor shaft (shaft-coupling)) (relate shaft out");
    let unknown = reacting(&src, &["root/p/motor"], false).unwrap();
    let m = unknown.at(0.5);
    let shaft = unknown.coupling_index("root/p/motor", "root/p/shaft").unwrap();
    for state in [unknown.state(0.5, &m.q), unknown.state_near(0.5, &m.q)] {
        assert_eq!(state.q, m.q);
        assert!(state.effort[0].is_nan() && state.f[0].is_nan() && state.margin(0).is_nan());
        assert!(state.reactions[0].force.iter().chain(&state.reactions[0].moment).all(|x| x.is_nan()));
        assert!(state.tensions[unknown.couplings()[shaft].1.clone()].iter().all(|x| x.is_nan()));
        near(state.effort[1], 125.0, 1e-9, "independent state");
    }
    assert!(unknown.tension_refusal(&m, shaft).unwrap().contains("pretension"));
    assert!(unknown.reaction_refused_lossless(0, &m).unwrap().why.contains("pretension"));
    assert!(unknown.point_effort(0, 0.5, 0.0).unwrap_err().why.contains("pretension"));
    near(unknown.point_effort(1, 0.5, 0.0).unwrap().effort, 125.0, 1e-9, "independent motor");

    let zero = model(&src.replace(r#""unknown""#, "0 1"));
    near(zero.point_effort(0, 0.5, 0.0).unwrap().effort, 100.0, 1e-9, "lossless shaft and belt");
    near(zero.pull("root/p/out", &zero.at(0.5)).unwrap().unwrap().0, 10.0, 1e-9, "one slack span");
}
