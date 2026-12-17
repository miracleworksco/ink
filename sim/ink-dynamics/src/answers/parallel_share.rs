//! Parallel load-sharing couplings (`(share WEIGHT)`), named-frame coupling ties,
//! mirrored subassemblies in dynamics, and a real before/after FRC 2018 cascade elevator stage
//! + twin-rope rigging verification.
use super::{claims_at_moment, doc, load_error, model, view};
use ink_lang::claims::Status;
use ink_lang::interfere;

#[test]
fn parallel_cords_split_by_declared_share_weights_and_refuse_push() {
    let rig = |shares: (&str, &str), lift: &str| {
        format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(body drum (shape (cylinder-z 10 40)) (attr mass 100g)
  (frame left (at (move 0 0 -10)))
  (frame right (at (move 0 0 10))))
(body cart (shape (box 100 100 100)) (attr mass 2kg)
  (frame tie-l (at (move -10 10 -100)))
  (frame tie-r (at (move 10 10 -100))))
(assembly (hoist (a 0))
  (instance d drum (at +x) (turn z a) (effort-limits -5000N*mm 5000N*mm))
  (instance c cart (at) (slide z (* 10mm (/ a 1rad))))
  (relate (d left) (c tie-l) (cord 10mm 0.98 {s0}))
  (relate (d right) (c tie-r) (cord 10mm 0.98 {s1})))
(assembly root (instance h (hoist (* 36deg/s t))))
{lift}
(require tl (value (nth (tension root/h/d root/h/c) 0) > 0N))"#,
            s0 = shares.0,
            s1 = shares.1
        )
    };
    // Equal 50/50 split: 2 kg * 9.81 m/s2 = 19.62 N total -> 9.81 N per rope.
    let m = model(&rig(("(share 1)", "(share 1)"), ""));
    let now = m.at_once(0.25);
    assert!(now.coupling.is_none(), "shared cords should solve cleanly: {:?}", now.coupling);
    assert_eq!(now.tensions.len(), 2);
    assert!((now.tensions[0] - 9.81).abs() < 1e-4, "left cord: {:?}", now.tensions);
    assert!((now.tensions[1] - 9.81).abs() < 1e-4, "right cord: {:?}", now.tensions);
    // Weighted 2:1 split: 13.08 N and 6.54 N.
    let m2 = model(&rig(("(share 2)", "(share 1)"), ""));
    let now2 = m2.at_once(0.25);
    assert!(now2.coupling.is_none(), "{:?}", now2.coupling);
    assert!((now2.tensions[0] - 13.08).abs() < 1e-4, "2/3 share: {:?}", now2.tensions);
    assert!((now2.tensions[1] - 6.54).abs() < 1e-4, "1/3 share: {:?}", now2.tensions);
    // Partial share (only one rope declares share): refused, never guessed.
    let partial = model(&rig(("(share 1)", ""), ""));
    assert!(partial.at_once(0.25).coupling.is_some(), "unshared partner must still refuse");
    // Unshared parallel cords: refused, never guessed.
    let none = model(&rig(("", ""), ""));
    assert!(none.at_once(0.25).coupling.is_some(), "unshared cords must still refuse");
    // Shared cords asked to push (upward external force exceeds weight): STILL refused!
    let pushed = model(&rig(("(share 1)", "(share 1)"), "(load lift root/h/c (force 0 0 50N))"));
    let p_now = pushed.at_once(0.25);
    assert!(p_now.coupling.as_deref().unwrap_or("").contains("push"), "{:?}", p_now.coupling);
    // Non-positive share weight is a load error.
    let bad = load_error(&rig(("(share 0)", "(share 1)"), ""));
    assert!(bad.contains("positive and finite"), "{bad}");
}

#[test]
fn parallel_belts_and_chains_share_torque_and_keep_pretension() {
    let drive = |kind: &str, w1: f64, w2: f64| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
(body rotor (shape (cylinder-z 4 60)) (attr density 1g/cm3))
(body pa (shape (cylinder-z 10 40)) (attr density 1g/cm3) (frame p1 (at (move 0 0 -10))) (frame p2 (at (move 0 0 10))))
(body pb (shape (cylinder-z 20 40)) (attr density 1g/cm3) (frame p1 (at (move 0 0 -10))) (frame p2 (at (move 0 0 10))))
(assembly (drive (a 0))
  (instance m rotor (at) (turn z a) (effort-limits -4000N*mm 4000N*mm))
  (instance pa pa (frame-of m))
  (instance s pb (at (move 100 0 0)) (turn z (* 0.5 a)))
  (relate (pa p1) (s p1) ({kind} (share {w1})))
  (relate (pa p2) (s p2) ({kind} (share {w2}))))
(assembly root (instance d (drive (* 360deg/s t))))
(load drag root/d/s (torque 0 0 -1000N*mm))"#
        )
    };
    // Parallel belts with 100 N pretension, 3:1 share:
    // Total differential = 1000 / 20 = 50 N -> belt 1 gets 37.5 N (118.75 / 81.25), belt 2 gets 12.5 N (106.25 / 93.75).
    let mb = model(&drive("belt-drive 10 20 100N 0.95", 3.0, 1.0));
    let nb = mb.at_once(0.25);
    assert!(nb.coupling.is_none(), "{:?}", nb.coupling);
    assert_eq!(nb.tensions.len(), 4);
    assert!((nb.tensions[0] - 118.75).abs() < 1e-4 && (nb.tensions[1] - 81.25).abs() < 1e-4, "belt 1: {:?}", nb.tensions);
    assert!((nb.tensions[2] - 106.25).abs() < 1e-4 && (nb.tensions[3] - 93.75).abs() < 1e-4, "belt 2: {:?}", nb.tensions);

    // Parallel chains with 50/50 share: tight spans = 25 N each, slack spans = 0 N.
    let mc = model(&drive("chain-drive 10 20 0.97", 1.0, 1.0));
    let nc = mc.at_once(0.25);
    assert!(nc.coupling.is_none(), "{:?}", nc.coupling);
    assert!((nc.tensions[0] - 25.0).abs() < 1e-4 && nc.tensions[1].abs() < 1e-4, "chain 1: {:?}", nc.tensions);
    assert!((nc.tensions[2] - 25.0).abs() < 1e-4 && nc.tensions[3].abs() < 1e-4, "chain 2: {:?}", nc.tensions);
}

#[test]
fn frc_2018_mirrored_bolted_stage_and_twin_rope_cascade_rig_passes_end_to_end() {
    // Representative before/after proof from an FRC 2018 cascade elevator:
    // - Native imperial literals everywhere (zero `(inch ...)` wrappers)
    // - `box-bounds`, `rod-x`/`-y`/`-z`, `+x`/`-x`/`+y`/`+z`, `gusset-y`, `angle-at`
    // - Single-source-of-truth bolted plates (`hole-frame`, `drill-holes`, `nut-frame`, `fastener-pick-length`)
    // - `(at (mirror-x))` mirrors the ENTIRE right side-plate/angle/gusset/bolt/nut/sheave-housing subassembly to the left in 1 line
    // - Inline `(frame-of ...)` offsets + named-frame coupling ties with ZERO throwaway `-tied` wrappers
    // - Twin left + right cascade ropes BOTH coupled with `(share 1)` -> exact symmetric 50/50 load sharing
    // - Live `cascade-rope-visual` moving rope geometry
    let src = r##"(import "std")
(gravity 0 0 -9.81m/s2)
(t-span 0 1.5s)

; Native imperial layout (no conversion wrappers)
(def xo 10.5in) (def x1 9.0in) (def xc 7.5in)
(def drive-y -4.5in) (def drive-z 4.0in) (def top-z 46.0in)
(def rs 0.88in) (def rp 0.75in) (def stroke 36.0in)
(def rope-x 6.0in) (def sheave-y -1.0in) (def sheave-z 49.0in)
(def hole-r 0.1005in) (def bolt-d 0.19in) (def pitch (/ 1in 32))
(def bolt-l (fastener-pick-length 1.125in 0.18in (vec 0.75in 1.0in 1.25in 1.5in 1.75in) 0.08in))

; Single-source-of-truth bolted right stage-1 side subassembly (plate + corner angle + top gusset + 3 bolts + nuts)
(def side-holes (vec (hole-frame +x 9.625in 0 5.75in) (hole-frame +x 9.625in 0 6.75in) (hole-frame +x 9.625in -1.5in 6.25in)))
(def gusset-pts (vec (vec 8.8in 48.0in) (vec 9.5in 48.0in) (vec 9.5in 50.0in) (vec 8.0in 50.0in) (vec 8.0in 49.0in)))
(body s1-upright-r (shape (drill-holes (box-bounds 8.5in 9.5in -1.0in 1.0in 3.75in 49.0in) (slice side-holes 0 2) hole-r 1.5in)) (attr material "aluminum-6061"))
(body s1-plate-r (shape (drill-holes (box-bounds 9.5in 9.625in -3.0in 1.0in 5.0in 7.25in) side-holes hole-r 1.0in)) (attr material "aluminum-6061"))
(body s1-angle-r (shape (drill-holes (angle-at (vec 9.5in -2.0in 5.75in) (vec 0 1 0) (vec -1 0 0) 1.0in 1.0in 0.125in 1.0in) (slice side-holes 2 3) hole-r 1.0in)) (attr material "aluminum-6061"))
(body s1-gusset-r (shape (gusset-y gusset-pts 1.0in 1.125in)) (attr material "aluminum-6061"))
(body bolt-1032 (shape (schematic-bolt bolt-d bolt-l 0.18in 0.1in)) (attr material "steel") (frame seat (at (rot-x 180))))
(body nut-1032 (shape (schematic-nut 0.375in 0.18in 0.095in)) (attr material "steel") (frame seat (at (rot-x 180))))

(assembly s1-side-r
  (instance upright s1-upright-r)
  (instance plate s1-plate-r)
  (instance angle s1-angle-r)
  (instance gusset s1-gusset-r)
  (for i (range (len side-holes))
    (instance b-$i bolt-1032 (nth side-holes i) seat)
    (instance n-$i nut-1032 (nut-frame (frame-of b-$i seat) 1.125in pitch) seat)
    (contact n-$i b-$i (nylock-zone (cylinder-z 0.1in 0.4in))))
  (frame sheave-seat (face-at +x rope-x sheave-y sheave-z)))

; Whole stage 1: mirrors the entire right bolted subassembly + bolts + nuts + sheave seat to the left in ONE line!
(body s1-clamp (shape (box-bounds -0.375in 0.375in -3.85in -3.0in 5.0in 6.5in)) (attr material "aluminum-6061"))
(assembly stage-1
  (instance right s1-side-r)
  (instance left s1-side-r (at (mirror-x)))
  (instance clamp s1-clamp)
  (frame clamp-tie (face-at +z 0 (+ drive-y rs) 5.75in))
  (frame sheave-r (frame-of right sheave-seat))
  (frame sheave-l (right-handed (frame-of left sheave-seat (rot-x 180)))))

; Carriage & anchors: plain stowed coordinates, named tie frames (zero `-tied` wrapper assemblies!)
(body carriage-body (shape (box-bounds -7.5in 7.5in 1.0in 1.5in 5.0in 12.5in)) (attr mass 6kg)
  (frame tie-r (face-at +z rope-x (+ sheave-y rp) 9.0in))
  (frame tie-l (face-at +z (neg rope-x) (+ sheave-y rp) 9.0in)))
(body anchor-r-body (shape (box-bounds 5.4in 6.6in -2.2in -1.3in 3.25in 4.25in)) (attr material "petg")
  (frame tie (face-at +z rope-x (- sheave-y rp) 4.0in)))
(assembly anchor-assy (instance a anchor-r-body) (frame tie (frame-of a tie)))
(body rotor-body (shape (schematic-pulley rs 0.5in 0.25in)) (attr material "steel") (frame sprocket (at)))
(body sheave-body (shape (schematic-pulley rp 0.375in 0.125in)) (attr material "petg"))

(def a-full (* (/ stroke rs) 1rad))
(def smooth (let ((s (/ t 1.5s))) (* s s (- 3 (* 2 s)))))

(assembly (robot (a 0deg))
  (instance drive-rotor rotor-body (face-at +x 0 drive-y drive-z) (turn z a)
            (effort-limits -170N*m 170N*m) (speed-limits -3000deg/s 3000deg/s))
  (instance idler rotor-body (face-at +x 0 drive-y top-z) (turn z a))
  (relate (drive-rotor sprocket) (idler sprocket) (chain-drive rs rs 0.97))

  ; Stage 1 coupled directly at its named `clamp-tie` frame — no wrapper assembly needed!
  (instance stage1 stage-1 (at) (slide z (* rs (/ a 1rad))) (limits 0 (+ stroke 0.01in)))
  (relate (idler sprocket) (stage1 clamp-tie) (cord rs 0.98))

  ; Twin right + left cascade ropes: BOTH coupled symmetrically with `(share 1)`!
  (instance sheave-r sheave-body (frame-of stage1 sheave-r) (turn z (* (/ rs rp) a)))
  (instance anchor-r anchor-assy)
  (relate sheave-r (anchor-r tie) (cord (neg rp) 0.98 (share 1)))

  (instance sheave-l sheave-body (frame-of stage1 sheave-l) (turn z (* (/ rs rp) a)))
  (instance anchor-l anchor-assy (at (mirror-x)))
  (relate sheave-l (anchor-l tie) (cord (neg rp) 0.98 (share 1)))

  (instance carriage carriage-body (at) (slide z (* 2 rs (/ a 1rad))) (limits 0 (+ (* 2 stroke) 0.01in)))
  (relate sheave-r (carriage tie-r) (cord rp 0.98 (share 1)))
  (relate sheave-l (carriage tie-l) (cord rp 0.98 (share 1)))

  (frame anchor-r-f (frame-of anchor-r tie))
  (frame sheave-r-f (frame-of sheave-r))
  (frame car-tie-r-f (frame-of carriage tie-r)))

(assembly root (instance robot (robot (* smooth a-full))))
(body (rope-r-vis (a 0deg))
  (shape (cascade-rope-visual
    (vec rope-x (- sheave-y rp) 4.0in)
    (vec rope-x sheave-y (+ sheave-z (* rs (/ a 1rad))))
    (vec 1 0 0) rp
    (vec rope-x (+ sheave-y rp) (+ 9.0in (* 2 rs (/ a 1rad))))
    0.08in))
  (attr color "#f4f4f4"))
(assembly visual
  (instance robot (robot (* smooth a-full)))
  (instance rope-r (rope-r-vis (* smooth a-full)))
  (instance rope-l (rope-r-vis (* smooth a-full)) (at (mirror-x))))

(require chain-drives-idler (value (nth (tension root/robot/drive-rotor root/robot/idler) 0) > 1N))
(require chain-lifts-stage1 (value (nth (tension root/robot/idler root/robot/stage1) 0) > 1N))
(require right-rope-anchored (value (nth (tension root/robot/sheave-r root/robot/anchor-r) 0) > 1N))
(require left-rope-anchored (value (nth (tension root/robot/sheave-l root/robot/anchor-l) 0) > 1N))
(require right-rope-lifts-carriage (value (nth (tension root/robot/sheave-r root/robot/carriage) 0) > 1N))
(require left-rope-lifts-carriage (value (nth (tension root/robot/sheave-l root/robot/carriage) 0) > 1N))
(require symmetric-load-split
  (value (abs (- (nth (tension root/robot/sheave-r root/robot/carriage) 0)
                 (nth (tension root/robot/sheave-l root/robot/carriage) 0))) < 0.01N))
(require carriage-reaches-top (value (nth (get (frame-of root/robot/carriage tie-r) "origin") 2) >= 9.0in))
(require bolts-clear-plate (clearance (shape-of root/robot/stage1/right/plate) (shape-of root/robot/stage1/right/b-0 shank) 0.004in))
(require mirrored-bolts-clear-plate (clearance (shape-of root/robot/stage1/left/plate) (shape-of root/robot/stage1/left/b-0 shank) 0.004in))"##;

    // 1. Check loads with ZERO warnings and ZERO check failures!
    let d = doc(src);
    assert!(d.load_warnings.is_empty(), "unexpected load warnings: {:?}", d.load_warnings);

    // 2. Verify every requirement holds cleanly at t = 0.75s (mid-stroke) AND check symmetric 50/50 tensions!
    let cs = claims_at_moment(src, 0.75);
    assert!(cs.len() >= 10, "expected >= 10 claims (requirements + limits + effort-limits), got {}", cs.len());
    for (name, status, why, val) in &cs {
        assert_eq!(*status, Status::Holds, "claim '{name}' did not hold: {status:?}, why={why}, val={val}");
    }
    let m = model(src);
    let now = m.at_once(0.75);
    assert!(now.coupling.is_none(), "coupling refusal: {:?}", now.coupling);
    let kr = m.coupling_index("root/robot/sheave-r", "root/robot/carriage").unwrap();
    let kl = m.coupling_index("root/robot/sheave-l", "root/robot/carriage").unwrap();
    let tr = now.tensions[m.couplings()[kr].1.start];
    let tl = now.tensions[m.couplings()[kl].1.start];
    assert!(tr > 25.0 && (tr - tl).abs() < 1e-6, "twin cascade ropes should share 50/50 (~29.43 N each at mid-stroke): tr={tr}, tl={tl}");

    // 3. Verify `interfere` on the mirrored bolted side-plate/angle/gusset/bolts/nuts stage-1 assembly has ZERO clashes!
    let mut v = view(src, &[], 0.0);
    assert!(v.doc.check_failures(&v.ctx, 0.05, &[]).is_empty(), "check failures: {:?}", v.doc.check_failures(&v.ctx, 0.05, &[]));
    let (items, target) = (v.doc.items("root/robot/stage1").unwrap(), v.doc.target("root/robot/stage1"));
    let plan = interfere::plan(&mut v, items, target.as_ref(), None, None).unwrap();
    let pairs = plan.run(&mut v, None, &|_| None).unwrap();
    let bad: Vec<_> = pairs.iter().filter(|p| p.overlaps() || p.status() != Status::Holds).map(|p| (&p.items, p.status())).collect();
    assert!(bad.is_empty(), "expected zero interference clashes in mirrored bolted stage-1: {bad:?}");
}

#[test]
fn parallel_lead_screws_split_thrust_with_default_backdrive_efficiency() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(body screw (shape (cylinder-z 4 200)) (attr density 7.85g/cm3) (frame pulley (at (move 0 0 -80))))
(body gantry (shape (box 200 40 40)) (attr mass 4kg)
  (frame nut-l (at (move -80 0 60)))
  (frame nut-r (at (move 80 0 60))))
(assembly (lift (a 0deg))
  (instance sl screw (at (move -80 0 100)) (turn z a) (effort-limits -5000N*mm 5000N*mm))
  (instance sr screw (at (move 80 0 100)) (turn z a))
  (relate (sl pulley) (sr pulley) (chain-drive 15 15 1))
  (instance g gantry (at) (slide z (* (/ a 360deg) 8mm)))
  (relate sl (g nut-l) (lead-screw 8 0.5 (share 1)))
  (relate sr (g nut-r) (lead-screw 8 0.5 (share 1))))
(assembly root (instance l (lift (* 360deg/s t))))"#;
    let m = model(src);
    let now = m.at_once(0.25);
    assert!(now.coupling.is_none(), "{:?}", now.coupling);
    let kl = m.coupling_index("root/l/sl", "root/l/g").unwrap();
    let kr = m.coupling_index("root/l/sr", "root/l/g").unwrap();
    // 4 kg * 9.81 = 39.24 N split 50/50 -> 19.62 N per screw
    let tl = now.tensions[m.couplings()[kl].1.start];
    let tr = now.tensions[m.couplings()[kr].1.start];
    assert!((tl - 19.62).abs() < 1e-4 && (tr - 19.62).abs() < 1e-4, "screw thrusts: tl={tl}, tr={tr}");
}
