use super::*;

fn span_source(drive: &str, cut: &str) -> String {
    format!(
        r#"(import "std")
      {drive}
      (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
      (assembly root
        (instance a socket (at (rot-y 90)))
        (instance b socket (at (rot-y -90) (move u 0 0)))
        (wiring loom (clearance 0.1) (wire lead a/p b/p (fep-wire 24) {cut})))"#
    )
}

fn span(drive: &str, cut: &str) -> R<Doc> {
    Doc::load_str_in(&CORE, &span_source(drive, cut), "t", Path::new("."), &[])
}

/// One mistyped in meters, or a real coil, is not worked out, moving or still, before a way or the parts about it are looked for as far as it goes.
#[test]
fn one_far_too_long_is_soon_said_to_be() {
    for drive in ["(param u 100 (limits 90 110))", "(def u 100)"] {
        for (cut, meant) in [("(length 150000)", Some("did you mean 150.0 mm? It is 150000.0 mm long")), ("(length 20000)", None)] {
            let d = span(drive, cut).unwrap();
            let text = d.asserts.iter().find(|a| a.name.contains("/laid/")).unwrap().text.clone();
            assert!(text.contains("is not worked out") && text.contains("its ends 100.0 mm apart"), "{text}");
            assert!(meant.map_or(!text.contains("did you mean"), |meant| text.contains(meant)), "{text}");
            let ctx = d.load_ctx();
            let report = claims::run_asserts(&mut view::ModelView::new(d, ctx), Some("wiring:root/loom/laid/lead"), false, Default::default()).unwrap();
            assert_eq!(report.asserts[0].check.status, claims::Status::Unknown);
        }
    }
    // One that far apart ends do not reach is too short, whatever way there is between them.
    for drive in ["(param u 5000 (limits 4990 5010))", "(def u 500000)"] {
        let d = span(drive, "(length 100)").unwrap();
        let text = &d.asserts.iter().find(|a| a.name.contains("/laid/")).unwrap().text;
        assert!(text.contains("too short") && !text.contains("mm long"), "{text}");
    }
    // The room about one of 500 m is in few cells, and one about a machine in those it was.
    let [long, short] = [5e5, 2000.].map(|far| [[ink_core::interval::I::new(-far, far); 3]]);
    assert!(crate::services::route::wide_cells(&long).0.len() <= 1000);
    assert!(crate::services::route::wide_cells(&short).0.iter().all(|(cell, _)| cell.0 == 9));
}

/// One nearly straight between parts that move apart is named, with the length to give it, at the worst of its travel: so long it is named no more. One too
/// short to reach is for its own claim to say.
#[test]
fn a_loop_with_next_to_no_slack_is_said() {
    let taut = |long: f64, moves: [&str; 2]| {
        let [says, slide] = moves;
        let src = format!(
            "{says} (body end (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins 1) (lead 4)))
             (assembly root (instance a end (at (rot-y 90))) (instance b end (at (rot-y -90) (move {slide} 0 0))) (wiring w (wire x a/p b/p (fep-wire 24) (length {long}))))"
        );
        Doc::load_str_in(&CORE, &format!("(import \"std\") {src}"), "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}")).wires_taut()
    };
    // The tips of the leads come 92 mm apart. A ninth more is 102.3 mm free, and 8 of leads.
    for moves in [["(t-span 0 1s)", "(+ 60 (* 40 (sin (* 180deg/s t))))"], ["(param d 60 (limits 60 100))", "d"]] {
        let found = taut(101.0, moves);
        assert!(found.len() == 1 && found[0].wire == "root/w/x" && (found[0].apart - 92.0).abs() < 1e-6 && (found[0].free - 93.0).abs() < 1e-6, "{found:?}");
        assert_eq!(found[0].needs, 111.0);
        assert!(taut(111.0, moves).is_empty() && taut(95.0, moves).is_empty());
    }
}

#[test]
fn moving_plugs_need_a_cut_length() {
    let result = span("(param u 100 (limits 80 120))", "");
    assert!(result.err().unwrap().message.contains("(length MM)"));
}

#[test]
fn a_live_wire_uses_the_placed_body_and_reaches_the_moving_plug() {
    let d = span("(param u 100 (limits 80 120))", "(length 130)").unwrap();
    let a = d.asserts.iter().find(|a| a.name == "wiring:root/loom/lead/clear").unwrap();
    let Claim::Clearance(wire, _, _) = a.claim else { panic!() };
    let guards = d.solves_read(&[wire]);
    assert_eq!(guards.len(), 1);
    assert!(d.guard_over(guards[0], &d.load_ctx()).unwrap().is_ok());
    let range = d.load_ctx().with_band(d.param_index("u").unwrap() as u32, (80., 120.));
    assert!(d.guard_over(guards[0], &range).unwrap().is_err());
    let mut groups = d.live_wires();
    assert_eq!(groups.len(), 1);
    let group = &mut groups[0];
    assert_eq!(group.paths, ["root/loom/lead"]);
    let mut ctx = d.load_ctx();
    for x in [100., 110.] {
        ctx.params[d.param_index("u").unwrap()] = x;
        let arcs = group.live.estimate(&ctx, &|| false).unwrap();
        assert!((arcs[0].last().unwrap().b[0] - x).abs() < 1e-6);
    }
}

#[test]
fn a_live_drawing_only_settles_the_pose_it_shows() {
    let scratch = Scratch::new("live-motion");
    let file = scratch.join("lead.ink");
    let src = span_source("(t-span 0 1s) (def u (+ 100 (* 10 (/ t 1s))))", &format!("(length {})", 130. + super::super::loose::new_mm()));
    std::fs::write(&file, src).unwrap();
    let preview = || Doc::load_guess(&CORE, &file, &[], &[], None, None, None, false).unwrap();
    let mut guess = preview();
    let mut ctx = guess.load_ctx();
    ctx.t = 1.;
    assert_eq!(guess.guessed(), 1);
    let mut items = guess.items("root").unwrap();
    let all = items.len();
    assert_eq!((guess.drop_unlaid(&mut items, &[]), items.len()), (1, all - 1), "a wire nobody has laid is not drawn");
    assert!(items.iter().all(|i| i.label != "root/loom/lead"));

    let live = Doc::load_live_drawing(&CORE, &file, &[], &[], None, None).unwrap();
    assert_eq!(live.guessed(), 0);
    let guard = live.placed_wires[0].guard;
    let guards = live.solves_read(&[guard]);
    assert_eq!(guards.len(), 1);
    assert!(live.guard_over(guards[0], &ctx).unwrap().is_err());
    let arcs = live.live_wires()[0].live.estimate(&ctx, &|| false).unwrap();
    assert!((arcs[0].last().unwrap().b[0] - 110.).abs() < 1e-6);
    assert_eq!(preview().guessed(), 0, "the live drawing is already settled");

    // Neither a preview nor a live drawing can stand in for a geometric
    // drawing of the same file, even when that drawing is loaded warm.
    let draw = Doc::load_drawing(&CORE, &file, &[]).unwrap();
    assert!(draw.solves_read(&[draw.placed_wires[0].guard]).is_empty());
}

#[test]
fn a_load_pose_cannot_answer_for_motion_or_hide_a_later_refusal() {
    use crate::view::ModelView;
    let scratch = Scratch::new("wire-at-load");
    for travel in [8, 40] {
        let file = scratch.join(format!("lead-{travel}.ink"));
        let src = span_source(&format!("(t-span 0 1s) (def u (+ 100 (* {travel} (/ t 1s))))"), "(length 130)");
        std::fs::write(&file, src).unwrap();
        let pose = || {
            let mut v = ModelView::load_pose(&CORE, &file, &[]).unwrap();
            let f = v.doc.items("root/loom/lead").unwrap()[0].shape;
            v.read(&[f]).unwrap();
            assert!(eval_point(&Tape::new(&v.doc.g, f), &v.ctx, [99., 0., 0.]) < 0.);
            let reason = v.refused_over_motion(&[f]).unwrap().message;
            assert!(reason.contains("Only the load pose"), "{reason}");
            let Claim::Value(reach, _, _) = v.doc.asserts.iter().find(|a| a.name.ends_with("/motion/reach")).unwrap().claim else { panic!() };
            assert!(v.read(&[reach]).is_err());
            assert!(!v.mass_refusals().iter().any(|(_, e)| e.message.contains("Only the load pose")));
            v.set_moment(1.).unwrap();
            assert!(v.read(&[f]).is_err());
        };
        let motion = || {
            let mut v = ModelView::load_in(&CORE, &file, &[], 1.).unwrap();
            let f = v.doc.items("root/loom/lead").unwrap()[0].shape;
            if travel == 40 {
                let why = v.read(&[f]).unwrap_err().message;
                assert!(why.contains("t="), "{why}");
                return Err(why);
            }
            v.read(&[f]).unwrap();
            assert!(v.refused_over_motion(&[f]).is_none());
            let at_end = eval_point(&Tape::new(&v.doc.g, f), &v.ctx, [107., 0., 0.]);
            assert!(at_end < 0.);
            Ok(at_end)
        };
        pose();
        let first = motion();
        pose();
        assert_eq!(motion(), first);
    }
}

#[test]
fn keep_a_walk_only_for_the_same_motion_and_cut() {
    use crate::services::route::FOUND;
    let read = |speed, length| {
        let before = FOUND.get();
        let d = span(&format!("(t-span 0 1s) (def u (+ 100 (* {speed} (/ t 1s))))"), &format!("(length {length})")).unwrap();
        let guarded = !d.solves_read(&[d.placed_wires[0].guard]).is_empty();
        (guarded, FOUND.get() - before)
    };
    // The same start pose can run out of wire later. A refusal is
    // reusable too, until a longer cut lets the wire follow again.
    assert!(!read(4, 119).0);
    assert!(read(21, 119).0);
    assert_eq!(read(21, 119), (true, 0));
    assert!(!read(21, 130).0);
    assert_eq!(read(21, 130), (false, 0));
}

#[test]
fn an_offset_of_zero_reuses_the_walk_but_moving_it_loses_the_rest() {
    use crate::services::route::FOUND;
    let src = span_source("(t-span 0 1s)", "(length 123)").replace("(assembly root", "(assembly (slide (u 100))");
    let src = format!("{src} (assembly root (instance head (slide (+ 100 (* 7 (/ t 1s))))))");
    let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap();
    let before = FOUND.get();
    let with = d.with_coordinates("root").unwrap();
    assert_eq!(FOUND.get(), before);
    let guard = with.assembly("root/head").unwrap().free_wires[0].guard;
    let guards = with.solves_read(&[guard]);
    assert_eq!(guards.len(), 1);
    let mut ctx = with.load_ctx();
    assert!(with.guard_over(guards[0], &ctx).unwrap().is_ok());
    ctx.params[with.coords[0].param] = 1.;
    assert!(with.guard_over(guards[0], &ctx).unwrap().is_err());
}

#[test]
fn a_free_wire_follows_t_between_its_plugs() {
    let mut d = span("(t-span 0 1s) (def u (+ 100 (* 10 (/ t 1s))))", "(length 130)").unwrap();
    let shape = d.items("root/loom/lead").unwrap()[0].shape;
    assert!(d.g.depends_on_t(shape));
    let tape = Tape::new(&d.g, shape);
    let a = d.asserts.iter().find(|a| a.name == "wiring:root/loom/lead/clear").unwrap();
    assert!(!d.asserts.iter().any(|a| a.name.ends_with("/motion/clear")));
    let Claim::Clearance(_, parts, _) = a.claim else { panic!() };
    let parts = Tape::new(&d.g, parts);
    let contacts = d.relations_under("root");
    let socket = contacts.iter().find(|r| r.a == "root/loom/lead" && r.b == "root/b").unwrap().zone.unwrap();
    let socket = Tape::new(&d.g, socket);
    let mut ctx = d.load_ctx();
    for t in [0., 0.37, 1.] {
        ctx.t = t;
        // Its socket may touch the lead, but the rest of the
        // moving part must still count in the clearance claim.
        assert!(eval_point(&socket, &ctx, [100.1 + 10. * t, 0., 0.]) < 0.);
        assert!(eval_point(&socket, &ctx, [102. + 10. * t, 0., 0.]) > 0.);
        assert!(eval_point(&parts, &ctx, [100.1 + 10. * t, 0., 0.]) > 0.);
        assert!(eval_point(&parts, &ctx, [102. + 10. * t, 0., 0.]) < 0.);
        assert!(eval_point(&tape, &ctx, [99. + 10. * t, 0., 0.]) < 0.);
    }
}

/// It goes on as its ends do, by the fit shown of it, so it is proven clear of what is out of its way however they stand:
/// turned, turning, or slid at an angle.
#[test]
fn a_free_wire_is_followed_from_ends_at_any_angle() {
    for (a, b, cut) in [
        ("20", "(rot-z 10) (move (+ 100 (* 10 u)) 0 0)", 125.),
        ("(+ 20 (* 15 u))", "(rot-z (* -25 u)) (move (+ 100 (* 10 u)) (* 6 u) 0)", 125.),
        ("0", "(move (+ 60.1 (* 5 u)) (- 14.5 (* 2.9 u)) (- -14.6 (* 15.8 u)))", 75.2),
    ] {
        let src = format!(
            r#"(import "std") (t-span 0 1s) (def u (/ t 1s))
            (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
            (body wall (shape (box 400 400 10)))
            (assembly root (instance wall wall (at (move 50 0 130))) (instance a socket (at (rot-y 90) (rot-z {a}))) (instance b socket (at (rot-y -90) {b}))
              (wiring loom (wire lead a/p b/p (fep-wire 24) (length {cut}))))"#
        );
        let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap();
        let ctx = d.ctx_at(&[], 0.).unwrap().0;
        let mut v = view::ModelView::new(d, ctx);
        v.set_motion(v.doc.t_span).unwrap();
        let [lead, wall] = ["root/loom/lead", "root/wall"].map(|p| v.doc.items(p).unwrap().remove(0)).map(|it| v.doc.placed_field(&it));
        assert!(v.doc.g.depends_on_t(lead), "{b}");
        let c = claims::check(&mut v, Claim::Disjoint(lead, wall), None, Default::default()).unwrap();
        assert_eq!(c.status, claims::Status::Holds, "{b}: {:?}", c.evidence);
    }
}

#[test]
fn a_terminal_cannot_put_a_wall_across_the_lead_or_the_insulated_wire() {
    let src = r#"(import "std")
        (param x-end 100 (limits 95 105))
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body closed (shape (min (box-bounds -2 2 -2 2 -4 0) (box-bounds -6 6 -6 6 1.5 2.5)))
          (port p (at) (pins pin) (lead 4)))
        (assembly root
          (instance a plug (at (rot-y 90)))
          (instance b closed (at (rot-y -90) (move x-end 0 0)))
          (wiring loom (wire lead a/p b/p (fep-wire 24) (length 130))))"#;
    // A larger air gap cannot allow the terminal to extend into the loop.
    let lip = src.replace("-6 6 -6 6 1.5 2.5", "0.33 3 -3 3 1 9").replace("(wiring loom", "(wiring loom (clearance 5)");
    // Even wholly inside the rim, metal cannot cross the insulated wire.
    let rim = src.replace("1.5 2.5", "4.2 4.8").replace("(wiring loom", "(wiring loom (clearance 0.5)");
    let timed = rim.replace("(param x-end 100 (limits 95 105))", "(t-span 0 1s) (def x-end (+ 100 (* 5 (/ t 1s))))");
    for case in [src, &lip, &rim, &timed] {
        let error = lies(case).err().expect("a wall across the lead");
        assert!(error.message.contains("loom/lead") && error.message.contains("root/b"), "{error:?}");
    }
    let still = rim.replace("(param x-end 100 (limits 95 105))", "(def x-end 100)");
    let error = lies(&still).err().expect("a wall across the wire");
    assert!(error.message.contains("lead") && error.message.contains("root/b"), "{error:?}");
}

#[test]
fn filament_tube_draws_at_all_four_corners() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/filament-tube.ink");
    let d = Doc::load_drawing(&CORE, &file, &[]).unwrap();
    for name in ["head-x", "head-y"] {
        let k = d.param_index(name).unwrap();
        assert!(matches!(d.live()[k].0, crate::Live::Rebuild));
        let live = d.live_with_wires(None);
        assert!(matches!(live[k].0, crate::Live::Sweep), "{name}: {:?}", live[k]);
    }
    let mut live = d.live_wires().pop().unwrap();
    assert_eq!(live.paths, ["printer/feed/tube"]);
    let mut ctx = d.load_ctx();
    for (x, y) in [(-125., 0.), (125., 0.), (125., 260.), (-125., 260.)] {
        ctx.params[d.param_index("head-x").unwrap()] = x;
        ctx.params[d.param_index("head-y").unwrap()] = y;
        let arcs = live.live.estimate(&ctx, &|| false).unwrap();
        assert!((ink_route::path_length(&arcs[0]) - 390.).abs() < 1e-6);
    }
}

#[test]
fn six_arm_loops_follow_five_joints() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/arm-leads.ink");
    let d = Doc::load_file_in(&CORE, &file, &[]).unwrap();
    let mut live = d.live_wires();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].paths.len(), 6);
    let arm = d.assembly("arm").unwrap();
    for (name, length) in [("yaw-lead", 70.), ("past-yaw", 95.), ("shoulder-lead", 85.), ("elbow-lead", 75.), ("pitch-lead", 80.), ("roll-lead", 70.)] {
        let w = arm.wirings[0].wires.iter().find(|w| w.name == name).unwrap();
        assert_eq!((w.cores.len(), w.length), (3, length));
    }
    let reach: Vec<_> = d.asserts.iter().filter(|a| a.name.ends_with("/motion/reach")).collect();
    assert_eq!(reach.len(), 6);
    for a in reach {
        let Claim::Value(v, _, _) = a.claim else { panic!() };
        assert!(d.solves_read(&[v]).is_empty(), "{}", a.name);
        assert!(d.load_eval(v) > 0., "{}", a.name);
    }
    let mut ctx = d.load_ctx();
    for (idx, name) in ["yaw", "shoulder", "elbow", "pitch", "roll"].iter().enumerate() {
        ctx.params[d.param_index(name).unwrap()] = idx as f64 + 1.;
        let arcs = live[0].live.estimate(&ctx, &|| false).unwrap();
        assert_eq!(arcs.len(), 6);
    }
}

#[test]
fn a_jump_leaves_a_gap_in_clearance_but_the_lead_tips_can_still_reach() {
    let mut d = span("(t-span 0 1s) (def u (select (- t 0.37s) 100 97))", "(length 130)").unwrap();
    let shape = d.items("root/loom/lead").unwrap()[0].shape;
    let ctx = d.load_ctx();
    let err = d.estimates_apply_over(&[shape], &ctx.params, (0., 1.)).unwrap_err();
    assert!(err.contains("jumps") && err.contains("no path") && err.matches("fitted paths").count() == 2, "{err}");
    let claim = d.asserts.iter().find(|a| a.name.ends_with("/motion/reach")).unwrap();
    let Claim::Value(v, _, _) = claim.claim else { panic!() };
    assert!(d.load_eval(v) > 0. && claim.text.contains("straight way"), "{}", claim.text);
}

#[test]
fn a_refusal_over_time_names_the_moment_and_bars_the_load_shape() {
    let mut d = span("(t-span 0 1s) (def u (+ 100 (* 40 (/ t 1s))))", "(length 130)").unwrap();
    let shape = d.items("root/loom/lead").unwrap()[0].shape;
    let roots = d.solves_read(&[shape]);
    let ctx = d.load_ctx();
    assert_eq!(roots.len(), 1);
    assert!(d.guard_over(roots[0], &ctx).unwrap().is_ok());
    let err = d.estimates_apply_over(&[shape], &ctx.params, (0., 1.)).unwrap_err();
    assert!(err.contains("not settled") && err.contains("t="), "{err}");
    assert!(
        err.contains("By estimate it needs 140.0 mm, 10.0 mm more than it has. That is at t=1. To change: give it 12.0 mm more length, (stretch 142mm): it lies so at t=1"),
        "{err}"
    );
    let a = d.asserts.iter().find(|a| a.name.ends_with("/motion/reach")).unwrap();
    // Its ends come farther apart than all of it: that is no question of where it hangs.
    let Claim::Value(v, _, _) = a.claim else { panic!() };
    assert!(d.solves_read(&[v]).is_empty() && d.load_eval(v) < 0. && a.text.contains("At t=1"), "{}", a.text);
}

#[test]
fn impossible_at_load_is_a_located_failure_and_does_not_invent_a_wire() {
    let mut d = span("(param u 140 (limits 80 150))", "(length 130)").unwrap();
    let shape = d.items("root/loom/lead").unwrap()[0].shape;
    let err = d.guard_over(d.solves_read(&[shape])[0], &d.load_ctx()).unwrap().unwrap_err();
    assert!(err.contains("too short") && err.contains("loom/lead"), "{err}");
    let a = d.asserts.iter().find(|a| a.name.ends_with("/motion/reach")).unwrap();
    let Claim::Value(v, _, _) = a.claim else { panic!() };
    assert!(d.load_eval(v) < 0. && a.text.contains("u="), "{}", a.text);
    // One beside it is laid all the same, and only that one is drawn as it goes.
    let src = r#"(import "std") (param u 140 (limits 80 150))
      (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
      (assembly root
        (instance a socket (at (rot-y 90))) (instance b socket (at (rot-y -90) (move u 0 0)))
        (instance c socket (at (rot-y 90) (move 0 30 0))) (instance d socket (at (rot-y -90) (move u 30 0)))
        (wiring loom (wire lead a/p b/p (fep-wire 24) (length 130)) (wire other c/p d/p (fep-wire 24) (length 160))))"#;
    for src in [src.to_string(), src.replace("(param u 140 (limits 80 150))", "(t-span 0 1s) (def u (+ 140 (* 2 (/ t 1s))))")] {
        let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap();
        let wires = &d.assembly("root").unwrap().wirings[0].wires;
        assert_eq!(wires.iter().map(|w| w.refused.is_some()).collect::<Vec<_>>(), [true, false]);
        assert_eq!(d.live_wires().iter().map(|w| w.paths.clone()).collect::<Vec<_>>(), [["root/loom/other"]]);
        let value = |name: &str| {
            let Claim::Value(v, _, _) = d.asserts.iter().find(|a| a.name == format!("wiring:root/loom/{name}")).unwrap().claim else { panic!() };
            v
        };
        assert!(d.load_eval(value("laid/lead")) < 0. && d.load_eval(value("other/motion/reach")) > 0.);
        assert_ne!(d.load_eval(value("lead/motion/reach")), 1.);
        let bend = d.solves_read(&[value("lead/motion/bend")]);
        assert!(bend.iter().any(|&i| d.guard_over(i, &d.load_ctx()).is_some_and(|g| g.is_err())));
    }
}

#[test]
fn no_clearance_from_a_missing_rest_even_when_another_part_moves() {
    let src = r#"(import "std")
            (t-span 0 1s)
            (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
            (assembly cell
              (instance a plug (at (rot-y 90)))
              (instance b plug (at (rot-y -90) (move 140 0 0)) (slide z (* -1 (/ t 1s))) (limits -10 0))
              (wiring loom (clearance 1) (wire lead a/p b/p (fep-wire 24) (length 130))))
            (body slab (shape (box 60 60 2)))
            (assembly root (instance cell cell (at))
              (instance slab slab (at (move 50 200 -34)) (slide y (* -200 (/ t 1s))) (limits -300 0)))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    let ctx = d.ctx_at(&[], 0.).unwrap().0;
    let mut v = view::ModelView::new(d, ctx);
    v.set_motion(v.doc.t_span).unwrap();
    let report = claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
    let clear = report.asserts.iter().find(|a| a.name.ends_with("/clear")).unwrap();
    assert_ne!(clear.check.status, claims::Status::Holds, "{clear:?}");
}

#[test]
fn only_a_joint_the_wire_crosses_needs_limits() {
    let src = |limits: &str| {
        format!(
            r#"(import "std")
        (param slide -100)
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly pair
          (instance a plug (at (rot-y 90)))
          (instance b plug (at (rot-y -90)) (slide z slide) {limits}))
        (assembly root (instance both pair (at) (turn y 0))
          (wiring loom (wire lead both/a/p both/b/p (fep-wire 24) (length 130))))"#
        )
    };
    let load = |s: &str| Doc::load_str_in(&CORE, s, "t", Path::new("."), &[]);
    let err = load(&src("")).err().unwrap();
    assert!(err.message.contains("both/b") && err.message.contains("without limits"), "{}", err.message);
    let d = load(&src("(limits -140 -80)")).unwrap();
    let a = d.asserts.iter().find(|a| a.name.ends_with("/motion/reach")).unwrap();
    let Claim::Value(v, _, _) = a.claim else { panic!() };
    assert!(d.load_eval(v) < 0. && a.text.contains("slide="), "{}", a.text);
}

#[test]
fn the_saved_model_keeps_the_placements_but_starts_fresh_wire_histories() {
    use ink_core::save::{Loader, Saver};
    let mut d = span("(param u 100 (limits 80 120))", "(length 130)").unwrap();
    d.source = None;
    d.warm = None;
    let mut out = Saver::new(&CORE);
    d.save(&mut out);
    let data = out.done().unwrap();
    let mut restored = Doc::load(&CORE, Loader::new(&data, &CORE).over(|| Some(d.g), |i| out.blobs.get(i).cloned())).unwrap();
    // The warm cache stores the file table beside the document.
    restored.files = d.files;
    let mut group = restored.live_wires().pop().unwrap();
    assert_eq!(group.paths, ["root/loom/lead"]);
    let mut ctx = restored.load_ctx();
    ctx.params[restored.param_index("u").unwrap()] = 115.;
    let arcs = group.live.estimate(&ctx, &|| false).unwrap();
    assert!((arcs[0].last().unwrap().b[0] - 115.).abs() < 1e-6);
}

/// Both the preview and the search for what surrounds the unit defer the good wire.
#[test]
fn a_blocked_loop_keeps_its_refusal_beside_a_moving_wire() {
    let dir = Scratch::new("blocked-loop");
    let file = dir.join("head.ink");
    let length = 130. + crate::tests::loose::new_mm();
    let src = format!(
        r#"(import "std")
        (param u 100 (limits 98 102))
        (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body clamp (shape (box-bounds -3 3 -3 0 -3 3)) (hold eye (at) (grip 6)))
        (assembly unit
          (instance a socket (at (rot-y 90))) (instance b socket (at (rot-y -90) (move u 0 0)))
          (instance post clamp (at (rot-y 90) (move 40 0 0)))
          (instance c socket (at (rot-y 90) (move 0 40 0))) (instance d socket (at (rot-y -90) (move u 40 0)))
          (wiring loom
            (wire bad a/p b/p (fep-wire 24) (spare 0) post/eye (stretch 80))
            (wire good c/p d/p (fep-wire 24) (length {length}))))
        (assembly root (instance head unit))"#
    );
    std::fs::write(&file, src).unwrap();
    let mut preview = Doc::load_guess(&CORE, &file, &[], &[], None, None, None, false).unwrap();
    let mut items = preview.items("root").unwrap();
    let refused = preview.show_guesses(&mut items);
    assert!(refused.iter().any(|g| g.label == "root/head/loom/bad-2" && g.why.contains("post")));
    assert_eq!(preview.drop_unlaid(&mut items, &refused), 1);
    let mut d = Doc::load_file_importing(&CORE, &file, &[], &[]).unwrap();
    let items = d.items("root").unwrap();
    let refused = d.wires_not_laid(&items);
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].wire, "root/head/loom/bad");
    assert!(refused[0].why.contains("would be in 'post'"), "{refused:?}");
    assert_eq!(d.live_wires()[0].paths, ["root/head/loom/good"]);
}

#[test]
fn a_loop_keeps_its_cut_between_two_grips() {
    let through = "(stretch 45) (held left/clip) (stretch 80) (held right/clip) (stretch 45)";
    let wire = |drive: &str, steps: &str| {
        let src = format!(
            r#"(import "std")
          {drive}
          (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4))
            (frame clip (at (move 0 0 40))))
          (assembly root
            (instance left plug (at (rot-y 90)))
            (instance right plug (at (rot-y -90) (move u 0 0)))
            (wiring loom (wire lead left/p right/p (fep-wire 24) {steps})))"#
        );
        if drive.starts_with("(param") {
            let scratch = Scratch::new("carried-leads");
            let file = scratch.join("loop.ink");
            std::fs::write(&file, &src).unwrap();
            let drawing = Doc::load_drawing(&CORE, &file, &[]).unwrap();
            let k = drawing.param_index("u").unwrap();
            assert_eq!(drawing.live_with_wires(None)[k], (crate::Live::Sweep, None));
        }
        Doc::load_str_in(&CORE, &src, "loop", Path::new("."), &[])
    };
    for drive in ["(def u 140)", "(param u 140 (limits 135 145))"] {
        let d = wire(drive, through).unwrap();
        let a = d.assembly("root").unwrap();
        let wire = &a.wirings[0].wires[0];
        assert!((wire.length - 170.).abs() < 1e-6);
        let mut live = d.live_wires();
        if drive.starts_with("(param") {
            assert_eq!(live.len(), 1);
            assert_eq!(live[0].paths, ["root/loom/lead-2"]);
            let mut ctx = d.load_ctx();
            ctx.params[d.param_index("u").unwrap()] = 145.;
            let p = live[0].live.estimate(&ctx, &|| false).unwrap();
            assert!((ink_route::path_length(&p[0]) - 80.).abs() < 1e-6);
            assert!((p[0].last().unwrap().b[0] - 105.).abs() < 1e-6);
        } else {
            assert!(live.is_empty());
        }
    }
    let steps = through.replace("(stretch 80)", "(length 170)");
    let d = wire("(t-span 0 1s) (def u (+ 140 (* 5 (/ t 1s))))", &steps).unwrap();
    let w = &d.assembly("root").unwrap().wirings[0].wires[0];
    assert!((w.stretches[1].length - 80.).abs() < 1e-6);
    let a = d.asserts.iter().find(|a| a.name.ends_with("lead-2/motion/reach")).unwrap();
    let Claim::Value(v, _, _) = a.claim else { panic!() };
    assert!(d.solves_read(&[v]).is_empty() && d.load_eval(v) > 0., "{}", a.text);
    let e = wire("(def u 140)", &format!("{through} (length 169)")).err().unwrap();
    assert!(e.message.contains("add up"), "{}", e.message);
    // What the wire's length leaves for the loop is not known while the stretch before it does not lie.
    let mut d = wire("(param u 140 (limits 135 145))", &steps.replacen("(stretch 45)", "(stretch 20)", 1)).unwrap();
    let no = d.asserts.iter().find(|a| a.name == "wiring:root/loom/laid/lead").unwrap();
    assert!(no.text.contains("too short") && no.text.contains("a longer (stretch MM)") && no.text.contains("another stretch of it is not laid"), "{}", no.text);
    assert!(!d.asserts.iter().any(|a| a.name.contains("lead-2/motion")) && d.live_wires().iter().all(|w| w.paths != ["root/loom/lead-2"]));
    let shape = d.items("root/loom/lead-2").unwrap()[0].shape;
    assert!(d.solves_read(&[shape]).iter().any(|&i| d.guard_over(i, &d.load_ctx()).is_some_and(|g| g.is_err())));
}

#[test]
fn a_tilted_wire_hangs_the_same_way_in_the_claim_and_the_viewer() {
    let src = r#"(import "std")
        (param u 100 (limits 90 110))
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly cell
          (instance a plug (at (rot-y 90)))
          (instance b plug (at (rot-y -90) (move u 0 0)))
          (wiring loom (clearance 0.5) (wire lead a/p b/p (fep-wire 24) (length 130))))
        (assembly root (instance cell cell (at (rot-x 90))))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    let clear = d.asserts.iter().find(|a| a.name == "wiring:root/cell/loom/lead/clear").unwrap();
    let Claim::Clearance(wire, ..) = clear.claim else { panic!() };
    let ctx = d.load_ctx_for(&[wire]);
    assert!(d.solves_read(&[wire]).into_iter().all(|i| d.guard_over(i, &ctx).is_none_or(|r| r.is_ok())));
    let arcs = d.live_wires()[0].live.estimate(&ctx, &|| false).unwrap();
    let mid = arcs[0][arcs[0].len() / 2].a;
    assert!(mid[2] < -10. && eval_point(&Tape::new(&d.g, wire), &ctx, mid) < 0., "{mid:?}");
}

#[test]
fn turning_a_part_does_not_hide_a_short_wire_on_a_slider() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (param u 100 (limits 80 150))
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly cell
          (instance a plug (at (rot-y 90)))
          (instance b plug (at (rot-y -90) (move u 0 0)))
          (instance fan plug (at (rot-z (* 90 (/ t 1s))) (move 0 500 0)))
          (wiring loom (clearance 0.5) (wire lead a/p b/p (fep-wire 24) (length 130))))
        (assembly root (instance cell cell (at) (turn x (* 180deg/s t)) (limits 0 180)))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    let reach = d.asserts.iter().find(|a| a.name.ends_with("/motion/reach")).unwrap();
    let Claim::Value(v, ..) = reach.claim else { panic!() };
    assert!(d.load_eval(v) < 0. && reach.text.contains("u=150"), "{}", reach.text);
    let clear = d.asserts.iter().find(|a| a.name == "wiring:root/cell/loom/lead/clear").unwrap();
    let Claim::Clearance(wire, ..) = clear.claim else { panic!() };
    assert!(d.solves_read(&[wire]).into_iter().all(|i| d.guard_over(i, &d.load_ctx()).is_none_or(|r| r.is_ok())));
    let range = d.load_ctx().with_band(d.param_index("u").unwrap() as u32, (80., 150.));
    assert!(d.solves_read(&[wire]).into_iter().any(|i| d.guard_over(i, &range).is_some_and(|r| r.is_err())));
}

#[test]
fn two_plugs_sliding_together_can_share_a_clip_without_a_cut() {
    let src = r#"(import "std")
        (param u 0 (limits 0 50))
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body clip (shape (box-bounds -5 5 -3 0 -5 5)) (hold h (at) (grip 10) (face 1) (wide 12)))
        (assembly root
          (instance a plug (at (rot-y 90) (move u 0 0)))
          (instance grip clip (at (rot-y 90) (move (+ u 40) 0 0)))
          (instance b plug (at (rot-y -90) (move (+ u 80) 0 0)))
          (wiring loom (wire lead a/p b/p (fep-wire 24) grip)))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    assert!(d.live_wires().is_empty());
    assert!(d.assembly("root").unwrap().wirings[0].wires[0].stretches[0].on.is_some());
}

/// Two placed on one slider ride together, however each is placed on it: as numbers that is so but for their last digits.
#[test]
fn two_on_one_slide_ride_together_however_they_are_turned() {
    let src = r#"(import "std")
        (param u 0 (limits 0 50))
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body pair (shape (box-bounds -3 3 -2 2 -4 0)) (port p (at) (pins (pin 1 (at (move 1.5 0 0))) (pin 2 (at (move -1.5 0 0)))) (lead 4)))
        (assembly head (instance pair pair (at (rot-z 90) (move 0 0 0.3) (rot 2.4e-8 -6.8e-14 1 179.999999) (rot-y -90) (move 60.1 0.2 -0.7))))
        (assembly root
          (instance a plug (at (axes (origin 0 0 0) (x 0 0 -1) (z 1 0 0)) (move u 0 0)))
          (instance head head (at (rot 0.577350288 -0.57735026 0.57735026 119.999998) (rot -0.577350288 0.57735026 -0.57735026 119.999998) (move u 0 0)))
          (wiring loom (wire one a/p head/pair/p/1 (fep-wire 24))))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{}", e.message));
    assert!(d.live_wires().is_empty());
}

#[test]
fn a_cable_is_stripped_on_what_a_slider_moves() {
    let src = r#"(import "std")
        (param u 0 (limits 0 10))
        (body plug (shape (box-bounds -5 5 -2 2 -4 0)) (port p (at) (pins a b) (pitch 6) (lead 3)))
        (body clip (shape (box-bounds -5 5 -3 0 -5 5)) (hold h (at) (grip 10) (face 1) (wide 12)))
        (def cable (concat (vec 1.8 12 14 60 200 "2 x 24") (vec (vec "cores" "r" "k") (vec "core" (fep-wire 24)))))
        (assembly root
          (instance a plug (at (rot-y 90)))
          (instance left clip (at (rot-y 90) (move 40 0 0)))
          (instance right clip (at (rot-y 90) (move (+ u 140) 0 0)))
          (instance b plug (at (rot-y -90) (move (+ u 190) 0 0)))
          (wiring loom (wire lead a/p b/p cable (strip from left) left (stretch 140) right (strip to right))))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{}", e.message));
    // Those at the plug that slides go along with it.
    let loose = &d.assembly("root").unwrap().wirings[0].wires[0].loose;
    assert_eq!(loose.iter().map(|l| (l.side, l.on.is_some())).collect::<Vec<_>>(), [(0, false), (0, false), (1, true), (1, true)]);
}

/// A cable's own cores leave it where it is stripped, so there they are not in its way, whether what it goes to moves or stands. From there on they are.
#[test]
fn a_moving_cable_comes_out_of_its_own_cores() {
    let ports = |n: usize| (1..=n).map(|k| format!("p{k} ")).collect::<String>();
    for (n, radius, far) in [(2, 1.4, 14), (4, 1.6, 18), (8, 2.4, 26)] {
        let lay = |turn: &str| {
            let cores: String = (1..=n).map(|k| format!("(c{k} b/q/p{k} a/q/p{k})")).collect();
            let named: String = (1..=n).map(|k| format!("\"c{k}\" ")).collect();
            let port = |at: &str| format!("(port q {at} (pins {}) (pitch 2.54) (lead 3))", ports(n));
            let src = format!(
                "(import \"std\") (t-span -0.5s 0.5s)
                 (body stand (shape (min (box-bounds -60 20 -20 20 -4 0) (box-bounds -30 -18 -14 14 0 56))) (hold c (axes (origin -24 0 56) (x 0 1 0) (z 1 0 0)) (grip 4) (face {radius}) (wide 6)) {})
                 (body head (shape (box-bounds 11 15 -14 14 50 76)) {})
                 (def cable (wire-make {radius} 10 16 120 1200 \"cable\" (vec \"moving-bend\" 10mm) (vec \"cores\" {named}) (vec \"core\" (pvc-wire 26))))
                 (assembly root (instance b stand) (instance a head (at (rot-z {turn})))
                   (wiring w (wire x cable (cores {cores}) (strip from 34mm) (at (axes (origin -34 0 57.6) (x 0 1 0) (z 1 0 0))) b/c (stretch 115mm) (strip to {far}mm))))",
                port("(at (move -50 0 0))"),
                port("(axes (origin 15 0 66) (x 0 1 0) (z 1 0 0))")
            );
            refused(lies(&src))
        };
        assert_eq!((lay("0deg"), lay("(* 90deg/s t)")), (None, None), "{n} cores");
    }
    // Its jacket comes round to cores that go up through where it lay: it goes aside of them.
    let aside = |port: &str| {
        let src = format!(
            "(import \"std\") (t-span -0.1s 0.1s) (body end (shape (box 4 4 1)) (port q (at) (pins a b) (pitch 2.54) (lead 3)))
             (body stand (shape (box-bounds -14 -6 -6 6 -10 -1.6)) (hold c (axes (origin -10 0 -1.6) (x 0 1 0) (z 1 0 0)) (grip 4) (face 1.6) (wide 6)))
             (def cable (wire-make 1.6 10 16 120 1200 \"cable\" (vec \"moving-bend\" 10mm) (vec \"cores\" \"r\" \"k\") (vec \"core\" (pvc-wire 26))))
             (assembly root (instance s stand) (instance f end (at (rot-y -90) (move -40 0 0))) (instance e end (at {port} (rot-z (* 10deg/s t))))
               (wiring w (wire x cable (cores (r f/q/a e/q/a) (k f/q/b e/q/b)) (strip from (at (rot-y 90) (move -25 0 0))) s/c (stretch 174) (strip to (at (rot-y 90) (move 80 0 -40) (rot-z (* 10deg/s t)))))))"
        );
        let mut d = lies(&src).unwrap_or_else(|e| panic!("{}", e.message));
        let across = (-12..=12).flat_map(|y| (0..=20).map(move |z| [40.0, y as f64 * 0.5, z as f64]));
        deepest(&mut d, "root/w/x-2", across).0[1].abs()
    };
    assert_eq!(aside("(rot-y 90) (move 40 0 -40)"), 0.0);
    assert!(aside("(rot-y 180) (move 40 0 14)") > 1.6);
}

#[test]
fn a_guided_stretch_on_a_tilting_link_is_known_only_at_load() {
    let src = r#"(import "std")
        (param angle 0 (limits 0 90))
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body clip (shape (box-bounds -5 5 -3 0 -5 5)) (hold h (at) (grip 10) (face 1) (wide 12)))
        (assembly link
          (instance a plug (at (rot-y 90)))
          (instance grip clip (at (rot-y 90) (move 40 0 0)))
          (instance b plug (at (rot-y -90) (move 80 0 0))))
        (assembly root (instance arm link (at (rot-x angle)))
          (wiring loom (wire lead arm/a/p arm/b/p (fep-wire 24) arm/grip)))"#;
    let mut d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    let wire = d.items("root/loom/lead").unwrap()[0].shape;
    let range = d.load_ctx().with_band(d.param_index("angle").unwrap() as u32, (0., 90.));
    let bend = d.asserts.iter().find(|a| a.name.ends_with("/loom/bend")).unwrap();
    let Claim::Value(radius, ..) = bend.claim else { panic!() };
    for field in [wire, radius] {
        let guards = d.solves_read(&[field]);
        assert!(guards.iter().all(|&i| d.guard_over(i, &d.load_ctx()).is_none_or(|r| r.is_ok())));
        assert!(guards.iter().any(|&i| d.guard_over(i, &range).is_some_and(|r| r.is_err())));
    }

    let timed = src.replace("(param angle 0 (limits 0 90))", "(t-span 0 1s) (def angle (* 90 (/ t 1s)))");
    let d = Doc::load_str_in(&CORE, &timed, "t", Path::new("."), &[]).unwrap();
    let ctx = d.ctx_at(&[], 0.).unwrap().0;
    let mut v = view::ModelView::new(d, ctx);
    v.set_motion(v.doc.t_span).unwrap();
    let report = claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
    let bend = report.asserts.iter().find(|a| a.name.ends_with("/loom/bend")).unwrap();
    assert_eq!(bend.check.status, claims::Status::Unknown, "{bend:?}");
}

#[test]
fn a_guided_wire_on_a_tilting_link_meets_the_post_that_goes_by() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body peg (shape (box-bounds -1 1 -1 1 -1 1)) (frame under (at (move 0 60 -20))))
        (body post (shape (box-bounds -3 3 -3 3 -30 0)))
        (assembly cell
          (instance a plug (at (rot-y 90)))
          (instance m peg (at (move 50 -60 0)))
          (instance b plug (at (rot-y -90) (move 100 0 0))))
        (assembly root
          (instance cell cell (at (rot-x (* 60 (/ t 1s)))))
          (instance post post (at (move 50 0 (+ -80 (* 70 (/ t 1s))))))
          (wiring loom (wire lead cell/a/p cell/b/p (fep-wire 24) cell/m/under (length 115))))"#;
    let mut d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    let wire = d.items("root/loom/lead").unwrap()[0].shape;
    let why = d.estimates_apply_over(&[wire], &d.load_ctx().params, (0., 1.)).unwrap_err();
    assert!(why.contains("clearance of wire 'lead' against 'post'"), "{why}");
}

#[test]
fn a_guided_lead_follows_gravity_until_it_flops_over() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body post (shape (box-bounds -3 3 4 7 -10 10)) (frame under (at (move 0 0 -20))))
        (assembly cell
          (instance a plug (at (rot-y 90)))
          (instance m post (at (move 50 0 0)))
          (instance b plug (at (rot-y -90) (move 100 0 0))))
        (assembly root (instance cell cell (at (rot-y (* 180deg/s t))))
          (wiring loom (wire lead cell/a/p cell/b/p (fep-wire 24) cell/m/under (length 115))))"#;
    let load = |src: &str| Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]);
    // As the line from pin to pin passes vertical, the bow changes sides.
    let mut d = load(src).unwrap();
    let shape = d.items("root/loom/lead").unwrap()[0].shape;
    let err = d.estimates_apply_over(&[shape], &d.load_ctx().params, (0., 1.)).unwrap_err();
    assert!(err.contains("jumps") && err.contains("lead"), "{err}");

    // The same lead on a shorter travel can be followed. At load the
    // solid is exactly the original lay, including the fitted arcs.
    let mut d = load(&src.replace("180deg/s", "30deg/s")).unwrap();
    let mut still = load(&src.replace("180deg/s", "0deg/s")).unwrap();
    let shape = d.items("root/loom/lead").unwrap()[0].shape;
    let was = still.items("root/loom/lead").unwrap()[0].shape;
    d.estimates_apply_over(&[shape], &d.load_ctx().params, (0., 1.)).unwrap();
    let (now, before) = (Tape::new(&d.g, shape), Tape::new(&still.g, was));
    let (at, zero) = (d.load_ctx(), still.load_ctx());
    for x in 0..=100 {
        let p = [f64::from(x), 0., -20.];
        assert_eq!(eval_point(&now, &at, p).to_bits(), eval_point(&before, &zero, p).to_bits());
    }

    // A guide cannot fix the split across two independently moving links.
    let apart = src.replace("cell/b/p", "b/p").replace("(assembly root ", "(assembly root (instance b plug (at (rot-y -90) (move 100 0 0))) ");
    let error = load(&apart).err().expect("one end is off the tilting link");
    assert!(error.message.contains("bends between moving parts"), "{error:?}");
}

#[test]
fn a_wire_with_fixed_ends_hangs_down_through_a_half_turn() {
    let load = |joint: &str, inside: bool| {
        let (here, there) = if inside {
            ("(wiring loom (clearance 0.5) (wire lead a/p b/p (fep-wire 24) (length 130)))", "")
        } else {
            ("", "(wiring loom (clearance 0.5) (wire lead cell/a/p cell/b/p (fep-wire 24) (length 130)))")
        };
        let src = format!(
            r#"(import "std")
            (t-span 0 1s)
            (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
            (assembly cell
              (instance a plug (at (rot-y 90)))
              (instance b plug (at (rot-y -90) (move 100 0 0)))
              {here})
            (param angle 0deg (limits 0deg 180deg))
            (assembly root (instance cell cell (at) (turn x {joint}) (limits 0 180)) {there})"#
        );
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap()
    };
    // A brief turn and return between the initial poses must still
    // let the wire hang down at the peak of the turn.
    let d = load("(* 25 (max 0 (- 1 (square (/ (- (/ t 1s) 0.6) 0.04)))))", true);
    let clear = d.asserts.iter().find(|a| a.name.ends_with("/lead/clear")).unwrap();
    let Claim::Clearance(wire, ..) = clear.claim else { panic!() };
    let mut ctx = d.load_ctx_for(&[wire]);
    ctx.t = 0.6;
    let arcs = d.live_wires().pop().unwrap().live.estimate(&ctx, &|| false).unwrap();
    let mid = arcs[0][arcs[0].len() / 2].a;
    assert!(mid[2] < -10. && eval_point(&Tape::new(&d.g, wire), &ctx, mid) < 0., "{mid:?}");
    for inside in [true, false] {
        for timed in [true, false] {
            let d = load(if timed { "(* 180deg/s t)" } else { "angle" }, inside);
            let clear = d.asserts.iter().find(|a| a.name.ends_with("/lead/clear")).unwrap();
            let Claim::Clearance(wire, ..) = clear.claim else { panic!() };
            let mut ctx = d.load_ctx_for(&[wire]);
            ctx.t_span = Some((0., 1.));
            let k = d.param_index("angle").unwrap();
            let guards = d.solves_read(&[wire]);
            for &i in &guards {
                if let Some(ans) = d.guard_over(i, &ctx) {
                    ans.unwrap();
                }
            }
            if !timed {
                let range = ctx.with_band(k as u32, (0., 180.));
                assert!(guards.iter().any(|&i| d.guard_over(i, &range).is_some_and(|r| r.is_err())));
                assert!(!matches!(d.live_with_wires(None)[k].0, crate::Live::Rebuild));
            }
            let mut live = d.live_wires().pop().unwrap().live;
            let field = Tape::new(&d.g, wire);
            for t in [0., 0.37, 0.5, 1.] {
                ctx.t = t;
                ctx.params[k] = 180. * t;
                let arcs = live.estimate(&ctx, &|| false).unwrap();
                let mid = arcs[0][arcs[0].len() / 2].a;
                assert!(mid[2] < -10., "{inside} {timed} {t} {mid:?}");
                if timed || t == 0. {
                    assert!(eval_point(&field, &ctx, mid) < 0., "{inside} {timed} {t} {mid:?}");
                }
            }
        }
    }
}

/// A wire that bends as the machine moves goes round what is beside its assembly as that goes too. A slab comes up under it, to
/// 30 mm down: it hangs lower without. One that comes up so far that the wire is not followed leaves its claim open.
#[test]
fn a_moving_wire_goes_round_what_moves_beside_its_assembly() {
    let machine = |more: &str| {
        let src = format!(
            r#"(import "std") (t-span 0 1s) (def u (+ 100 (* 10 (/ t 1s))))
              (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4))) (body slab (shape (box 60 60 2)))
              (assembly cell (instance a socket (at (rot-y 90))) (instance b socket (at (rot-y -90) (move u 0 0)))
                (wiring loom (clearance 0.01) (wire lead a/p b/p (fep-wire 24) (length 130))))
              (assembly root (instance c cell) {more})"#
        );
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"))
    };
    let slab = |up: i32| format!("(instance s slab (at (move 55 0 (+ -50 (* {up} (/ t 1s))))))");
    let lowest = |more: &str| {
        let mut d = machine(more);
        let item = d.items("root/c/loom/lead").unwrap().remove(0);
        let wire = d.placed_field(&item);
        assert!(d.g.depends_on_t(wire), "it is followed over the motion");
        let (tape, ctx) = (Tape::new(&d.g, wire), Ctx { t: 1., ..d.load_ctx() });
        let there = |z: f64| (30..=75).any(|x| eval_point(&tape, &ctx, [f64::from(x), 0., z]) < 0.);
        (-400..0).map(|z| 0.1 * f64::from(z)).find(|z| there(*z)).expect("it hangs")
    };
    let (alone, lifted) = (lowest(""), lowest(&slab(19)));
    assert!(alone < -30.05 && lifted >= -30., "alone it hangs to {alone}, over the slab to {lifted}");
    let d = machine(&slab(31));
    let claim = d.asserts.iter().find(|a| a.name.ends_with("/loom/lead/clear")).unwrap().claim.clone();
    let pose = d.pose(&[], 0.).unwrap();
    let mut v = pose.view(d);
    v.motion = Some((0., 1.));
    assert_ne!(claims::check(&mut v, claim, None, Default::default()).unwrap().status, claims::Status::Holds);
}

/// A post whose clip faces down, and one that turns beside it; each has a frame over its clip and one under it.
fn hung(steps: &str) -> R<Doc> {
    let src = format!(
        r#"(import "std")
      (param turn 0 (limits -30 30))
      (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
      (body post (shape (box-bounds -3 3 4 7 -10 10))
        (hold clip (at) (grip 6)) (frame over (at (move 0 0 12))) (frame under (at (move 0 0 -12))))
      (assembly swing (instance post post (at (move 40 0 0))) (instance end plug (at (move 80 0 -20))))
      (assembly root
        (instance from plug (at (rot-y 90) (move -40 0 -30)))
        (instance fixed post)
        (instance swing swing (at) (turn z turn) (limits -30 30))
        (wiring loom (wire lead from/p swing/end/p (fep-wire 24) {steps})))"#
    );
    Doc::load_str_in(&CORE, &src, "hung", Path::new("."), &[])
}

#[test]
fn a_moving_tie_can_pull_a_stretch_short_whichever_way_it_faces() {
    let load = |cut| {
        let src = format!(
            r#"(import "std") (t-span 0 1s)
            (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 3)))
            (body post (shape (box-bounds -4 4 5 8 -5 5)) (hold clip (at) (grip 6) (tie)))
            (assembly root (instance a plug (at (rot-y 90))) (instance b plug (at (rot-y -90) (move 100 0 0)))
              (instance tie post (at (rot-y 90) (move 50 (* 35 (/ t 1s)) 0)))
              (wiring loom (wire lead a/p b/p (fep-wire 24) (stretch 70) tie/clip (stretch {cut}))))"#
        );
        Doc::load_str_in(&CORE, &src, "tie", Path::new("."), &[]).err().unwrap().message
    };
    let short = load(52);
    assert!(short.contains("9.0 mm too short at t=1") && short.contains("61.0 mm"), "{short}");
    assert!(load(70).contains("which way it goes through"));
}

#[test]
fn a_hold_beside_a_loop_is_told_which_way_the_wire_goes() {
    // From below and 40 mm aside, on to a clip that stands level with this one: the loop may hang under them or stand over them.
    for steps in ["fixed/clip (stretch 70) swing/post/clip", "(spare 30) fixed/over fixed/clip (stretch 70) swing/post/clip"] {
        let e = hung(steps).err().expect(steps);
        assert!(e.message.contains("which way it goes through") && e.hint.unwrap().contains("frame"), "{}", e.message);
    }
    for (behind, side) in [("over", 1.), ("under", -1.)] {
        let mut d = hung(&format!("(spare 30) fixed/{behind} fixed/clip (stretch 70) swing/post/clip swing/post/{behind} (spare 30)")).unwrap();
        let still = d.items("root/loom/lead-1").unwrap()[0].shape;
        let still = Tape::new(&d.g, still);
        let ctx = d.load_ctx();
        assert!(eval_point(&still, &ctx, [0., 0., 6. * side]) < 0. && eval_point(&still, &ctx, [0., 0., -6. * side]) > 0., "{behind}");
        let mut live = d.live_wires();
        let arcs = live[0].live.estimate(&ctx, &|| false).unwrap();
        // The loop is on the other side of the clips than what leads to them.
        assert!(arcs[0].iter().all(|p| p.b[2] * side < 1e-6), "{behind}");
    }
}

/// The clamp where a loop begins takes its tie as any other does: it goes with the clamp's part, both sides of the wire lie clear
/// round it, and the wire bends no nearer than its edge.
/// One drawn so that its wire is in its part refuses that wire alone, with that reason and no other.
#[test]
fn a_clamp_where_a_loop_begins_has_its_tie() {
    let clamped = |hold: &str, more: &str| {
        let src = format!(
            r#"(import "std") (t-span 0 1s) (def turn (* 30 (sin (* 180deg/s t))))
          (body plug (attr material "brass") (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
          (body post (shape (box-bounds -3 3 -3 0 -1 1)) (hold clip (at) {hold} (wide 6))
            (frame over (at (move 0 0.6 12))) (frame under (at (move 0 0.6 -12))))
          (body wall (shape (box 2 2 2)))
          (assembly swing (instance post post (at (move 40 0 0))) (instance end plug (at (move 80 0 -20))))
          (assembly root
            (instance from plug (at (rot-y 90) (move -40 0 -30))) (instance fixed post) {more}
            (instance swing swing (at) (turn z turn) (limits -30 30))
            (wiring loom (clearance 0.2) (ties "Panduit" "PLT1M-M")
              (wire lead from/p swing/end/p (wire-make 0.6 5 10 100 200 (vec "moving-bend" 6)) (spare 30) fixed/over fixed/clip (stretch 70) swing/post/clip swing/post/over (spare 30))))"#
        );
        lies(&src)
    };
    let mut d = clamped("(grip 1) (face 0) (tie 3)", "").unwrap_or_else(|e| panic!("{e:?}"));
    let w = d.assembly("root").unwrap().wirings[0].clone();
    assert_eq!(w.ties.iter().map(|t| t.wires.join(" ")).collect::<Vec<_>>(), ["loom/lead-1 loom/lead-2", "loom/lead-3 loom/lead-2"]);
    // Straight as far as the edge of the tie, 2.5 mm wide, where the grip is 1.
    let ends = w.wires[0].stretches[1].ends.unwrap();
    assert!(ends.iter().all(|([a, b], _)| (ink_core::v3::norm(ink_core::v3::sub(*b, *a)) - 1.25).abs() < 1e-9), "{ends:?}");
    let ties: Vec<Item> = d.items("root").unwrap().into_iter().filter(|i| i.label.contains("/tie-")).collect();
    let moves: Vec<bool> = ties
        .iter()
        .map(|i| {
            let f = d.placed_field(i);
            d.g.depends_on_t(f)
        })
        .collect();
    assert_eq!(moves, [false, true], "each stands on its own post");
    let items = d.items("root").unwrap();
    assert_eq!(clashes_at(d, items, &[]), Vec::<String>::new());
    // Its lock is on the +x side, where something stands; and a face under the wire's own.
    let e = clamped("(grip 2) (face 0) (tie 3)", "(instance wall wall (at (move 4 0.5 0)))").err().expect("the lock is in the wall");
    assert!(e.message.contains("the tie of 'fixed' would stand in the part 'root/wall'"), "{}", e.message);
    let d =
        clamped("(grip 2)", "(instance p plug (at (rot-y 90) (move -40 60 0))) (instance q plug (at (rot-y -90) (move 10 60 0))) (wiring other (wire near p/p q/p (fep-wire 24)))");
    let e = d.err().expect("the wire is in both posts").message;
    let told = |what: &str| e.matches(what).count();
    assert_eq!([told("would be in"), told("(face MM) is too low"), told("'near'"), told("finds no rest")], [2, 1, 0, 0], "{e}");
}

#[test]
fn a_joint_gives_its_travel_to_the_param_that_drives_it_either_way() {
    let load = |drive: &str| {
        let src = format!(
            r#"(import "std")
          {drive}
          (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
          (assembly arm (instance end plug (at (rot-y 180) (move 40 0 0))))
          (assembly root
            (instance hub plug (at (rot-y 180)))
            (instance arm arm (at) (turn z angle) (limits -60 90))
            (wiring loom (wire lead hub/p arm/end/p (fep-wire 24) (length 90))))"#
        );
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[])
    };
    for drive in ["(param bend 10) (def angle (neg bend))", "(param bend 10) (def angle (- 20 (* 2 bend)))"] {
        let d = load(drive).unwrap();
        assert!(d.asserts.iter().any(|a| a.name == "wiring:root/loom/lead/motion/reach"), "{drive}");
    }
    // A motion worked out from a length that does not slide is known without limits on it.
    let d = load("(t-span 0 1s) (param link 100) (def angle (* 0.5 link (/ t 1s)))").unwrap();
    assert!(d.asserts.iter().any(|a| a.name == "wiring:root/loom/lead/motion/reach"));
    let e = load("(param link 100) (def angle (* link link 0.001))").err().unwrap();
    assert!(e.message.contains("needs limits on 'link'"), "{}", e.message);
}

#[test]
fn a_plug_and_its_cable_ride_the_part_they_are_on() {
    let src = r#"(import "std")
        (param turn 0 (limits -30 30))
        (def cable (wire-make 1.5 6 10 200 200 (vec "cores" "a" "b")))
        (body housing (shape (box-bounds -3 3 -2 2 -4 0)) (frame mate (at (rot-x 180) (move 0 0 -4))) (port wires (at) (pins 1 2) (pitch 2) (lead 4)))
        (body plug (shape (box-bounds -3 3 -2 2 -4 0)) (port p (at) (pins + -) (pitch 2) (mates housing)))
        (body post (shape (box-bounds -3 3 4 7 -10 10)) (hold clip (at) (grip 6)))
        (assembly swing (instance post post (at (move 40 0 -10))) (instance end plug (at (rot-x 180) (move 40 0 60))))
        (assembly root
          (instance from plug (at (rot-x 180) (move 0 0 0)))
          (instance swing swing (at) (turn z turn) (limits -30 30))
          (wiring loom (wire lead cable (cores (a from/p/+ swing/end/p/+) (b from/p/- swing/end/p/-)) (stretch 90) swing/post/clip)))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    let wire = &d.assembly("root").unwrap().wirings[0].wires[0];
    assert_eq!(wire.stretches.len(), 2);
    assert_eq!(d.live_wires()[0].paths, ["root/loom/lead-1"]);
}

/// A lead clipped beside a joint, on the side the turning link closes on or the other one. Drawn open the link is clear of both;
/// it comes round into the clip on its own side, and that is a no as the joint moves.
#[test]
fn a_lead_on_the_side_where_a_joint_closes_is_a_no_as_it_moves() {
    let clipped = |side: i32, drive: &str| {
        lies(&format!(
            r#"(import "std") {drive}
          (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
          (body post (shape (box-bounds -3 3 4 7 -3 3)) (hold clip (at) (grip 6)))
          (body cheek (shape (box-bounds 5 45 -2 2 -8 8)))
          (assembly link (instance cheek cheek) (instance end plug (at (rot-y 90) (move 25 0 -45))))
          (assembly root
            (instance from plug (at (rot-y 90) (move -70 {y} 0)))
            (instance post post (at (rot-z {turn}) (rot-y 90) (move -22 {y} 0)))
            (instance link link (at) (turn z fold) (limits 0 150))
            (wiring loom (wire lead from/p link/end/p (fep-wire 24) post/clip (stretch 130))))"#,
            y = 12 * side,
            turn = if side > 0 { 0 } else { 180 },
        ))
    };
    let (still, folds) = ("(param fold 0 (limits 0 150))", "(t-span 0 1s) (def fold (* 150 (/ t 1s)))");
    for (side, drive) in [(1, still), (-1, folds)] {
        clipped(side, drive).unwrap_or_else(|e| panic!("{side} {drive}: {e:?}"));
    }
    let no = clipped(1, folds).err().expect("the cheek comes round into the clip").message;
    assert!(no.contains("lead") && no.contains("root/link/cheek"), "{no}");
}

/// A wire that hangs still over 100 mm, and an arm of `long` that turns once round, `aside` of it, in 10 s.
fn passed(long: f64, aside: f64, until: u32) -> R<Doc> {
    let src = format!(
        r#"(import "std")
      (t-span 0 {until}s)
      (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
      (body blade (shape (box-bounds 10 {long} -1 1 -40 40)))
      (assembly root
        (instance a plug (at (rot-y 90)))
        (instance b plug (at (rot-y -90) (move 100 0 0)))
        (instance blade blade (at (rot-z (+ 90 (* 360 (/ t 10s)))) (move 50 {aside} 0)))
        (wiring loom (wire lead a/p b/p (fep-wire 24) (length 110))))"#
    );
    Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[])
}

#[test]
fn a_still_wire_keeps_clear_of_what_goes_by_and_of_nothing_else() {
    // Its tip passes 60 mm off at the nearest, and over the whole turn at once it might be anywhere within 300 mm.
    let mut d = passed(240., 300., 10).unwrap();
    let lead = d.items("root/loom/lead").unwrap()[0].shape;
    assert!(!d.g.depends_on_t(lead));
    // Here its tip comes 8 mm past the line between the plugs, for a moment of the turn, and the wire lies aside of all it reaches.
    // The same blade stops short over just the first second. That
    // search cannot stand in for the full turn on the next load.
    let mut first = passed(60., 52., 1).unwrap();
    let lead = first.items("root/loom/lead").unwrap()[0].shape;
    let lead = Tape::new(&first.g, lead);
    let ctx = first.load_ctx();
    assert!((-60..=60).any(|z| eval_point(&lead, &ctx, [50., 0., 0.5 * f64::from(z)]) < 0.));
    let mut d = passed(60., 52., 10).unwrap();
    let lead = d.items("root/loom/lead").unwrap()[0].shape;
    let (lead, mut ctx) = (Tape::new(&d.g, lead), d.load_ctx());
    ctx.t = 5.;
    for y in 0..=16 {
        for z in -60..=60 {
            assert!(eval_point(&lead, &ctx, [50., 0.5 * f64::from(y) - 8., 0.5 * f64::from(z)]) > 0.);
        }
    }
}

/// The arm moves away from the wall, but the lock of the tie would stand in it at load.
#[test]
fn the_lock_of_a_tie_must_clear_a_wall_the_arm_moves_away_from() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (body post (shape (box-bounds -3 3 -3 0 -1 1)) (hold clip (at) (grip 2) (face 0.6) (tie 3) (wide 6)))
        (body wall (shape (box 2 2 2)))
        (assembly arm (instance a plug (at (move 0 0.6 -60))) (instance post post) (instance b plug (at (rot-x 180) (move 0 0.6 60))))
        (assembly root
          (instance arm arm (at (move (* -40 (/ t 1s)) 0 0)))
          (instance wall wall (at (move 4 0.5 0)))
          (wiring loom (clearance 0.2) (ties "Panduit" "PLT1M-M")
            (wire lead arm/a/p arm/b/p (wire-make 0.6 5 10 100 200) arm/post/clip (length 124))))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    let no = d.asserts.iter().find(|a| a.name == "wiring:root/loom/laid/lead").expect("the tie is in the wall");
    assert!(no.text.contains("root/wall"), "{}", no.text);
}

/// The post is well clear at load. Halfway through the swing the wire passes over its top.
#[test]
fn a_wire_that_rides_an_arm_keeps_its_gap_from_a_post_it_passes_later() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body post (shape (box-bounds -3 3 -3 3 -40 -21)))
        (assembly arm (instance a plug (at (rot-y 90))) (instance b plug (at (rot-y -90) (move 100 0 0))))
        (assembly root
          (instance arm arm (at (rot-z (* 60 (/ t 1s)))))
          (instance post post (at (move 43.3013 25 0)))
          (wiring loom (clearance 3) (wire lead arm/a/p arm/b/p (fep-wire 24) (length 110))))"#;
    let mut d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    let lead = d.items("root/loom/lead").unwrap().remove(0);
    let wire = d.placed_field(&lead);
    let wire = Tape::new(&d.g, wire);
    let mut ctx = d.load_ctx();
    ctx.t = 0.5;
    let gap = eval_point(&wire, &ctx, [43.3013, 25., -21.]);
    assert!(gap >= 3., "the wire passes only {gap} mm above the post");
}

/// Two wires a blade does not come near, and one it does: what each comes to is kept, and for that motion alone.
#[test]
fn a_wire_that_something_goes_by_is_kept_for_that_motion_and_the_others_as_if_nothing_moved() {
    use crate::services::route::FOUND;
    // (Each rest is found on this thread, and counted.)
    let _alone = crate::HoldAhead::new();
    let new = crate::tests::loose::new_mm();
    let laid = |until: u32, turn: u32, aside: f64, by: bool| {
        let blade = if by { "(instance blade blade (at (rot-z (+ 90 (* TURN (/ t 10s)))) (move 50 (+ 52 aside) 0)))" } else { "" };
        let src = r#"(import "std")
          (t-span 0 UNTILs)
          (param aside ASIDE)
          (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
          (body blade (shape (box-bounds 10 60 -1 1 -40 40)))
          (assembly pair (instance a plug (at (rot-y 90))) (instance b plug (at (rot-y -90) (move 100 0 0))))
          (assembly root
            (instance near pair) (instance one pair (at (move 0 -200 0))) (instance other pair (at (move 0 -300 0)))
            BLADE
            (wiring loom
              (wire near near/a/p near/b/p (fep-wire 24) (length LONG))
              (wire one one/a/p one/b/p (fep-wire 24) (length LONG))
              (wire other other/a/p other/b/p (fep-wire 24) (length LONG))))"#;
        let words = [("BLADE", blade.to_string()), ("UNTIL", until.to_string()), ("TURN", turn.to_string()), ("ASIDE", aside.to_string()), ("LONG", (110. + new).to_string())];
        let src = words.iter().fold(src.to_string(), |src, (word, is)| src.replace(word, is));
        let before = FOUND.get();
        let mut d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap();
        let shapes = ["near", "one", "other"].map(|w| d.items(&format!("root/loom/{w}")).unwrap()[0].shape);
        let lies = d.g.fingerprint_roots(&shapes, &[], false);
        (FOUND.get() - before, lies)
    };
    let (still, rest) = laid(1, 360, 0., false);
    // Over the first second it stops short of all three, and as it stands then none of them is laid otherwise.
    let (_, short) = laid(1, 360, 0., true);
    assert_eq!(rest, short);
    // The whole turn moves the near one, and it alone is laid anew.
    let (more, whole) = laid(10, 360, 0., true);
    assert!(more > 0 && more < still, "{more} of {still}");
    assert!(whole[0] != short[0] && whole[1..] == short[1..]);
    assert_eq!(laid(10, 360, 0., true), (0, whole.clone()));
    assert_eq!(laid(1, 360, 0., true), (0, short));
    // Another speed over as long, and another place: a setting it is read by. The near one is laid anew. (It may come to rest
    // where it did: at some lengths what is clear of the whole turn is so of the half.)
    for (turn, aside) in [(180, 0.), (360, 0.5)] {
        let (more, other) = laid(10, turn, aside, true);
        assert!(more > 0 && other[1..] == whole[1..], "{turn} {aside}: {more}, {other:?}, {whole:?}");
    }
}

/// A wire that hangs over 100 mm for ten seconds, and a body that goes by it `at` this.
fn passed_by(body: &str, at: &str) -> R<Doc> {
    let src = r#"(import "std")
      (t-span 0 10s)
      (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
      (body by (shape BODY))
      (assembly root
        (instance a plug (at (rot-y 90)))
        (instance b plug (at (rot-y -90) (move 100 0 0)))
        (instance by by (at AT))
        (wiring loom (wire lead a/p b/p (fep-wire 24) (length 110))))"#;
    Doc::load_str_in(&CORE, &src.replace("BODY", body).replace("AT", at), "t", Path::new("."), &[])
}

/// What is looked at of a motion is a few moments of it. What comes by between them is in the way all the same.
#[test]
fn a_wire_keeps_clear_of_what_is_there_for_half_a_millisecond_and_of_a_lug_that_whirls() {
    // Whether any of the wire is where x is 50, y between these and z far up and down.
    let lies = |d: &mut Doc, ys: std::ops::RangeInclusive<i32>| {
        let lead = d.items("root/loom/lead").unwrap()[0].shape;
        let (lead, ctx) = (Tape::new(&d.g, lead), d.load_ctx());
        ys.flat_map(|y| (-120..=120).map(move |z| [50., f64::from(y) * 0.25, f64::from(z) * 0.25])).any(|p| eval_point(&lead, &ctx, p) < 0.)
    };
    // 60 mm aside it stays there, and the wire hangs straight.
    let block = "(box-bounds -5 5 -5 5 -40 40)";
    let mut d = passed_by(block, "(move 50 60 0)").unwrap();
    assert!(lies(&mut d, -20..=20));
    // It strikes across the wire and is back at once, 3.3333 s on.
    let mut d = passed_by(block, "(move 50 (* 60 (min 1 (/ (abs (- t 3.3333s)) 0.25ms))) 0)").unwrap();
    assert!(!lies(&mut d, -20..=20));
    // Fifty turns a second, its tip 8 mm past the wire: between two moments looked at it has been round.
    // The same drawn lying, about its own x. It is asked once, as the round solid it sweeps, not slice by slice.
    let _alone = crate::HoldAhead::new();
    let new = 60. + crate::tests::loose::new_mm();
    let upright = (format!("(box-bounds 10 {new} -1 1 -40 40)"), "(rot-z (* 360 50 (/ t 1s))) (move 50 52 0)");
    let lying = (format!("(box-bounds -40 40 -1 1 10 {new})"), "(rot-x (* 360 50 (/ t 1s))) (rot-y 90) (move 50 52 0)");
    // And turned to stand before it is spun, by an angle that no float is exact for.
    let turned = (lying.0.clone(), "(rot-x 33) (rot-y 90) (rot-z (* 360 50 (/ t 1s))) (move 50 52 0)");
    for (body, at) in [upright, lying, turned] {
        let before = crate::services::route::FOUND.get();
        let mut d = passed_by(&body, at).unwrap();
        assert!(!lies(&mut d, -32..=32), "{at}");
        // (Its rest, and that no tie is beside it.)
        assert!(crate::services::route::FOUND.get() - before <= 2, "{at}");
    }
}

#[test]
fn a_still_wire_on_a_moving_link_is_not_passed_by_that_link() {
    // Two joints on, all of it inside one part of the root, the wire runs along a wall of its own link.
    let src = r#"(import "std")
        (t-span 0 4s)
        (def swing (* 100 (sin (* 90deg (/ t 1s)))))
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body wall (shape (box-bounds 0 100 -30 30 -4 -3)))
        (assembly hand (instance wall wall)
          (instance a plug (at (rot-y 90))) (instance b plug (at (rot-y -90) (move 100 0 0))))
        (assembly fore (instance hand hand (at) (turn z swing)))
        (assembly arm (instance fore fore (at (move 200 0 0)) (turn z swing)))
        (assembly root (instance arm arm (at) (turn z swing))
          (wiring loom (wire lead arm/fore/hand/a/p arm/fore/hand/b/p (fep-wire 24) (length 104))))"#;
    let mut d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    assert_eq!(d.assembly("root").unwrap().wirings[0].wires[0].stretches.len(), 1);
    assert!(d.items("root/loom/lead").unwrap().len() == 1);
}

#[test]
fn a_loop_out_on_a_turning_arm_keeps_its_contacts_bounded() {
    // The grip, and the socket at the far end, go round three joints out: 1.2 m from the middle of the motion, all of it at once.
    let src = r#"(import "std")
        (t-span 0 3s)
        (def swing (* 60 (sin (* 60deg (/ t 1s)))))
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body post (shape (box-bounds -3 3 4 7 -10 10)) (hold clip (at) (grip 6)) (frame over (at (move 0 0 12))))
        (assembly hand (instance post post) (instance end plug (at (rot-x 180) (move 25 0 50))))
        (assembly fore (instance from plug (at (rot-x 180) (move -20 20 0))) (instance hand hand (at) (turn z swing) (limits -60 60)))
        (assembly upper (instance fore fore (at (move 300 0 0)) (turn z swing)))
        (assembly arm (instance upper upper (at (move 300 0 0)) (turn z swing)))
        (assembly root (instance arm arm (at) (turn z swing))
          (wiring loom (wire lead arm/upper/fore/from/p arm/upper/fore/hand/end/p (fep-wire 24)
            (stretch 60) arm/upper/fore/hand/post/clip arm/upper/fore/hand/post/over)))"#;
    let dir = Scratch::new("loop-on-an-arm");
    let file = dir.join("arm.ink");
    std::fs::write(&file, src).unwrap();
    let view = crate::view::ModelView::load_in(&CORE, &file, &[], 0.);
    assert!(view.is_ok(), "{}", view.err().unwrap().message);
}

#[test]
fn a_plug_across_a_joint_is_seen_through_that_joint_alone() {
    // 4 m out on two joints the wire swings by a plug on the link before it, 30 mm clear of it all the way round.
    let src = r#"(import "std")
        (t-span 0 4s)
        (def swing (* 100 (sin (* 90deg (/ t 1s)))))
        (body housing (shape (box-bounds -2 2 -2 2 -4 0)) (frame mate (at (rot-x 180) (move 0 0 -4))) (port wires (at) (pins 1 2) (pitch 1) (lead 4)))
        (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins + -) (pitch 1) (mates housing)))
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly hand (instance a plug (at (rot-y 90))) (instance b plug (at (rot-y -90) (move 100 0 0))))
        (assembly fore (instance hand hand (at) (turn z swing) (limits -100 100))
          (instance s socket (at (rot-y 90) (move 135 0 0))) (instance far plug (at (rot-y -90) (move 200 0 0))))
        (assembly arm (instance fore fore (at (move 2000 0 0)) (turn z swing) (limits -100 100)))
        (assembly root (instance arm arm (at (move 2000 0 0)) (turn z swing) (limits -100 100))
          (wiring loom
            (wire lead arm/fore/hand/a/p arm/fore/hand/b/p (fep-wire 24) (length 104))
            (wire other arm/fore/s/p/+ arm/fore/far/p (fep-wire 24) (length 64))))"#;
    let mut d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    assert_eq!(d.items("root/loom/lead").unwrap().len(), 1);
}

#[test]
fn a_wire_goes_round_one_on_its_own_link_however_many_joints_carry_them() {
    // Nine joints, each at a rate of its own: too much to follow in the formulas that the two ride together. The joints say it.
    let rates = [-41, 13, -53, 29, 47, -17, 61, 23, -37];
    let links: String = rates
        .iter()
        .enumerate()
        .map(|(k, rate)| format!("(assembly l{} (instance n l{k} (at (rot-z {}) (move 60 {} -5)) (turn z (* {rate} (/ t 1s))) (limits -90 90)))", k + 1, 5 * rate / 4, 7 * k))
        .collect();
    let arm = "n/n/n/n/n/n/n/n/n/n";
    let src = format!(
        r#"(import "std") (t-span 0 1s)
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly l0
          (instance a plug (at (rot-y 90))) (instance b plug (at (rot-y -90) (move 100 1.3 0.4)))
          (instance c plug (at (rot-x -90) (move 50 -45 -17))) (instance d plug (at (rot-x 90) (move 51.1 45 -17))))
        {links}
        (assembly root (instance n l9 (at))
          (wiring loom (clearance 0.5) (wire low {arm}/a/p {arm}/b/p (fep-wire 24) (length 115)) (wire up {arm}/c/p {arm}/d/p (fep-wire 24) (length 92))))"#
    );
    let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap();
    let clear: Vec<_> = d.asserts.iter().filter(|a| a.name.ends_with("/clear")).map(|a| a.claim.clone()).collect();
    assert_eq!(clear.len(), 2);
    let pose = d.pose(&[], 0.).unwrap();
    let mut v = pose.view(d);
    for claim in clear {
        assert_eq!(claims::check(&mut v, claim, None, Default::default()).unwrap().status, claims::Status::Holds);
    }
}

#[test]
fn a_plugs_wire_exit_that_moves_in_the_plug_does_not_ride_its_socket() {
    // Its contacts stay on the pins, and its wires' own port goes 12 mm aside: not to be laid as if that stood still.
    let laid = |wires: &str| {
        let src = format!(
            r#"(import "std") (t-span 0 1s) (def s (/ t 1s))
            (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
            (body housing (shape (box-bounds -2 2 -2 2 -4 0)) (port mate (at (rot-x 180) (move 0 0 -4)) (pins 1 2) (pitch 1))
              (port wires {wires} (pins 1 2) (pitch 1) (lead 4)))
            (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins + -) (pitch 1) (mates housing)))
            (assembly hand (instance s socket (at (rot-y 90))) (instance b plug (at (rot-y -90) (move 100 0 0))))
            (assembly root (instance hand hand (at) (turn z (* 90 s)) (limits 0 90))
              (wiring loom (clearance 0.5) (wire lead hand/s/p/+ hand/b/p (fep-wire 24) (spare 15))))"#
        );
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).map(|_| ()).map_err(|e| e.message)
    };
    laid("(at)").unwrap();
    for moves in ["(at (move 0 (* 12 s) 0))", "(at (rot-x (* 80 s)))"] {
        assert!(laid(moves).expect_err(moves).contains("which move apart"));
    }
}

#[test]
fn a_frame_that_its_own_part_moves_does_not_ride_that_part() {
    // No joint stands between the parts, and all the same the way point leaves the wire: 28 mm as the hand turns, 40 as the ports slide.
    let cases = [
        r#"(body hand (shape (box-bounds 48 52 -3 3 -60 -50)) (frame clip (at (move 50 0 -20))))
        (assembly arm (instance a plug (at (rot-y 90))) (instance b plug (at (rot-y -90) (move 100 0 0)))
          (instance hand hand (at) (turn x (* 90 (/ t 1s))) (limits 0 90)) (frame clip (frame-of hand clip)))
        (assembly root (instance arm arm (at) (turn z (* 90 (/ t 1s))) (limits 0 90))
          (wiring loom (clearance 0.5) (wire lead arm/a/p arm/b/p (fep-wire 24) arm/clip (spare 10))))"#,
        r#"(def far (* 40 (/ t 1s)))
        (body rail (shape (box-bounds -60 160 20 24 0 4)) (frame clip (at (move 30 0 -20)))
          (port a (at (rot-y 90) (move far 0 0)) (pins pin) (lead 4)) (port b (at (rot-y -90) (move (+ far 60) 0 0)) (pins pin) (lead 4)))
        (assembly root (instance rail rail) (wiring loom (clearance 0.5) (wire lead rail/a rail/b (fep-wire 24) rail/clip (spare 15))))"#,
    ];
    for case in cases {
        let src = format!(r#"(import "std") (t-span 0 1s) (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4))) {case}"#);
        let e = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).err().expect(case);
        assert!(e.message.contains("/clip' moves with t against the rest of its stretch"), "{}", e.message);
    }
}

/// Beside a loop across a joint, neither a plug on its socket nor the loose cores of a cable make a viewer load the model
/// again to draw a slider moved: the plug rides one part with its socket, and the cores lie where they were laid as a jaw
/// goes by. Nor does a wire that is wired inside the part that turns, on contacts of its own. What each rides is told.
#[test]
fn what_rides_one_part_leaves_the_sliders_live() {
    let cable = r#"(concat (vec 1.8 12 14 60 200 "2 x 24") (vec (vec "cores" "r" "k") (vec "core" (fep-wire 24))))"#;
    let plugged = "(instance s socket (at (move -50 0 60))) (instance a box2 (at (move 40 30 60)))";
    let parted = "(instance a box2 (at (move -50 30 0))) (instance b box2 (at (move 50 30 0))) (instance c box2 (at (move 20 30 0)))";
    let wire = "(wire x link/s/s/+ link/a/p/+ (fep-wire 24) (length 150))";
    let cores = format!("(wire x {cable} (cores (r a/p/+ b/p/+) (k a/p/- c/p/-)) (strip to 45))");
    let inside = "(instance a box2 (at (move -50 30 0))) (instance b box2 (at (move 50 30 0))) (wiring in (wire y a/p/+ b/p/+ (fep-wire 24)))";
    // A housing on the part that turns whose contact its wire picks, and one whose contact is placed there by hand.
    let picks = "(instance h hull (at (move -50 0 60))) (instance a box2 (at (move 40 30 60)))";
    let placed = format!("{picks} (instance k fits (at (rot-x -90) (move -53 4 60)))");
    let housed = "(wire x link/h/wires/+ link/a/p/+ (fep-wire 24) (length 150))";
    let deeper = placed.replace("move -53 4", "move -53 3");
    let hands = [(placed.as_str(), "", housed), (deeper.as_str(), "", housed)];
    for (riding, still, wire) in [(plugged, "", wire), ("", parted, cores.as_str()), (inside, "", ""), (picks, "", housed)].into_iter().chain(hands) {
        let src = format!(
            r#"{PARTS} (param angle 0 (limits 0 20)) (param by 0 (limits 0 20))
              (body end (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
              (body fits (shape (box-bounds -0.9 0.9 -0.9 0.9 -2.5 0)) (attr material "brass") (port wire (at) (takes-wire (awg 28 22))))
              (body hull (shape (box-bounds -5 5 0 4 -3 3)) (attr material "nylon") (port wires (at (rot-x -90) (move 0 4 0)) (pins + -) (pitch 6) (lead 2) (crimp fits)))
              (assembly link {riding} (instance e end (at (rot-y 90) (move 0 -90 0))))
              (assembly root {still} (instance link link (at) (turn z angle) (limits 0 20)) (instance f end (at (rot-y -90) (move 100 -90 0)))
                (instance jaw post (at (move 0 80 0)) (slide y by) (limits 0 20))
                (wiring w (clearance 0.2) {wire} (wire loop link/e/p f/p (fep-wire 24) (length 160))))"#
        );
        let scratch = Scratch::new("rides-one-part");
        let file = scratch.join("arm.ink");
        std::fs::write(&file, &src).unwrap();
        let live = Doc::load_live_drawing(&CORE, &file, &[], &[], None, None).map_err(|e| e.0);
        for d in [Doc::load_drawing(&CORE, &file, &[]), live] {
            let d = d.unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint));
            for slider in ["angle", "by"] {
                let live = &d.live_with_wires(None)[d.param_index(slider).unwrap()];
                assert!(!matches!(live.0, crate::Live::Rebuild), "{slider}: {live:?} of {wire}");
            }
            let wiring = &d.assembly("root").unwrap().wirings[0];
            let rides: std::collections::HashMap<_, _> = wiring.rides().into_iter().collect();
            assert_eq!(rides["loop"], ["link/e", "f"]);
            if wire.contains("link/h") {
                assert_eq!(rides.contains_key("link.h.wires.+-crimp"), !riding.contains("instance k"), "one contact, drawn or placed");
            }
            if wire.contains("link/s") {
                assert_eq!(rides["link.s.s-plug"], ["link/s"]);
                assert_eq!(rides["link.s.s-plug.+-crimp"], ["w/link.s.s-plug"]);
                assert_eq!(rides["x"], ["w/link.s.s-plug", "link/a"]);
            }
        }
    }
}

/// Nor does a slider that takes a part by wires none of which crosses a joint, round ones and flat: they lie where they were
/// laid as it goes by. That is so in a drawing alone.
#[test]
fn a_part_that_slides_by_still_wires_stays_live() {
    let idc = |name: &str, pins: &str| format!("(body {name} (shape (box-bounds -8 8 -4 4 0 11)) (port w (at (rot-x 90) (move 0 -4 9)) (pins {pins}) (pitch 1.27) (lead 3)))");
    let round = "(instance a box2 (at (move -50 40 0))) (instance b box2 (at (move 50 40 0))) (wiring w (wire x a/p/+ b/p/+ (fep-wire 24)))";
    let flat = "(instance a idc (at (move -50 40 0))) (instance b idc (at (rot-z 90) (move 50 -30 0))) (wiring w (wire x a/w b/w (ribbon 6 3) (folded 1.5)))";
    // And two halves of a plug that the part takes along, sliding or turning.
    let mated = |by: &str| format!("(instance a box2 (at {by} (move 0 40 0))) (instance b box2 (frame-of a p (rot-y 180)) p) (wiring w (mate a/p b/p))");
    for wired in [round, flat, &mated("(move 0 dy 0)"), &mated("(rot-z dy)")] {
        let src = format!(
            "{PARTS} (param by 0 (limits 0 20)) {} (assembly (machine (dy 0)) {wired} (instance head post (at (move 0 100 0)) (slide y dy)))
             (assembly root (instance m (machine by)))",
            idc("idc", "1 2 3 4 5 6")
        );
        let scratch = Scratch::new("slides-by");
        let file = scratch.join("machine.ink");
        std::fs::write(&file, &src).unwrap();
        let live = Doc::load_live_drawing(&CORE, &file, &[], &[], None, None).map_err(|e| e.0);
        for d in [Doc::load_drawing(&CORE, &file, &[]), live] {
            let d = d.unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint));
            let live = &d.live_with_wires(None)[d.param_index("by").unwrap()];
            assert!(!matches!(live.0, crate::Live::Rebuild), "{live:?} of {wired}");
        }
        // Where claims are asked it is read as the model loads: what they say is of wires laid clear of the part where it stands.
        let d = Doc::load_file_in(&CORE, &file, &[]).unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint));
        let live = &d.live_with_wires(None)[d.param_index("by").unwrap()];
        assert!(matches!(live.0, crate::Live::Rebuild), "{live:?} of {wired}");
    }
}

/// A slider that takes a contact from one pin to another changes what is joined: that is read as the model loads, and a
/// viewer loads it again. So of two halves one of which slides, and of a plug whose contacts slide along its own face.
#[test]
fn a_slider_that_changes_the_pin_loads_the_model_again() {
    let halves = "(assembly root (instance a box2) (instance b box2 (frame-of a p (rot-y 180)) p (slide x by) (limits 0 6)) (wiring w (mate a/p b/p)))";
    let plug = r#"(body plug-by (shape (box-bounds -5 5 0 4 -3 3)) (port mate (at (rot-x 90) (move by 0 0)) (pins + -) (pitch 6))
            (port wires (at (rot-x -90) (move 0 4 0)) (pins + -) (pitch 6) (lead 2)))
          (body socket-by (shape (box-bounds -8 8 -4 0 0 12)) (port s (at (rot-x -90) (move 0 0 6)) (pins + -) (pitch 6) (mates plug-by (crimp crimp (ways 2)))))
          (assembly root (instance s socket-by (at (move -50 0 0))) (instance b box2 (at (move 50 30 0))) (wiring w (wire x s/s/+ b/p/+ (fep-wire 24) (length 150))))"#;
    for of in [halves, plug] {
        let scratch = Scratch::new("changes-the-pin");
        let file = scratch.join("mate.ink");
        std::fs::write(&file, format!("{PARTS} (param by 0 (limits 0 6)) {of}")).unwrap();
        for d in [Doc::load_drawing(&CORE, &file, &[]), Doc::load_live_drawing(&CORE, &file, &[], &[], None, None).map_err(|e| e.0)] {
            let d = d.unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint));
            let live = &d.live_with_wires(None)[d.param_index("by").unwrap()];
            assert!(matches!(live.0, crate::Live::Rebuild), "{live:?} of {of}");
        }
    }
}

#[test]
fn a_socket_and_the_cut_for_its_lead_slide_together() {
    use ink_core::{interval::I, sign};
    let scratch = Scratch::new("moving-socket");
    let file = scratch.join("lead.ink");
    // (7.8 and 8.5 come to 16.3 but for the last digit.) The pins are the socket's own, or those of the head that carries it; and the socket may lie on its side in that.
    let port = |z: &str, lies: &str| format!("(port p (at (move 0 0 {z}) {lies}) (pins r k) (pitch 1.5) (lead 8.5))");
    let cases = [
        ("b/s", port("7.8", ""), String::new(), "", ""),
        ("b", String::new(), port("(+ 7.3 7.8)", ""), "", ""),
        ("b/s", port("7.8", "(rot-y 90)"), String::new(), "(rot-y 90)", "(rot-y -90)"),
    ];
    for (at, own, heads, lies, stands) in cases {
        let src = format!(
            r#"(import "std")
           (t-span 0 1s)
           (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins r k) (pitch 1.5) (lead 4)))
           (body socket (shape (place (min (box-bounds -2 2 -2 2 0 7.8) (extrude-z (ring-2d 1.26 2) 7 16.3)) (at {lies}))) {own})
           (assembly head (instance s socket (at {stands} (move 0 0 7.3))) {heads})
           (assembly root
              (instance a plug (at (rot-x 180) (move 0 0 119.6)))
              (instance b head (at (move 0 0 (* 10 (/ t 1s)))))
              (wiring loom (wire lead (vec 1.26 12 14 60 200 "two pins" (vec "cores" "r" "k"))
                (cores (r a/p/r {at}/p/r) (k a/p/k {at}/p/k)) (length 130))))"#
        );
        std::fs::write(&file, src).unwrap();
        let d = Doc::load_live_drawing(&CORE, &file, &[], &[], None, None).unwrap();
        let ctx = Ctx { t_span: Some((0., 0.001)), ..d.load_ctx() };
        let cell = [I::new(1.24, 1.28), I::new(0., 0.02), I::new(23.5, 23.7)];
        // A cell spanning both the rim and the end of the permitted cut.
        // The cut and socket are flush at every moment of the slide.
        let mut rim = false;
        for &part in &d.placed_wires[0].parts {
            let f = Tape::new(&d.g, part).held(&ctx);
            assert!(sign::air(&f, &ctx, cell) || sign::none_inside_where_faces_meet(&f, &ctx, cell), "{at} {lies}");
            rim |= eval_point(&f, &ctx, [1.95, 0., 23.5]) < 0.;
        }
        assert!(rim, "the socket outside the lead's cut is still solid");
    }
}

#[test]
fn the_contact_at_a_loops_moving_end_is_bounded_through_whole_turns() {
    let scratch = Scratch::new("turning-socket");
    let file = scratch.join("turn.ink");
    let src = r#"(import "std")
        (t-span 0 120s)
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly rotor (instance end plug (at (rot-y -90) (move 100 0 0))))
        (assembly root
          (instance a plug (at (rot-y 90)))
          (instance b rotor (at) (turn z (* 360 (/ t 1s))) (limits 0 43200))
          (wiring loom (wire lead a/p b/end/p (fep-wire 24) (length 104))))"#;
    std::fs::write(&file, src).unwrap();
    let mut d = Doc::load_live_drawing(&CORE, &file, &[], &[], None, None).map_err(|e| e.0).unwrap();
    let mut ctx = d.load_ctx();
    ctx.t_span = d.t_span;
    let contacts = d.relations_under("root");
    let socket = contacts.iter().find(|r| r.a == "root/loom/lead" && r.b == "root/b/end").unwrap().zone.unwrap();
    assert!(d.reach(socket, &ctx).whole);
    let zone = Tape::new(&d.g, socket);
    ctx.t = 0.25;
    let at = |x: f64| eval_point(&zone, &ctx, [0., x, 0.]);
    assert!(at(100.1) < 0. && at(99.) > 0. && at(94.) > 0.);
}

/// A wire shorter than the straight way between its ends is a no at that moment, however it hangs, and one that only
/// may not come to rest is left open.
#[test]
fn a_wire_too_short_partway_through_a_motion_is_a_no() {
    let reach = |to: &str| {
        let d = span(&format!("(t-span 0 {to}) (def u (+ 100 (* 40 (sin (* 90deg/s t)))))"), "(length 130)").unwrap();
        let ctx = d.load_ctx();
        let mut v = view::ModelView::new(d, ctx);
        v.set_motion(v.doc.t_span).unwrap();
        let a = v.doc.asserts.iter().find(|a| a.name.ends_with("/motion/reach")).unwrap().text.clone();
        let report = claims::run_asserts(&mut v, Some("wiring:root/loom/lead/motion/reach"), false, Default::default()).unwrap();
        (a, report.asserts[0].check.status, report.asserts[0].check.clone())
    };
    let (text, status, check) = reach("2s");
    assert_eq!(status, claims::Status::Fails, "{check:?}");
    assert!(text.contains("At t=0.999 they need at least 140.0 mm of it, and it is 130.0 mm long: 10.0 mm too short"), "{text}");
    // Its worst pose is outside the machine's own travel here.
    let (text, status, _) = reach("0.2s");
    assert!(status != claims::Status::Fails && !text.contains("too short"), "{status:?} {text}");
}

/// Of a wire that only hangs in a loop between parts that move apart there is no run to measure, and that is no yes. And
/// a no is an estimate where the place of an end is one.
#[test]
fn a_claim_on_a_loop_says_what_it_rests_on() {
    let asked = |drive: &str, wire: &str, name: &str| {
        let d = span(drive, wire).unwrap();
        let ctx = d.load_ctx();
        let mut v = view::ModelView::new(d, ctx);
        v.set_motion(v.doc.t_span).unwrap();
        let a = claims::run_asserts(&mut v, Some(name), false, Default::default()).unwrap().asserts.remove(0);
        (a.check.status, a.check.accuracy, format!("{a:?}"))
    };
    let held = asked("(t-span 0 1s) (def u (+ 100 (* 0.1 (/ t 1s))))", "(length 130)) (held every 305mm", "wiring:root/loom/held");
    assert!(held.0 != claims::Status::Holds && held.2.contains("'lead' 130 mm"), "{held:?}");
    let motion = "(* 40 (sin (* 90deg/s t)))";
    let sure = asked(&format!("(t-span 0 2s) (def u (+ 100 {motion}))"), "(length 130)", "wiring:root/loom/lead/motion/reach");
    let about = asked(&format!("(t-span 0 2s) (def u (+ (estimate-when 100 1 \"ok\") {motion}))"), "(length 130)", "wiring:root/loom/lead/motion/reach");
    assert!(sure.0 == claims::Status::Fails && sure.1.is_some(), "{sure:?}");
    assert!(about.0 == claims::Status::Fails && about.1.is_none(), "{about:?}");
}

/// What a parts list reads: the wires that do not reach over the motion, told apart by what the no rests on. One that reaches, and one
/// whose length is not said to be too short anywhere, are not among them.
#[test]
fn the_wires_too_short_for_their_motion_are_told_with_why() {
    let short = |u: &str, cut: u32| {
        let mut d = span(&format!("(t-span 0 2s) (def u (+ {u} (* 40 (sin (* 90deg/s t)))))"), &format!("(length {cut})")).unwrap();
        let items = d.items("root").unwrap();
        d.wires_too_short(&items).into_iter().map(|w| (w.wire, w.why)).collect::<Vec<_>>()
    };
    let [(wire, why)] = &short("100", 130)[..] else { panic!() };
    assert!(wire == "root/loom/lead" && why.starts_with("at t=") && why.contains(" its ends need at least 140.0 mm of it") && why.ends_with("10.0 mm too short"), "{wire} {why}");
    let [(_, why)] = &short("(estimate-when 100 1 \"ok\")", 130)[..] else { panic!() };
    assert!(why.starts_with("by estimate, at t="), "{why}");
    assert_eq!(short("100", 180), []);
}

#[test]
fn a_wire_refused_where_the_model_loads_is_a_no_of_that_moment_alone() {
    use claims::Status::{Fails, Unknown};
    // Too short at 0 s, and long enough from 1.7 s on.
    let short = |over: &str| span(&format!("{over} (def u (- 200 (* 30 (/ t 1s))))"), "(length 150)");
    let asked = |over: &str, t: f64| {
        let d = short(over).unwrap();
        let ctx = d.ctx_at(&[], t).unwrap().0;
        let mut v = view::ModelView::new(d, ctx);
        v.set_motion(v.doc.t_span).unwrap();
        let report = claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
        report.asserts.iter().find(|a| a.name == "wiring:root/loom/laid/lead").unwrap().check.status
    };
    assert_eq!(asked("(t-span 2s 4s)", 0.), Unknown);
    assert_eq!(["(t-span 0 4s)", "(t-span -1s 4s)", ""].map(|s| asked(s, 0.)), [Fails; 3]);
    assert_eq!(asked("", 3.), Unknown);
}

/// Refused where the model loads, a wire that moves is told what it lies on, where and when, and a length that was tried: as one
/// that stands still is, or that none was found.
#[test]
fn a_moving_wire_that_does_not_lie_is_told_what_would_let_it() {
    let model = |lid: &str| {
        let src = format!(
            "(import \"std\") (t-span 0 1s)
             (body stand (shape (box-bounds -30 -18 -14 14 0 56)) (hold c (axes (origin -24 0 56) (x 0 1 0) (z 1 0 0)) (grip 4) (face 1.6) (wide 6)))
             (body head (shape (box-bounds 11 15 -14 14 50 76)) (port q (axes (origin 11 0 60) (x 0 1 0) (z -1 0 0)) (pins 1) (lead 3)))
             (body plug (shape (box-bounds -72 -70 -3 3 55 60)) (port q (axes (origin -70 0 57.6) (x 0 1 0) (z 1 0 0)) (pins 1) (lead 3)))
             (body disc (shape (cylinder-z 12 3))) (body slab (shape (box-bounds -17 80 -80 80 20 54)))
             (def cable (wire-make 1.6 10 16 120 1200 \"cable\" (vec \"moving-bend\" 16mm)))
             (assembly root (instance p plug) (instance b stand) (instance horn disc (at (move 0 0 51))) {lid} (instance a head (at (rot-z (* 20deg/s t))))
               (wiring w (wire x p/q/1 a/q/1 cable b/c (stretch 44mm))))"
        );
        refused(lies(&src)).expect("it is bent on the horn")
    };
    let said = model("");
    assert!(said.contains("It lies on 'root/horn' there, at (") && said.contains("That is where the model loads, at t=0"), "{said}");
    assert!(said.contains("give it 88.0 mm more length, (stretch 132mm): it lies so") && said.contains("clear of 'root/horn'"), "{said}");
    let said = model("(instance floor slab)");
    assert!(!said.contains("give it") && said.contains("tried at 132 mm, it does not lie either"), "{said}");
}

/// One of two that are each too short is told what it needs itself, and that the other lies no more; and never to go farther.
#[test]
fn a_short_moving_wire_is_not_told_the_fault_of_another() {
    let src = r#"(import "std") (param u 100 (limits 90 110)) (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly root
         (instance a0 plug (at (rot-y 90))) (instance b0 plug (at (rot-y -90) (move u 0 0)))
         (instance a1 plug (at (rot-y 90) (move 0 100 0))) (instance b1 plug (at (rot-y -90) (move u 100 0)))
         (wiring loom (wire w0 a0/p b0/p (fep-wire 24) (length 75)) (wire w1 a1/p b1/p (fep-wire 24) (length 75))))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    let said: Vec<_> = d.asserts.iter().filter(|a| a.name.contains("/laid/")).map(|a| a.text.clone()).collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said.iter().all(|s| s.contains("(stretch 101mm): it lies so") && !s.contains("farther apart")), "{said:?}");
    assert!(said[0].contains("with wire 'loom/w1' left out, which does not lie itself"), "{said:?}");
}

/// Up a hollow shaft that turns: from a plug a little below its clamp, straight to the clamp on the shaft, and on to a plug a
/// little past that.
#[test]
fn a_loom_on_the_line_its_shaft_turns_about_lies() {
    let load = |stretch: &str| {
        let src = format!(
            "(import \"std\")\n(t-span 0 2s)\n(def make (stranded-wire 30 0.08 4.2 5 1.2 5 \"loom\"))\n\
             (body base (shape (box-bounds -4 4 -9.1 -2.1 -28 -17)) (hold clip (at (move 0 0 -20)) (grip 5)) (port one (at (move 0 0 -23.5)) (pins 1)))\n\
             (body top (shape (extrude-z (ring-2d 2.8 8) 5 70)) (hold clip (at (move 0 0 80)) (grip 5)) (port one (axes (origin 0 0 84) (x 1 0 0) (z 0 0 -1)) (pins 1)))\n\
             (assembly root (instance base base) (instance top top (at) (turn z (* 90deg (sin (* 180deg/s t)))) (limits -95 95))\n\
             (wiring w (wire loom base/one top/one make (spare 0) base/clip (stretch {stretch}) top/clip (spare 0))))"
        );
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap()
    };
    let laid = |d: &Doc| d.asserts.iter().find(|a| a.name.contains("/laid/")).map(|a| a.text.clone());
    let followed = |d: &Doc| d.asserts.iter().find(|a| a.name.ends_with("/motion/reach")).is_some_and(|a| !a.text.contains("not settled"));
    for stretch in ["100", "100.02"] {
        let d = load(stretch);
        assert!(laid(&d).is_none() && followed(&d), "{stretch}: {:?}", laid(&d));
    }
    // With more than it can take up in there it is wedged; and the length it is told lies.
    let no = laid(&load("104")).expect("4 mm have no room in there");
    assert!(no.contains("is wedged: it is 4.0 mm longer than the straight way") && no.contains("make it a (stretch 100mm)") && !no.contains("too short"), "{no}");
}

#[test]
fn the_two_halves_of_a_grip_meet_however_what_carries_it_is_turned() {
    // One machine, seen from another side each time: its upper clamp stands on a part that turns, on the wire's own line.
    // (By a param: 0 times what reads one is no plain 0, so that a place worked out in two ways is written in two.)
    let turned = |inner: &str, outer: &str| {
        let src = format!(
            r#"(import "std")
            (t-span 0 1s) (param sweep 90deg)
            (body low (shape (box-bounds 4 8 -3 3 -8 3)) (hold clip (at) (grip 5)) (port p (at (move 0 0 -8)) (pins x)))
            (body high (shape (box-bounds 4 8 -3 3 57 68)) (hold clip (at (move 0 0 60)) (grip 5))
              (port p (axes (origin 0 0 68) (x 1 0 0) (z 0 0 -1)) (pins x)))
            (assembly head (instance high high (at {inner}) (turn z (* sweep (/ t 1s))) (limits 0 90)))
            (assembly root (instance low low) (instance head head (at {outer}))
              (wiring loom (clearance 0.3) (wire lead low/p head/high/p (fep-wire 24) (spare 0) low/clip (stretch 62) head/high/clip (spare 0))))"#
        );
        lies(&src).err().map(|e| e.message)
    };
    for deg in [0., 1., 7.3, 45., 101., 163.7, 211., 300.] {
        assert_eq!(turned(&format!("(rot-z {deg})"), ""), None, "turned {deg}");
        assert_eq!(turned(&format!("(rot-z {deg})"), &format!("(rot-z -{deg})")), None, "{deg} and back");
    }
    // Nor does it tilt as it turns, tipped over and back.
    assert_eq!(turned("(rot-x 50)", "(rot-x -50)"), None);
}

#[test]
fn a_plug_stands_still_in_its_part_however_its_place_is_worked_out() {
    // All on one yoke that turns by a slider. Only what a slider or t moves in the plug takes it off its socket.
    let wired = |mate: &str, wires: &str, socket: &str| {
        let src = format!(
            r#"(import "std")
            (param pan 0 (limits -90 90)) (param size 4) (param slide 0 (limits 0 5))
            (body socket (shape (box-bounds -5 0 -2 2 -4 4)) (port p (at (rot-y 90) {socket}) (pins a b c) (pitch 2.54)))
            (body plug (shape (box-bounds -5 5 -2 2 -4 0)) (frame mate (at {mate} (move 0 0 -4)))
              (port wires (at {wires}) (pins 1 2 3) (pitch 2.54) (lead 3)) (port pins (axes (origin 0 0 -4) (x 1 0 0) (z 0 0 -1)) (pins 1 2 3) (pitch 2.54)))
            (body clip (shape (box-bounds -5 5 -3 0 -4 4)) (hold h (at) (grip 8) (face 1) (wide 12)))
            (body far (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins x) (lead 4)))
            (assembly yoke (instance e socket) (instance k clip (at (rot-y 90) (move 45 0 0))) (instance f far (at (rot-y -90) (move 90 1 0.5))))
            (assembly root (instance yoke yoke (at) (turn z pan) (limits -100 100))
              (wiring loom (wire lead yoke/e/p/c yoke/f/p/x (fep-wire 24) yoke/k (end from plug))))"#
        );
        lies(&src).err().map(|e| e.message)
    };
    let over = "(rot-x 180)";
    for (mate, wires, socket) in [(over, "", ""), ("(rot-x 45) (rot-x 135)", "", ""), (over, "(move 0 0 (- size 4))", ""), (over, "", "(move (- size 4) 0 0)")] {
        assert_eq!(wired(mate, wires, socket), None, "{mate} | {wires} | {socket}");
    }
    let no = wired(over, "(move slide 0 0)", "").expect("its wires leave by a port that slides");
    assert!(no.contains("move apart"), "{no}");
}

#[test]
fn a_missed_clearance_names_the_wire_and_part_once() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (def u (/ t 1s))
        (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body block (shape (box 1 1 1)))
        (assembly root
            (instance a socket (at (rot-y 90)))
            (instance b socket (at (rot-y -90) (move (+ 100 u) 0 0)))
            (instance c socket (at (rot-y 90) (move 0 20 0)))
            (instance d socket (at (rot-y -90) (move (+ 100 u) 20 0)))
            (instance bar block (at (move 2 20 (* 1000000 (- u 0.37)))))
            (wiring loom (wire other a/p b/p (fep-wire 24) (length 130))
                         (wire lead c/p d/p (fep-wire 24) (length 130))))"#;
    let d = Doc::load_str_in(&CORE, src, "test", Path::new("."), &[]).unwrap();
    let reason = |wire: &str| {
        let a = d.asserts.iter().find(|a| a.name.ends_with(&format!("/{wire}/motion/reach"))).unwrap();
        let Claim::Value(v, _, _) = a.claim else { panic!() };
        d.guard_over(d.solves_read(&[v])[0], &d.load_ctx()).unwrap().unwrap_err()
    };
    let why = reason("lead");
    assert!(why.contains("wire 'loom/lead' against 'root/bar'"), "{why}");
    let at = why.split_once("at t=").unwrap().1.split_once(',').unwrap().0.parse::<f64>().unwrap();
    assert!((0.36..0.38).contains(&at), "{why}");
    let other = reason("other");
    assert!(other.contains("waiting on wire 'loom/lead'") && !other.contains("root/bar"), "{other}");
}

/// Read back the surroundings alone, as another process would. The new paint and requirement
/// still take effect. A colour that moves the post is an input to how the wire lies.
#[test]
fn a_change_to_paint_can_leave_a_wire_where_it_was() {
    use crate::hung::FINDS;
    use crate::warm::{forget_warm, stored};
    let dir = Scratch::new("wire-paint");
    let model = dir.join("machine.ink");
    std::fs::write(dir.join("unit.ink"), span_source("(param u 100 (limits 98 102))", "(length 130)")).unwrap();
    let load = |red: bool, y: &str, limit: u32, space: &str, finds| {
        let color = if red { "#ff0000" } else { "#000000" };
        let text = format!(
            r##"(import "std") (import "unit.ink" as u)
            (body post (shape (box-bounds -4 4 -8 8 -60 60)) (attr color "{color}"))
            {space}(assembly root (instance head u.root) (instance p post (at (move 50 {y} 0))))
            (require test (value 1 <= {limit}))"##
        );
        std::fs::write(&model, text).unwrap();
        forget_warm(Some(&model));
        let before = FINDS.get();
        stored::ON.set(true);
        let mut d = Doc::load_file_importing(&CORE, &model, &[], &[]).unwrap();
        stored::ON.set(false);
        assert_eq!(FINDS.get() - before, finds);
        let paint = crate::look::Look::of(&d.body("post").unwrap().attrs).color.unwrap();
        assert_eq!(d.g.as_const(paint[0]), Some(if red { 1. } else { 0. }));
        assert_eq!(d.asserts.iter().find(|a| a.name == "test").unwrap().text, format!("(value 1 <= {limit})"));
        let wire = d.items("root/head/loom/lead").unwrap()[0].shape;
        d.g.fingerprint_roots(&[wire], &[], false)
    };
    let clear = load(false, "30", 1, "", 1);
    let live = |overrides: &[(String, Given)]| {
        stored::ON.set(true);
        let known = Doc::knows_live_surroundings(&CORE, &model, &[], overrides);
        stored::ON.set(false);
        known
    };
    assert!(!live(&[]), "a model's surroundings do not settle a live drawing");
    let draw = || {
        forget_warm(Some(&model));
        stored::ON.set(true);
        let d = Doc::load_live_drawing(&CORE, &model, &[], &[], None, None).unwrap();
        let file = stored::Stood::of(d.source.as_ref().unwrap(), &[], &d).unwrap().file();
        stored::ON.set(false);
        file
    };
    let file = draw();
    assert_eq!(load(true, "30", 0, "; changed\n  ", 0), clear);
    assert!(live(&[]));
    assert!(!live(&[("u.u".into(), Given::from(101.))]));
    std::fs::write(file, b"torn").unwrap();
    assert!(!live(&[]));
    draw();
    let blocked = load(true, "0", 0, "", 1);
    assert!(!live(&[]));
    assert_ne!(blocked, clear);
    let by_color = "(* 30 (nth (attr-of post color) 0))";
    assert_eq!(load(true, by_color, 0, "", 1), clear);
    draw();
    assert!(live(&[]));
    assert_eq!(load(false, by_color, 0, "", 1), blocked);
    assert!(!live(&[]));
    assert_eq!(load(false, by_color, 0, "; only a note\n", 0), blocked);
    draw();
    assert!(live(&[]));
    std::fs::write(dir.join("unit.ink"), span_source("(param u 100 (limits 98 102))", "(length 131)")).unwrap();
    assert!(!live(&[]));
}

/// Only the load that weighs the rail at its published size reads the colour. Its density moves
/// the obstruction, so a repaint must find the wire's surroundings again.
#[test]
fn paint_read_only_at_another_size_can_move_a_wire() {
    use crate::warm::stored;
    let dir = Scratch::new("wire-paint-size");
    let model = dir.join("machine.ink");
    std::fs::write(dir.join("unit.ink"), span_source("(param u 100 (limits 98 102))", "(length 130)")).unwrap();
    let text = |color| {
        format!(
            r#"(import "std") (import "unit.ink" as u)
            (body post (shape (box-bounds -4 4 -8 8 -60 60)) (attr color "{color}"))
            (param n 2)
            (def long (len (range n)))
            (def r (if (> long 3) (+ 1 (nth (attr-of post color) 0)) 1))
            (body rail (shape (box (* 10 long) 10 (* 10 r))) (attr mass 8g) (attr mass-params (data n 4)))
            (def seen (by-body rail density))
            (assembly root (instance head u.root) (instance p post (at (move 50 (- (* 30000 (/ (attr-of rail density) 1g/mm3)) 30) 0))))"#
        )
    };
    std::fs::write(&model, text("#ff0000")).unwrap();
    stored::ON.set(true);
    // The drawing defers mass, so asking for density here takes the full model path.
    let d = Doc::load_live_drawing(&CORE, &model, &[], &[], None, None).unwrap();
    let mut origin = d.source.clone().unwrap();
    assert!(origin.read_as == As::Model);
    let known = |o: &Origin| stored::Stood::of(o, &[], &d).unwrap().has_surroundings(&CORE);
    assert!(known(&origin));
    origin.src = text("#000000");
    assert!(!known(&origin));
    stored::ON.set(false);
}

/// This file's root is also placed inside a machine. Its wire must see the machine's post on
/// a fresh load, on a drawing of the named assembly and when another process opens the machine.
#[test]
fn a_moving_wire_keeps_only_the_same_surroundings() {
    use crate::hung::FINDS;
    use crate::warm::{forget_warm, stored};
    let dir = Scratch::new("moving-surroundings");
    let unit = dir.join("unit.ink");
    let model = dir.join("machine.ink");
    let src = span_source("(param u 100 (limits 98 102))", "(length 130)");
    std::fs::write(&unit, src).unwrap();
    Doc::load_file_importing(&CORE, &unit, &[], &[]).unwrap();
    let post = |y: &str, lead: &str| {
        let src = format!(
            r#"(import "std")
            (body post (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead {lead})))
            (assembly stand (instance p post (at (move 50 {y} 0))))"#
        );
        std::fs::write(dir.join("post.ink"), src).unwrap();
    };
    post("12", "4");
    std::fs::write(&model, r#"(import "unit.ink" as u) (import "post.ink" as p) (assembly root (instance head u.root) (instance beside p.stand))"#).unwrap();
    let load = |drawing, expected| {
        forget_warm(Some(&model));
        stored::ON.set(true);
        let before = FINDS.get();
        let d = if drawing { Doc::load_drawing(&CORE, &model, &[]) } else { Doc::load_file_importing(&CORE, &model, &[], &[]) }.unwrap();
        let origin = d.source.as_ref().unwrap();
        let file = stored::Stood::of(origin, &[], &d).unwrap().file();
        stored::ON.set(false);
        assert_eq!(FINDS.get() - before, expected);
        let mut d = d.laid_for(Some("root/head")).unwrap();
        let wire = d.items("root/head/loom/lead").unwrap()[0].shape;
        let seen = d.g.fingerprint_roots(&[wire], &[], false);
        (d.source.as_ref().unwrap().downs.clone(), seen, file)
    };
    let first = load(false, 1);
    let drawn = load(true, 1);
    assert_eq!(load(true, 0), drawn);
    assert_eq!(load(false, 0), first);
    let mut bytes = std::fs::read(&first.2).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&first.2, &bytes).unwrap();
    assert_eq!(load(false, 1), first);
    std::fs::write(&first.2, &bytes[..bytes.len() / 2]).unwrap();
    assert_eq!(load(false, 1), first);
    post("12.0001", "4");
    let moved = load(true, 1);
    assert_ne!(drawn.0, moved.0);
    assert_eq!(load(true, 0), moved);
    assert_eq!(load(false, 1).0, moved.0);
    post("12.0001", "5");
    assert_eq!(load(false, 1), load(false, 0));
    // The machine text stays the same. The stale record with a nearby post must
    // give way to the bare placement once the post has moved away.
    post("5000", "5");
    assert_eq!(load(false, 1), load(false, 0));
    post("12.0001", "5");
    // Turning gravity needs the placement expressions too. No disk hit for this case.
    let tilted = std::fs::read_to_string(&model)
        .unwrap()
        .replace("(assembly root (instance head u.root)", "(param tilt 0 (limits -5 5)) (assembly root (instance head u.root (at (rot-x tilt)))");
    std::fs::write(&model, tilted).unwrap();
    assert_eq!(load(false, 1), load(false, 1));
    // Without surrounding fields a drawing and a model share the same placement.
    std::fs::write(&model, r#"(import "unit.ink" as u) (assembly root (instance head u.root))"#).unwrap();
    assert_eq!(load(true, 1).0, load(false, 0).0);
}

/// The load that finds what is round an assembly lays none of its wires: with nothing round them they lie as nobody asks.
#[test]
fn what_is_round_a_moving_wire_is_found_before_it_is_laid() {
    use crate::services::route::FOUND;
    let _alone = crate::HoldAhead::new();
    let dir = Scratch::new("found-before-laid");
    let (unit, model) = (dir.join("unit.ink"), dir.join("machine.ink"));
    std::fs::write(&unit, span_source("(param u 100 (limits 98 102))", &format!("(length {})", 130. + crate::tests::loose::new_mm()))).unwrap();
    let post = "(body post (shape (box-bounds -2 2 -2 2 -4 0)))";
    std::fs::write(&model, format!("(import \"std\") (import \"unit.ink\" as u) {post} (assembly root (instance head u.root) (instance beside post (at (move 50 12 0))))"))
        .unwrap();
    let found = |file: &std::path::Path| {
        let before = FOUND.get();
        let d = Doc::load_drawing(&CORE, file, &[]).unwrap();
        assert!(d.has_wires());
        FOUND.get() - before
    };
    assert!(found(&model) > 0);
    // A moving neighbour must be found as moving, or the wire will be laid twice.
    let moving = std::fs::read_to_string(&model).unwrap().replace("(body post", "(t-span 0 1s) (body post").replace("50 12 0", "50 (+ 14 (/ t 1s)) 0");
    std::fs::write(&model, moving).unwrap();
    assert_eq!(found(&model), 1);
    // Alone it has nothing round it, and so is still to lay.
    assert_eq!((found(&unit), found(&unit)), (1, 0), "it was laid as if nothing were round it, before");
}

/// The slack wire was laid with nothing nearby, and still lay well when the crossing
/// wire appeared. Forgetting that empty round on disk can make it take another path.
#[test]
fn reopening_keeps_a_wire_laid_before_its_neighbour() {
    use crate::warm::{forget_warm, stored};
    let dir = Scratch::new("empty-round");
    let model = dir.join("machine.ink");
    let unit = UNIT.replace("(fep-wire 24)", "(fep-wire 24) (length 104)");
    let mover = span_source("(param u 100 (limits 98 102))", "(length 130)").replace("(assembly root", "(assembly mover").replace(r#"(import "std")"#, "");
    let load = || {
        forget_warm(Some(&model));
        stored::ON.set(true);
        let mut d = Doc::load_file_importing(&CORE, &model, &[], &[]).unwrap();
        stored::ON.set(false);
        let wire = d.items("root/u/loom/one").unwrap().remove(0);
        let shape = d.placed_field(&wire);
        (d.g.fingerprint_roots(&[shape], &[], false), d.source.as_ref().unwrap().downs.clone())
    };
    let src = format!(
        "{unit} {mover}
            (assembly over (instance a near (at (move -300 0 0))) (instance b far (at (move 300 0 0)))
              (wiring loom (wire one a/p b/p (pvc-wire 20) (length 601))))
            (assembly root (instance u unit) (instance o over (at (rot-z 90) (move 0 0 6)))
              (instance m mover (at (move 0 900 0))) (instance beside post (at (move 50 912 0))))"
    );
    std::fs::write(&model, src).unwrap();
    assert_eq!(load(), load());
}

/// Swapping the posts changes neither the walk nor which of two coincident walls is blamed.
#[test]
fn moving_wire_ignores_instance_order() {
    use crate::services::route::FOUND;
    let _alone = crate::HoldAhead::new();
    let len = 130. + crate::tests::loose::new_mm();
    let build = |extra: &str| {
        format!(
            r#"(import "std")
            (t-span 0 1s)
            (def u (+ 100 (* 10 (/ t 1s))))
            (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
            (body post (shape (box-bounds -2 2 -2 2 -25 0)))
            (body wall (shape (box-bounds -2 2 -2 2 -25 25)))
            (assembly root
              (instance a socket (at (rot-y 90)))
              (instance b socket (at (rot-y -90) (move u 0 0)))
              {extra}
              (wiring loom (clearance 0.1) (wire lead a/p b/p (fep-wire 24) (length {len}))))"#
        )
    };
    let p1 = "(instance p1 post (at (move 35 15 0)))";
    let p2 = "(instance p2 post (at (move 65 -15 0)))";
    let load = |extra: &str| {
        let before = FOUND.get();
        Doc::load_str_in(&CORE, &build(extra), "t", Path::new("."), &[]).unwrap();
        FOUND.get() - before
    };
    assert_eq!(load(&format!("{p1} {p2}")), 1);
    assert_eq!(load(&format!("{p2} {p1}")), 0);

    // Two identical blocking walls right across the wire's lead: swapping their declaration order
    // must report the same blocker.
    let block_a = "(instance blocker_a wall (at (move 3 0 0)))";
    let block_b = "(instance blocker_b wall (at (move 3 0 0)))";
    let blame = |extra: &str| {
        let mut d = Doc::load_str_in(&CORE, &build(extra), "t", Path::new("."), &[]).unwrap();
        let items = d.items("root").unwrap();
        d.wires_not_laid(&items).into_iter().map(|r| r.why).collect::<Vec<_>>()
    };
    let ab = blame(&format!("{block_a} {block_b}"));
    let ba = blame(&format!("{block_b} {block_a}"));
    assert_eq!(ab.len(), 1, "expected refusal against blocking walls: {ab:?}");
    assert_eq!(ab, ba, "blocker diagnosis must not depend on instance declaration order");
}
