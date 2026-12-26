//! What lies between the moments read over a motion: a claim that holds at
//! each moment is a yes only where the span between them is shown too, and a
//! body that meets another only between two moments is never one.

use crate::common;

use ink::claims::{Check, ClaimOptions, Status, run_asserts};

fn asked(tag: &str, src: &str) -> Vec<(String, Check)> {
    let dir = common::Scratch::new(tag);
    let mut v = common::over_motion(&dir, src);
    let a = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    a.asserts.into_iter().map(|r| (r.name, r.check)).collect()
}

/// A yes over a motion: shown at the moments and between them.
fn proven(c: &Check) -> bool {
    c.status == Status::Holds && c.motion.as_ref().is_some_and(|m| m.between.is_none())
}

/// Seven thin blades folded about z, turning once over the span: 17 moments, 22.5
/// degrees apart. A blade passes a post's angle every 360 / 7 degrees, so the
/// seven passes fall 360 / 112 apart between the moments: a post at half that
/// (1.607 degrees) is 0.52 mm clear of every blade at every moment, and is struck
/// between them.
const ROTOR: &str = r#"(import "std")
(param blades 7)
(t-span 0 4s)
(def r (len2 x y))
(def sector (/ (* 2 pi) blades))
(def off (- (mod (+ (atan2 y x) (* 0.5 sector)) sector) (* 0.5 sector)))
(def blade (max (- (abs (* r off)) 0.3) (- r 40) (- 10 r) (- (abs z) 2)))
(body rotor (shape (min blade (cylinder-z 10.5 4))))
(body post (shape (cylinder-z 0.3 4)))
(assembly root
  (instance rotor rotor (at) (turn z (* 90deg/s t)))
  (instance post post (at (move (* RADIUS (cos 1.607deg)) (* RADIUS (sin 1.607deg)) 0))))
(require clear (disjoint (shape-of root/rotor) (shape-of root/post)))
"#;

#[test]
fn a_rotor_of_folded_blades_is_proven_over_one_blades_turn_and_a_post_struck_between_moments_is_never_a_yes() {
    let clear = &asked("between-rotor-clear", &ROTOR.replace("RADIUS", "41.5"))[0].1;
    assert!(proven(clear), "{clear:?}");

    let struck = &asked("between-rotor-struck", &ROTOR.replace("RADIUS", "39"))[0].1;
    assert_ne!(struck.status, Status::Holds, "{struck:?}");
}

/// The rotor with 21 blades, whose 2 pi / 21 as a float is over its share of the
/// circle, turning a blade's pitch between each two moments: each moment reads
/// the blades where the last did. Its cover, which repeats by a blade, shows a
/// post past the tips clear over one blade's turn. A post between two blades at
/// every moment is struck between them, and is never a yes. Its tips are
/// crowned by a hair, so no disk is seen to hold it at every angle: that would need no cover.
#[test]
fn a_rotor_whose_blade_pitch_overruns_the_circle_is_proven_by_its_cover_and_a_post_struck_between_moments_is_never_a_yes() {
    let rotor = ROTOR
        .replace("(param blades 7)", "(param blades 21)")
        .replace("90deg/s t", "1440deg/s (/ t 21)")
        .replace("1.607deg", "(/ 180deg 21)")
        .replace("(- r 40)", "(- r (- 40 (* 1e-3 (abs off))))");
    let clear = &asked("between-rotor-21-clear", &rotor.replace("RADIUS", "41.5"))[0].1;
    assert!(proven(clear) && clear.note.is_some_and(|n| n.contains("one period of the drive")), "{clear:?}");

    let struck = &asked("between-rotor-21-struck", &rotor.replace("RADIUS", "39"))[0].1;
    assert_ne!(struck.status, Status::Holds, "{struck:?}");
}

/// Two walls joined by a smooth union 4 wide: its blend fills their inside corner
/// with a fillet up to 1 deep. A ball rides the corner's diagonal, 0.5 from each
/// wall at its nearest (t = 0.47, between the moments at 0.4375 and 0.5), where it
/// is inside the fillet and touches neither wall. FAR further out it clears the
/// fillet at every moment and between.
const FILLET: &str = r#"(import "std")
(t-span 0 1s)
(def wall-x (max x (- -10 x) (- (abs y) 10) (- (abs z) 2)))
(def wall-y (max y (- -10 y) (- (abs x) 10) (- (abs z) 2)))
(body walls (shape (smooth-union wall-x wall-y 4)))
(body ball (shape (sphere 0.3)))
(def s (+ FAR 0.5 (* 45 (abs (- (/ t 1s) 0.47)))))
(assembly root
  (instance walls walls)
  (instance ball ball (at (move s s 0))))
(require clear CLAIM)
"#;

#[test]
fn a_blends_fillet_is_a_member_of_its_own_and_a_ball_inside_it_between_moments_is_never_a_yes() {
    for claim in ["(disjoint (shape-of root/ball) (shape-of root/walls))", "(clearance (shape-of root/ball) (shape-of root/walls) 0.1)"] {
        let src = FILLET.replace("CLAIM", claim);
        let clear = &asked("between-fillet-clear", &src.replace("FAR", "3"))[0].1;
        assert!(proven(clear), "{claim}: {clear:?}");
        assert!(clear.note.is_some_and(|n| n.contains("blended unions")), "{claim}: {:?}", clear.note);

        // 0.5 from each wall, the ball is in neither: only the blend's own member finds it.
        let inside = &asked("between-fillet-inside", &src.replace("FAR", "0"))[0].1;
        assert_ne!(inside.status, Status::Holds, "{claim}: {inside:?}");
    }
}

/// A GT2 belt routed as a CoreXY's is, from a head that two drives move: from the
/// head along -x to an idler riding y, a quarter round it, up to a wheel fixed in
/// the frame, a quarter round that, and out to a fixed end. x and y each read
/// both drives (d1 = |t - 1/2|, d2 a sine); every span's length and every arc's
/// start station reads x and y, and only x - y = 32 d1 is left at the wheel and
/// along the run up to it. At the 17 moments x - y is a whole number of pitches
/// (2 |k - 8| mm), so the teeth stand alike at every one, and pass between them.
const ROUTE: &str = r#"(import "std")
(def gt2 gt2-2mm)
(t-span 0 1s)
(def R (/ 20 pi))
(def d1 (abs (- (/ t 1s) 0.5)))
(def d2 (sin (* 720deg (/ t 1s))))
(def X (+ (* 32 d1) (* 6 d2)))
(def Y (* 6 d2))
(fn start (x y) (vec (- x 6) (- y 36)))
(fn circles (x y) (vec (vec -60 (+ y -36 R) R -1 1) (vec -60 60 R -1 1)))
(fn end (x y) (vec 40 (+ 60 R)))
(body (belt (x 0) (y 0)) (shape (belt-route gt2 (start x y) (circles x y) (end x y) 6 0.37)))
(body wheel (shape (subtract (extrude-z (gt-pulley-teeth-2d 20 2 0) -3.5 3.5) (cylinder-z 2.5 10))))
(body pin (shape (cylinder-z 0.15 4)))
(body block (shape (box 4 2 6)))
; The run up to the wheel is at x = run-x, its teeth toward +x: lands 0.254 from the
; pitch line, tips 0.75 further. At y = 28.736 a land is beside the pin at every moment.
(def run-x (- -60 R))
(def dips (* 0.8 (square (sin (* 2880deg (/ t 1s))))))
(assembly root
  (instance belt (belt X Y))
  (instance wheel wheel (at (move -60 60 0)) (turn z (belt-route-phase gt2 (start X Y) (circles X Y) (end X Y) 1 0.37)))
  (instance stuck wheel (at (move -60 60 0)) (turn z (belt-route-phase gt2 (start 16 0) (circles 16 0) (end 16 0) 1 0.37)))
  (instance clear pin (at (move (+ run-x 0.254 0.75 0.4) 28.736 0)))
  (instance struck pin (at (move (+ run-x 0.254 0.45) 28.736 0)))
  (instance dipping pin (at (move (- (+ run-x 0.254 0.75 0.4) dips) 28.736 0)))
  (instance block block (at (move (- X 10) (- Y 37.676) 0))))
"#;

/// Each caller its own tag: tests run side by side, each in its own scratch folder.
fn route(tag: &str, claims: &[&str]) -> Vec<(String, Check)> {
    let claims: String = claims.iter().map(|c| format!("(require {c} (disjoint (shape-of root/belt) (shape-of root/{c})))\n")).collect();
    asked(tag, &format!("{}{claims}", ROUTE))
}

const READ_AGAIN: &str = "one combination of the drives";

#[test]
fn a_belt_routed_from_two_drives_is_proven_beside_what_it_passes_and_a_pin_its_teeth_strike_between_moments_is_never_a_yes() {
    let got = route("between-route-beside", &["clear", "block", "struck", "dipping"]);
    let of = |name: &str| &got.iter().find(|g| g.0 == name).unwrap().1;
    // A pin 0.25 past the teeth's tips, and a block riding the head under the belt's
    // back, which the belt never moves against.
    for name in ["clear", "block"] {
        let c = of(name);
        assert!(proven(c), "{name}: {c:?}");
        assert!(c.note.is_some_and(|n| n.contains(READ_AGAIN)), "{name}: {:?}", c.note);
    }
    // A pin between two teeth at every moment, which each tooth passing strikes.
    assert_ne!(of("struck").status, Status::Holds, "{:?}", of("struck"));
    // A pin clear of the teeth at every moment that dips among them between, by a
    // drive of its own: no combination carries that read of t.
    assert_ne!(of("dipping").status, Status::Holds, "{:?}", of("dipping"));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to belts, the period reader or claims over a motion")]
fn a_belt_routed_from_two_drives_is_proven_on_the_wheel_its_teeth_turn_and_never_on_one_that_stands() {
    let wheel = &route("between-route-wheel", &["wheel"])[0].1;
    assert!(proven(wheel), "{wheel:?}");
    assert!(wheel.note.is_some_and(|n| n.contains(READ_AGAIN)), "{:?}", wheel.note);
    // The same wheel standing as it is at t = 0: the belt is a whole number of pitches
    // on at each of the 17 moments, so it meshes at every one, and its teeth run
    // through the wheel's between them.
    let stuck = &route("between-route-stuck", &["stuck"])[0].1;
    assert_ne!(stuck.status, Status::Holds, "{stuck:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to blends, turn symmetry or claims over a motion")]
fn the_fans_impeller_is_proven_clear_of_its_blended_frame() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../demos/fan-120.ink")).unwrap();
    // 2 pi / 21 and 2 pi / 25 as floats overrun the circle: each member is asked of
    // its cover.
    for blades in ["7", "21", "25"] {
        let clear = &asked(&format!("between-fan-{blades}"), &src.replace("(param blades 7)", &format!("(param blades {blades})")))[0].1;
        assert!(proven(clear), "{blades}: {clear:?}");
        assert!(clear.note.is_some_and(|n| n.contains("blended unions")), "{blades}: {:?}", clear.note);
    }
}

/// The back of the last wrap rides a smooth wheel on Y. The preceding idler
/// stays in the frame. Its wrap reads Y even in the frame of the moving wheel.
const GANTRY: &str = r#"(import "std")
(def gt2 gt2-2mm)
(t-span 0 12s)
(def X (* 110 (sin (* 90deg/s t))))
(def Y (* 110 (sin (* 60deg/s t))))
(def R (/ 20 pi))
(def S 6.376)
; At the peak of the optional excursion the first straight run crosses the drum.
(def excursion (* EXCURSION (max 0 (- 1 (* 8 (abs (- (/ t 1s) 0.375)))))))
(fn first-y (y) (- y 36 (* (+ 18 S) excursion)))
(fn start (x y) (vec (+ (- x 6) (* 400 excursion)) (first-y y)))
(fn end (x y) (vec (+ x 6) (- y 54)))
(fn circles (x y) (vec (vec -175 (+ (first-y y) R) R -1 1) (vec -175 255 R -1 1)
                       (vec 175 255 R -1 1) (vec 175 -215 R -1 1)
                       (vec (- 175 R S) (- y 54 S) 6 1 0)))
(body (belt (x 0) (y 0)) (shape (belt-route gt2 (start x y) (circles x y) (end x y) 6 0.37)))
(body wheel (shape (cylinder-z 6 5)))
(assembly root
  (instance belt (belt X Y))
  (instance wheel wheel (at (move (- 175 R S) (- Y 54 S) 0))
                        (turn z (belt-route-phase gt2 (start X Y) (circles X Y) (end X Y) 4 0.37))))
(require clear (disjoint (shape-of root/belt) (shape-of root/wheel)))
"#;

#[test]
fn a_gantry_wheel_clears_the_last_wrap_but_is_struck_when_the_first_run_crosses_it_between_moments() {
    let src = GANTRY;
    let c = &asked("between-gantry", &src.replace("EXCURSION", "0"))[0].1;
    assert!(proven(c) && c.note.is_some_and(|n| n.contains(READ_AGAIN)), "{:?} {:?}", c.status, c.note);

    // The pulse is zero at every sampled moment. At its peak halfway between
    // the first two, the far run lies across the wheel's centre.
    let dir = common::Scratch::new("between-gantry-intrusion");
    let mut v = common::over_motion(&dir, &src.replace("EXCURSION", "1"));
    let at = ink::eval::Ctx { t: 0.375, t_span: None, ..v.ctx.clone() }.point();
    let centre = [175.0 - 20.0 / std::f64::consts::PI - 6.376, 110.0 * 22.5_f64.to_radians().sin() - 54.0 - 6.376, 0.0];
    for root in v.doc.claim_roots(&v.doc.asserts[0].claim) {
        assert!(ink::eval::eval_point(&ink::tape::Tape::new(&v.doc.g, root), &at, centre) < -0.1);
    }
    let a = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    assert_ne!(a.asserts[0].check.status, Status::Holds);
}

/// An arm that steps from 0 to 90 degrees past a post at 45: at every moment it is at 0 or at 90, clear of the
/// post, and as written it never passes it. A joint that jumps is not a motion, so its clearance is never a yes
/// (wherever the step falls, not only on a bisection point). Swept by a ramp, it strikes the post.
#[test]
fn an_arm_that_jumps_past_a_post_between_moments_is_never_a_yes() {
    let arm = |drive: &str| {
        format!(
            r#"(import "std")
(t-span 0 1s)
(body arm (shape (move (box 40 2 2) 25 0 0)))
(body post (shape (move (cylinder-z 1.5 10) 30 0 0)))
(assembly root
  (instance post post (at (rot-z 45)))
  (instance a arm (at) (turn z {drive})))
(require clear (disjoint (shape-of root/a) (shape-of root/post)))
"#
        )
    };
    for at in ["0.5s", "0.37s", "0.123456s"] {
        let jumped = &asked("between-arm-jump", &arm(&format!("(select (- t {at}) 0 90)")))[0].1;
        assert_eq!(jumped.status, Status::Unknown, "{at}: {jumped:?}");
        assert!(format!("{:?}", jumped.evidence).contains("joint 'root/a' jumps by 90 degrees"), "{at}: {jumped:?}");
    }
    let swept = &asked("between-arm-ramp", &arm("(* 90 (clamp (/ t 1s) 0 1))"))[0].1;
    assert_eq!(swept.status, Status::Fails, "{swept:?}");
    // A dwell that ramps on from where it stood, short of the post: no jump, and a yes.
    let dwell = &asked("between-arm-dwell", &arm("(select (- t 0.5s) 0 (* 40 (/ (- t 0.5s) 1s)))"))[0].1;
    assert!(proven(dwell), "{dwell:?}");
}
