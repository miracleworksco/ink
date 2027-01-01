//! What a claim is asked over: guards on t, item boxes, sides shaved off space,
//! drives that jump, and fields read again through a combination of drives.

use super::*;

#[test]
fn an_estimates_guard_on_t_is_shown_at_each_moment_over_the_ranges() {
    let src = "(t-span 0 1s)\n(param q 1 (tol -.1 .1))\n(param w 5 (tol -.1 .1))
               (def time-only (estimate-when 2 (> (+ .5 (/ t 1s)) 0) \"positive\"))
               (def both (estimate-when 2 (> (+ q (/ t 1s)) .905) \"above 0.905\"))";
    let mut v = view(src, (0.0, 1.0));
    let (q, w) = (v.doc.param_index("q").unwrap(), v.doc.param_index("w").unwrap());
    v.set_param_spans(&[(q, (0.9, 1.1)), (w, (4.9, 5.1))]).unwrap();
    let (a, b) = (field(&v, "time-only"), field(&v, "both"));
    v.want(&[a]).unwrap();
    let refused = v.want(&[b]).expect_err("q = 0.9 at t = 0");
    assert!(refused.message.contains("above 0.905"), "{refused:?}");
    for (t, holds) in [(0.25, true), (1.0, true), (0.004, false), (0.006, true), (0.0, false)] {
        v.set_moment(t).unwrap();
        assert!(v.refusal(&[a]).is_none(), "{t}");
        match v.refusal(&[b]) {
            None => assert!(holds, "{t}: q + t > 0.905 fails at q = 0.9"),
            Some(e) => assert!(!holds && e.message.contains("above 0.905"), "{t}: {e:?}"),
        }
    }
}

#[test]
fn a_guard_says_the_same_at_a_moment_however_it_is_reached() {
    let src = "(t-span 0 1s)\n(param w 5 (tol -.1 .1))
               (def e (estimate-when 2 (> (- (+ 1e16 (* 2 (/ t 1s))) 1e16) 1.75) \"rounding\"))";
    let mut v = view(src, (0.75, 1.0));
    let w = v.doc.param_index("w").unwrap();
    v.set_param_spans(&[(w, (4.9, 5.1))]).unwrap();
    let e = field(&v, "e");
    let first = v.want(&[e]).is_ok();
    v.set_moment(1.0).unwrap();
    v.set_moment(0.75).unwrap();
    let stepped = v.refusal(&[e]).is_none();
    let again = v.want(&[e]).is_ok();
    assert!(first == stepped && stepped == again, "want {first}, set_moment {stepped}, want again {again}");
}

#[test]
fn a_wanted_guard_on_t_takes_a_scope_over_its_range_and_a_motion() {
    let src = "(t-span 0 1s)\n(param q 1 (tol -.1 .1))
               (def holds (estimate-when 2 (> (+ q (/ t 1s)) 0) \"positive\"))
               (def corner (estimate-when 2 (> (+ q (/ t 1s)) .905) \"above 0.905\"))";
    let mut v = view(src, (0.0, 1.0));
    let q = v.doc.param_index("q").unwrap();
    let (a, b) = (field(&v, "holds"), field(&v, "corner"));
    v.want(&[a, b]).unwrap();
    let scope = crate::view::ClaimScope { motion: Some((0.0, 1.0)), by_file: false, spans: vec![(q, (0.9, 1.1))] };
    v.set_claim_scope(&scope).unwrap();
    assert!(v.refusal(&[a]).is_none());
    assert!(v.refusal(&[b]).is_some_and(|e| e.message.contains("above 0.905")), "q = 0.9 at t = 0");
    v.want(&[a]).unwrap();
    assert!(v.want(&[b]).is_err_and(|e| e.message.contains("above 0.905")));
    v.set_moment(0.5).unwrap();
    assert!(v.refusal(&[a]).is_none() && v.refusal(&[b]).is_none());
}

#[test]
fn moving_items_are_boxed_alike_side_by_side_and_alone() {
    let src = "(import \"std\")\n(t-span 0 1s)\n(def drive (* 90 (/ t 1s)))\n\
               (body wheel (shape (move (box 4 1 1) 2 0 0)))\n(body post (shape (box 1 1 1)))\n\
               (body belt (shape (box (+ 2 (* 20 (/ t 1s))) 2 2)))\n\
               (assembly root (instance a wheel (at) (turn z drive)) (instance b wheel (at (move 0 0 5)) (turn z drive))\n\
               (instance c wheel (at (rot 0.57735 0.57735 0.57735 120) (move 0 0 10)) (turn z (/ drive 9))) (instance d belt (at (move 0 20 0)))\n\
               (instance e wheel (at (rot 1 (/ t 1s) 0 30) (move 0 0 -10))) (instance p post (at (move 9 9 9))))";
    let planned = || {
        let mut v = view(src, (0.0, 1.0));
        v.set_motion(Some((0.0, 1.0))).unwrap();
        let items = v.doc.items("root").unwrap();
        (v, items)
    };
    let shown = |b: &[ItemBox]| format!("{b:?}");
    let on = |threads: usize| {
        rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
            let (mut v, items) = planned();
            item_boxes(&mut v, &items)
        })
    };
    let (one, four) = (on(1), on(4));
    assert_eq!(shown(&one), shown(&four));
    let (mut v, items) = planned();
    let alone: Vec<ItemBox> = (0..items.len()).flat_map(|k| item_boxes(&mut v, &items[k..=k])).collect();
    assert_eq!(shown(&one), shown(&alone));
    let label = |k: usize| items[k].label.rsplit('/').next().unwrap().to_string();
    let by: std::collections::HashMap<String, &ItemBox> = (0..items.len()).map(|k| (label(k), &one[k])).collect();
    assert!(!by["a"].2.is_empty() && !by["b"].2.is_empty() && !by["c"].2.is_empty(), "{by:?}");
    assert!(!by["e"].2.is_empty() && by["d"].0.is_some_and(|b| b.1[0] >= 11.0), "{by:?}");
    assert!(by["p"].2.is_empty() && by["p"].0.is_some(), "{by:?}");
}

#[test]
fn a_link_rotating_over_a_slider_range_stays_near_its_pivot() {
    let src = "(import \"std\")\n(param slide 0)\n(param angle 0 (limits -360 360))\n(param pivot 211)\n(param width 3)\n\
               (body link (shape (move (box 17 width 14) 8.5 0 0)))\n\
               (assembly root (instance arm link (at (rot-y angle) (move -300 (+ pivot slide) -140)))\n\
                 (instance tilted link (at (rot-y angle) (rot 1 1 1 120) (move 300 0 0))))";
    let mut v = view(src, (0.0, 0.0));
    v.set_param_spans(&[(0, (-1.0, 1.0)), (1, (0.0, 180.0))]).unwrap();
    let items = v.doc.items("root").unwrap();
    let (_, corner, cell) = v.bounds(items[0].shape).unwrap();
    let radius = 17.0_f64.hypot(7.0);
    for (shift, extra_width) in [(0.0, 0.0), (3.0, 1.0)] {
        if shift > 0.0 {
            v.doc.allowances.push((v.doc.param_index("pivot").unwrap(), shift));
            v.doc.allowances.push((v.doc.param_index("width").unwrap(), extra_width));
        }
        let mut boxes = item_boxes(&mut v, &items);
        let (b, whole, pieces) = boxes.remove(0);
        assert!(whole && pieces.is_empty());
        let (lo, hi, _) = b.unwrap();
        // The outer corners sweep all the way to both sides and below the pivot.
        assert!(lo[0] <= -300.0 - radius && hi[0] >= -300.0 + radius && lo[2] <= -140.0 - radius, "{lo:?} {hi:?}");
        let reach = 1.0 + shift + (3.0 + extra_width) / 2.0;
        assert!(lo[1] <= 211.0 - reach && hi[1] >= 211.0 + reach, "{lo:?} {hi:?}");
        // The slide comes first but cannot change the radius. Allow one cell beyond the local box's corner.
        assert!(hi[0] + 300.0 <= corner[0].hypot(corner[2]) + cell, "{hi:?} {corner:?} {cell}");
        // The tilted mount cycles X onto Y. Rounding in that turn must neither lose the tip nor send it far away.
        let (lo, hi, _) = boxes[0].0.unwrap();
        assert!(lo[1] <= -17.0 && hi[1] >= 17.0 && hi[1] - lo[1] < 40.0, "{lo:?} {hi:?}");
    }
}

#[test]
fn a_turn_the_algebra_does_not_read_is_swept() {
    // One under another about a tilted axis, one whose axis tips over as it goes, and a part held by one frame and then another.
    let tilted = "(import \"std\")\n(t-span 0 1s)\n(body roller (shape (move (box 6 2 2) 3 0 0)))\n\
               (assembly arm (instance r roller (at (rot 0.57735 0.57735 0.57735 120) (move 20 0 0)) (turn z (* 720 (/ t 1s)))))\n\
               (assembly root (instance a arm (at (rot 1 1 0 30) (move 0 0 5)) (turn z (* 90 (/ t 1s)))))";
    let tipping = "(import \"std\")\n(t-span 0 1s)\n(body roller (shape (move (box 6 2 2) 3 0 0)))\n\
               (assembly root (instance e roller (at (rot 1 (/ t 1s) 0 30) (move 0 0 -10))))";
    let handed = "(import \"std\")\n(t-span 0 1s)\n(body roller (shape (move (box 6 2 2) 3 0 0)))\n\
               (assembly root (instance r roller (select (- t 0.4s) (at (rot-z 20) (move 5 0 0)) (at (rot-z (+ 20 (* 90 (- (/ t 1s) 0.4)))) (move 5 0 (* 30 (- (/ t 1s) 0.4)))))))";
    // Its heading passes 180 degrees at 0.5 s, where atan2 steps from one end of its range to the other.
    let headed = "(import \"std\")\n(t-span 0 1s)\n(body roller (shape (move (box 6 2 2) 3 0 0)))\n\
               (def u (- (/ t 1s) 0.5))\n(def far (/ 1 (+ 0.6 (* (sin (* 9 (/ t 1s))) (cos (* 9 (/ t 1s)))))))\n\
               (assembly root (instance r roller (at (rot-z (rad->deg (atan2 (* far (neg u)) (neg far)))) (move far 0 0))))";
    for src in [tilted, tipping, handed, headed] {
        swept_holds(src);
    }
}

fn swept_holds(src: &str) {
    let mut v = view(src, (0.0, 1.0));
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let items = v.doc.items("root").unwrap();
    let (_, at) = items[0].instance.clone().unwrap();
    assert!(Isometry::over(&v.doc.g, &at.r, &at.t, &Ctx { t_span: Some((0.0, 1.0)), ..v.ctx.clone() }).is_none());
    let (b, whole, pieces) = item_boxes(&mut v, &items).remove(0);
    assert!(whole && b.is_some() && !pieces.is_empty());
    let entries: Vec<Tape> = at.r.iter().flatten().chain(&at.t).map(|&n| Tape::new(&v.doc.g, n)).collect();
    let f = v.doc.placed_field(&items[0]);
    let field = Tape::new(&v.doc.g, f);
    for &((t0, t1), (lo, hi)) in &pieces {
        // Where an angle passes 180, for a moment, the box is one for any heading.
        assert!((0..3).all(|k| hi[k] - lo[k] <= if t1 - t0 > 1.0 / 1024.0 { 16.0 } else { 26.0 }), "{lo:?} {hi:?}");
        for u in [0.0, 0.3, 0.5, 0.7, 1.0] {
            let c = Ctx { t: t0 + u * (t1 - t0), t_span: None, ..v.ctx.clone() };
            let e: Vec<f64> = entries.iter().map(|x| ink_core::eval::eval_point(x, &c, [0.0; 3])).collect();
            let moved = |q: V3| -> V3 { std::array::from_fn(|j| e[9 + j] + (0..3).map(|k| e[3 * j + k] * q[k]).sum::<f64>()) };
            for corner in 0..8 {
                let p = moved(std::array::from_fn(|k| if corner >> k & 1 == 1 { [6.0, 1.0, 1.0][k] } else { [0.0, -1.0, -1.0][k] }));
                assert!((0..3).all(|k| lo[k] <= p[k] && p[k] <= hi[k]), "t {}: {p:?} outside {lo:?} {hi:?}", c.t);
            }
            assert!(ink_core::eval::eval_point(&field, &c, moved([3.0, 0.0, 0.0])) < -0.9, "t {}", c.t);
        }
    }
}

#[test]
fn a_side_over_space_shaves_off_only_what_it_never_reads() {
    use interval::I;
    let conditions = [
        ("affine", "(- x 10mm)"),
        ("zero beyond", "(- 0 (sqrt (/ (- 10mm x) 1mm)))"),
        ("pole", "(/ 1 (/ (- x 10mm) 1mm))"),
        ("two ends", "(- (abs (- x 10mm)) 1mm)"),
        ("moving", "(- x (* 20mm (/ t 1s)))"),
        ("param", "(- x (* q 1mm))"),
        ("signed zero", "(- x 0mm)"),
    ];
    let src: String = conditions.iter().enumerate().map(|(k, (_, c))| format!("(def c{k} {c})\n")).collect();
    let v = view(&format!("(import \"std\")\n(t-span 0 1s)\n(param q 10)\n{src}"), (0.0, 1.0));
    let q = v.doc.param_index("q").unwrap();
    let (inf, sub) = (f64::INFINITY, [-0.0, 0.0, (-0.0f64).next_down(), 0.0f64.next_up()]);
    let near = [10.0f64.next_down(), 10.0, 10.0f64.next_up(), 5.0f64.next_down(), 5.0, 5.0f64.next_up(), 15.0];
    let boxes = [
        (0.0, 20.0),
        (6.0, 10.0),
        (10.0, 10.0),
        (10.0, 14.0),
        (-1.0, 1.0),
        (-inf, 5.0),
        (12.0, inf),
        (-inf, inf),
        (-0.0, 0.0),
        ((-0.0f64).next_down(), 0.0f64.next_up()),
        (-1.0, -0.0),
        (0.0, 1.0),
        (0.0f64.next_up(), 1.0),
    ];
    // Each scope is a band of time and of q; the condition may change sign across it.
    let scopes = [((0.0, 0.0), None), ((0.5, 0.5), None), ((0.25, 0.75), None), ((0.0, 0.0), Some((5.0, 15.0))), ((0.25, 0.75), Some((5.0, 15.0)))];
    let across = |(a, b): (f64, f64)| [a, ink_core::eval::span_mid((a, b)), b];
    for (k, (name, _)) in conditions.iter().enumerate() {
        let tape = Tape::new(&v.doc.g, field(&v, &format!("c{k}")));
        for (t_span, q_band) in scopes {
            let mut ctx = Ctx { t: ink_core::eval::span_mid(t_span), t_span: Some(t_span), ..v.ctx.clone() };
            if let Some(band) = q_band {
                ctx = ctx.with_band(q as u32, band);
            }
            for below in [true, false] {
                let unread = |b: [I; 3]| {
                    let c = ink_core::eval::eval_interval_scope(&tape, &ctx, b, None);
                    if below { c.lo > 0.0 } else { c.hi < 0.0 }
                };
                for (lo, hi) in boxes {
                    let b = [I::new(lo, hi), I::new(-1.0, 1.0), I::new(-1.0, 1.0)];
                    let got = clock::shaved(b, [true, false, false], || false, unread);
                    let grid = (0..=400).map(|i| -100.0 + 0.5 * i as f64);
                    for x in grid.chain(near).chain(sub).chain([lo, hi]).filter(|x| x.is_finite() && lo <= *x && *x <= hi) {
                        for t in across(t_span) {
                            for qv in across(q_band.unwrap_or((10.0, 10.0))) {
                                let mut at = Ctx { t, t_span: Some((t, t)), ..v.ctx.clone() };
                                at.params[q] = qv;
                                let c = ink_core::eval::eval_point(&tape, &at, [x, 0.0, 0.0]);
                                // A select takes its first input where c < 0, its second at c >= 0 or NaN.
                                let read = if below { !(c > 0.0) } else { !(c < 0.0) };
                                let kept = got.is_some_and(|g| g[0].lo <= x && x <= g[0].hi);
                                assert!(!read || kept, "{name}, below {below}, t {t}, q {qv}: x = {x:e} (c = {c}) is read but shaved off [{lo:e}, {hi:e}]: {got:?}");
                            }
                        }
                    }
                }
            }
        }
    }
    // It narrows: what a side never reads is gone, to the float its condition turns at.
    let tape = Tape::new(&v.doc.g, field(&v, "c0"));
    let unread = |b: [I; 3], below: bool| {
        let c = ink_core::eval::eval_interval_scope(&tape, &v.ctx, b, None);
        if below { c.lo > 0.0 } else { c.hi < 0.0 }
    };
    let space = |lo, hi| [I::new(lo, hi), I::ENTIRE, I::ENTIRE];
    let shaved = |b, below| clock::shaved(b, [true, false, false], || false, |s| unread(s, below)).map(|b| (b[0].lo, b[0].hi));
    assert_eq!(shaved(space(0.0, 20.0), false), Some((10.0f64.next_down(), 20.0)));
    assert_eq!(shaved(space(0.0, 20.0), true), Some((0.0, 10.0f64.next_up())));
    assert_eq!(shaved(space(-inf, inf), false), Some((10.0f64.next_down(), inf)));
    assert_eq!(shaved(space(-1.0, 1.0), false), None);
    assert_eq!(shaved(space(6.0, 10.0), false), Some((10.0f64.next_down(), 10.0)));
    assert_eq!(shaved(space(10.0, 10.0), false), Some((10.0, 10.0)));
    // Over a band of time or of q it keeps what any moment or value in it reads.
    let banded = |c: &str, ctx: &Ctx, b: [I; 3], below: bool| {
        let tape = Tape::new(&v.doc.g, field(&v, c));
        clock::shaved(
            b,
            [true, false, false],
            || false,
            |s| {
                let c = ink_core::eval::eval_interval_scope(&tape, ctx, s, None);
                if below { c.lo > 0.0 } else { c.hi < 0.0 }
            },
        )
        .map(|b| (b[0].lo, b[0].hi))
    };
    let moving = Ctx { t: 0.5, t_span: Some((0.25, 0.75)), ..v.ctx.clone() };
    assert_eq!(banded("c4", &moving, space(0.0, 20.0), false), Some((5.0f64.next_down(), 20.0)));
    assert_eq!(banded("c4", &moving, space(0.0, 20.0), true), Some((0.0, 15.0f64.next_up())));
    let ranged = v.ctx.with_band(q as u32, (5.0, 15.0));
    assert_eq!(banded("c5", &ranged, space(0.0, 20.0), false), Some((5.0f64.next_down(), 20.0)));
    assert_eq!(banded("c5", &ranged, space(0.0, 20.0), true), Some((0.0, 15.0f64.next_up())));
    // At a condition turning at 0, both zeros are read and the subnormals beside them are where it turns.
    assert_eq!(banded("c6", &v.ctx, space(-1.0, 1.0), false), Some(((-0.0f64).next_down(), 1.0)));
    assert_eq!(banded("c6", &v.ctx, space(-1.0, 1.0), true), Some((-1.0, 0.0f64.next_up())));
    assert_eq!(banded("c6", &v.ctx, space(-0.0, 0.0), false), Some((-0.0, 0.0)));
    assert_eq!(banded("c6", &v.ctx, space(-0.0, 0.0), true), Some((-0.0, 0.0)));
    assert_eq!(banded("c6", &v.ctx, space(0.0f64.next_up(), 1.0), true), None);
    assert_eq!(banded("c6", &v.ctx, space(-1.0, (-0.0f64).next_down()), false), None);
    // Not reading an axis, it keeps the box whole.
    assert_eq!(clock::shaved(space(0.0, 20.0), [false, true, true], || false, |s| unread(s, false)).map(|b| (b[0].lo, b[0].hi)), Some((0.0, 20.0)));
}

/// Two independent drives both jump. When the deadline fires after drive 1 is handled
/// but before drive 2 runs, `jumps` must report the whole claim span as undecided so
/// asking cannot accept a witness in a prefix drive 1 cleared without rechecking.
#[test]
fn jumps_marks_whole_claim_undecided_when_deadline_stops_before_a_later_drive() {
    let src = "(import \"std\")\n(t-span 0 1s)\n\
               (def a (select (- t 0.75s) (* 10 (/ t 1s)) (+ 30 (* 10 (/ t 1s)))))\n\
               (def b (select (- t 0.25s) (* 20 (/ t 1s)) (+ 40 (* 20 (/ t 1s)))))\n\
               (def sum (+ (diff a t) (diff b t)))\n";
    let mut v = view(src, (0.0, 1.0));
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let c = field(&v, "sum");
    let claim = Claim::Value(c, Cmp::Lt, 1e9);
    let roots = vec![c];
    // Baseline: no between-drives stop. `jumps` narrows to one drive's region.
    let (baseline_check, baseline) = span::jumps_with_stop(&mut v, &claim, &roots, 1e-3, || false, || false).expect("drives jump");
    assert!(baseline.is_some(), "without a stop, the search narrows to the first drive's region");
    let baseline_undecided = baseline_check.motion.expect("motion").motion.undecided;
    assert_eq!(baseline_undecided.len(), 1, "baseline reports one undecided interval: {baseline_undecided:?}");
    assert!(baseline_undecided[0].1 - baseline_undecided[0].0 < 1.0, "baseline undecided narrower than the whole claim span: {baseline_undecided:?}");
    // Fix: with the between-drives stop firing, the whole claim span is undecided — in
    // both the returned witness interval and the reported `motion.undecided` — since an
    // unchecked drive could jump in the prefix a drive 1 cleared.
    let (stopped_check, stopped) = span::jumps_with_stop(&mut v, &claim, &roots, 1e-3, || false, || true).expect("drives jump");
    assert_eq!(stopped, Some((0.0, 1.0)), "whole claim span must be undecided when a required drive is left unchecked");
    let stopped_undecided = stopped_check.motion.expect("motion").motion.undecided;
    assert_eq!(stopped_undecided, vec![(0.0, 1.0)], "motion.undecided must cover the full claim span when a later drive is unchecked");
}

/// An eager provider that has already refused leaves its default in the context;
/// `want` still returns `Ok` because it only re-runs on-demand solves. `inside_region`
/// must notice the refusal and not narrow the region to the default's bounds, or a
/// side condition read with the default's value would silently exclude space.
#[test]
fn an_eager_provider_refusal_stops_narrowing_a_range_region() {
    // A region sitting at x = shift mm. When the shift provider has refused, the
    // default 0 must not be trusted to bound the region for the drive-jump check.
    let src = "(param shift 0)\n(import \"std\")\n(t-span 0 1s)\n\
               (require far (range (select (- x 2mm) 0 (/ 1 (- (/ t 1s) 0.5))) -2 2 (move (box 2 2 2) (* shift 1mm) 0 0)))";
    let mut v = solved(src, "shift", Some(Solve("shift", false, |_| 0.0)));
    // Stage a refusal on the eager shift solve; `want` would skip re-running it and
    // return `Ok`, hiding the stale default behind a false sense of success.
    let shift_k = v.doc.param_index("shift").unwrap();
    let shift_field = v.doc.g.var(Var::Param(shift_k as u32));
    let shift_solve = v.doc.solves.iter().position(|s| s.owns.contains(&shift_k)).expect("shift solve");
    v.unsolved.push((shift_solve, crate::InkError::msg("test: shift provider refused")));
    assert!(v.want(&[shift_field]).is_ok(), "want skips eager solves even when they have refused");
    assert!(v.refusal(&[shift_field]).is_some(), "the refusal is still recorded");
    let claim = v.doc.asserts[0].claim.clone();
    let (violation, region) = match &claim {
        Claim::Range(violation, region) => (*violation, *region),
        _ => unreachable!("the assert is a range claim"),
    };
    // Pre-fix `inside_region` would narrow the region to a box around shift=0 and shave
    // the side; past the fix a refusal keeps the violation checked over all of space.
    let scoped = clock::inside_region(&mut v, violation, region, (0.0, 1.0));
    assert_eq!(scoped.len(), 1, "a refused region must not be narrowed: {scoped:?}");
    assert_eq!(scoped[0].0, violation);
    assert_eq!(scoped[0].1, [ink_core::interval::I::ENTIRE; 3]);
    assert!(scoped[0].2.is_empty(), "no sides should be imposed from a refused region");
}

/// The claim `combined` writes is the claim's own: the belt's field in the frame
/// that rides the other side, at points of the region and moments of the span, to
/// the bounds it wrote for what it read as numbers.
#[test]
fn a_route_read_through_one_combination_of_its_drives_is_the_route() {
    let src = String::from(
        "(import \"std\")\n(def gt2 gt2-2mm)\n(t-span 0 1s)\n(def R (/ 20 pi))\n\
         (def d1 (abs (- (/ t 1s) 0.5)))\n(def d2 (sin (* 720deg (/ t 1s))))\n(def X (+ (* 32 d1) (* 6 d2)))\n(def Y (* 6 d2))\n\
         (fn start (x y) (vec (- x 6) (- y 36)))\n(fn circles (x y) (vec (vec -60 (+ y -36 R) R -1 1) (vec -60 60 R -1 1)))\n(fn end (x y) (vec 40 (+ 60 R)))\n\
         (body (belt (x 0) (y 0)) (shape (belt-route gt2 (start x y) (circles x y) (end x y) 6 0.37)))\n\
         (body wheel (shape (subtract (extrude-z (gt-pulley-teeth-2d 20 2 0) -3.5 3.5) (cylinder-z 2.5 10))))\n(body block (shape (box 4 2 6)))\n\
         (assembly root (instance belt (belt X Y))\n\
           (instance wheel wheel (at (move -60 60 0)) (turn z (belt-route-phase gt2 (start X Y) (circles X Y) (end X Y) 1 0.37)))\n\
           (instance block block (at (move (- X 10) (- Y 37.676) 0))))\n\
         (def sb (shape-of root/belt))\n(def sw (shape-of root/wheel))\n(def sk (shape-of root/block))",
    );
    let span = (0.0, 1.0);
    // Asked again of the same model, it is read through the same combination, written alike.
    let written = |name: &str| {
        let mut v = view(&src, span);
        let (belt, side) = (field(&v, "sb"), field(&v, name));
        combined(&mut v, &Claim::Disjoint(belt, side), span, 0.05).map(|(c, through)| (v.doc.claim_roots(&c), through))
    };
    for name in ["sw", "sk"] {
        let first = written(name);
        assert!(first.is_some() && (0..4).all(|_| written(name) == first), "{name}");
    }
    let mut v = view(&src, span);
    let belt = field(&v, "sb");
    let head = |t: f64| {
        let wave = 6.0 * (4.0 * std::f64::consts::PI * t).sin();
        [32.0 * (t - 0.5).abs() + wave, wave]
    };
    type Rides = Box<dyn Fn(f64) -> V3>;
    let sides: [(&str, Rides, V3, bool); 2] =
        [("sw", Box::new(|_| [-60.0, 60.0, 0.0]), [9.0, 9.0, 3.0], true), ("sk", Box::new(move |t| [head(t)[0] - 10.0, head(t)[1] - 37.676, 0.0]), [2.0, 1.0, 3.0], false)];
    for (name, rides, reach, turns) in sides {
        let side = field(&v, name);
        let (Claim::Disjoint(a, b), through) = combined(&mut v, &Claim::Disjoint(belt, side), span, 0.05).unwrap_or_else(|| panic!("{name}: not read")) else {
            panic!("a disjoint")
        };
        // Past the wheel the teeth pass with x - y; the block rides the head, where the belt is at rest.
        assert_eq!(through.is_some(), turns, "{name}");
        assert_eq!(v.doc.g.depends_on(a, |x| x == Var::T), turns, "{name}");
        let tapes = [(Tape::new(&v.doc.g, belt), Tape::new(&v.doc.g, a)), (Tape::new(&v.doc.g, side), Tape::new(&v.doc.g, b))];
        let mut seed = 0x9E3779B97F4A7C15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        for _ in 0..2000 {
            let p: V3 = std::array::from_fn(|i| reach[i] * (2.0 * next() - 1.0));
            let t = next();
            let at = Ctx { t, t_span: None, ..v.ctx.clone() }.point();
            let world: V3 = std::array::from_fn(|i| p[i] + rides(t)[i]);
            for (was, now) in &tapes {
                let (x, y) = (ink_core::eval::eval_point(was, &at, world), ink_core::eval::eval_point(now, &at, p));
                assert!((x - y).abs() <= 1e-9, "{name}: {x} at {world:?} in the world, {y} at {p:?} riding, t = {t}");
            }
        }
    }
}

/// A value with no finite bounds (an estimate's, behind a guard that reads t) is no
/// number to write a field through: the pair is asked as it stands.
#[test]
fn a_field_reading_a_value_without_bounds_is_not_written_through_it() {
    let span = (0.0, 1.0);
    let mut v = view(
        "(import \"std\")\n(t-span 0 1s)\n(def side (estimate-when 2 (> (+ 0.5 (/ t 1s)) 0) \"needs positive\"))\n\
         (body cube (shape (box 2 2 2)))\n(body grown (shape (box side side side)))\n\
         (assembly root (instance b cube (at (move (- 10 (* 9mm/s t)) 0 0))) (instance c grown (at (move 0 (- 6 (* 3mm/s t)) 0))))\n\
         (def sb (shape-of root/b))\n(def sc (shape-of root/c))",
        span,
    );
    let (b, c) = (field(&v, "sb"), field(&v, "sc"));
    for claim in [Claim::Disjoint(b, c), Claim::Disjoint(c, b)] {
        if let Some((Claim::Disjoint(x, y), _)) = combined(&mut v, &claim, span, 0.05) {
            // Whatever is written is bounded where the two are.
            for n in [x, y] {
                let over = Ctx { t_span: Some(span), ..v.ctx.clone() };
                let at = ink_core::eval::eval_interval_scope(&Tape::new(&v.doc.g, n), &over, [interval::I::point(0.0); 3], None);
                assert!(!at.lo.is_nan() && !at.hi.is_nan(), "{at:?}");
            }
        }
    }
}

#[test]
fn clearance_refines_a_short_excursion_and_keeps_its_witness() {
    // Over a wide interval the two factors lose their correlation. A
    // conditional distance can even put the moving box outside Ink's range.
    for distance in ["(abs u)", "(select u (neg u) u)"] {
        let src = format!(
            r#"(import "std")
(t-span 0 10s)
(def u (- (/ t 1s) 6.123))
(def h (max 0 (- 1 (* 5000 {distance}))))
(def moving (move (box 50 50 50) (* h (- 2 h)) (/ t 1s) 0))
(require close (clearance moving (move (box 50 50 50) 51.05 0 0) 0.1) (accuracy 0.01))
(require clear (clearance moving (move (box 50 50 50) 51.15 0 0) 0.1) (accuracy 0.01))"#
        );
        let rows = asserted(&src);
        let (bad, good) = (&rows[0].check, &rows[1].check);
        assert!(bad.status == Status::Fails && bad.accuracy == Some(0.01), "{distance}: {bad:?}");
        let t = bad.motion.as_ref().unwrap().motion.t.unwrap();
        let h = (1.0 - 5000.0 * (t - 6.123).abs()).max(0.0);
        let Evidence::ClearanceSearch { pair: Some((q, p)), .. } = bad.evidence else { panic!("{bad:?}") };
        let inside = |pt: V3, x: f64, y: f64| (pt[0] - x).abs() <= 25.0 && (pt[1] - y).abs() <= 25.0 && pt[2].abs() <= 25.0;
        assert!(inside(p, h * (2.0 - h), t) && inside(q, 51.05, 0.0) && ink_kernel::query::distance_up(p, q) < 0.1, "{bad:?}");
        assert!(good.holds_guaranteed() && good.accuracy == Some(0.01), "{distance}: {good:?}");
        let m = good.motion.as_ref().unwrap();
        assert!(m.ranged && m.motion.span == (0.0, 10.0) && m.motion.steps > 1 && good.ranged.iter().any(|r| r.1 == m.motion.span), "{good:?}");
        assert_eq!(bad.ranged, good.ranged, "the failing step and the proven gap answer the same time range");
    }
}

#[test]
fn clearance_cannot_cover_an_out_of_range_piece() {
    // Beyond coordinate reach, then inside reach but too far for the requested accuracy.
    for x in ["1e14", "1e10"] {
        let src = format!(
            r#"(import "std")
(t-span 0 1s)
(def moving (move (box 1 1 1) (+ 5 (* {x} (max 0 (- (/ t 1s) 0.98)))) 0 0))
(require apart (clearance moving (box 1 1 1) 1) (accuracy 0.01))"#
        );
        let c = &asserted(&src)[0].check;
        assert!(c.status == Status::Unknown && c.accuracy.is_none(), "{c:?}");
        let m = &c.motion.as_ref().unwrap().motion;
        assert!(m.steps > 0 && m.undecided.iter().any(|&(a, b)| 0.0 < a && a <= 0.99 && b == 1.0), "{m:?}");
    }
}

#[test]
fn a_moving_part_cannot_clear_a_part_whose_shape_is_unavailable() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (def stop (select (estimate-when 0 0 "stop unavailable") (box 3 2 2) (box 2 2 2)))
        (def moving (move (box 2 2 2) (+ 10 (/ t 1s)) 0 0))
        (require gap (clearance stop moving 1))
        (require apart (disjoint moving stop))"#;
    let mut v = view(src, (0., 1.));
    v.set_motion(v.doc.t_span).unwrap();
    let gap = v.doc.asserts[0].claim.clone();
    assert_eq!(claims::check(&mut v, gap, None, ClaimOptions::default()).unwrap().status, Status::Unknown);
    let statuses: Vec<_> = asserted(src).iter().map(|a| a.check.status).collect();
    assert_eq!(statuses, [Status::Unknown; 2]);
}

#[test]
fn a_limit_is_worked_out_before_it_is_compared() {
    // Each claim alone, the first of its model to read the estimate: a limit nobody had worked out was read as 0.
    let asked = |given: &str, claim: &str| {
        let src = format!("(import \"std\")\n{given}\n(def n (box 10 10 10))\n(def far (move (box 10 10 10) 15 0 0))\n(require one {claim})");
        asserted(&src).remove(0).check.status
    };
    for given in ["", "(t-span 0 1s)"] {
        for (claim, yes, no) in [
            ("(volume n > LIMIT)", 500., 5000.),
            ("(volume n < LIMIT)", 5000., 500.),
            ("(integral n 2 > LIMIT)", 500., 5000.),
            ("(mean n (+ x 7) > LIMIT)", 5., 50.),
            ("(clearance n far LIMIT)", 4., 50.),
            ("(value (+ 1 2) > LIMIT)", 2., 50.),
            ("(value (+ 1 2) < LIMIT)", 50., 2.),
        ] {
            let limit = |x: f64, applies: u8| claim.replace("LIMIT", &format!("(estimate-when {x} {applies} \"no limit\")"));
            assert_eq!(asked(given, &limit(yes, 1)), Status::Holds, "{given} {claim} {yes}");
            assert_eq!(asked(given, &limit(no, 1)), Status::Fails, "{given} {claim} {no}");
            // Past every size, a limit is still one; and no number compares with what is none.
            let (above, unbounded) = (claim.contains('>'), claim.contains("< LIMIT"));
            if above || unbounded {
                assert_eq!(asked(given, &claim.replace("LIMIT", "(* (estimate-when 1 1 \"\") inf)")), if above { Status::Fails } else { Status::Holds }, "{given} {claim} inf");
            }
            for x in [yes, no] {
                assert_eq!(asked(given, &limit(x, 0)), Status::Unknown, "{given} {claim} refused");
            }
        }
    }
}

#[test]
fn a_limit_that_is_no_number_is_neither_met_nor_missed() {
    let mut v = view("(import \"std\")\n(def n (box 10 10 10))\n(def far (move n 15 0 0))\n(def three (+ 1 2))", (0., 1.));
    let (n, far, three, one) = (field(&v, "n"), field(&v, "far"), field(&v, "three"), v.doc.g.constant(1.0));
    use crate::{Claim, Cmp};
    for cmp in [Cmp::Lt, Cmp::Le, Cmp::Gt, Cmp::Ge] {
        for claim in [
            Claim::Value(three, cmp, f64::NAN),
            Claim::Clearance(n, far, f64::NAN),
            Claim::Integral { parts: vec![(n, vec![one])], frames: vec![None], cmp, bound: f64::NAN },
            Claim::Mean { parts: vec![(n, one, vec![one])], frames: vec![None], cmp, bound: f64::NAN },
        ] {
            assert_eq!(claims::check(&mut v, claim, None, ClaimOptions::default()).unwrap().status, Status::Unknown);
        }
    }
}
