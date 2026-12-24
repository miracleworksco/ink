//! `motion::carried`: what counts as two parts riding one rigid carrier. A wrong yes would carry one pose's
//! proof across motion it never saw, so every way of not riding is a control here.
use super::*;
use crate::motion::carried;
use ink_core::eval::eval_point;
use ink_core::graph::Fingerprint;

const PARTS: &str = "(import \"std\")\n(t-span 0 1s)\n(def u (/ t 1s))\n(body block (shape (box 12 12 2)))\n(body pin (shape (cylinder-z 2 6)))\n";

fn riders(rest: &str, span: (f64, f64)) -> (ModelView, Vec<crate::Item>) {
    let mut v = view(&format!("{PARTS}{rest}"), span);
    v.set_motion(Some(span)).unwrap();
    let items = v.doc.items("root").unwrap();
    (v, items)
}

fn rides(rest: &str) -> Option<usize> {
    let (mut v, items) = riders(rest, (0.0, 1.0));
    carried(&mut v, &items[0], &items[1]).map(|c| c.links())
}

fn key(rest: &str, span: (f64, f64), asked: &str) -> u128 {
    let (mut v, items) = riders(rest, span);
    let c = carried(&mut v, &items[0], &items[1]).expect("riding");
    c.key(&v, Fingerprint::default().str(asked))
}

const PAYLOAD: &str = "(assembly pay (instance a block) (instance b pin (at (move 1 0 0))))\n";

#[test]
fn a_pair_under_one_moving_instance_rides_it() {
    for (carrier, links) in [
        ("(assembly root (instance p pay (at (move 5 0 0)) (slide x (* 40 u))))", 1),
        ("(assembly root (instance p pay (at (rot-x 90) (move 30 -4 7)) (turn z (* 80deg u))))", 1),
        ("(assembly root (instance p pay (at (mirror-x) (move 50 0 0)) (turn z (* 80deg u))))", 1),
        ("(assembly car (instance q pay (at (move 0 0 10)) (turn z (* 60deg u))))\n(assembly root (instance p car (at) (slide x (* 40 u))))", 2),
        // The inner instance is still: only the outer link carries.
        ("(assembly car (instance q pay (at (move 0 0 10))))\n(assembly root (instance p car (at) (slide x (* 40 u))))", 1),
    ] {
        assert_eq!(rides(&format!("{PAYLOAD}{carrier}")), Some(links), "{carrier}");
    }
}

#[test]
fn a_frame_reference_needs_a_fixed_offset_throughout_the_span() {
    let pair = |drive: &str, placement: &str| {
        format!("(param phase 0) (assembly root (instance a block (at (rot-z phase) (rot-y 90) (move 7 0 0)) {drive}) (instance b pin {placement}))")
    };
    for drive in ["(slide z (* 10 u))", "(turn x (* 90 u))"] {
        let rest = pair(drive, "(at (rot-y -180) (rot-z (neg phase)) (move 0 0 -7) (frame-of a))");
        let (mut v, items) = riders(&rest, (0., 1.));
        for [i, j] in [[0, 1], [1, 0]] {
            let c = carried(&mut v, &items[i], &items[j]).expect("attached to a");
            assert_eq!(c.poses[i].t, [0.; 3]);
            assert_eq!(c.poses[j].t, [0., 0., -7.]);
        }
        assert_eq!(rides(&pair(drive, "(frame-of a (move 3 4 5))")), Some(1));
        assert_eq!(rides(&pair(drive, "(frame-of a)")), Some(1));
        for placed in [
            "(frame-of a) (turn z (* 1e-9deg u))",
            "(frame-of a) (slide x (* 1e-9 u))",
            "(at (move 0 0 (ranged 0 2)) (frame-of a))",
            // Zero at both ends and at the middle.
            "(at (move 0 0 (* u (- 1 u) (- u 0.5))) (frame-of a))",
        ] {
            assert_eq!(rides(&pair(drive, placed)), None, "{drive} {placed}");
        }
    }
}

/// Each names the drive for itself: a carriage on a slide, and the screw in it on the same slide.
#[test]
fn two_parts_on_one_slide_ride_it() {
    let pair = |a: &str, b: &str| format!("(assembly root (instance a block {a}) (instance b pin {b}))");
    let at = "(at (rot-x 30) (move 0.1 5 0.3))";
    let slide = "(slide x (* 40 u))";
    for a in ["(at)", "(at (move 7 0 0.1))", at, "(at (rot-x -90))"] {
        assert_eq!(rides(&pair(&format!("{a} {slide}"), &format!("{at} {slide}"))), Some(1), "{a}");
    }
    let halves = format!("(assembly half (instance part block))\n(assembly root (instance l half (at) {slide}) (instance r half (at (move 9 0 0)) {slide}))");
    assert_eq!(rides(&halves), Some(1));
    let placed = "(at (move (* 40 u) 0 0))";
    assert_eq!(rides(&pair(placed, placed)), Some(1));
    for (a, b) in [
        ("(at) (slide x (* 40 u))", "(at) (slide x (* 40.001 u))"),
        ("(at) (slide x (* 40 u))", "(at) (slide y (* 40 u))"),
        ("(at) (slide x (* 40 u))", "(at (rot-z 1e-6)) (slide x (* 40 u))"),
        ("(at) (slide x (* 40 u))", "(at (rot-z 180)) (slide x (* 40 u))"),
        ("(at) (slide x (* 40 u))", "(at (move (* 1e-9 u) 0 0)) (slide x (* 40 u))"),
        // One turn about two axes.
        ("(at) (turn z (* 80deg u))", "(at (move 5 0 0)) (turn z (* 80deg u))"),
    ] {
        assert_eq!(rides(&pair(a, b)), None, "{a} {b}");
    }
}

#[test]
fn two_followers_of_one_moving_frame_share_the_carrier() {
    let src = "(body arm (shape (box 20 10 1)) (frame end (at (move 10 0 0))))
        (assembly root (instance r arm (at) (turn z (* 60 u)))
            (instance a block (frame-of r end)) (instance b pin (frame-of r (move 10 1 0))))";
    let (mut v, items) = riders(src, (0., 1.));
    let c = carried(&mut v, &items[1], &items[2]).unwrap();
    assert_eq!(c.poses.map(|p| p.t), [[10., 0., 0.], [10., 1., 0.]]);
    let chain = src.replace("(frame-of r (move 10 1 0))", "(frame-of a (move 0 1 0))");
    let (mut nested, parts) = riders(&chain, (0., 1.));
    assert!(carried(&mut nested, &parts[1], &parts[2]).is_some());
    // An offset recorded for the original placement cannot certify an edited item.
    let mut changed = items[2].clone();
    changed.instance.as_mut().unwrap().1 = items[1].instance.as_ref().unwrap().1;
    assert!(carried(&mut v, &items[1], &changed).is_none());
}

#[test]
fn the_carrier_frame_reads_each_solid_as_the_world_does_at_every_moment() {
    let src = format!("{PAYLOAD}(assembly car (instance q pay (at (move 0 0 10)) (turn z (* 60deg u))))\n(assembly root (instance p car (at (rot-x 30)) (slide x (* 40 u))))");
    let (mut v, items) = riders(&src, (0.0, 1.0));
    let c = carried(&mut v, &items[0], &items[1]).unwrap();
    for (k, it) in items.iter().enumerate() {
        let world = v.doc.placed_field(it);
        let (world, local) = (Tape::new(&v.doc.g, world), Tape::new(&v.doc.g, c.fields[k]));
        assert!(!v.doc.g.depends_on_t(c.fields[k]));
        for step in 0..=20 {
            let t = f64::from(step) / 20.0;
            let p = [7.0 + 31.0 * t, 3.0 - 9.0 * t, 11.0 * t - 2.0];
            let at = Ctx { t, t_span: None, ..v.ctx.clone() };
            let x = c.local(&v, p, t).unwrap();
            let (w, l) = (eval_point(&world, &at, p), eval_point(&local, &at, x));
            assert!((w - l).abs() < 1e-9, "{w} {l} at t = {t}");
        }
    }
}

#[test]
fn any_motion_of_one_part_inside_the_carrier_stops_the_ride() {
    let on = |inside: &str| rides(&format!("{inside}(assembly root (instance p pay (at (move 5 0 0)) (slide x (* 40 u))))"));
    assert_eq!(on(PAYLOAD), Some(1));
    for inside in [
        // A drive of its own, however small.
        "(assembly pay (instance a block) (instance b pin (at (move 1 0 0)) (slide x (* 1e-9 u))))\n",
        "(assembly pay (instance a block) (instance b pin (at (move 1 0 0)) (turn z (* 1e-9deg u))))\n",
        // A bump that only arrives late in the span.
        "(assembly pay (instance a block) (instance b pin (at (move 1 0 (* 3 (clamp (* 10 (- u 0.9)) 0 1))))))\n",
        // A shape that changes with the clock, placed still.
        "(body grows (shape (cylinder-z (+ 2 (clamp (* 10 (- u 0.9)) 0 1)) 6)))\n(assembly pay (instance a block) (instance b grows (at (move 1 0 0))))\n",
        // A placement ranged inside the carrier.
        "(assembly pay (instance a block) (instance b pin (at (move (ranged 0 2) 0 0))))\n",
    ] {
        assert_eq!(on(inside), None, "{inside}");
    }
    // Parts that do not move at all ride nothing: they are asked as they stand.
    assert_eq!(rides(&format!("{PAYLOAD}(assembly root (instance p pay (at (move 5 0 0))))")), None);
}

#[test]
fn an_error_band_in_the_carrier_is_not_carried_and_one_in_a_part_stays_in_its_field() {
    let src = "(param r 2)\n(param reach 40)\n(body peg (shape (cylinder-z r 6)))\n(assembly pay (instance a block) (instance b peg))\n\
        (assembly root (instance p pay (at) (slide x (* reach u))))";
    let (mut v, items) = riders(src, (0.0, 1.0));
    assert!(carried(&mut v, &items[0], &items[1]).is_some());
    // A band on the part's own radius: the frame is still one frame, and the field still reads the param the
    // claim checker will range.
    let r = v.doc.param_index("r").unwrap();
    v.doc.allowances.push((r, 0.1));
    let c = carried(&mut v, &items[0], &items[1]).expect("the carrier reads no band");
    assert!(v.doc.params_read(&[c.fields[1]]).contains(&r));
    let banded = c.key(&v, &mut Fingerprint::default());
    v.doc.allowances[0].1 = 0.2;
    assert_ne!(banded, c.key(&v, &mut Fingerprint::default()), "another band is another question");
    // A band on the carrier's own travel: a range of frames, never answered in one.
    let reach = v.doc.param_index("reach").unwrap();
    v.doc.allowances.push((reach, 0.1));
    assert!(carried(&mut v, &items[0], &items[1]).is_none());
}

#[test]
fn the_key_changes_with_everything_the_answer_depends_on() {
    let carrier = |speed: f64| format!("(assembly root (instance p pay (at (move 5 0 0)) (slide x (* {speed} u))))");
    let base = format!("{PAYLOAD}{}", carrier(40.0));
    let k = key(&base, (0.0, 1.0), "zone");
    assert_eq!(k, key(&base, (0.0, 1.0), "zone"), "one question, one key");
    let moved = "(assembly pay (instance a block) (instance b pin (at (move 1.001 0 0))))\n";
    let reshaped = "(body pin2 (shape (cylinder-z 2.001 6)))\n(assembly pay (instance a block) (instance b pin2 (at (move 1 0 0))))\n";
    for (what, other) in [
        ("the drive", key(&format!("{PAYLOAD}{}", carrier(41.0)), (0.0, 1.0), "zone")),
        ("the span", key(&base, (0.0, 0.5), "zone")),
        ("a placement in the carrier", key(&format!("{moved}{}", carrier(40.0)), (0.0, 1.0), "zone")),
        ("a shape", key(&format!("{reshaped}{}", carrier(40.0)), (0.0, 1.0), "zone")),
        ("what was asked", key(&base, (0.0, 1.0), "another zone")),
    ] {
        assert_ne!(k, other, "{what}");
    }
    assert_ne!(crate::motion::Carried::certificate(k, ["root/p/a", "root/p/b"]), crate::motion::Carried::certificate(k, ["root/q/a", "root/q/b"]));
}

#[test]
fn a_sibling_mounted_by_a_non_trivial_mount_frame_still_rides_its_carrier() {
    let src = r#"(body hub (shape (box 12 12 4)) (frame seat (at (rot-y 90) (move 6 0 2))))
        (body housing (shape (box 10 10 6)) (frame mount (at (rot-x 180) (move 0 0 -3))))
        (assembly (drive (q 0))
          (instance case housing)
          (instance shaft pin (at (move 2 0 3)) (turn z q))
          (frame mount (frame-of case mount))
          (frame output (frame-of shaft)))
        (assembly root
          (instance h hub (at (move -10.05 0 40)) (turn z (* 45deg (sin (* 90deg/s t)))))
          (instance d (drive (* 30deg (sin (* 180deg/s t)))) (frame-of h seat) mount))"#;
    let (mut v, items) = riders(src, (0.0, 4.0));
    let yoke = items.iter().find(|i| i.label == "root/h").unwrap();
    let case = items.iter().find(|i| i.label == "root/d/case").unwrap();
    let shaft = items.iter().find(|i| i.label == "root/d/shaft").unwrap();
    assert!(carried(&mut v, yoke, case).is_some(), "yoke and mounted drive case share the pan carrier");
    assert!(carried(&mut v, yoke, shaft).is_none(), "turning drive output does not ride rigidly with the yoke");
}
