use super::judging::{Judged, Judgement, Sent, beside, judge};
use super::run::over_motion;
use super::*;
use crate::Claim;
use crate::claims::ClaimOptions;
use crate::motion;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn a_search_that_panics_is_sent_back() {
    let (tx, rx) = std::sync::mpsc::channel::<Sent>();
    beside(7, || panic!("a search's bug"), &tx);
    let (k, found, ..) = rx.recv_timeout(Duration::from_secs(60)).expect("sent back");
    assert!(k == 7 && found.is_err());
}

fn planned(src: &str, motion: Option<(f64, f64)>) -> (ModelView, Result<Plan, InkError>) {
    planned_to(src, motion, None)
}

fn planned_to(src: &str, motion: Option<(f64, f64)>, accuracy: Option<f64>) -> (ModelView, Result<Plan, InkError>) {
    static CORE: crate::Registry = crate::Registry::new(&[]);
    let doc = crate::Doc::load_str_in(&CORE, src, "t", std::path::Path::new("."), &[]).unwrap();
    let (ctx, _) = doc.ctx_at(&[], 0.0).unwrap();
    let mut v = ModelView::new(doc, ctx);
    if motion.is_some() {
        v.set_motion(motion).unwrap();
    }
    let (items, target) = (v.doc.items("root").unwrap(), v.doc.target("root"));
    let plan = plan(&mut v, items, target.as_ref(), None, accuracy);
    (v, plan)
}

/// The whole design planned as the view stands now.
fn again(v: &mut ModelView) -> Plan {
    let (items, target) = (v.doc.items("root").unwrap(), v.doc.target("root"));
    plan(v, items, target.as_ref(), None, None).unwrap()
}

fn refused(plan: Plan, v: &mut ModelView) -> bool {
    plan.run(v, None, &|_| None).err().is_some_and(|e| e.message.contains("plan them again"))
}

fn moving_cubes(at: f64) -> (ModelView, Result<Plan, InkError>) {
    let src = format!(
        "(import \"std\")\n(t-span 0 1s)\n(body cube (shape (box 2 2 2)))\n\
         (assembly root (instance a cube (at (move {at} 0 0))) (instance b cube (at (move (+ {at} (* 1mm/s t)) 0 0))))"
    );
    planned(&src, Some((0.0, 1.0)))
}

#[test]
fn a_kept_cover_is_of_its_own_question() {
    // One cube passes the other: clear of it for part of the motion, through it for the rest.
    let src = "(import \"std\")\n(t-span 0 1s)\n(body cube (shape (box 2 2 2)))\n\
         (assembly root (instance a cube) (instance b cube (at (move (- 6 (* 8mm/s t)) 0 0))))";
    let (mut v, plan) = planned(src, Some((0.0, 1.0)));
    let plan = plan.unwrap();
    v.known = looks::known(&mut v, &plan.items, &plan.over);
    let mut asked = {
        let mut rigids = looks::Rigids::of(&v, &plan.items);
        plan.askable(&mut v, &[0], &mut rigids, None)
    }
    .pop()
    .flatten()
    .expect("two boxed cubes");
    // The cover of both fields as one, which is all there is of parts that are not rigid.
    asked.posed = None;
    let everywhere = ([-10.0; 3], [10.0; 3]);
    let mut seen = Vec::new();
    for (span, gap, strict) in [((0.0, 0.4), 0.0, false), ((0.0, 1.0), 0.0, false), ((0.0, 0.4), 1.0, false), ((0.0, 0.5), 0.0, false), ((0.0, 0.5), 0.0, true)] {
        asked.met = vec![(span, everywhere)];
        for side in &mut asked.sides {
            side.grown = (gap > 0.0).then(|| side.covered.clone());
            (side.gap, side.strict) = (gap, strict);
        }
        let now = looks::covered_now(&asked, posed::Until::SHOWN);
        // Worked out, then as it was kept.
        assert_eq!([looks::covered_alone(&asked), looks::covered_alone(&asked)], [now; 2], "{span:?} {gap} {strict}");
        seen.push(now == posed::Clear::Outright);
    }
    assert!(seen.contains(&true) && seen.contains(&false), "{seen:?}");
}

fn check_moving(v: &mut ModelView, plan: &Plan) -> Check {
    let (a, b) = placed_fields(v, &plan.items, (0, 1));
    let proven = plan.proven_box(v, 0, None);
    let opts = ClaimOptions { accuracy: Some(plan.tols[0]), beside: true, ..Default::default() };
    let Answer::Moving { check } = over_motion(v, (a, b), plan.zones[0], proven, opts).unwrap().wait(v).unwrap() else { unreachable!("a moving pair's answer") };
    match v.upgrades.pop() {
        Some(up) => (up.start)(v).unwrap(),
        None => check,
    }
}

#[test]
fn a_round_clash_in_a_shared_frame_is_checked_in_world_coordinates() {
    let src = r#"(import "std")
        (param r 0.065)
        (body pin (shape (cylinder-z r 0.4)))
        (body block (shape (box 1 1 1)))
        (assembly pair (instance a pin) (instance b block))
        (assembly root (instance p pair (at (move 50 0 0))))"#;
    let (mut v, plan) = planned(src, None);
    let plan = plan.unwrap();
    assert!(plan.asks[0].2.is_some());
    let pairs = plan.run(&mut v, None, &|_| None).unwrap();
    let Answer::Still { check, .. } = &pairs[0].answer else { panic!("still pair") };
    assert_eq!(check.status, Status::Fails, "{check:?}");
    let claims::Evidence::Empty(p) = &check.evidence else { panic!("{check:?}") };
    let ink_kernel::query::Verdict::Disproven { witness: [x, y, z], .. } = p.verdict else { panic!("{p:?}") };
    let r = check.accuracy.unwrap();
    assert!((x - 50.0).hypot(y) + r < 0.065 && z.abs() + r < 0.2, "{check:?}");

    // At the small end of the allowance the pin cannot hold this ball.
    let k = v.doc.param_index("r").unwrap();
    v.doc.allowances.push((k, 0.016));
    let (items, target) = (v.doc.items("root").unwrap(), v.doc.target("root"));
    let banded = super::plan(&mut v, items, target.as_ref(), None, Some(0.05)).unwrap();
    let pairs = banded.run(&mut v, None, &|_| None).unwrap();
    assert_eq!(pairs[0].status(), Status::Unknown);
}

#[test]
fn a_moving_pair_boxed_over_the_motion_is_judged_on_its_region() {
    let (mut v, plan) = moving_cubes(0.0);
    let plan = plan.unwrap();
    assert_eq!(plan.candidates.len(), 1);
    assert_eq!(check_moving(&mut v, &plan).status, Status::Fails);
    let Some((key, Judgement::Region(r))) = plan.judge_ahead(&mut v, 0, None) else { panic!("judged on its region") };
    assert_eq!((r.lo, r.hi), plan.regions[0]);
    v.found_ahead(key, r);
    assert_eq!(check_moving(&mut v, &plan).status, Status::Fails);
    let (key, _) = plan.judge_ahead(&mut v, 0, None).expect("judged ahead");
    v.found_ahead(key, crate::Reach { lo: [-1e12; 3], hi: [1e12; 3], whole: true, stopped: false });
    let c = check_moving(&mut v, &plan);
    assert!(c.status == Status::Unknown && matches!(&c.evidence, claims::Evidence::Outside(why) if why.contains("outside ink's range")), "{:?}", c.evidence);
}

#[test]
fn a_moving_pair_judged_otherwise_searches_the_views_reach() {
    let (mut v, plan) = moving_cubes(0.0);
    let mut plan = plan.unwrap();
    let f = placed_intersection(&mut v, &plan.items, (0, 1));
    let at = crate::validity::scope(&v);
    let reach = v.at_point(at.clone(), |v| v.reach(f));
    for (region, boxed) in [(([6e7; 3], [6e7 + 2.0; 3]), true), (plan.regions[0], false)] {
        (plan.regions[0], plan.boxed[0]) = (region, boxed);
        let Some((_, Judgement::Search(search))) = plan.judge_ahead(&mut v, 0, None) else { panic!("searched") };
        assert_eq!(search.run(), reach);
    }
}

#[test]
fn a_moving_part_60_km_away_is_outside_the_range() {
    let (_, plan) = moving_cubes(6e7);
    let e = plan.err().expect("refused");
    assert!(e.message.contains("outside ink's range"), "{}", e.message);
}

#[test]
fn a_judgement_that_panics_is_sent_back_and_one_stopped_is_not_begun() {
    let (tx, rx) = std::sync::mpsc::channel::<Judged>();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    judge(3, || panic!("a judgement's bug"), &tx, &stop);
    let (q, r, _) = rx.recv_timeout(Duration::from_secs(60)).expect("sent back");
    assert!(q == 3 && r.is_err());
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    judge(4, || panic!("begun"), &tx, &stop);
    let (q, r, _) = rx.recv_timeout(Duration::from_secs(60)).expect("sent back");
    assert!(q == 4 && matches!(r, Ok(None)));
}

#[test]
fn a_pointwise_view_is_planned_over_its_ranges() {
    let src = "(import \"std\")\n(def u (ranged 0 10))\n(body cube (shape (box 2 2 2)))\n\
               (assembly root (instance a cube) (instance b cube (at (move (- 10 u) 0 0))))";
    let (mut v, plan) = planned(src, None);
    let plan = plan.unwrap();
    assert_eq!((plan.apart, plan.candidates.len()), (0, 1));
    let pairs = plan.run(&mut v, None, &|_| None).unwrap();
    assert!(pairs[0].overlaps());
}

const WORLD_WAIT: &str = "(import \"std\")\n(t-span 0 1s)\n\
        (def blur (/ 1 (+ 0.5 (- (sin (* 6 (/ t 1s))) (sin (+ (* 6 (/ t 1s)) 1e-6))))))\n\
        (body b (shape (box 2 2 2)))\n\
        (body wall (shape (- 10 x)))\n\
        (assembly root (instance a b) (instance w wall (at (move blur 0 0))))";

#[test]
fn a_stop_keeps_the_clash_found_in_mid_travel_and_claims_nothing_else() {
    // The deadline is process-wide. Run alone with both serial and parallel searches.
    const CHILD: &str = "INK_TEST_STOP_UPGRADE";
    if std::env::var_os(CHILD).is_none() {
        for threads in ["1", "4"] {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap()])
                .env(CHILD, "1")
                .env("RAYON_NUM_THREADS", threads)
                .env("INK_NO_CACHE", "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&result.stdout);
            assert!(result.status.success() && stdout.contains("1 passed"), "{threads} workers: {stdout}{}", String::from_utf8_lossy(&result.stderr));
        }
        return;
    }

    // Beside the wall's search, two parts that clash where they stand and an arm that meets a post in mid travel only.
    let src = WORLD_WAIT.replace(
        "(instance a b)",
        "(instance a b) (instance clash b) (instance post b (at (move 0 20 0)))\n(instance arm b (at (move (* 8 (- (/ t 1s) 0.4)) 20 (* 60 (- (/ t 1s) 0.4)))))",
    );
    let (mut v, plan) = planned(&src, Some((0.0, 1.0)));
    let plan = plan.unwrap();
    assert!(!plan.planning_incomplete);
    let is = |p: &Pair, a: &str, b: &str| p.items == [format!("root/{a}"), format!("root/{b}")];
    let mut told = false;
    let pairs = plan
        .run_watched(&mut v, None, &|_| None, &mut |_, rows, _| {
            let open = |a, b| !rows.iter().flatten().any(|p| is(p, a, b));
            assert!(open("a", "w"), "clashes are told before the first search over the motion");
            // What stands still is told first, then what the looks found.
            if !open("post", "arm") {
                told = true;
                ink_kernel::stop::now();
            }
        })
        .unwrap();
    assert!(told && ink_kernel::stop::reached());
    let status = |a: &str, b: &str| pairs.iter().find(|p| is(p, a, b)).unwrap_or_else(|| panic!("no row for {a} and {b}")).status();
    assert_eq!((status("a", "clash"), status("post", "arm")), (Status::Fails, Status::Fails));
    let hit = pairs.iter().find(|p| is(p, "post", "arm")).unwrap();
    let Answer::Moving { check } = &hit.answer else { panic!("a moving pair's answer") };
    let t = check.motion.as_ref().and_then(|m| m.motion.t).expect("the moment it hits");
    assert!(check.accuracy.is_some() && (t - 0.4).abs() < 1.0 / 30.0, "at {t}: {check:?}");
    for (a, b) in [("a", "w"), ("clash", "w")] {
        assert_eq!(status(a, b), Status::Unknown, "{a} and {b} were never proven clear");
    }
}

/// Two unit spheres 0.0495 mm into each other for all but the last thousandth of the motion, which no search calls
/// either way, and one inside the other at its end.
#[test]
fn a_pose_too_close_to_call_hides_no_clash_at_the_end() {
    let src = "(import \"std\")\n(t-span 0 1s)\n(body a (shape (sphere 1)))\n\
        (body b (shape (move (sphere 1) (min 1.901 (* 1000 (- 1 (/ t 1s)))) 0 0)))\n(assembly root (instance a a) (instance b b))";
    let (mut v, plan) = planned(src, Some((0.0, 1.0)));
    let plan = plan.unwrap();
    // As a look that saw only the first pose leaves it.
    let (a, b) = placed_fields(&mut v, &plan.items, (0, 1));
    let opts = ClaimOptions { accuracy: Some(plan.tols[0]), beside: true, level: Some(0.0), ..Default::default() };
    let Answer::Moving { check } = over_motion(&mut v, (a, b), None, None, opts).unwrap().wait(&mut v).unwrap() else { panic!("moving") };
    let check = v.upgrades.pop().map_or(Ok(check), |up| (up.start)(&mut v)).unwrap();
    assert_eq!(check.status, Status::Fails, "{check:?}");
    let pairs = plan.run(&mut v, None, &|_| None).unwrap();
    assert_eq!(pairs[0].status(), Status::Fails);
}

#[test]
fn world_frame_ranged_upgrade_reuses_proven_box_for_unbounded_partner() {
    let disjoint = "(import \"std\")\n(t-span 0 1s)\n\
        (body b (shape (box 2 2 2)))\n\
        (body wall (shape (- (+ 10 (* 1 (/ t 1s))) x)))\n\
        (assembly root (instance a b (at (move (* 2mm/s t) 0 0))) (instance w wall))";
    let (mut v, plan) = planned(disjoint, Some((0.0, 1.0)));
    let plan = plan.unwrap();
    assert_eq!(plan.unbounded_items, vec!["root/w"]);
    assert!(plan.boxed[0]);
    assert_eq!(plan.proven_box(&mut v, 0, None).expect("proven box").region, plan.regions[0]);
    let pairs = plan.run(&mut v, None, &|_| None).unwrap();
    let Answer::Moving { check } = &pairs[0].answer else { panic!("moving") };
    assert_eq!(check.status, Status::Holds);
    assert!(check.motion.as_ref().is_some_and(|m| m.ranged), "settled by t ranged");
    assert!(check.accuracy.is_some());

    let (mut vw, planw) = planned(WORLD_WAIT, Some((0.0, 1.0)));
    let planw = planw.unwrap();
    assert_eq!(planw.unbounded_items, vec!["root/w"]);
    assert!(planw.boxed[0]);
    let (aw, bw) = placed_fields(&mut vw, &planw.items, (0, 1));
    let pbw = planw.proven_box(&mut vw, 0, None).expect("proven box");
    let optsw = ClaimOptions { accuracy: Some(planw.tols[0]), beside: true, ..Default::default() };
    let motion::Asked::Wait(search, then) = over_motion(&mut vw, (aw, bw), None, Some(pbw), optsw).unwrap() else { panic!("expected a world-frame search beside others") };
    assert_eq!(search.region(), planw.regions[0], "the search must reuse plan's proven box, not [-500, 500]^3");
    let found = search.run();
    let Answer::Moving { check } = then(&mut vw, found).unwrap().wait(&mut vw).unwrap() else { panic!("moving") };
    assert_eq!(check.status, Status::Holds);
    assert!(check.motion.as_ref().is_some_and(|m| m.ranged));

    let zoned = "(import \"std\")\n(t-span 0 1s)\n\
        (body b (shape (box 2 2 2)))\n\
        (body wall (shape (- (+ 0.5 (* 0.2 (/ t 1s))) x)))\n\
        (assembly root (instance a b) (instance w wall)\n\
          (contact a w (box 4 4 4)))";
    let (mut vz, planz) = planned(zoned, Some((0.0, 1.0)));
    let pairs_z = planz.unwrap().run(&mut vz, None, &|_| None).unwrap();
    let Answer::Moving { check: cz } = &pairs_z[0].answer else { panic!("moving") };
    assert_eq!(cz.status, Status::Holds);
    assert!(cz.motion.as_ref().is_some_and(|m| m.ranged), "zoned pair settled by t ranged");

    let overlapping = "(import \"std\")\n(t-span 0 1s)\n\
        (body b (shape (box 2 2 2)))\n\
        (body wall (shape (- (+ 1.5 (* 0 (/ t 1s))) x)))\n\
        (assembly root (instance a b (at (move (* 2mm/s t) 0 0))) (instance w wall))";
    let (mut vo, plano) = planned(overlapping, Some((0.0, 1.0)));
    let pairs_o = plano.unwrap().run(&mut vo, None, &|_| None).unwrap();
    assert_eq!(pairs_o[0].status(), Status::Fails);
}

#[test]
fn proven_box_is_ignored_when_field_span_or_frame_does_not_match() {
    let tiny_away = ([50.0; 3], [52.0; 3]);

    let world_src = "(import \"std\")\n(t-span 0 1s)\n\
        (def blur (/ 1 (+ 0.5 (- (sin (* 6 (/ t 1s))) (sin (+ (* 6 (/ t 1s)) 1e-6))))))\n\
        (body cube (shape (box 2 2 2)))\n\
        (assembly root (instance a cube) (instance w cube (at (move (+ (- 5 (* 5 (/ t 1s))) (- blur 2)) 0 0))))";
    let (mut vw, planw) = planned(world_src, Some((0.0, 1.0)));
    let planw = planw.unwrap();
    let (aw, bw) = placed_fields(&mut vw, &planw.items, (0, 1));
    let fw = vw.doc.g.max(aw, bw);
    let opts = ClaimOptions { accuracy: Some(planw.tols[0]), beside: true, ..Default::default() };

    let bad_span = motion::ProvenBox { field: fw, span: (0.0, 0.5), region: tiny_away };
    match motion::ranged(&mut vw, &Claim::Disjoint(aw, bw), None, (0.0, 1.0), opts, Some(bad_span)).unwrap() {
        motion::Ranged::Wait(search, ..) => {
            assert_ne!(search.region(), tiny_away, "uncertified span must not use proven box");
            assert!(search.run().disproven(), "collision must still be found");
        }
        _ => panic!("expected world-frame ranged search"),
    }

    let bad_field = motion::ProvenBox { field: aw, span: (0.0, 1.0), region: tiny_away };
    match motion::ranged(&mut vw, &Claim::Disjoint(aw, bw), None, (0.0, 1.0), opts, Some(bad_field)).unwrap() {
        motion::Ranged::Wait(search, ..) => {
            assert_ne!(search.region(), tiny_away, "wrong field must not use proven box");
            assert!(search.run().disproven(), "collision must still be found");
        }
        _ => panic!("expected world-frame ranged search"),
    }

    let rigid_src = "(import \"std\")\n(t-span 0 1s)\n\
        (body cube (shape (box 2 2 2)))\n\
        (assembly root (instance a cube) (instance b cube (at (move (- 10 (* 10 (/ t 1s))) 0 0))))";
    let (mut vr, planr) = planned(rigid_src, Some((0.0, 1.0)));
    let mut planr = planr.unwrap();
    let (ar, br) = placed_fields(&mut vr, &planr.items, (0, 1));
    let fr = vr.doc.g.max(ar, br);
    let world_far = motion::ProvenBox { field: fr, span: (0.0, 1.0), region: tiny_away };
    match motion::ranged(&mut vr, &Claim::Disjoint(ar, br), None, (0.0, 1.0), opts, Some(world_far)).unwrap() {
        motion::Ranged::Wait(search, ..) => {
            assert_ne!(search.region(), tiny_away, "world box must never be used in a moving frame");
            assert!(search.run().disproven(), "collision in moving frame must still be found");
        }
        _ => panic!("expected moving-frame ranged search"),
    }

    let orig_region = planr.regions[0];
    planr.boxed[0] = false;
    assert!(planr.proven_box(&mut vr, 0, None).is_none());
    planr.boxed[0] = true;
    planr.regions[0] = ([6e7; 3], [6e7 + 2.0; 3]);
    assert!(planr.proven_box(&mut vr, 0, None).is_none());
    planr.regions[0] = orig_region;
    assert!(planr.proven_box(&mut vr, 0, None).is_some());
}

#[test]
fn a_changed_param_or_motion_scope_refuses_the_plan_and_its_box_and_a_new_plan_finds_the_clash() {
    let param_src = "(import \"std\")\n(t-span 0 1s)\n(param p 0)\n(def u (/ t 1s))\n\
        (body b (shape (box 2 2 2)))\n\
        (body wall (shape (- (+ 7.5 (* 4000 (* (- u 0.03125) (- u 0.03125)))) x)))\n\
        (assembly root (instance a b (at (move (+ p (* 0.2 u)) 0 0))) (instance w wall))";
    let (mut vp, planp) = planned(param_src, Some((0.0, 1.0)));
    let planp = planp.unwrap();
    assert_eq!(planp.candidates.len(), 1);
    assert!(planp.proven_box(&mut vp, 0, None).is_some());
    vp.set_param_spans(&[(0, (0.0, 8.0))]).unwrap();
    assert!(refused(planp, &mut vp), "widened param scope must invalidate planned box");
    let pairs_p = again(&mut vp).run(&mut vp, None, &|_| None).unwrap();
    let Answer::Moving { check: cp } = &pairs_p[0].answer else { panic!("moving") };
    assert_eq!(cp.status, Status::Fails, "collision under widened param range must not be hidden");
    assert!(cp.motion.as_ref().is_some_and(|m| m.ranged), "collision between sample moments must be caught by t ranged");

    let motion_src = "(import \"std\")\n(t-span 0 1s)\n(def u (/ t 1s))\n\
        (body b (shape (box 2 2 2)))\n\
        (body wall (shape (- (+ 6.5 (* 4000 (* (- u 0.78125) (- u 0.78125)))) x)))\n\
        (assembly root (instance a b (at (move (* 8 u) 0 0))) (instance w wall))";
    let (mut vm, planm) = planned(motion_src, Some((0.0, 0.5)));
    let planm = planm.unwrap();
    assert_eq!(planm.candidates.len(), 1);
    assert_eq!(planm.proven_box(&mut vm, 0, None).expect("proven box at planned span").span, (0.0, 0.5));
    vm.set_motion(Some((0.0, 1.0))).unwrap();
    assert!(refused(planm, &mut vm), "widened motion span must invalidate planned box");
    let pairs_m = again(&mut vm).run(&mut vm, None, &|_| None).unwrap();
    let Answer::Moving { check: cm } = &pairs_m[0].answer else { panic!("moving") };
    assert_eq!(cm.status, Status::Fails, "collision under widened motion span must not be hidden");
    assert!(cm.motion.as_ref().is_some_and(|m| m.ranged), "collision between sample moments must be caught by t ranged");

    let (mut vpt, planpt) = planned(param_src, Some((0.0, 1.0)));
    let planpt = planpt.unwrap();
    vpt.ctx.params[0] = 8.0;
    assert!(refused(planpt, &mut vpt), "mutated pointwise param must invalidate planned box");

    let (mut vsw, plansw) = planned(param_src, Some((0.0, 1.0)));
    let plansw = plansw.unwrap();
    vsw.set_param_spans(&[(0, (0.0, 0.0))]).unwrap();
    assert!(refused(plansw, &mut vsw), "pointwise-to-singleton-span mode switch must invalidate planned box");

    let ranged_src = "(import \"std\")\n(t-span 0 1s)\n(param p 0)\n(def u (/ t 1s))\n\
        (body b (shape (box 2 2 2)))\n\
        (body wall (shape (- (+ 7.5 (* 4000 (* (- u 0.03125) (- u 0.03125)))) x)))\n\
        (assembly root (instance a b (at (move (+ p (* 0.2 u)) 0 0))) (instance w wall))";
    static CORE_R: crate::Registry = crate::Registry::new(&[]);
    let doc_r = crate::Doc::load_str_in(&CORE_R, ranged_src, "r", std::path::Path::new("."), &[]).unwrap();
    let (ctx_r, _) = doc_r.ctx_at(&[], 0.0).unwrap();
    let mut vr = ModelView::new(doc_r, ctx_r);
    vr.set_motion(Some((0.0, 1.0))).unwrap();
    vr.set_param_spans(&[(0, (0.0, 0.0))]).unwrap();
    let (items_r, target_r) = (vr.doc.items("root").unwrap(), vr.doc.target("root"));
    let planr = plan(&mut vr, items_r, target_r.as_ref(), None, None).unwrap();
    assert!(planr.proven_box(&mut vr, 0, None).is_some());
    vr.set_param_spans(&[]).unwrap();
    assert!(refused(planr, &mut vr), "singleton-span-to-pointwise mode switch must invalidate planned box");

    let (mut vn, plann) = planned(motion_src, Some((0.0, 1.0)));
    let plann = plann.unwrap();
    vn.set_motion(Some((0.1, 0.4))).unwrap();
    assert!(refused(plann, &mut vn), "a narrower span is another");
    assert_eq!(again(&mut vn).proven_box(&mut vn, 0, None).expect("proven box at the narrower span").span, (0.1, 0.4));

    let (mut vs, plans) = planned(motion_src, None);
    let plans = plans.unwrap();
    vs.set_motion(Some((0.0, 1.0))).unwrap();
    assert!(refused(plans, &mut vs), "static plan must not certify a later motion span");
}

/// A plan is of the numbers it was made under. Whichever has changed it is refused, and made again it finds what they bring.
#[test]
fn a_plan_run_under_other_numbers_is_refused() {
    let arcs = "(extrude-z (polygon (vec (vec -2 -2) (vec 2 -2) (vec 2 2))) -2 2)";
    let still = |first: &str, at: &str, zone: &str| {
        format!(
            "(import \"std\")\n(t-span 0 1s)\n(param p 6)\n(body first (shape {first}))\n(body second (shape (box 4 4 4)))\n\
             (assembly root (instance a first) (instance b second (at (move {at} 0 0))) {zone})"
        )
    };
    let riding = |src: &str| src.replace("(assembly root", "(assembly car") + "\n(assembly root (instance c car (at) (turn z (* 90deg/s t))))";
    let span = Some((0.0, 1.0));
    type Change = fn(&mut ModelView);
    let widened: Change = |v| v.set_param_spans(&[(0, (0.2, 6.0))]).unwrap();
    let written: Change = |v| v.ctx.params[0] = 0.2;
    let later: Change = |v| v.set_moment(1.0).unwrap();
    let moved: Change = |v| v.set_motion(Some((0.0, 1.0))).unwrap();
    let changed = |src: &str, motion: Option<(f64, f64)>, change: Change| {
        let (mut v, plan) = planned(src, motion);
        assert!(plan.unwrap().run(&mut v, None, &|_| None).unwrap().iter().all(|p| p.status() == Status::Holds), "{src}");
        let plan = again(&mut v);
        change(&mut v);
        assert!(refused(plan, &mut v), "{src}");
        again(&mut v).run(&mut v, None, &|_| None).unwrap()[0].status()
    };
    for first in [arcs, "(box 4 4 4)"] {
        // The zone shrinks off the overlap: at the numbers planned for there is none outside it.
        let zoned = still(first, "3", "(contact a b (move (box p 6 6) 1.5 0 0))");
        for (src, motion) in [(zoned.clone(), None), (riding(&zoned), span)] {
            for change in [widened, written] {
                assert_eq!(changed(&src, motion, change), Status::Fails, "{src}");
            }
        }
        // The parts come together: out of a sliver they were known to meet in, or from where they were apart.
        for at in ["(- p 2.0001)", "(+ p 1)"] {
            assert_eq!(changed(&still(first, at, ""), None, widened), Status::Fails, "{at}");
        }
        for change in [later, moved] {
            assert_eq!(changed(&still(first, "(- 3.9999 (* 3mm/s t))", ""), None, change), Status::Fails);
        }
    }
    // An outline's own allowance is one of them, and so is a param there was not.
    let touching = still(arcs, "3.9999", "");
    assert_ne!(changed(&touching, None, |v| v.doc.allowances.iter_mut().for_each(|a| a.1 = 1.5)), Status::Holds);
    changed(&touching, None, |v| {
        v.doc.add_param(crate::Param { name: "late".into(), default: 0.0, tol: None });
        v.ctx.params.push(0.0);
    });
    // Nor may what is shown the pairs as they are answered change them.
    let (mut v, plan) = planned(&touching, None);
    assert!(plan.unwrap().run_watched(&mut v, None, &|_| None, &mut |v, _, _| v.ctx.params[0] = 0.2).is_err());

    // A rule asked of a contact while planning may not either, whatever it puts back after.
    let (mut v, _) = planned(&still(arcs, "3", "(contact a b (move (box p 6 6) 1.5 0 0))"), None);
    written(&mut v);
    let (items, target) = (v.doc.items("root").unwrap(), v.doc.target("root"));
    let ruled = plan_where(&mut v, items, target.as_ref(), None, None, &mut |v, _, _, _| {
        v.ctx.params[0] = 6.0;
        Excuse::Stands
    });
    assert!(ruled.is_err());
    // A plan is of its document, however alike another is, a copy too.
    let (mut far, plan) = planned(&still(arcs, "10", ""), None);
    let (mut near, _) = planned(&still(arcs, "1", ""), None);
    assert!(refused(plan.unwrap(), &mut near));
    let plan = again(&mut far);
    far.doc = far.doc.clone();
    assert!(refused(plan, &mut far));
    // The boxes of a plan are of its numbers, and what is shown the pairs may ask of others. No answer is got from them.
    let (mut v, plan) = planned(&still(arcs, "(+ p 4)", ""), span);
    let items = v.doc.items("root").unwrap();
    let (a, b) = (v.doc.placed_field(&items[0]), v.doc.placed_field(&items[1]));
    let near = |v: &mut ModelView| {
        v.set_param_spans(&[(0, (-3.0, -3.0))]).unwrap();
        claims::check(v, Claim::Disjoint(a, b), None, Default::default()).unwrap().status
    };
    let mut seen = Vec::new();
    assert!(plan.unwrap().run_watched(&mut v, None, &|_| None, &mut |v, _, _| seen.push(near(v))).is_err());
    assert_eq!((seen, near(&mut v)), (vec![Status::Fails], Status::Fails));
    // The same numbers set again are the same, those worked out from a range too (a density, from a published mass).
    let weighed = still("(box 4 4 4)", "9", "").replace("4 4)))\n(body second", "4 4)) (attr mass (* p 0.05g)))\n(body second");
    let (mut v, _) = planned(&weighed, None);
    let density = v.doc.solves[0].owns[0] as u32;
    let density = v.doc.g.var(ink_core::graph::Var::Param(density));
    v.want(&[density]).unwrap();
    let range = |v: &mut ModelView| v.set_param_spans(&[(0, (5.9, 6.1))]).unwrap();
    range(&mut v);
    assert!(v.ctx.p_spans.has_derivations());
    let plan = again(&mut v);
    range(&mut v);
    assert!(plan.run(&mut v, None, &|_| None).is_ok());
}

#[test]
fn rigid_pairs_are_proved_in_their_carrier_over_axes_and_ranged_joints() {
    for (carrier, span) in [
        ("(def a (/ t 1s)) (assembly root (instance p payload (axes (origin 0 0 a) (x 1 0 0) (z 0 a 1))))", Some((0.0, 1.0))),
        ("(assembly root (instance p payload (at (mirror-x) (move 50 0 0)) (turn z (* 80deg/s t))))", Some((0.0, 1.0))),
        ("(assembly root (instance p payload (at (mirror-y)) (turn z (* 1deg (ranged -60 60)))))", None),
        (
            "(assembly car (instance sw payload (at (move 0 0 10)) (turn z (* 1deg (ranged -60 60)))))
          (assembly root (instance p car (at) (slide x (ranged -150 150))))",
            None,
        ),
    ] {
        let src = format!(
            r#"(import "std")
            (body block (shape (box 12 12 2)))
            (assembly payload (instance a block) (instance b block (at (move 0 0 2))))
            {carrier}"#
        );
        let (mut v, plan) = planned(&src, span);
        let plan = plan.unwrap();
        assert_eq!(plan.candidates.len(), 1);
        assert!(plan.asks.first().is_some_and(|(_, _, fr)| fr.is_some()), "{carrier}");
        let pairs = plan.run(&mut v, None, &|_| None).unwrap();
        let Answer::Still { check, .. } = &pairs[0].answer else { panic!("{carrier}") };
        assert_eq!(check.status, Status::Holds);
        assert!(check.accuracy.is_some());
    }
}

/// An arm stepped past a post by its joint's drive: at every moment it is clear, and in between it jumps. The
/// pair is not settled, and says why; the same turn as a ramp strikes the post; a dwell that ramps on short of it
/// is clear.
#[test]
fn a_joint_that_jumps_past_a_post_is_not_settled() {
    let arm = |drive: &str| {
        let src = format!(
            r#"(import "std")
            (t-span 0 1s)
            (body arm (shape (move (box 40 2 2) 25 0 0)))
            (body post (shape (move (cylinder-z 1.5 10) 30 0 0)))
            (assembly root (instance post post (at (rot-z 45))) (instance a arm (at) (turn z {drive})))"#
        );
        let (mut v, plan) = planned(&src, Some((0.0, 1.0)));
        let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
        // No pair asked: their boxes over the motion are apart.
        pairs.first().map(|p| match &p.answer {
            Answer::Moving { check } | Answer::Still { check, .. } => check.clone(),
            _ => panic!("{drive}: no check"),
        })
    };
    let jumped = arm("(select (- t 0.5s) 0 90)").unwrap();
    assert_eq!(jumped.status, Status::Unknown, "{jumped:?}");
    let claims::Evidence::NotCovered(why) = &jumped.evidence else { panic!("{jumped:?}") };
    assert!(why.starts_with("joint 'root/a' jumps by 90 degrees at t = 0.5 (from 0 to 90)"), "{why}");
    assert_eq!(arm("(* 90 (clamp (/ t 1s) 0 1))").unwrap().status, Status::Fails);
    assert!(arm("(select (- t 0.5s) 0 (* 40 (/ (- t 0.5s) 1s)))").is_none_or(|c| c.status == Status::Holds));
}

/// The sphere sits outside a corner but inside its swept box. A clear answer needs the face
/// to move continuously, including where the warp reads the section at z = 0.
#[test]
fn a_jump_inside_a_section_prevents_clearance_by_cells() {
    for (face, want) in [("(- x (* 2 u))", Status::Holds), ("(select (- (+ z u) 0.5) x (- x 2))", Status::Unknown)] {
        let src = format!(
            r#"(import "std")
            (t-span 0 2s)
            (def u (/ t 2s))
            (body a (shape (max (warp {face} x y (- z (clamp z -2 2))) (box 8 8 (+ 8 (- u 0.5))))))
            (body b (shape (sphere 1)))
            (assembly root (instance a a) (instance b b (at (move 2.8 4.8 0))))"#
        );
        let (mut v, plan) = planned(&src, Some((0.0, 2.0)));
        let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
        let Answer::Moving { check } = &pairs[0].answer else { panic!("{face}") };
        assert_eq!(check.status, want, "{face}: {check:?}");
        if want == Status::Unknown {
            assert!(matches!(&check.evidence, claims::Evidence::NotCovered(why) if why.contains("jump")), "{check:?}");
        }
    }
}

/// The plan's first pair, asked by the search over all of t alone: no moment is looked at first.
fn over_t(v: &mut ModelView, plan: &Plan) -> claims::Check {
    let fields = placed_fields(v, &plan.items, plan.candidates[0]);
    let claim = claims::pair_claim(&mut v.doc.g, fields, plan.zones[0]);
    let span = v.motion.unwrap();
    match motion::ranged(v, &claim, None, span, ClaimOptions { accuracy: Some(plan.tols[0]), ..Default::default() }, None).unwrap() {
        motion::Ranged::Decided(c) => c,
        _ => panic!("not decided over t"),
    }
}

#[test]
fn room_inside_a_contact_zone_is_not_space_between_the_parts() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (body block (shape (box 2 2 2)))
        (assembly root (instance a block)
            (instance b block (at (move (* 1mm/s t) 0 0)))
            (contact a b (box 6 6 6)))"#;
    let (mut v, plan) = planned(src, Some((0.0, 1.0)));
    let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
    assert_eq!(pairs[0].status(), Status::Holds);
    assert_eq!(pairs[0].near, None, "the two blocks overlap throughout the motion");
}

#[test]
fn reflected_carrier_returns_a_world_witness_outside_both_contact_zones() {
    // The first zone covers the overlap at both endpoints, but withdraws
    // midway. The other rides on b, leaving a strip exposed between them.
    let src = r#"(import "std")
        (t-span 0 1s)
        (body block (shape (box 4 4 4)))
        (assembly payload (instance a block (at (move 10 0 0))) (instance b block (at (move 11 0 0)))
                          (contact a b (move (box 4 6 6) (- (abs (- (* 4 (/ t 1s)) 2)) 2) 0 0))
                          (contact b a (move (box 2 6 6) 1 0 0)))
        (assembly root (instance p payload (at (mirror-x) (move 50 0 0)) (turn z (* 80deg/s t))))"#;
    let (mut v, plan) = planned(src, Some((0.0, 1.0)));
    let plan = plan.unwrap();
    let world = plan.world_question(&mut v, 0).node;
    let check = &over_t(&mut v, &plan);
    let pairs = plan.run(&mut v, None, &|_| None).unwrap();
    assert!(pairs[0].zones == [0, 1] && pairs[0].overlaps());
    assert_eq!(check.status, Status::Fails);
    assert!(check.accuracy.is_some());
    let claims::Evidence::Empty(p) = &check.evidence else { panic!("{check:?}") };
    let ink_kernel::query::Verdict::Disproven { witness, .. } = p.verdict else { panic!("{check:?}") };
    let t = check.motion.as_ref().unwrap().motion.t.unwrap();
    assert!(0.0 < t && t < 1.0);
    let ctx = Ctx { t, ..v.ctx.clone() };
    assert!(ink_core::eval::eval_point(&ink_core::tape::Tape::new(&v.doc.g, world), &ctx, witness) < 0.0);
}

#[test]
fn a_carrier_cannot_hide_motion_inside_it() {
    // All are clear (or covered) at both ends. Only the interior fails.
    for (shape, placement, contact) in [
        ("(box 2 2 2)", "(at) (slide x d)", ""),
        ("(move (box 2 2 2) d 0 0)", "", ""),
        ("(box (- 10 (* 2 (abs d))) 2 2)", "(at (move 4 0 0))", ""),
        ("(box 2 2 2)", "", "(contact a b (move (box 4 4 4) (- 4 (abs d)) 0 0))"),
    ] {
        let src = format!(
            r#"(import "std")
            (t-span 0 1s)
            (def d (- (* 8 (/ t 1s)) 4))
            (body block (shape (box 2 2 2)))
            (body other (shape {shape}))
            (assembly payload (instance a block) (instance b other {placement}) {contact})
            (assembly root (instance p payload (at) (slide y (* 10mm/s t))))"#
        );
        let (mut v, plan) = planned(&src, Some((0.0, 1.0)));
        let plan = plan.unwrap();
        assert_eq!(over_t(&mut v, &plan).status, Status::Fails, "{src}");
        let pairs = plan.run(&mut v, None, &|_| None).unwrap();
        assert!(pairs[0].overlaps(), "{src}");
    }
}

#[test]
fn matching_instance_names_do_not_cancel_relative_travel() {
    let src = r#"(import "std")
        (body block (shape (box 2 2 2)))
        (assembly half (instance part block))
        (def dx (ranged -4 4))
        (assembly payload (instance left half (at) (slide x dx))
                          (instance right half (at) (slide x (neg dx))))
        (assembly root (instance p payload (at) (slide y (ranged -150 150))))"#;
    let (mut v, plan) = planned(src, None);
    let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
    assert!(pairs[0].overlaps());
}

/// A stage's platform and a pad set on the stage ride one ranged travel from different depths of the tree,
/// their faces 0 apart throughout. Asked in the world, faces that touch over an area exhaust the search.
#[test]
fn parts_that_ride_one_ranged_travel_are_proved_where_they_meet() {
    // `pad`: its height over the platform's face, and its slide.
    let stage = |turn: &str, pad: &str, slide: &str| {
        let src = format!(
            r#"(import "std")
            (def travel (ranged 0 4.5))
            (body platform (shape (move (box 40 40 6) 0 0 25)))
            (body pad (shape (move (box 28 28 4) 0 0 2)))
            (assembly drive (instance platform platform (at (move 0 0 -2.25)) (slide z travel)))
            (assembly stage (instance drive drive))
            (assembly root (instance stage stage (at (move 0 0 4.5) {turn}))
                           (instance pad pad (at (move 0 0 {pad}) {turn}) (slide z {slide})))"#
        );
        // 0.05 mm of overlap is 0.025 deep: inside the default accuracy, past this one.
        let (mut v, plan) = planned_to(&src, None, Some(0.01));
        let plan = plan.unwrap();
        assert_eq!(plan.candidates.len(), 1, "{src}");
        let framed = plan.asks.first().is_some_and(|(_, _, fr)| fr.is_some());
        let pairs = plan.run(&mut v, None, &|_| None).unwrap();
        (framed, pairs[0].status())
    };
    for turn in ["", "(rot-x 90)", "(rot-y 30) (rot-z 17)"] {
        assert_eq!(stage(turn, "30.25", "travel"), (true, Status::Holds), "{turn}");
        // Set 0.05 mm into the platform, it clashes at every travel.
        assert_eq!(stage(turn, "30.2", "travel").1, Status::Fails, "{turn}");
    }
    // Riding, but 0.05 mm short of the travel by its end: touching at the start, a clash after it.
    assert_eq!(stage("", "30.25", "(* travel (- 1 (/ 0.05 4.5)))"), (false, Status::Fails));
    // Into it only midway, and back out by both ends.
    assert_eq!(stage("", "30.25", "(- travel (* 0.05 (- 1 (abs (- (/ travel 2.25) 1)))))"), (false, Status::Fails));
}

#[test]
fn a_ranged_carrier_preserves_the_contact_exception_and_the_overlap_outside_it() {
    for (zone, want) in [(4, Status::Holds), (1, Status::Fails)] {
        let src = format!(
            r#"(import "std")
            (body block (shape (box 2 2 2)))
            (assembly payload (instance a block) (instance b block) (contact a b (box {zone} 4 4)))
            (assembly root (instance p payload (at) (slide x (ranged -150 150))))"#
        );
        let (mut v, plan) = planned(&src, None);
        let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
        assert_eq!(pairs[0].zones, [0]);
        assert_eq!(pairs[0].status(), want);
    }
}

#[test]
fn a_single_moment_keeps_the_allowance_and_the_curve_enclosure() {
    let src = r#"(import "std")
        (param shift 0)
        (def drive (/ (* 7 (/ t 1s)) 6))
        (body cube (shape (box 1 1 1)))
        (assembly root (instance a cube) (instance b cube (at (move (+ shift drive) 0 0))))"#;
    let (mut stepped, _) = planned(src, None);
    let k = stepped.doc.param_index("shift").unwrap();
    stepped.doc.allowances.push((k, 0.4));
    let items = stepped.doc.items("root").unwrap();
    let field = stepped.doc.placed_field(&items[1]);
    for (t, want) in [(0.0, Some(Status::Fails)), (1.0, Some(Status::Unknown)), (3.0, None), (0.0, Some(Status::Fails))] {
        stepped.set_moment(t).unwrap();
        let mut v = ModelView::new(stepped.doc.clone(), stepped.ctx.clone());
        let f = motion::at_moment(&mut v, field);
        assert!(!v.doc.g.depends_on_t(f));
        assert_eq!(v.doc.params_read(&[f]), [k]);
        let point = |n| ink_core::eval::eval_point(&ink_core::tape::Tape::new(&v.doc.g, n), &v.ctx, [0.0; 3]);
        assert_eq!(point(f).to_bits(), point(field).to_bits());
        if t == 1.0 {
            use ink_core::{eval::eval_interval, interval::I, tape::Tape};
            let at = [I::point(0.0); 3];
            let value = |n| eval_interval(&Tape::new(&v.doc.g, n), &v.ctx, at, None);
            let original = value(field);
            assert!(original.lo < original.hi);
            assert_eq!(value(f), original);
        }
        for view in [&mut v, &mut stepped] {
            let plan = plan(view, items.clone(), None, None, None).unwrap();
            let pairs = plan.run(view, None, &|_| None).unwrap();
            assert_eq!(pairs.first().map(Pair::status), want, "t = {t}");
        }
    }
    let again = motion::at_moment(&mut stepped, field);
    assert!(!stepped.doc.g.depends_on_t(again));
    let nodes = stepped.doc.g.nodes.len();
    for i in 1..=100 {
        stepped.set_moment(i as f64 / 100.0).unwrap();
        assert_eq!(motion::at_moment(&mut stepped, field), field);
    }
    assert_eq!(stepped.doc.g.nodes.len(), nodes);
    stepped.set_moment(0.0).unwrap();
    stepped.set_motion(Some((0.0, 3.0))).unwrap();
    assert_eq!(motion::at_moment(&mut stepped, field), field);
}

#[test]
fn a_polygon_allowance_cannot_add_to_the_reported_penetration() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (body slab (shape (extrude-z (polygon (vec (vec 0 0) (vec 100 0) (vec 0 100))) -5 5)))
        (body block (shape (box-bounds 5 15 -10 1 -5 5)))
        (assembly car (instance a slab) (instance b block (at (move (* 1mm/s t) 0 0))))
        (assembly root (instance car car (at (move (* 10mm/s t) 0 0))))"#;
    // Both motions are along x. At the thin end the two faces lie at
    // y=allowance and y=1, even in the moving carriage.
    for motion in [None, Some((0.0, 1.0))] {
        let ask = |accuracy| {
            let (mut v, plan) = planned_to(src, motion, Some(accuracy));
            let plan = plan.unwrap();
            let allowance = v.doc.allowances[0].1;
            if motion.is_some() {
                return (check_moving(&mut v, &plan), allowance);
            }
            let mut pairs = plan.run(&mut v, None, &|_| None).unwrap();
            let Answer::Still { check, .. } = pairs.pop().unwrap().answer else { panic!("expected a static pair") };
            (check, allowance)
        };
        let (check, allowance) = ask(0.001);
        assert_eq!(check.status, Status::Fails);
        let claims::Evidence::Empty(p) = &check.evidence else { panic!("{check:?}") };
        let ink_kernel::query::Verdict::Disproven { witness, value, .. } = p.verdict else { panic!("{p:?}") };
        let (point, deeper) = p.deepest.expect("a deeper point");
        let (held, _) = ask(0.6);
        assert_eq!(held.status, Status::Holds);
        let Some(claims::Held::ToAccuracy { near: Some((near, Some((sample, _)))) }) = held.held else { panic!("{held:?}") };
        for ([_, y, _], depth) in [(witness, -value), (point, -deeper), (sample, near)] {
            assert!(depth > 0.001 && depth <= (y - allowance).min(1.0 - y), "{motion:?} at {y} reported {depth}");
        }
    }
}

#[test]
fn an_unconfirmed_clash_at_the_accuracy_has_no_witness() {
    let src = r#"(import "std")
        (body slab (shape (extrude-z (polygon (vec (vec 0 0) (vec 6750 0) (vec 0 6750))) -5 5)))
        (body block (shape (box-bounds 5 15 -10 0.2 -5 5)))
        (assembly root (instance a slab) (instance b block))"#;
    let (mut v, plan) = planned_to(src, None, Some(0.1));
    let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
    let Answer::Still { check, .. } = &pairs[0].answer else { panic!("expected a static pair") };
    assert_eq!(check.status, Status::Unknown);
    let row = crate::answer::check_json(check, &[]);
    assert!(row.get("witness").is_none() && row.get("depth").is_none(), "{row}");
}

#[test]
fn independent_allowances_give_the_same_boxes_and_answers_together_and_alone() {
    let src = r#"(import "std")
        (param r 0.065) (param s 0.25)
        (body pin (shape (cylinder-z r 0.4)))
        (body post (shape (cylinder-z s 0.4)))
        (body block (shape (box 1 1 1)))
        (assembly root (instance a pin) (instance b block) (instance c post (at (move 0.25 0.25 0))))"#;
    let (mut v, _) = planned(src, None);
    for (name, width) in [("r", 0.016), ("s", 0.005)] {
        v.doc.allowances.push((v.doc.param_index(name).unwrap(), width));
    }
    let items = v.doc.items("root").unwrap();
    let boxes = motion::item_boxes(&mut v, &items);
    for (item, b) in items.iter().zip(boxes) {
        assert_eq!(motion::item_boxes(&mut v, std::slice::from_ref(item)), [b]);
    }
    let run = |v: &mut ModelView, items| plan(v, items, None, None, Some(0.05)).unwrap().run(v, None, &|_| None).unwrap();
    let pairs = run(&mut v, items.clone());
    // The two pins have intersecting boxes but are clear even at maximum
    // size. Only the post still penetrates the block at minimum size.
    assert_eq!(pairs.len(), 3);
    for (i, j, status) in [(0, 1, Status::Unknown), (0, 2, Status::Holds), (1, 2, Status::Fails)] {
        let single = run(&mut v, vec![items[i].clone(), items[j].clone()]);
        assert_eq!(single[0].status(), status);
        assert_eq!(pairs.iter().find(|p| p.items == single[0].items).map(Pair::status), Some(status));
    }
}

#[test]
fn an_allowance_can_bring_two_apart_boxes_together() {
    let src = r#"(import "std")
        (param shift 2)
        (body cube (shape (box 1 1 1)))
        (assembly root (instance a cube) (instance b cube (at (move shift 0 0))))"#;
    let (mut v, nominal) = planned(src, None);
    assert_eq!(nominal.unwrap().boxed_apart, 1);
    let k = v.doc.param_index("shift").unwrap();
    v.doc.allowances.push((k, 2.0));
    let (items, target) = (v.doc.items("root").unwrap(), v.doc.target("root"));
    let plan = plan(&mut v, items, target.as_ref(), None, None).unwrap();
    assert_eq!(plan.boxed_apart, 0);
    let pairs = plan.run(&mut v, None, &|_| None).unwrap();
    assert_eq!(pairs[0].status(), Status::Unknown);
}

#[test]
fn an_allowance_still_applies_to_a_deferred_search_on_a_carrier() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (def speed (diff (floor (/ t 1s)) t))
        (param r 0.2)
        (body pin (shape (cylinder-z r 0.4)))
        (body block (shape (box 1 1 1)))
        (assembly pair (instance a pin) (instance b block))
        (assembly root (instance p pair (at (move (* 1mm/s t) 0 0))))"#;
    let (mut v, _) = planned(src, Some((0.0, 1.0)));
    let k = v.doc.param_index("r").unwrap();
    v.doc.allowances.push((k, 0.16));
    let (items, target) = (v.doc.items("root").unwrap(), v.doc.target("root"));
    let plan = plan(&mut v, items, target.as_ref(), None, Some(0.05)).unwrap();
    assert!(plan.riding[0]);
    let mut left = Vec::new();
    let pairs = plan.run_with_progress(&mut v, None, &|_| None, &mut |_, _, _| {}, &mut |_, n| left.push(n)).unwrap();
    assert_eq!(pairs[0].status(), Status::Unknown);
    assert_eq!(left, [1]);
}

#[test]
fn a_turning_follower_in_a_sliding_carriage_checks_the_entire_arc() {
    // A small boss can foul the follower between square and either stop.
    // The sleeve and follower move together along x, independently of angle.
    let joint = "(at) (turn z (* 1deg (ranged -60 60)))";
    for (sleeve, arm, sign) in [("", joint, -1.0), (joint, "", 1.0)] {
        for (radius, want) in [(106.2, Status::Holds), (105.8, Status::Fails)] {
            let src = format!(
                r#"(import "std")
            (def theta (deg->rad 17))
            (body sleeve (shape (min (subtract (cylinder-z 110 6) (cylinder-z 103.2 8))
                                    (rod-z 3 -3 3 (* {radius} (sin theta)) (* {radius} (cos theta))))))
            (body pin (shape (cylinder-z 3 8)))
            (assembly arm (instance pin pin (at (move 0 100 0))))
            (assembly car (instance sleeve sleeve {sleeve}) (instance arm arm {arm}))
            (assembly root (instance car car (at (move 25 0 0)) (slide x (ranged -150 150))))"#
            );
            let (mut v, plan) = planned_to(&src, None, Some(0.05));
            let plan = plan.unwrap();
            let world = plan.world_question(&mut v, 0).node;
            let pairs = plan.run(&mut v, None, &|_| None).unwrap();
            let Answer::Still { check, .. } = &pairs[0].answer else { panic!("ranged pair") };
            assert_eq!(check.status, want, "{check:?}");
            assert_eq!(check.accuracy, Some(0.05));
            assert_eq!(check.ranged, [(0, (-60.0, 60.0)), (1, (-150.0, 150.0))]);
            if want == Status::Fails {
                let claims::Evidence::Empty(p) = &check.evidence else { panic!("{check:?}") };
                let ink_kernel::query::Verdict::Disproven { witness, ref params, .. } = p.verdict else { panic!("{p:?}") };
                assert_eq!(params.len(), 2);
                let mut at = v.ctx.clone();
                for &(k, x) in params {
                    at.params[k as usize] = x;
                }
                assert!(at.in_scope() && (16.0..18.0).contains(&(sign * at.params[0])), "{params:?}");
                let tape = ink_core::tape::Tape::new(&v.doc.g, world);
                assert!(ink_core::eval::eval_point(&tape, &at, witness) < 0.0);
                let (point, value) = p.deepest.expect("a deeper point");
                let actual = ink_core::eval::eval_point(&tape, &at, point);
                assert!(actual <= value && value < 0.0, "{point:?} in world reads {actual} vs {value}");
            }
        }
    }
}

#[test]
fn a_turn_cannot_round_a_folded_fraction_out_of_a_clash() {
    // The static expression rounds to 8. The world placement recovers
    // 16/3 beside the turn, so the pin is inside the disk.
    for (inside, outside) in [("", "(instance disk disk)"), ("(instance disk disk)", "")] {
        let src = format!(
            r#"(import "std")
            (def dx (* 16 (- 3002399751580331 (/ 9007199254740992 3))))
            (body disk (shape (cylinder-z 6 4)))
            (body pin (shape (cylinder-z 1 2)))
            (assembly arm {inside} (instance pin pin (at (move dx 0 0))))
            (assembly root {outside} (instance arm arm (at) (turn z (* 1deg (ranged -60 60)))))"#
        );
        let (mut v, plan) = planned(&src, None);
        let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
        assert!(pairs[0].overlaps(), "{src}");
    }
}

#[test]
fn a_roller_pair_crosses_the_path_seam_and_a_phase_error_hits_between_endpoints() {
    // Two 2 mm rollers in 3.5 mm seats. At half a tooth of slip the
    // roller centre is on a tooth, even though both endpoint poses fit.
    let run = |slip: usize, plate: f64| {
        let src = format!(
            r#"(import "std")
            (t-span 0 1s)
            (def route (roller-chain-path 10 12 12 60))
            (def shift (- (* 120 (/ t 1s)) 30))
            (def turn (+ (roller-chain-phase-a 10 12 12 60 shift) (* {slip} (sin (* pi (/ t 1s))))))
            (def rho (len2 x y))
            (def a (- (mod (+ (atan2 x y) (/ pi 12)) (/ pi 6)) (/ pi 12)))
            (def gap (- (len2 (* rho (sin a)) (- (* rho (cos a)) (roller-chain-r 10 12))) 3.5))
            (body wheel (shape (subtract (cylinder-z 20 4) gap)))
            (body link (shape (min (cylinder-z 2 8) (move (cylinder-z 2 8) 10 0 0)
                                    (move (box 10 4 1) 5 0 {plate}))))
            (assembly root
                (instance gear wheel (at (rot-z turn)))
                (instance rollers link (path-link-at route shift 10)))"#
        );
        let (mut v, plan) = planned(&src, Some((0., 1.)));
        let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
        let Answer::Moving { check } = &pairs[0].answer else { panic!("moving") };
        check.clone()
    };
    let clear = run(0, 3.);
    assert!(clear.holds_guaranteed() && clear.held == Some(claims::Held::Outright) && clear.motion.as_ref().unwrap().ranged, "{clear:?}");
    for collision in [run(15, 3.), run(0, 1.8)] {
        assert_eq!(collision.status, Status::Fails, "{collision:?}");
    }
}

#[test]
fn a_roller_pair_can_share_only_the_declared_pin() {
    let run = |radius: usize| {
        let src = format!(
            r#"(import "std")
            (t-span 0 1s)
            (def route (roller-chain-path 10 12 12 60))
            (def shift (* 120 (/ t 1s)))
            (body link (shape (min (cylinder-z 2 4) (move (cylinder-z 2 4) 10 0 0))))
            (assembly root
                (instance a link (path-link-at route shift 10))
                (instance b link (path-link-at route (+ shift 10) 10))
                (contact a b (move (cylinder-z {radius} 6) 10 0 0)))"#
        );
        let (mut v, plan) = planned(&src, Some((0., 1.)));
        let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
        let Answer::Moving { check } = &pairs[0].answer else { panic!("moving") };
        check.clone()
    };
    let clear = run(3);
    assert!(clear.held == Some(claims::Held::Outright) && clear.motion.as_ref().unwrap().ranged, "{clear:?}");
    let collision = run(1);
    assert_eq!(collision.status, Status::Fails, "{collision:?}");
}

#[test]
fn a_belt_contact_band_allows_the_mesh_but_not_the_flange() {
    let run = |travel: i32| {
        let src = format!(
            r#"(import "std")
            (t-span 0 1s)
            (def u (/ t 1s))
            (def pitch-r (sync-pitch-r 2 24))
            (def route (vec (vec 0 0 pitch-r 1) (vec 30 0 pitch-r 1)))
            (body belt (shape (sync-belt-around gt2-2mm route 54 6 (* 48 u))))
            (body wheel (shape (min (cylinder-z 7.4 7) (move (cylinder-z 10 1) 0 0 4))))
            (assembly root
                (instance belt belt (at (move 0 0 (* {travel} (sin (* pi u))))))
                (instance wheel wheel (at (rot-x 180)) (turn z (* -360 u)))
                (contact wheel belt (extrude-z (ring-2d 6.5 8) -3.5 3.5)))"#
        );
        let (mut v, plan) = planned(&src, Some((0., 1.)));
        check_moving(&mut v, &plan.unwrap())
    };
    let clear = run(0);
    assert!(clear.holds_guaranteed() && clear.motion.as_ref().unwrap().ranged && clear.note.is_some_and(|s| s.contains("contact band")), "{clear:?}");
    // The flipped flange is at world z = -4, the belt runs to z = -3.
    assert_eq!(run(-2).status, Status::Fails);
}

/// A belt round two 24-tooth wheels 30 mm apart, the second one the model's: its
/// shape, how it is placed and turned, the contact declared, and how far the belt
/// rides up its axis.
fn belted(wheel: &str, placed: &str, contact: &str, lift: f64) -> String {
    format!(
        r#"(import "std")
        (t-span 0 1s)
        (def u (/ t 1s))
        (def spin (* -360 u))
        (def pitch-r (sync-pitch-r 2 24))
        (def route (vec (vec 0 0 pitch-r 1) (vec 30 0 pitch-r 1)))
        (body belt (shape (sync-belt-around gt2-2mm route 54 6 (* 48 u))))
        (fn rim (tip) (polygon (map (lambda (i) (let ((a (* i (/ pi 24))) (r (if (> (mod i 2) 0.5) 6.9 (if (> i 0.5) 7.3 tip)))) (vec (* r (cos a)) (* r (sin a))))) (range 48))))
        (fn band (inner outer half) (extrude-z (ring-2d inner outer) (neg half) half))
        (body wheel (shape {wheel}))
        (assembly root
            (instance belt belt (at (move 0 0 (* {lift} (sin (* pi u))))))
            (instance wheel wheel {placed})
            {contact})"#
    )
}

/// A traced wheel: 24 teeth cut from an outline, and a flange above the belt.
const TRACED: &str = "(min (extrude-z (rim 7.3) -3.5 3.5) (move (cylinder-z 10 1) 0 0 4))";
const BY_JOINT: &str = "(at (move 30 0 0)) (turn z spin)";
const IN_SHAPE: &str = "(at (move 30 0 0))";
const BELT_BAND: &str = "(contact belt wheel (move (band 6.5 7.8 3.5) 30 0 0))";

fn belt_pair(src: &str) -> (ModelView, Plan) {
    let (v, plan) = planned(src, Some((0., 1.)));
    (v, plan.unwrap())
}

fn in_shape(wheel: &str) -> String {
    format!("(rotate-z {wheel} spin)")
}

/// The OSH Cut stage's stall, its idler turned by a joint: a wheel that
/// reads a toleranced number (a polygon's allowance) and turns by a joint was boxed
/// by a search of every tooth over the whole span, 20 s and more, and left unbounded.
#[test]
fn a_toleranced_wheel_is_boxed_by_its_placement_however_its_turn_is_written() {
    let plans = [belted(TRACED, BY_JOINT, BELT_BAND, 0.), belted(&in_shape(TRACED), IN_SHAPE, BELT_BAND, 0.)].map(|src| belt_pair(&src));
    for (v, plan) in &plans {
        assert!(!v.doc.allowances.is_empty(), "the outline carries an allowance");
        assert!(plan.unbounded_items.is_empty() && !plan.planning_incomplete, "{:?}", plan.unbounded_items);
        // One pair, its region within the turning flange's box (10 mm, turned: its diagonal), no search's window.
        let (lo, hi) = plan.regions[0];
        assert!(plan.candidates == [(0, 1)] && lo[0] > 30. - 14.2 && hi[0] < 30. + 14.2 && lo[1] > -14.2 && hi[1] < 14.2, "{lo:?} {hi:?}");
    }
    // One writing of the turn: a still shape, carried.
    let [(a, p), (b, q)] = &plans;
    assert!(!a.doc.g.depends_on_t(p.items[1].shape) && !b.doc.g.depends_on_t(q.items[1].shape));
    assert_eq!(p.regions, q.regions);
    assert_eq!((p.items[1].links.len(), q.items[1].links.len()), (1, 2));
}

/// The contact band's proof reads a wheel turned in its shape as one turned by a
/// joint, a band declared from the belt's side as one declared from the wheel's,
/// and a traced outline's teeth as a turned profile's.
#[test]
fn a_belt_contact_band_is_proved_for_either_writing_of_the_turn_and_the_band() {
    let wheel_band = "(contact wheel belt (band 6.5 7.8 3.5))";
    for (wheel, placed, contact) in
        [(TRACED.to_string(), BY_JOINT, wheel_band), (TRACED.to_string(), BY_JOINT, BELT_BAND), (in_shape(TRACED), IN_SHAPE, BELT_BAND), (in_shape(TRACED), IN_SHAPE, wheel_band)]
    {
        let (mut v, plan) = belt_pair(&belted(&wheel, placed, contact, 0.));
        let clear = check_moving(&mut v, &plan);
        assert!(clear.holds_guaranteed() && clear.held == Some(claims::Held::Outright) && clear.note.is_some_and(|s| s.contains("contact band")), "{placed} {contact}: {clear:?}");
    }
}

/// What the band's proof must never carry over: each change makes material meet
/// outside the band, and each is found, in either writing of the turn.
#[test]
fn a_belt_contact_band_proof_gives_way_to_every_real_clash() {
    for (wheel, placed) in [(TRACED.to_string(), BY_JOINT), (in_shape(TRACED), IN_SHAPE)] {
        let fails = |what: &str, wheel: &str, contact: &str, lift: f64| {
            let (mut v, plan) = belt_pair(&belted(wheel, placed, contact, lift));
            let c = check_moving(&mut v, &plan);
            assert_eq!(c.status, Status::Fails, "{what} ({placed}): {c:?}");
        };
        // The contact removed: the teeth mesh, and nothing allows it.
        fails("no contact declared", &wheel, "", 0.);
        // The band's mask altered: it stops short of the belt's teeth, or of its edges.
        fails("a band that stops above the tooth tips", &wheel, "(contact belt wheel (move (band 7.0 7.8 3.5) 30 0 0))", 0.);
        fails("a band narrower than the belt", &wheel, "(contact belt wheel (move (band 6.5 7.8 2) 30 0 0))", 0.);
        // A band about another axis covers no ring of this wheel.
        fails("a band off the wheel's axis", &wheel, "(contact belt wheel (move (band 6.5 7.8 3.5) 31 0 0))", 0.);
        // The stroke changed: the belt rides up into the flange.
        fails("a belt lifted into the flange", &wheel, BELT_BAND, 2.);
        // One tooth shifted out past the band, through the belt's back.
        let shifted = wheel.replace("(rim 7.3)", "(rim 8.6)");
        assert_ne!(shifted, wheel);
        fails("a tooth past the band", &shifted, BELT_BAND, 0.);
        // A clash introduced: a second flange inside the belt's width.
        let clash = wheel.replace("(move (cylinder-z 10 1) 0 0 4)", "(move (cylinder-z 10 1) 0 0 4) (move (cylinder-z 10 1) 0 0 2)");
        assert_ne!(clash, wheel);
        fails("a flange in the belt's width", &clash, BELT_BAND, 0.);
    }
}

/// A wheel fixed beside a run whose far wheel travels (a gantry's front idler, its belt running to the carriage):
/// the route's tangents read the travel, loosely over the whole span and closely over a piece of it. The band's
/// proof is made piece by piece, outright, and still gives way to a clash at any moment.
#[test]
fn a_belt_contact_band_is_proved_in_pieces_where_the_route_changes_with_the_drive() {
    let routed = |wheel: &str, lift: &str| {
        format!(
            r#"(import "std")
        (t-span 0 1s)
        (def u (/ t 1s))
        (def r (sync-pitch-r 2 24))
        (def far (+ 60 (* 80 u)))
        (def circles (vec (vec 0 0 r 1 1) (vec 0 far r 1 1)))
        (body belt (shape (belt-route gt2-2mm (vec -90 (neg r)) circles (vec -90 (+ far r)) 6 0)))
        (fn rim (tip) (polygon (map (lambda (i) (let ((a (* i (/ pi 24))) (r (if (> (mod i 2) 0.5) 6.9 (if (> i 0.5) 7.3 tip)))) (vec (* r (cos a)) (* r (sin a))))) (range 48))))
        (fn band (inner outer half) (extrude-z (ring-2d inner outer) (neg half) half))
        (body wheel (shape {wheel}))
        (assembly root
            (instance belt belt (at (move 0 0 {lift})))
            (instance wheel wheel (at) (turn z (* -360 u)))
            (contact wheel belt (band 6.5 7.8 3.5)))"#
        )
    };
    let (mut v, plan) = belt_pair(&routed(TRACED, "0"));
    let clear = check_moving(&mut v, &plan);
    assert!(clear.holds_guaranteed() && clear.held == Some(claims::Held::Outright) && clear.note.is_some_and(|s| s.contains("contact band")), "{clear:?}");
    // A second zone set down where the wheel is not allows nothing, and takes nothing from the band.
    let twice = |wheel: &str| {
        let one = "(contact wheel belt (band 6.5 7.8 3.5))";
        let model = routed(wheel, "0");
        assert!(model.contains(one));
        model.replace(one, &format!("{one} (contact wheel belt (move (band 6.5 7.8 3.5) 0 0 61))"))
    };
    let (mut v, plan) = belt_pair(&twice(TRACED));
    let clear = check_moving(&mut v, &plan);
    assert!(clear.held == Some(claims::Held::Outright) && clear.note.is_some_and(|s| s.contains("contact band")), "{clear:?}");
    // A flange inside the belt's width, and a belt that rides up into the flange late in the span.
    let clash = TRACED.replace("(move (cylinder-z 10 1) 0 0 4)", "(move (cylinder-z 10 1) 0 0 4) (move (cylinder-z 10 1) 0 0 2)");
    let (mut v, plan) = belt_pair(&twice(&clash));
    assert_eq!(check_moving(&mut v, &plan).status, Status::Fails, "a flange in the belt's width, and a stray zone");
    for (what, wheel, lift) in [("a flange in the belt's width", clash.as_str(), "0"), ("a belt lifted late", TRACED, "(* 2 (clamp (* 10 (- u 0.9)) 0 1))")] {
        let (mut v, plan) = belt_pair(&routed(wheel, lift));
        let c = check_moving(&mut v, &plan);
        assert_eq!(c.status, Status::Fails, "{what}: {c:?}");
    }
}

/// A wheel that travels with its carriage, the belt's route running to it from a head that travels too (a
/// CoreXY's Y-carriage idler): over any piece of the span the wheel's centre is a range as wide as the carriage
/// travels in it, and read apart from the route no halving of the span closed the 0.1 mm the proof has. Read in
/// the frame that rides the centre the route stands still but for the head's run, and the band is proved
/// outright over the whole span. Every clash is still found: one that lasts, one late, one from a wheel that
/// lags its carriage.
#[test]
fn a_belt_contact_band_is_proved_on_a_wheel_that_travels_with_its_carriage() {
    let carried = |wheel: &str, at: &str, lift: &str| {
        format!(
            r#"(import "std")
        (t-span 0 2s)
        (fn ramp (a) (clamp (- (/ t 1s) a) 0 1))
        (def r (sync-pitch-r 2 24))
        (def X (+ -70 (* 40 (- (ramp 0) (* 0.5 (ramp 1))))))
        (def Y (+ 20 (* 80 (ramp 1))))
        (def circles (vec (vec 0 Y r 1 1) (vec 0 200 r 1 1)))
        (body belt (shape (belt-route gt2-2mm (vec X (- Y r)) circles (vec -90 (+ 200 r)) 6 0)))
        (fn rim (tip) (polygon (map (lambda (i) (let ((a (* i (/ pi 24))) (r (if (> (mod i 2) 0.5) 6.9 (if (> i 0.5) 7.3 tip)))) (vec (* r (cos a)) (* r (sin a))))) (range 48))))
        (fn band (inner outer half) (extrude-z (ring-2d inner outer) (neg half) half))
        (body wheel (shape {wheel}))
        (assembly root
            (instance belt belt (at (move 0 0 {lift})))
            (instance wheel wheel (at (move {at} 0)) (turn z (* -7.5 X)))
            (contact wheel belt (band 6.5 7.8 3.5)))"#
        )
    };
    let ask = |wheel: &str, at: &str, lift: &str| {
        let (mut v, plan) = planned(&carried(wheel, at, lift), Some((0., 2.)));
        check_moving(&mut v, &plan.unwrap())
    };
    let clear = ask(TRACED, "0 Y", "0");
    assert!(clear.holds_guaranteed() && clear.held == Some(claims::Held::Outright) && clear.note.is_some_and(|s| s.contains("contact band")), "{clear:?}");
    let clash = TRACED.replace("(move (cylinder-z 10 1) 0 0 4)", "(move (cylinder-z 10 1) 0 0 4) (move (cylinder-z 10 1) 0 0 2)");
    for (what, wheel, at, lift) in [
        ("a flange in the belt's width", clash.as_str(), "0 Y", "0"),
        ("a belt lifted into the flange late", TRACED, "0 Y", "(* 2 (clamp (* 10 (- (/ t 1s) 1.9)) 0 1))"),
        ("a wheel set into the belt's run", TRACED, "0 (- Y 0.5)", "0"),
        ("a wheel set into the belt's rising run", TRACED, "0.5 Y", "0"),
        ("a wheel that lags its carriage", TRACED, "0 (- Y (* 0.01 (- Y 20)))", "0"),
        ("a wheel that steps into the run late", TRACED, "0 (- Y (* 0.5 (clamp (* 10 (- (/ t 1s) 1.9)) 0 1)))", "0"),
        ("a wheel that stays behind", TRACED, "0 20", "0"),
    ] {
        let c = ask(wheel, at, lift);
        assert_eq!(c.status, Status::Fails, "{what}: {c:?}");
    }
    // Set off the run by less than the band holds, the wheel is clear still: the proof is of the band, no closer.
    let off = ask(TRACED, "0 (+ Y 0.3)", "0");
    assert!(off.holds_guaranteed(), "{off:?}");
}

/// A band that turns with the wheel may be any shape; one declared in another
/// frame stands for the wheel's only where every turn about the axis leaves it
/// as it is. A band of one sector, fixed beside a turning wheel, is asked as it is.
#[test]
fn a_band_that_is_no_ring_is_not_read_as_one_from_another_frame() {
    let sector = "(contact belt wheel (move (max (band 6.5 7.8 3.5) (neg y)) 30 0 0))";
    let (mut v, plan) = belt_pair(&belted(TRACED, BY_JOINT, sector, 0.));
    let c = check_moving(&mut v, &plan);
    assert!(c.status != Status::Holds || !c.note.is_some_and(|s| s.contains("contact band")), "{c:?}");
    assert_eq!(c.status, Status::Fails, "the belt meets the wheel below y = 0 too: {c:?}");
}

/// Reading a turn or a move out of a shape's coordinates sums numbers as real
/// numbers, never as floats round them (two false clears found in review,
/// 2026-12-14): a z read as z + ((1e16 z - z / 2) - 1e16 z) is half z, a ball
/// stretched to twice its height, where floats make it z; a band read at
/// ((x + 1e18) + 10) - 1e18 sits 10 mm off the wheel, where floats put it on it.
#[test]
fn a_turn_or_a_move_read_from_coordinates_is_not_rounded_into_one() {
    let stretched = r#"(import "std")
        (t-span 0 1s)
        (def a (/ t 1s))
        (body wheel (shape (warp (sphere 1) (+ (* (cos a) x) (* (sin a) y)) (- (* (cos a) y) (* (sin a) x)) (+ z (- (- (* 1e16 z) (* 0.5 z)) (* 1e16 z))))))
        (body ball (shape (sphere 0.2)))
        (assembly root (instance w wheel) (instance b ball (at (move 0 0 1.5))))"#;
    let (mut v, plan) = belt_pair(stretched);
    assert!(v.doc.g.depends_on_t(plan.items[0].shape), "no rotation: the shape is asked as it is written");
    assert_eq!(plan.candidates, [(0, 1)], "the ball is inside the stretched shape's reach");
    let pairs = plan.run(&mut v, None, &|_| None).unwrap();
    let Answer::Moving { check } = &pairs[0].answer else { panic!("moving") };
    assert_ne!(check.status, Status::Holds, "{check:?}");

    let off_axis = r#"(import "std")
        (t-span 0 1s)
        (def a (/ t 1s))
        (body belt (shape (sphere (+ 0.5 (* 0.1 a)))))
        (body wheel (shape (cylinder-z 1 2)))
        (assembly root (instance b belt) (instance w wheel (at) (turn z (* a 90)))
            (contact b w (warp (sphere 2) (- (+ (+ x 1e18) 10) 1e18) y z)))"#;
    let (mut v, plan) = belt_pair(off_axis);
    let c = check_moving(&mut v, &plan);
    // Its bounds through 1e18 are 128 mm wide: no proof either way, and no yes.
    assert_ne!(c.status, Status::Holds, "the band is 10 mm from where they meet: {c:?}");
}

/// Two comoving parts carried by one or two drives — where the first drive is placed by its mount
/// frame with a non-binary translation and the second is placed on the first's output via
/// `(frame-of ...) mount` — are recognized as riding one rigid carrier and proved outright in one
/// static pass, while a real overlap or tiny relative drift still fails or leaves riding.
#[test]
fn comoving_pair_across_two_mounted_drives_is_proved_once_in_carrier() {
    let head = |case_shift: f64, cam_drift: &str| {
        format!(
            r#"(import "std")
            (t-span 0 4s)
            (def p (* 45deg (sin (* 90deg/s t))))
            (def q (* 30deg (sin (* 180deg/s t))))
            (body case-b (shape (move (box 20 12 16) 0 0 -8)) (frame mount (at (rot-x 180) (move 0 0 0))))
            (body shaft-b (shape (move (cylinder-z 3 10) 0 0 5)) (frame output (at (move 0 0 10))))
            (assembly (drive (a 0))
              (instance case case-b)
              (instance output shaft-b (at (move 10.05 0 6.95)) (turn z a))
              (frame mount (frame-of case mount))
              (frame output (frame-of output output)))
            (body yoke (shape (subtract (min (move (box 60 30 4) 0 0 2) (move (box 5 30 40) 27.5 0 20))
                                        (move (box 10 8 10) 27.5 0 25)))
              (frame seat (at (rot-y -90) (move {} 0 25))))
            (body cradle (shape (move (box 20 20 4) 0 0 2)) (frame cam-seat (at (move 0 0 4))))
            (body camera (shape (move (box 12 12 8) 0 0 4)))
            (assembly root
              (instance ps (drive p) (at (move -10.05 0 40)) mount)
              (instance yoke yoke (frame-of ps output))
              (instance ts (drive q) (frame-of yoke seat) mount)
              (instance cradle cradle (frame-of ts output))
              (instance camera camera (frame-of cradle cam-seat) {cam_drift}))"#,
            30.0 + case_shift
        )
    };

    // Nominal flush head: both yoke×ts/case (1 drive) and cradle×camera (2 drives) ride and hold outright.
    let (mut v, plan) = planned(&head(0.0, ""), Some((0.0, 4.0)));
    let plan = plan.unwrap();
    let idx = |a: &str, b: &str| {
        plan.candidates.iter().position(|&(i, j)| (plan.items[i].label == a && plan.items[j].label == b) || (plan.items[i].label == b && plan.items[j].label == a)).unwrap()
    };
    let yc = idx("root/yoke", "root/ts/case");
    let cc = idx("root/cradle", "root/camera");
    assert!(plan.riding[yc], "yoke and ts/case must ride the pan carrier");
    assert!(plan.riding[cc], "cradle and camera must ride the pan+tilt carrier");
    let pairs = plan.run(&mut v, None, &|_| None).unwrap();
    for (name, k) in [("yoke×ts/case", yc), ("cradle×camera", cc)] {
        let Answer::Still { check, .. } = &pairs[k].answer else { panic!("{name} must be proved once as a riding pair") };
        assert!(check.holds_guaranteed(), "{name} must hold outright: {check:?}");
    }

    // Direct motion claim (bypasses interfere's riding path) must also cancel t via exact_moving_frame.
    let (mut claim_v, _) = planned(&format!("{}\n(require clear (disjoint (shape-of root/yoke) (shape-of root/ts/case)))", head(0.0, "")), Some((0.0, 4.0)));
    let claim = claim_v.doc.asserts.iter().find(|a| a.name == "clear").unwrap().claim.clone();
    let res = crate::claims::decide(&mut claim_v, claim, Default::default()).unwrap();
    assert!(res.holds_guaranteed(), "direct disjoint claim across mounted drives must hold outright: {res:?}");

    // Adversarial control 1: real 0.5 mm penetration between yoke and ts/case must FAIL.
    let (mut v_hit, plan_hit) = planned(&head(-0.5, ""), Some((0.0, 4.0)));
    let plan_hit = plan_hit.unwrap();
    let yc_hit = plan_hit.candidates.iter().position(|&(i, j)| plan_hit.items[i].label == "root/yoke" && plan_hit.items[j].label == "root/ts/case").unwrap();
    let pairs_hit = plan_hit.run(&mut v_hit, None, &|_| None).unwrap();
    assert_eq!(pairs_hit[yc_hit].status(), Status::Fails, "penetrating yoke×ts/case must fail");

    // Adversarial control 2: relative motion between cradle and camera must NOT ride, and a clash mid-motion must FAIL.
    let (mut v_drift, plan_drift) = planned(&head(0.0, "(slide z (* -1 (sin (* 180deg/s t))))"), Some((0.0, 4.0)));
    let plan_drift = plan_drift.unwrap();
    let cc_drift = plan_drift.candidates.iter().position(|&(i, j)| plan_drift.items[i].label == "root/cradle" && plan_drift.items[j].label == "root/camera").unwrap();
    assert!(!plan_drift.riding[cc_drift], "camera moving relative to cradle must NOT be treated as riding");
    let pairs_drift = plan_drift.run(&mut v_drift, None, &|_| None).unwrap();
    assert_eq!(pairs_drift[cc_drift].status(), Status::Fails, "drifting camera clashing into cradle must fail");
}

#[test]
fn a_moving_wire_can_leave_its_contact_zone_between_clear_ends() {
    // Both offsets vanish at the two probe values. Only the larger one takes
    // the wire outside its permitted radius in the middle of the motion.
    for (scale, want) in [(0.2, Status::Holds), (4., Status::Fails)] {
        let source = format!(
            r#"(import "std")
            (t-span 0 1s)
            (def u (/ t 1s))
            (def slide (* 10 u))
            (def offset (* {scale} (- u (* u u))))
            (body plug (shape (box 4 4 2)))
            (body lead (shape (rod-z .4 .6 3 (+ slide offset) 0)))
            (assembly root
                (instance socket plug (at (move slide 0 0)))
                (instance wire lead)
                (contact socket wire (rod-z .52 .5 1.1 0 0)))"#
        );
        let (mut v, plan) = planned_to(&source, Some((0., 1.)), Some(0.05));
        let plan = plan.unwrap();
        let check = over_t(&mut v, &plan);
        assert_eq!(plan.run(&mut v, None, &|_| None).unwrap()[0].status(), want);
        assert_eq!(check.status, want, "{check:?}");
        assert_eq!(check.accuracy, Some(0.05));
        let motion = check.motion.as_ref().unwrap();
        assert!(motion.ranged);
        if want == Status::Fails {
            assert!(motion.motion.t.is_some_and(|t| 0. < t && t < 1.), "{check:?}");
        }
    }
}

#[test]
fn cable_routing_lifts_a_ribbon_over_all_three_wires() {
    let source = r##"(import "std")
        (def power (wire-bundle (cable-port (vec -50 0 0) (vec 1 0 0) 5 (vec 0 1 0))
                                (cable-port (vec 50 0 0) (vec -1 0 0) 5 (vec 0 1 0))
                                inf 2.5 .8 .35 8 (vec "#C82D26" "#1E2024" "#1E2024")))
        (def flex (ribbon-cable (cable-port (vec 0 -50 0) (vec 0 1 0) 4 (vec 1 0 0))
                               (cable-port (vec 0 50 0) (vec 0 -1 0) 4 (vec 1 0 0))
                               (cable-shape power) 12 .48 .5 10 "#DFD6C7"))
        (body ffc (shape (cable-shape flex)))
        (for i (range 3) (body wire-$i (shape (nth (cable-shapes power) i))))
        (assembly root (instance ribbon ffc) (for i (range 3) (instance wire-$i wire-$i)))"##;
    for (model, collisions) in [(source.replace("(cable-shape power)", "inf"), 3), (source.to_string(), 0)] {
        let (mut v, plan) = planned(&model, None);
        let plan = plan.unwrap();
        assert!(plan.unbounded_items.is_empty() && plan.unsolved_items.is_empty() && !plan.planning_incomplete);
        let pairs = plan.run(&mut v, None, &|_| None).unwrap();
        assert!(pairs.iter().all(|p| p.status() != Status::Unknown));
        assert_eq!(pairs.iter().filter(|p| p.overlaps()).count(), collisions);
    }
}

#[test]
fn a_folded_ribbon_is_proven_clear_of_what_it_folds_round() {
    // A rib across the first run and a post where the ribbon would fold.
    let source = r##"(import "std")
        (def rib (move (box 4 40 12) 18 0 0))
        (def post (move (box 9 9 4) 40 0 0))
        (def flex (ribbon-cable (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0))
                               (cable-port (vec 40 34 0) (vec 0 -1 0) 4 (vec 1 0 0))
                               (min rib post) 8 .3 .5 3 "#DFD6C7" (folded 1mm)))
        (body rib (shape rib))
        (body post (shape post))
        (body ffc (shape (cable-shape flex)))
        (assembly root (instance rib rib) (instance post post) (instance ribbon ffc))"##;
    for (model, collisions) in [(source.replace("(min rib post) 8", "inf 8"), 2), (source.to_string(), 0)] {
        let (mut v, plan) = planned(&model, None);
        let plan = plan.unwrap();
        assert!(plan.unbounded_items.is_empty() && plan.unsolved_items.is_empty() && !plan.planning_incomplete);
        let pairs = plan.run(&mut v, None, &|_| None).unwrap();
        let flex: Vec<_> = pairs.iter().filter(|p| p.items.iter().any(|i| i == "root/ribbon")).collect();
        assert!(flex.iter().all(|p| p.status() != Status::Unknown), "every pair with the ribbon is decided");
        assert_eq!(flex.iter().filter(|p| p.overlaps()).count(), collisions);
    }
}

#[test]
fn a_bought_cable_bows_its_slack_away_from_a_roof_over_it() {
    // A roof spans the default bow, straight above the run. The slack must
    // go round it, and the proof must clear every wire of it.
    let source = r##"(import "std")
        (def roof (move (box 50 60 30) 50 0 25))
        (def a (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)))
        (def b (cable-port (vec 100 0 0) (vec -1 0 0) 4 (vec 0 1 0)))
        (def loom (wire-bundle a b roof 1.25 .43 .2 10 (vec "#C82D26" "#1E2024" "#F5F2EA") (length 150)))
        (def flex (ribbon-cable a b roof 12 .2 .5 10 "#DFD6C7" (length 150)))
        (body cover (shape roof))
        (body ffc (shape (cable-shape flex)))
        (for i (range 3) (body wire-$i (shape (nth (cable-shapes loom) i))))
        (assembly root (instance cover cover) (instance ribbon ffc) (for i (range 3) (instance wire-$i wire-$i)))"##;
    // Routed as if in open space, the slack bows up through the roof.
    for (model, collisions) in [
        (source.replace("loom (wire-bundle a b roof", "loom (wire-bundle a b inf").replace("flex (ribbon-cable a b roof", "flex (ribbon-cable a b inf"), 4),
        (source.to_string(), 0),
    ] {
        let (mut v, plan) = planned(&model, None);
        let plan = plan.unwrap();
        assert!(plan.unbounded_items.is_empty() && plan.unsolved_items.is_empty() && !plan.planning_incomplete);
        let pairs = plan.run(&mut v, None, &|_| None).unwrap();
        let cover: Vec<_> = pairs.iter().filter(|p| p.items.iter().any(|i| i == "root/cover")).collect();
        assert!(cover.iter().all(|p| p.status() != Status::Unknown), "every pair with the roof is decided");
        assert_eq!(cover.iter().filter(|p| p.overlaps()).count(), collisions);
    }
}

#[test]
fn riding_banded_with_contact_zone_proves_clear_and_catches_penetration_and_carrier_allowance() {
    // Two parts riding on a rotating rigid carrier, with a manufacturing allowance on the pin
    // and a contact zone covering their intentional interface.
    let run_case = |r_nom: f64, tol: f64| {
        let src = format!(
            r#"(import "std")
(t-span 0 2s)
(param r {r_nom})
(body plate (shape (box 20 20 4)))
(body pin (shape (cylinder-z r 12)))
(assembly stage
  (instance p plate)
  (instance b pin)
  (contact p b (box 10 10 4.5)))
(assembly root
  (instance s stage (at (move 15 0 0)) (turn z (* 90deg/s t))))"#
        );
        let (mut v, _) = planned(&src, Some((0.0, 2.0)));
        let k = v.doc.param_index("r").unwrap();
        v.doc.allowances.push((k, tol));
        let (items, target) = (v.doc.items("root").unwrap(), v.doc.target("root"));
        let plan = plan(&mut v, items, target.as_ref(), None, None).unwrap();
        let at_one_moment = plan.ready.len() == 1 && plan.asks.len() == 1;
        let pairs = plan.run(&mut v, None, &|_| None).unwrap();
        (at_one_moment, pairs)
    };

    // Positive control: pin radius 4 +/- 0.05 stays strictly inside the 10x10 contact zone.
    let (at_one_moment, pairs) = run_case(4.0, 0.05);
    assert!(at_one_moment, "a riding pair with an allowance and a zone of its carrier is asked beside the still ones");
    assert_eq!(pairs.len(), 1);
    let Answer::Still { check, .. } = &pairs[0].answer else { panic!("expected carrier-reduced Still answer") };
    assert!(check.holds_guaranteed(), "clear riding banded pair must hold guaranteed: {check:?}");

    // Negative control 1: nominal pin clears the contact zone, but +1.5 mm allowance exceeds
    // x = 5.0 outside the zone — must NEVER be proven clear.
    let (_, pairs_band) = run_case(4.0, 1.5);
    assert_ne!(pairs_band[0].status(), Status::Holds, "allowance-induced overlap outside zone must NOT hold");

    // Negative control 2: 0.2 mm sliver outside the contact zone across the entire allowance band must FAIL.
    let (_, pairs_sl) = run_case(5.3, 0.05);
    assert_eq!(pairs_sl[0].status(), Status::Fails, "sliver overlap outside contact zone must FAIL");
}

#[test]
fn ranged_first_catches_sliver_collision_strictly_between_moments() {
    // A block pulses briefly into a stationary post ONLY in a narrow window around t = 0.531 s,
    // missing t = 0, t = 1, and every 1/16 s uniform sample. `Plan::run` must NEVER falsely
    // prove it clear.
    let src = r#"(import "std")
(t-span 0 1s)
(body post (shape (box 2 2 2)))
(body arm (shape (box 2 2 2)))
(assembly root
  (instance p post (at (move 0 0 0)))
  (instance a arm (at (move (- 2.5 (* 0.8 (exp (neg (square (/ (- (/ t 1s) 0.531) 0.015)))))) 0 0))))"#;
    let (mut v, plan) = planned(src, Some((0.0, 1.0)));
    let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].status(), Status::Fails, "between-moments sliver collision must FAIL, never Holds");
}

#[test]
fn banded_moving_wait_proves_clear_and_catches_allowance_corner_clash() {
    // A moving block sweeps past a stationary toleranced block (exercises WaitMode::Banded).
    let run_case = |gap: f64, tol: f64| {
        let src = format!(
            r#"(import "std")
(t-span 0 1s)
(param w 4)
(body fixed (shape (box w 4 4)))
(body mover (shape (box 4 4 4)))
(assembly root
  (instance a fixed)
  (instance b mover (at (move (- {gap} (* 3 (square (square (- (* 2 (/ t 1s)) 1))))) (* 14 (- (/ t 1s) 0.5)) 0))))"#
        );
        let (mut v, _) = planned(&src, Some((0.0, 1.0)));
        let k = v.doc.param_index("w").unwrap();
        v.doc.allowances.push((k, tol));
        let (items, target) = (v.doc.items("root").unwrap(), v.doc.target("root"));
        let plan = plan(&mut v, items, target.as_ref(), None, None).unwrap();
        plan.run(&mut v, None, &|_| None).unwrap()
    };

    // Positive control: worst-case allowance leaves 0.4 mm clearance across the whole sweep.
    let pairs_ok = run_case(4.6, 0.2);
    assert_eq!(pairs_ok.len(), 1);
    let Answer::Moving { check } = &pairs_ok[0].answer else { panic!("expected Moving answer") };
    assert!(check.holds_guaranteed(), "clear banded moving pair must be proven clear: {check:?}");

    // Negative control 1: nominal gap is clear (+0.1 mm), but upper allowance expands fixed
    // by +0.3 mm (half-width +0.15 mm) causing penetration at t = 0.5 s — must NEVER hold.
    let pairs_corner = run_case(4.1, 0.3);
    assert_eq!(pairs_corner.len(), 1);
    assert_ne!(pairs_corner[0].status(), Status::Holds, "allowance-corner mid-motion overlap must NOT hold");

    // Negative control 2: penetrates across the whole allowance band at t = 0.5 s — must FAIL.
    let pairs_hit = run_case(3.7, 0.1);
    assert_eq!(pairs_hit.len(), 1);
    assert_eq!(pairs_hit[0].status(), Status::Fails, "solid mid-motion overlap must FAIL");
}

#[test]
fn a_zone_that_is_its_parts_own_piece_excuses_that_piece_and_no_other() {
    // The nut's boss sits in the plate's pocket 0.2 mm too tight, and its flange `sunk` into the plate beside it.
    let src = |sunk: f64| {
        format!(
            "(import \"std\")\n(def boss (extrude-z (circle-2d 5.2) -4 0.5))\n(def flange (extrude-z (circle-2d 9) (neg {sunk}) 2))\n(body nut (shape (min boss flange)))\n\
             (body plate (shape (max (box 40 40 20) z (neg (circle-2d 5)))))\n(assembly root (instance n nut) (instance p plate) (contact n p boss))"
        )
    };
    for (sunk, status) in [(0.0, Status::Holds), (0.01, Status::Fails)] {
        let (mut v, plan) = planned_to(&src(sunk), None, Some(1e-3));
        let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
        assert_eq!(pairs[0].status(), status, "{sunk} mm sunk");
    }
}

#[test]
fn a_clash_over_a_range_measures_what_overlaps_where_it_was_found() {
    let src = "(import \"std\")\n(def out (ranged 0 3))\n(body cube (shape (box 2 2 2)))\n(assembly root (instance a cube) (instance b cube (at (move 3.5 0 0))) (instance c cube (at (move out 0 0))))\n";
    let (mut v, plan) = planned(src, None);
    let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
    let hit = pairs.iter().find(|p| p.items == ["root/a", "root/c"]).expect("they meet");
    let Answer::Still { check, volume: Some(volume) } = &hit.answer else { panic!("it overlaps at rest") };
    let claims::Evidence::Empty(p) = &check.evidence else { panic!("{check:?}") };
    let ink_kernel::query::Verdict::Disproven { params, .. } = &p.verdict else { panic!("{p:?}") };
    let shared = 4.0 * (2.0 - params[0].1);
    assert!((volume.estimate - shared).abs() < 0.03 * shared, "{} at {params:?}", volume.estimate);
}

#[test]
fn a_moving_body_checks_its_guard_before_any_pair_is_boxed() {
    let (_, plan) = planned(
        r#"(import "std")
        (t-span 0 1s)
        (body stop (shape (select (estimate-when 0 0 "stop unavailable") (box 3 2 2) (box 2 2 2))))
        (body block (shape (box 2 2 2)))
        (assembly root (instance a stop (at (move (/ t 1s) 0 0))) (instance b block (at (move 8 0 0))))"#,
        Some((0., 1.)),
    );
    let plan = plan.unwrap();
    assert!(matches!(&plan.unsolved_items[..], [(name, e)] if name == "root/a" && e.message.contains("stop unavailable")));
}

#[test]
fn a_guard_reads_the_estimates_it_depends_on_before_boxing_a_part() {
    for (given, x, over) in [("(t-span 0 1s)", "(+ 10 (/ t 1s))", Some((0., 1.))), ("(param u 10 (tol -1 1))", "u", None)] {
        let src = format!(
            r#"(import "std")
            {given}
            (def a (estimate-when 2 1 "a"))
            (def b (estimate-when 2 (> a 0) "b"))
            (body p (shape (box b 2 2)))
            (body q (shape (box 2 2 2)))
            (assembly root (instance p p) (instance q q (at (move {x} 0 0))))"#
        );
        let (mut v, plan) = planned(&src, over);
        let plan = plan.unwrap();
        assert!(plan.unsolved_items.is_empty(), "{:?}", plan.unsolved_items);
        let boxed = plan.boxed_apart;
        let pairs = plan.run(&mut v, None, &|_| None).unwrap();
        assert_eq!(boxed + pairs.iter().filter(|p| p.status() == Status::Holds).count(), 1);
    }
}

#[test]
fn a_wire_carried_on_a_slide_has_an_estimated_box() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (def u (* 20 (/ t 1s)))
        (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body stop (shape (box 2 2 2)))
        (assembly root
          (instance a socket (at (rot-y 90) (move u 0 0)))
          (instance b socket (at (rot-y -90) (move (+ 100 u) 0 0)))
          (instance stop stop (at (move 500 0 0)))
          (wiring loom (wire lead a/p b/p (fep-wire 24) (length 130))))"#;
    let (_, plan) = planned(src, Some((0., 1.)));
    let plan = plan.unwrap();
    assert!(plan.unbounded_items.is_empty(), "{:?}", plan.unbounded_items);
    assert_eq!(plan.boxed_apart - plan.apart, 1, "the lead and the stop are apart only by estimate");
    let lead = plan.items.iter().position(|i| i.label.ends_with("/lead")).unwrap();
    assert!(plan.over[lead].iter().any(|&((a, b), (lo, hi))| a <= 0.5 && b >= 0.5 && lo[0] <= 108. && hi[0] >= 108.), "the last straight crosses x=108 mid-travel");

    // With the plugs moving apart the same cut is too short. The
    // estimate at load must not clear the stop for the whole motion.
    let short = src.replace("move u 0 0", "move 0 0 0").replace("100 u", "100 (* 3 u)");
    let (_, plan) = planned(&short, Some((0., 1.)));
    let plan = plan.unwrap();
    assert_eq!(plan.boxed_apart, plan.apart);
    assert!(plan.unbounded_items.iter().any(|p| p.ends_with("/lead")) || plan.unsolved_items.iter().any(|p| p.0.ends_with("/lead")));
}

/// What cells of space and time show of a design's one pair, what those about the axis it turns by do, and its answer.
fn by_cells(src: &str) -> (posed::Clear, posed::Clear, Status) {
    let (mut v, plan) = planned(src, Some((0.0, 1.0)));
    let plan = plan.unwrap();
    assert_eq!(plan.candidates.len(), 1, "{src}");
    v.known = looks::known(&mut v, &plan.items, &plan.over);
    let mut rigids = looks::Rigids::of(&v, &plan.items);
    let asked = plan.askable(&mut v, &[0], &mut rigids, None).pop().flatten().expect("two boxed parts");
    assert!(asked.posed.is_some(), "not two rigid parts: {src}");
    let over = looks::covered_alone(&asked);
    let about = asked.axis().map_or(posed::Clear::No, |(axis, fields)| {
        let parts = [0, 1].map(|n| {
            let f = ink_core::symmetry::polar(&mut v.doc.g, fields[n], axis.at[n].0, axis.at[n].1);
            Arc::new(ink_core::tape::Tape::new(&v.doc.g, f))
        });
        asked.about(&axis, &parts)
    });
    let pairs = plan.run(&mut v, None, &|_| None).unwrap();
    (over, about, pairs[0].status())
}

/// Parts a hair apart all through a motion are shown so by cells of it, and none that meet are: at one moment, at one
/// angle, or by less than what they are seen apart by at every other.
#[test]
fn cells_of_a_motion_show_parts_a_hair_apart_and_never_a_clash() {
    let turning = |a: &str, b: &str, place: &str| {
        format!(
            "(import \"std\")\n(t-span 0 1s)\n(body a (shape {a}))\n(body b (shape {b}))\n\
             (assembly root (instance a a) (instance b b (at {place}) (turn z (* 360deg/s t))))"
        )
    };
    // A plate with a hole of 5, and a shaft in it.
    let plate = |hole: f64| format!("(subtract (box 30 30 4) (cylinder-z {hole} 10))");
    let keyed = |r: f64| format!("(min (cylinder-z 4.99 12) (move (box 1 0.2 2) {} 0 0))", r - 0.5);
    // Turned about its own axis, which stands beside the hole's.
    let aside = |x: f64| format!("(move {x} 0 0)");
    let still = "(move 0 0 0)";
    for (src, apart) in [
        (turning(&plate(5.0), "(cylinder-z 4.99 12)", still), true),
        (turning(&plate(5.0), "(cylinder-z 5 12)", still), true),
        (turning(&plate(5.0), "(cylinder-z 5.002 12)", still), false),
        // A key that fits all the way round, and one that would not at any angle.
        (turning(&plate(5.0), &keyed(4.997), still), true),
        (turning(&plate(5.0), &keyed(5.004), still), false),
        // A hole with a flat that only the key strikes, once a turn.
        (turning(&format!("(min {} (move (box 1 0.1 2) 5.493 0 0))", plate(5.0)), &keyed(4.996), still), false),
        (turning(&plate(5.0), "(cylinder-z 4.99 12)", &aside(0.006)), true),
        (turning(&plate(5.0), "(cylinder-z 4.99 12)", &aside(0.014)), false),
    ] {
        let (over, about, answer) = by_cells(&src);
        assert_eq!(over.max(about) != posed::Clear::No, apart, "{over:?} {about:?}: {src}");
        assert_eq!(answer == Status::Holds, apart, "{answer:?}: {src}");
    }
}

/// Two motions that go as far at other times are two questions where a shape moves in itself: how one is told is not kept for
/// the other.
#[test]
fn a_shape_that_reads_t_is_asked_by_when_it_is_where_it_is() {
    let key = |ahead: &str| {
        let src = format!(
            "(import \"std\")\n(t-span 0 1s)\n(def p (* 360deg/s t))\n(body a (shape (move (box 2 2 2) 0 (* 10 (sin p)) 0)))\n(body b (shape (box 2 2 2)))\n\
             (assembly root (instance a a) (instance b b (at (move 0 5 0)) (slide y (* 10 (sin (+ p {ahead}))))))"
        );
        let (mut v, plan) = planned(&src, Some((0.0, 1.0)));
        let plan = plan.unwrap();
        v.known = looks::known(&mut v, &plan.items, &plan.over);
        let mut rigids = looks::Rigids::of(&v, &plan.items);
        let asked = plan.askable(&mut v, &[0], &mut rigids, None).pop().flatten().expect("two boxed parts");
        (looks::key(&asked).expect("a key"), plan.run(&mut v, None, &|_| None).unwrap()[0].status())
    };
    let (together, apart) = (key("0"), key("90deg"));
    assert_eq!((together.1, apart.1), (Status::Holds, Status::Fails));
    assert_ne!(together.0, apart.0);
}

/// A part placed by a number known to within an allowance is clear only where it is at every value of that: how fast it turns,
/// how far out it is carried, and which way its axis leans.
#[test]
fn cells_of_a_motion_range_what_places_are_known_to_within() {
    let arm = |out: &str, turn: &str, post: &str| {
        format!(
            "(import \"std\")\n(t-span 0 1s)\n(param off 0)\n(body pin (shape (cylinder-z 1 4)))\n(body post (shape {post}))\n\
             (assembly crank (instance pin pin (at (move {out} 0 0))))\n(assembly root (instance p post) (instance c crank (at) {turn}))"
        )
    };
    let round = "(turn z (* 360deg/s t))";
    let post = "(move (box 1 1 4) 8.6 8.6 0)";
    let leaning = "(import \"std\")\n(t-span 0 1s)\n(param off 0)\n(body rod (shape (cylinder-z 1 20)))\n(body post (shape (move (box 2 2 2) 4.6 0 5)))\n\
        (assembly root (instance p post) (instance r rod (at (rot-y (* 1deg (+ 20 off)))) (turn z (* 360deg/s t))))";
    let wheel = "(import \"std\")\n(t-span 0 1s)\n(param off 0)\n(body wheel (shape (cylinder-z 10 4)))\n(body post (shape (move (box 2 0.2 4) 28 0 0)))\n\
        (assembly crank (instance wheel wheel (at (move (+ 10 off) (+ 10 off) 0))))\n(assembly root (instance p post) (instance c crank (at) (turn z (* 360deg/s t))))";
    for (src, off, clear) in [
        (arm("(+ 10 off)", round, post), 0.0, true),
        (arm("(+ 10 off)", round, post), 0.1, true),
        (arm("(+ 10 off)", round, post), 2.0, false),
        (arm("10", "(turn z (* t (+ 90 off) 1deg/s))", "(move (box 1 1 4) (* 10 (cos 112deg)) (* 10 (sin 112deg)) 0)"), 30.0, false),
        // On its crank's own joint, where the drum it turns in is no drum at every value.
        (wheel.to_string(), 0.0, true),
        (wheel.to_string(), 3.0, false),
        (leaning.to_string(), 0.0, true),
        (leaning.to_string(), 10.0, false),
    ] {
        let (mut v, _) = planned(&src, Some((0.0, 1.0)));
        let k = v.doc.params.iter().position(|p| p.name == "off").unwrap();
        v.doc.allowances.push((k, off));
        let plan = again(&mut v);
        v.known = looks::known(&mut v, &plan.items, &plan.over);
        let mut rigids = looks::Rigids::of(&v, &plan.items);
        let shown = plan.askable(&mut v, &[0], &mut rigids, None).pop().flatten().map_or(posed::Clear::No, |a| looks::covered_alone(&a));
        let answer = plan.run(&mut v, None, &|_| None).unwrap()[0].status();
        assert_eq!((shown != posed::Clear::No && shown != posed::Clear::Spent, answer == Status::Holds), (clear, clear), "{off} {shown:?} {answer:?}: {src}");
    }
}

#[test]
fn a_post_can_stand_anywhere_in_its_strip_but_not_above_it() {
    let src = r#"(import "std")
        (body base (shape (max (box 10 10 2) (tag "estimated: feature post location" (cylinder-z .5 2)))))
        (body pin (shape (sphere .1)))
        (assembly root (instance a base) (instance b pin (at (move 2 0 0))) (instance c pin (at (move 2 0 3))))"#;
    let (mut v, plan) = planned(src, None);
    let plan = plan.unwrap();
    assert_eq!((plan.boxed_apart, plan.apart), (2, 2));
    let pairs = plan.run(&mut v, None, &|_| None).unwrap();
    assert_eq!(pairs.len(), 1);
    assert!(pairs[0].inexact.only_features());
}

#[test]
fn a_known_bore_through_a_post_clears_the_screw_but_the_outer_wall_is_uncertain() {
    let src = r#"(import "std")
        (body post (shape (subtract
          (max (cylinder-z 4 5) (tag "estimated: feature post radius" (cylinder-z 3 5)))
          (cylinder-z 1 6))))
        (body pin (shape (cylinder-z .2 7)))
        (assembly root (instance boss post) (instance screw pin)
          (instance near pin (at (move 3.5 0 0))) (instance edge pin (at (move 4.19 0 0)))
          (instance hit pin (at (move 2 0 0))))"#;
    let (mut v, plan) = planned_to(src, None, Some(0.05));
    let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
    assert_eq!(pairs.len(), 4);
    let pair = |name: &str| pairs.iter().find(|p| p.items.iter().any(|s| s.ends_with(name))).unwrap();
    assert!(matches!(&pair("screw").answer, Answer::Still { check, .. } if check.holds_guaranteed()));
    assert!(!pair("screw").inexact.any());
    assert_eq!(pair("near").status(), Status::Holds);
    assert!(pair("near").inexact.only_features());
    // The pin enters the envelope by 0.01 mm but clears the nominal post by 0.99 mm.
    assert_eq!(pair("edge").status(), Status::Holds);
    assert!(pair("edge").inexact.only_features());
    assert!(matches!(&pair("edge").answer, Answer::Still { check, volume: None } if matches!(check.held, Some(claims::Held::Outright))));
    assert!(pair("hit").overlaps());
    assert!(pair("hit").inexact.only_features());
    let Answer::Still { volume: Some(volume), .. } = &pair("hit").answer else { panic!("expected a measured overlap") };
    let expected = std::f64::consts::PI * 0.2_f64.powi(2) * 5.0;
    assert!((volume.estimate - expected).abs() < 0.03 * expected);
}

#[test]
fn a_cut_with_an_unknown_position_cannot_prove_void_or_metal_in_its_strip() {
    let src = r#"(import "std")
        (body base (shape (subtract (box 10 10 2)
          (max (slab-x -1 1) (tag "estimated: feature drill location" (cylinder-z .5 4))))))
        (body pin (shape (sphere .05)))
        (assembly root (instance plate base) (instance bore pin)
          (instance web pin (at (move .8 0 0))) (instance far pin (at (move 3 0 0))))"#;
    let (mut v, _) = planned(src, None);
    let items = v.doc.items("root").unwrap();
    let [plate, bore, web, far] = std::array::from_fn(|i| v.doc.placed_field(&items[i]));
    for (claim, proven) in [(Claim::Disjoint(plate, bore), false), (Claim::Subset(web, plate), false), (Claim::Subset(far, plate), true)] {
        let answer = claims::check(&mut v, claim, None, Default::default()).unwrap();
        assert_eq!(answer.status, Status::Holds);
        assert_eq!(answer.holds_guaranteed(), proven);
    }
}

#[test]
fn four_drawn_posts_do_not_prove_a_board_fits_the_1591ebk() {
    // Freeze the old base at the board section. The maker's two additional
    // posts leave 88.2 mm between them, less than the board's 100 mm.
    let src = r#"(import "std")
        (def outside (extrude-z (rect-2d 190 111) 0 57))
        (def shell (subtract outside (extrude-z (rect-2d 184 105) 2 62)))
        (def four (warp (extrude-z (circle-2d 4) .2 57) (- (abs x) 90) (- (abs y) 50.5) z))
        (body base (shape (min shell (max outside (tag "estimated: feature lid posts" four)))))
        (body board (shape (extrude-z (rect-2d 164 100) 10 11.6)))
        (body stop (shape (move (box 1 1 1) 99 0 10)))
        (assembly root (instance a base) (instance b board) (instance c stop))"#;
    let (mut v, _) = planned(src, None);
    let items = v.doc.items("root").unwrap();
    let [base, board, stop] = std::array::from_fn(|i| v.doc.placed_field(&items[i]));
    for (part, proven) in [(board, false), (stop, true)] {
        let answer = claims::check(&mut v, Claim::Disjoint(base, part), None, Default::default()).unwrap();
        assert_eq!(answer.status, Status::Holds);
        assert_eq!(answer.holds_guaranteed(), proven);
    }
    let gaps = spacing::keep_apart(&mut v, &items, 1., &|_, _| spacing::Ask::Everywhere, None, None).unwrap();
    assert_eq!((gaps.apart, gaps.near.len()), (2, 1));
}

#[test]
fn only_the_known_floor_can_hold_a_part_next_to_an_estimated_post() {
    let src = r#"(import "std")
        (body case (shape (min (extrude-z (rect-2d 20 20) -1 0)
          (tag "estimated: feature post" (extrude-z (circle-2d 1) 0 6)))))
        (body pin (shape (box 1 1 1)))
        (assembly root (instance a case) (instance b pin (at (move 5 0 .5)))
          (instance c pin (at (move 0 0 6.5))))"#;
    let (mut v, _) = planned(src, None);
    let items = v.doc.items("root").unwrap();
    let found = crate::loose::at_start(&mut v, &items, &[], 1.).unwrap().unwrap();
    assert!(found.loose.is_empty());
    assert_eq!(found.open, ["root/c"]);
}

#[test]
fn a_strip_with_no_known_length_can_still_miss_a_whole_box() {
    let src = r#"(import "std")
        (body base (shape (max (slab-z 0 2) (tag "estimated: feature post" (move (cylinder-z .5 2) 0 0 1)))))
        (body pin (shape (sphere .1)))
        (assembly root (instance a base) (instance b pin (at (move 2 0 1)))
          (instance c pin (at (move 2 0 3))))"#;
    let (_, plan) = planned(src, None);
    let plan = plan.unwrap();
    assert_eq!((plan.boxed_apart, plan.apart), (3, 2));
}

#[test]
fn an_unknown_groove_leaves_only_the_ring_in_it_open_as_the_shaft_turns() {
    // One groove of a turning, sliding shaft has an unknown far edge. A bearing seats on the shaft elsewhere, face to face.
    // A ring sits in the groove, and a stop slides into where an unknown boss may stand only as the motion ends.
    let src = |ring: &str, place: &str| {
        format!(
            r#"(import "std") (t-span 0 1s)
            (def groove (max (ring-2d 4 6) (- 10 z) (tag "estimated: feature groove width" (- z 11))))
            (body shaft (shape (subtract (min (extrude-z (circle-2d 5) 0 30) (move (box 2 2 4) 0 8 28)) groove)))
            (body bearing (shape (extrude-z (ring-2d 5 9) 18 24)))
            (body ring (shape (extrude-z (ring-2d {ring} 9) 10 10.9)))
            (body post (shape (min (box 2 2 2) (max (box 2 2 40) (tag "estimated: feature boss height" (- z 5))))))
            (body stop (shape (box 1 1 1)))
            (assembly drive (instance shaft shaft (at {place}) (turn z (* 360deg (/ t 1s)))))
            (assembly root (instance drive drive) (instance bearing bearing) (instance ring ring)
              (instance post post (at (move 40 0 0)))
              (instance stop stop (at (move (- 60 (* 20 (/ t 1s))) 0 15))))"#
        )
    };
    let status = |src: &str, motion: Option<(f64, f64)>, name: &str| {
        let (mut v, plan) = planned(src, motion);
        let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
        let ends = |s: &String, e: &str| s.rsplit('/').next() == Some(e);
        let (a, b) = name.split_once(' ').unwrap();
        let Some(p) = pairs.iter().find(|p| p.items.iter().any(|s| ends(s, a)) && p.items.iter().any(|s| ends(s, b))) else { return "boxed" };
        let (Answer::Still { check, .. } | Answer::Moving { check }) = &p.answer else { panic!("{name} was not answered") };
        assert_eq!(check.holds_guaranteed(), check.status == Status::Holds && !p.inexact.any(), "{name}");
        match (check.status, p.inexact.any()) {
            (Status::Holds, false) => "proven",
            (Status::Holds, true) => "estimated",
            (Status::Fails, _) => "overlap",
            (Status::Unknown, _) => "unknown",
        }
    };
    let plain = src("4", "(move 0 0 0)");
    for motion in [None, Some((0., 1.))] {
        assert_eq!(status(&plain, motion, "shaft bearing"), "proven", "{motion:?}");
        assert_eq!(status(&plain, motion, "shaft ring"), "estimated", "{motion:?}");
        // A ring that goes past the groove's known root meets metal whatever the width is.
        assert_eq!(status(&src("3.9", "(move 0 0 0)"), motion, "shaft ring"), "overlap", "{motion:?}");
        // Where the shaft itself stands is an estimate, nothing about it is proven.
        let guessed = src("4", r#"(move 0 0 (tag "estimated: feature shaft end" 0.0))"#);
        assert_eq!(status(&guessed, motion, "shaft bearing"), "estimated", "{motion:?}");
    }
    // Turned as it stands, its round seat meets the bearing only to within rounding.
    let turned = src("4", "(rot-z 30)");
    assert_eq!(status(&turned, None, "shaft bearing"), "proven");
    assert_eq!(status(&turned, None, "shaft ring"), "estimated");
    assert_eq!(status(&plain, None, "post stop"), "boxed");
    assert_eq!(status(&plain, Some((0., 1.)), "post stop"), "estimated");
    assert_eq!(status(&plain, Some((0., 0.5)), "post stop"), "boxed");
}

#[test]
fn a_part_and_its_half_turned_copy_each_turned_back_are_both_bounded() {
    // Each is then the other placed.
    let src = r#"(import "std")
        (def s (max (move (box 4 4 4) 10 0 0) (tag "estimated: feature boss" (- z 1))))
        (body a (shape s)) (body b (shape (rotate-z s 180))) (body c (shape (box 4 4 4)))
        (assembly root (instance a a (at (rot-z 180))) (instance b b (at (rot-z 180))) (instance c c (at (move 14 0 0))))"#;
    // And where one of them moves too: it may jump only where the part it places does.
    let moving =
        src.replace("(at (move 14 0 0)))", "(at (move 14 0 0))) (instance d a (at (rot-z (* 360deg (/ t 1s))) (move 0 0 9)))").replace("(assembly", "(t-span 0 1s) (assembly");
    for (src, motion) in [(src, None), (&moving, Some((0., 1.)))] {
        let (mut v, plan) = planned(src, motion);
        let pairs = plan.unwrap().run(&mut v, None, &|_| None).unwrap();
        assert!(pairs.iter().all(|p| p.status() == Status::Holds && !p.inexact.any()));
    }
}

#[test]
fn an_unknown_nested_forty_deep_in_quarter_turned_copies_is_bounded_once() {
    let level = |i: usize| {
        let (below, up) = (i - 1, 5 + 2 * i);
        format!(
            "(body s{i} (shape (shape-of a{below}))) (body n{i} (shape (move (box 2 2 1) 10 1 {up})))
            (assembly a{i} (instance p s{i} (at (rot-z 90))) (instance q s{i} (at (rot-z 270))) (instance n n{i}))"
        )
    };
    let nested: String = (1..=40).map(level).collect();
    let src = format!(
        r#"(import "std") (body s0 (shape (max (move (box 4 4 4) 10 0 0) (tag "estimated: feature boss" (- z 1))))) (assembly a0 (instance s s0))
        {nested} (body post (shape (extrude-z (circle-2d 3) -2 3))) (assembly root (instance s s40) (instance post post))"#
    );
    let (mut v, plan) = planned(&src, None);
    assert!(plan.unwrap().run(&mut v, None, &|_| None).unwrap().iter().all(|p| p.status() == Status::Holds && !p.inexact.any()));
}

/// A wire that hangs in a loop between two sockets that slide apart, with `extra` beside it.
fn loop_with(says: &str, extra: &str, way: &str) -> String {
    format!(
        r#"(import "std") (t-span 0 1s) {says}
        (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body post (shape (box-bounds -3 3 -3 3 -3 3)))
        (body clip (shape (box-bounds -3 3 0.7 4 -3 3)) (hold grip (at) (grip 6)))
        (assembly rig
          (instance a socket (at (rot-y 90)))
          (instance b socket (at (rot-y -90) (move (+ 100 (* 10 (/ t 1s))) 0 0)))
          {extra}
          (wiring loom (wire lead a/p b/p (fep-wire 24) {way})))
        (assembly root (instance rig rig))"#
    )
}

const INSIDE: &str = "(instance post post (at (move 50 0 -8)))";

/// Of the pair of the loop and `part`: whether the load answers it, and its status.
fn told((mut v, plan): (ModelView, Result<Plan, InkError>), part: &str) -> (bool, claims::Status) {
    let plan = plan.unwrap();
    let k = plan
        .facts
        .iter()
        .position(|f| f.items.iter().any(|i| i == "root/rig/loom/lead" || i == "root/rig/loom/lead-2") && f.items.iter().any(|i| i == part))
        .unwrap_or_else(|| panic!("{part} is boxed apart, {:?}: {:?}", v.doc.bodies_not_laid(), plan.facts.iter().map(|f| &f.items).collect::<Vec<_>>()));
    let by_load = plan.followed[k];
    let row = plan.run(&mut v, None, &|_| None).unwrap().swap_remove(k);
    if let Answer::Moving { check } = &row.answer {
        assert_eq!(by_load, check.note.is_some_and(|n| n.contains("as the wire was laid")), "{:?}", check.note);
        assert!(row.inexact.any(), "where it hangs is an estimate");
    }
    (by_load, row.status())
}

#[test]
fn a_loop_is_answered_by_the_proof_it_was_laid_with() {
    let src = loop_with("", INSIDE, "(length 130)");
    assert_eq!(told(planned(&src, Some((0., 1.))), "root/rig/post"), (true, claims::Status::Holds));
    // Over part of that motion it says as much, and over more of it nothing.
    assert!(told(planned(&src, Some((0.2, 0.7))), "root/rig/post").0);
    // Asked with no such proof, the answer is the same.
    let (mut v, _) = planned(&src, Some((0., 1.)));
    v.doc.followed.clear();
    let plan = again(&mut v);
    assert_eq!(told((v, Ok(plan)), "root/rig/post"), (false, claims::Status::Holds));
}

/// The proof is of the part where it stood: moved into the loop's way since, it is asked and found there.
#[test]
fn a_part_pushed_into_the_loop_since_is_asked_and_found_there() {
    let (mut v, _) = planned(&loop_with("", INSIDE, "(length 130)"), Some((0., 1.)));
    let (mut items, target) = (v.doc.items("root").unwrap(), v.doc.target("root"));
    let post = items.iter_mut().find(|i| i.label == "root/rig/post").unwrap();
    let at = post.instance.as_mut().unwrap();
    at.1.t[2] = v.doc.g.constant(-35.);
    let plan = plan(&mut v, items, target.as_ref(), None, None);
    assert_eq!(told((v, plan), "root/rig/post"), (false, claims::Status::Fails));
}

/// Room is cut from what a wire is held in and what it ends in, before it is laid: that proves less than a pair asks.
#[test]
fn a_loop_in_its_own_hold_or_socket_is_asked() {
    let clip = "(instance clip clip (at (rot-y 90) (move 12 0 0)))";
    let held = loop_with("", clip, "clip/grip (stretch 110)");
    assert_eq!(told(planned(&held, Some((0., 1.))), "root/rig/clip"), (false, claims::Status::Holds));
    // A lip across the wire's way, a hair past the grip: near enough for it to be laid, and in it.
    let lip = held.replace("(box-bounds -3 3 0.7 4 -3 3)", "(min (box-bounds -3 3 0.7 4 -3 3) (box-bounds -3 3 0.5 4 3 3.03))");
    let (v, plan) = planned(&lip, Some((0., 1.)));
    assert!(v.doc.followed.len() == 1, "it was laid");
    assert_eq!(told((v, plan), "root/rig/clip"), (false, claims::Status::Fails));
}

#[test]
fn a_loop_laid_at_one_setting_answers_for_no_other() {
    let at = |says: &str| loop_with(says, "(instance post post (at (move 50 0 (- h 8))))", "(length 130)");
    let slider = at("(param h 0 (limits -30 30))");
    assert_eq!(told(planned(&slider, Some((0., 1.))), "root/rig/post"), (true, claims::Status::Holds));
    let answers = |v: &mut ModelView| {
        let plan = again(v);
        plan.followed.iter().any(|&f| f)
    };
    let (mut v, _) = planned(&slider, Some((0., 1.)));
    let k = v.doc.param_index("h").unwrap();
    assert!(answers(&mut v));
    v.ctx.params[k] = -1.;
    assert!(!answers(&mut v), "another setting");
    // Over a range of settings or a tolerance the view itself is refused: the loop was laid at one.
    let (mut v, _) = planned(&slider, Some((0., 1.)));
    assert!(v.set_param_spans(&[(k, (-1., 1.))]).is_err());
    // One that neither the loop nor the part reads takes nothing from the proof.
    let (mut v, _) = planned(&loop_with("(param other 0 (limits -1 1))", INSIDE, "(length 130)"), Some((0., 1.)));
    v.set_param_spans(&[(v.doc.param_index("other").unwrap(), (-1., 1.))]).unwrap();
    assert!(answers(&mut v));
}

/// Loads again from what the last load of the file kept: a changed file is answered from its own proof, or asked.
#[test]
fn a_changed_file_is_not_answered_by_the_proof_of_the_last() {
    static CORE: crate::Registry = crate::Registry::new(&[]);
    let dir = std::env::temp_dir().join(format!("ink-followed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("rig.ink");
    let load = |extra: &str| {
        std::fs::write(&file, loop_with("", extra, "(length 130)")).unwrap();
        let doc = crate::Doc::load_file_in(&CORE, &file, &[]).unwrap();
        let (ctx, _) = doc.ctx_at(&[], 0.).unwrap();
        let mut v = ModelView::new(doc, ctx);
        v.set_motion(Some((0., 1.))).unwrap();
        let plan = again(&mut v);
        (v, Ok(plan))
    };
    let holds = (true, claims::Status::Holds);
    assert_eq!(told(load(INSIDE), "root/rig/post"), holds);
    assert_eq!(told(load(INSIDE), "root/rig/post"), holds, "loaded again as it was");
    // Where the loop hung there is now a part: it was laid anew, round it, and is as clear asked without that proof.
    let low = "(instance post post (at (move 50 0 -35)))";
    assert_eq!(told(load(low), "root/rig/post"), holds);
    let (mut v, _) = load(low);
    v.doc.followed.clear();
    let plan = again(&mut v);
    assert_eq!(told((v, Ok(plan)), "root/rig/post"), (false, claims::Status::Holds));
    assert_eq!(told(load(INSIDE), "root/rig/post"), holds, "and back");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_guided_lead_answers_only_for_whole_parts_it_was_followed_past() {
    let src = r#"(import "std") (t-span 0 1s)
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body post (shape (box-bounds -3 3 -3 3 -3 3)) (frame under (at (move 0 0 -12))))
        (assembly cell
          (instance a plug (at (rot-y 90)))
          (instance slide post (at (move (+ 20 (* 30 (/ t 1s))) 0 -3)))
          (instance m post (at (move 50 0 -8)))
          (instance b plug (at (rot-y -90) (move 100 0 0))))
        (assembly rig (instance cell cell (at (rot-y (* 30deg/s t))))
          (instance fixed post (at (move 45 0 -60)))
          (wiring loom (wire lead cell/a/p cell/b/p (fep-wire 24) cell/m/under (length 115))))
        (assembly root (instance rig rig))"#;
    let plan = |s: &str| planned(s, Some((0., 1.)));
    for name in ["root/rig/cell/m", "root/rig/cell/slide", "root/rig/fixed"] {
        assert_eq!(told(plan(src), name), (true, claims::Status::Holds), "{name}");
    }
    assert!(!told(plan(src), "root/rig/cell/a").0);

    // It starts clear. On the way through the wire the post must stop the proof.
    let crosses = src.replace("45 0 -60", "50 0 (- (* 80 (/ t 1s)) 90)");
    assert_eq!(told(plan(&crosses), "root/rig/fixed"), (false, claims::Status::Unknown));
}

/// A moving wire's place is an estimate, and so is every answer of it: but its box is of the very field that is searched, and
/// is not looked for again.
#[test]
fn a_moving_estimate_is_searched_where_the_plan_boxed_it_and_stays_an_estimate() {
    let src = |post: &str| {
        format!(
            r#"(import "std")
            (t-span 0 1s)
            (body lead (shape (tag "estimated: where it hangs" (move (cylinder-z 1 10) (* 10 (/ t 1s)) 0 0))))
            (body plate (shape (min (subtract (box 40 20 2) (box 30 3 4)) {post})))
            (assembly root (instance lead lead) (instance plate plate))"#
        )
    };
    // Along a slot, and along one with a post in it that the lead meets halfway.
    for (post, status) in [("(move (cylinder-z 1 2) 5 9 0)", Status::Holds), ("(move (cylinder-z 0.2 2) 5 0 0)", Status::Fails)] {
        let (mut v, plan) = planned(&src(post), Some((0., 1.)));
        let plan = plan.unwrap();
        assert_eq!(plan.candidates.len(), 1);
        assert!(plan.facts[0].inexact.any());
        // Nothing takes the box for a proof of an exact part.
        assert!(plan.proven_box(&mut v, 0, None).is_none());
        let Some((_, Judgement::Region(r))) = plan.judge_ahead(&mut v, 0, None) else { panic!("its box is looked for again") };
        assert_eq!((r.lo, r.hi), plan.regions[0]);
        let pairs = plan.run(&mut v, None, &|_| None).unwrap();
        assert_eq!(pairs[0].status(), status);
        let Answer::Moving { check } = &pairs[0].answer else { panic!("moving") };
        assert!(check.inexact.any() && check.accuracy.is_none(), "{check:?}");
    }
}

/// A wire that lies as drawn on a condition is boxed over the motion where that is shown at every moment of it, tightly
/// enough to be apart from what stands well clear, and is not where it is not.
#[test]
fn a_wire_that_lies_on_a_condition_is_boxed_only_where_that_is_shown_all_along() {
    let src = |guard: &str, at: &str| {
        format!(
            r#"(import "std")
            (t-span 0 1s)
            (def u (* 40 (/ t 1s)))
            (def path (- (polyline-distance (vec (vec u 0 0) (vec (+ u 20) 0 10) (vec (+ u 60) 0 0) (vec (+ u 20) 0 10))) 1))
            (body lead (shape (tag "routed-cable" (+ path (estimate-when 0 {guard} "it lies otherwise")))))
            (body block (shape (box 2 2 2)))
            (assembly root (instance lead lead) (instance block block (at (move {at}))))"#
        )
    };
    let boxed = |guard: &str, at: &str| {
        let (v, plan) = planned(&src(guard, at), Some((0., 1.)));
        let plan = plan.unwrap();
        (v, plan)
    };
    let (_, far) = boxed("1", "50 60 0");
    assert!(far.unbounded_items.is_empty(), "{:?}", far.unbounded_items);
    assert_eq!((far.candidates.len(), far.boxed_apart - far.apart), (0, 1), "apart by an estimate alone");
    let lead = far.items.iter().position(|i| i.label.ends_with("/lead")).unwrap();
    // All of it is in its box at each moment: its two ends and its middle.
    for t in [0.0, 0.31, 0.5, 1.0] {
        let (lo, hi) = far.over[lead].iter().filter(|p| p.0.0 <= t && t <= p.0.1).map(|p| p.1).reduce(ink_core::v3::box_union).unwrap();
        let u = 40.0 * t;
        assert!(lo[0] <= u - 1.0 && hi[0] >= u + 61.0 && lo[1] <= -1.0 && hi[1] >= 1.0 && lo[2] <= -1.0 && hi[2] >= 11.0, "{t}: {lo:?} {hi:?}");
        assert!(hi[0] - lo[0] < 110.0 && hi[1] - lo[1] < 45.0);
    }
    // Shown at the pose loaded and not at another: nothing is boxed by it, or told apart.
    let (_, open) = boxed("(- 0.5 (/ t 1s))", "50 60 0");
    assert_eq!(open.boxed_apart, open.apart);
    assert!(!open.unbounded_items.is_empty() || !open.unsolved_items.is_empty());
    // What it meets on the way is still found.
    let (mut v, hit) = boxed("1", "90 0 1");
    assert_eq!(hit.candidates.len(), 1);
    assert_eq!(hit.run(&mut v, None, &|_| None).unwrap()[0].status(), Status::Fails);
}

/// What a wire's condition reads within an allowance has to be shown at every value of it, at each moment too: a box or a
/// search at the numbers written tells nothing of the part built.
#[test]
fn a_wire_on_a_condition_an_allowance_breaks_is_told_clear_of_nothing() {
    for guard in ["(== mount 0)", "(* (== mount 0) (+ 1 (/ t 1s)))", "(- 1 (abs mount))"] {
        // Far off, where boxes tell, and near, where a search does.
        for y in ["60", "2.6", "(+ 2.6 mount)"] {
            let src = format!(
                r#"(import "std")
                (t-span 0 1s)
                (param mount 0)
                (def u (/ t 1s))
                (def path (- (polyline-distance (vec (vec u 0 -20) (vec u 0 19) (vec u 0 20))) 1))
                (body lead (shape (tag "routed-cable" (+ path (estimate-when 0 {guard} "it lies otherwise")))))
                (body block (shape (box 2 2 2)))
                (assembly root (instance lead lead) (instance block block (at (move 0 {y} 0))))"#
            );
            let (mut v, _) = planned(&src, Some((0., 1.)));
            let k = v.doc.param_index("mount").unwrap();
            v.doc.allowances.push((k, 0.25));
            let plan = again(&mut v);
            let within = guard.starts_with("(-");
            assert_eq!(plan.unbounded_items.is_empty(), within, "{guard} {y}");
            assert_eq!(plan.boxed_apart, usize::from(within && y == "60"), "{guard} {y}");
            let shown = |p: &Pair| matches!(&p.answer, Answer::Moving { check } if check.status == Status::Holds && check.motion.as_ref().is_some_and(|m| m.ranged));
            assert!(plan.run(&mut v, None, &|_| None).unwrap().iter().all(|p| shown(p) == within), "{guard} {y}");
        }
    }
}

/// So it is of a wire that stands still, asked over a motion or as it stands.
#[test]
fn a_still_wire_on_a_condition_an_allowance_breaks_is_told_clear_of_nothing() {
    for motion in [None, Some((0., 1.))] {
        for (guard, within) in [("(== mount 0)", false), ("(+ 1 (estimate-when 0 (== mount 0) \"nor does this\"))", false), ("(- 1 (abs mount))", true)] {
            // Apart by boxes, and only by a search.
            for at in ["0 60 0", "1.5 1.5 0"] {
                let src = format!(
                    r#"(import "std")
                    (t-span 0 1s)
                    (param mount 0)
                    (body lead (shape (tag "routed-cable" (+ (cylinder-z 1 40) (estimate-when 0 {guard} "it lies otherwise")))))
                    (body post (shape (cylinder-z 1 2)))
                    (assembly root (instance lead lead) (instance post post (at (move {at}))))"#
                );
                let (mut v, _) = planned(&src, motion);
                let k = v.doc.param_index("mount").unwrap();
                v.doc.allowances.push((k, 0.25));
                let plan = again(&mut v);
                assert_eq!(plan.boxed_apart, usize::from(within && at == "0 60 0"), "{motion:?} {guard} {at}");
                let want = if within { Status::Holds } else { Status::Unknown };
                assert!(plan.run(&mut v, None, &|_| None).unwrap().iter().all(|p| p.status() == want), "{motion:?} {guard} {at}");
            }
        }
    }
}

/// A laid wire is boxed round what is drawn to an allowance beside it, whose own places are ranged; not where an end of it is
/// placed by one.
#[test]
fn a_laid_wire_is_boxed_unless_its_own_end_is_placed_within_an_allowance() {
    for (end, boxed) in [("0", true), ("(warp face 0 0 0)", false)] {
        let src = format!(
            r#"(import "std")
            (t-span 0 1s)
            (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
            (def face (polygon (vec (vec 0 0) (vec 4 0) (vec 1 3))))
            (body stop (shape (extrude-z face -2 2)))
            (assembly root
              (instance a socket (at (rot-y 90) (move {end} 0 0)))
              (instance b socket (at (rot-y -90) (move (+ 100 (/ t 1s)) 0 0)))
              (instance stop stop (at (move 500 0 0)))
              (wiring loom (wire lead a/p b/p (fep-wire 24) (length 130))))"#
        );
        let (v, plan) = planned(&src, Some((0., 1.)));
        let plan = plan.unwrap();
        assert!(!v.doc.allowances.is_empty() && plan.unsolved_items.is_empty(), "{:?}", plan.unsolved_items);
        assert_eq!(!plan.unbounded_items.iter().any(|l| l.ends_with("/lead")), boxed, "{end}: {:?}", plan.unbounded_items);
    }
}

#[test]
fn a_moving_pair_checks_between_samples_even_when_a_condition_reads_time() {
    // The lead passes the post at t = 1/32 s, 4 mm away in x at either sample beside it.
    for (guard, y, want) in [
        ("(+ 1 u)", 0.44, Status::Fails),
        // Each square can vanish, but the two cannot vanish in the same step.
        ("(+ (square u) (square (- 1 u)))", 2.1, Status::Holds),
        ("(- u 0.03125)", 2.1, Status::Unknown),
    ] {
        let src = format!(
            r#"(import "std")
            (t-span 0 1s)
            (def u (/ t 1s))
            (def cx (* 128 u))
            (def path (- (polyline-distance (vec (vec cx 0 -5) (vec cx 0 0) (vec cx 0 5))) 1))
            (body lead (shape (tag "routed-cable" (+ path (estimate-when 0 {guard} "lead not laid")))))
            (body post (shape (cylinder-z 1 2)))
            (assembly root (instance lead lead) (instance post post (at (move 4 {y} 0))))"#
        );
        let (mut v, plan) = planned(&src, Some((0., 1.)));
        let reported = std::sync::Mutex::new(Vec::new());
        let report = |p: &Pair| {
            reported.lock().unwrap().push(p.status());
            None
        };
        let pairs = plan.unwrap().run(&mut v, None, &report).unwrap();
        assert_eq!(reported.into_inner().unwrap(), [want], "one answer in progress for {guard} at {y}");
        let Answer::Moving { check } = &pairs[0].answer else { panic!("moving pair") };
        assert_eq!(check.status, want, "{guard} {y}: {check:?}");
        assert!(check.accuracy.is_none() && check.inexact.any());
        let m = check.motion.as_ref().unwrap();
        match want {
            Status::Fails => assert!(m.motion.t.is_some_and(|t| (128. * t - 4.).hypot(y) < 2.)),
            Status::Holds => assert!(m.ranged),
            Status::Unknown => assert!(m.unsettled().is_some_and(|why| why.contains("lead not laid"))),
        }
    }
}

/// A wire tied down on an arm that swings through most of a turn, and led off it to a plug that stands: beside the arm's wall, a
/// twentieth of a millimetre off, it is asked in the arm's frame, where it hardly moves.
#[test]
fn a_wire_that_rides_an_arm_is_shown_clear_of_it_and_never_where_it_is_not() {
    let src = |wall: &str| {
        format!(
            r#"(import "std") (t-span 0 3s)
            (def swing (* 60 (sin (* 60deg (/ t 1s)))))
            (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
            (body clip (shape (min (box-bounds -3 3 0.68 4 -3 3) {wall})) (hold grip (at) (grip 6)) (frame over (at (move 0 0 12))))
            (assembly arm (instance clip clip) (instance end plug (at (rot-x 180) (move 25 0 50))))
            (assembly rig (instance from plug (at (rot-x 180) (move -20 20 0))) (instance arm arm (at) (turn z swing) (limits -60 60))
              (wiring loom (wire lead from/p arm/end/p (fep-wire 24) (stretch 60) arm/clip/grip arm/clip/over)))
            (assembly root (instance rig rig))"#
        )
    };
    // As much wall as it has already, and a lip a hair past the grip that the wire is in.
    let (plain, lip) = ("(box-bounds -3 3 3 4 -3 3)", "(box-bounds -3 3 0.5 4 3 3.03)");
    let (mut v, first) = planned(&src(plain), Some((0., 3.)));
    let laid = first.unwrap();
    // Drawn anew in the arm's frame it is the wire that is seen from there, at every moment and everywhere.
    let field = |v: &mut ModelView, name: &str| {
        let it = laid.items.iter().find(|i| i.label.ends_with(name)).unwrap();
        v.doc.placed_field(it)
    };
    let (clip, wire) = (field(&mut v, "/clip"), laid.items.iter().filter(|i| i.label.contains("/loom/lead")).map(|i| v.doc.placed_field(i)).collect::<Vec<_>>());
    let wire = wire.into_iter().find(|&f| !v.doc.wires_in(&[f]).is_empty()).unwrap_or_else(|| {
        panic!("no stretch of it moves: {:?} {:?}", v.doc.bodies_not_laid(), v.doc.asserts.iter().filter(|a| a.name.contains("motion")).map(|a| &a.text).collect::<Vec<_>>())
    });
    let arm = v.doc.placement_of(clip).unwrap().at;
    let over = Ctx { t: 1.5, t_span: Some((0., 3.)), ..v.ctx.clone() };
    let back = v.doc.inverse(&arm);
    let seen = v.doc.wire_seen(wire, &back, &over).expect("it is a moving wire");
    let warped = v.doc.warped(wire, &back);
    assert_ne!(seen, warped);
    let (seen, warped) = (ink_core::tape::Tape::new(&v.doc.g, seen), ink_core::tape::Tape::new(&v.doc.g, warped));
    for k in 0..400 {
        let at = Ctx { t: 3. * k as f64 / 399., ..v.ctx.clone() };
        let p = [0.618, 0.414, 0.732].map(|x| 60. * ((k as f64 * x).fract() - 0.5));
        let (a, b) = (ink_core::eval::eval_point(&seen, &at, p), ink_core::eval::eval_point(&warped, &at, p));
        assert!((a - b).abs() < 1e-9, "{p:?} at {}: {a} {b}", at.t);
    }
    // Of each stretch of the wire and the clip: the loop, and what lies still on the arm.
    let of_clip = |mut v: ModelView, plan: Plan| -> Vec<claims::Status> {
        let ks: Vec<usize> =
            (0..plan.facts.len()).filter(|&k| plan.facts[k].items.iter().any(|i| i.ends_with("/clip")) && plan.facts[k].items.iter().any(|i| i.contains("/loom/lead"))).collect();
        assert!(!ks.is_empty() && ks.iter().all(|&k| !plan.followed[k]));
        let rows = plan.run(&mut v, None, &|_| None).unwrap();
        ks.into_iter().map(|k| rows[k].status()).collect()
    };
    assert!(of_clip(v, laid).iter().all(|&s| s == claims::Status::Holds));
    // Its clip pushed up to within a fiftieth of a millimetre of it since, and as far into it: only the one is clear.
    for past in [-0.02, 0.02] {
        let (mut v, _) = planned(&src(plain), Some((0., 3.)));
        let by = 0.68 - v.doc.strung.values().next().unwrap().radius() + past;
        let (mut items, target) = (v.doc.items("root").unwrap(), v.doc.target("root"));
        let clip = items.iter_mut().find(|i| i.label == "root/rig/arm/clip").unwrap().instance.as_mut().unwrap();
        let mut push = v.doc.identity();
        push.t[1] = v.doc.g.constant(-by);
        clip.1 = v.doc.compose(&push, &clip.1);
        let moved = plan(&mut v, items, target.as_ref(), None, None);
        let told = of_clip(v, moved.unwrap());
        assert!(if past < 0. { told.iter().all(|&s| s == claims::Status::Holds) } else { told.contains(&claims::Status::Fails) }, "{past}: {told:?}");
    }
    let (v, plan) = planned(&src(lip), Some((0., 3.)));
    assert!(of_clip(v, plan.unwrap()).contains(&claims::Status::Fails));
}

/// A search tells a moment, and no more: the clash is of the parts as they are drawn, asked there with all they rest on.
#[test]
fn a_moment_to_look_at_is_a_clash_only_where_the_parts_themselves_clash_then() {
    // A lead of radius 1 slides 10 mm past a post of radius 0.2 beside its way.
    let src = |post: &str, more: &str, guard: &str| {
        format!(
            r#"(import "std")
            (t-span 0 1s)
            (param wide 0 (tol -0.05 0.05))
            (body lead (shape (+ (move (cylinder-z 1 10) (* 10 (/ t 1s)) 0 0) (estimate-when 0 {guard} "it lies otherwise"))))
            (body post (shape {post}))
            (assembly root (instance lead lead) (instance post post) {more})"#
        )
    };
    let within = |post: &str, more: &str, guard: &str, t: f64, allowance: f64| {
        let (mut v, _) = planned(&src(post, more, guard), Some((0., 1.)));
        let k = v.doc.param_index("wide").unwrap();
        v.doc.allowances.push((k, allowance));
        let plan = again(&mut v);
        let fields = placed_fields(&mut v, &plan.items, plan.candidates[0]);
        let claim = claims::pair_claim(&mut v.doc.g, fields, plan.zones[0]);
        let before = (v.ctx.t, v.motion);
        let c = motion::clash_at(&mut v, &claim, t, (0., 1.), ClaimOptions { accuracy: Some(1e-3), beside: true, ..Default::default() });
        assert_eq!(before, (v.ctx.t, v.motion));
        if let Some(c) = &c {
            assert!(c.status == Status::Fails && c.inexact.any() && c.accuracy.is_none(), "an estimate still: {c:?}");
            assert_eq!(c.motion.as_ref().and_then(|m| m.motion.t), Some(t));
        }
        c.is_some()
    };
    let at = |post: &str, more: &str, guard: &str, t: f64| within(post, more, guard, t, 0.0);
    let beside = |y: f64| format!("(move (cylinder-z 0.2 2) 5 {y} 0)");
    // A hundredth in, and a hair deeper than the accuracy. No deeper than it, just touching, and barely clear.
    for (y, clash) in [(1.19, true), (1.195, true), (1.1995, false), (1.2, false), (1.2005, false), (1.21, false)] {
        assert_eq!(at(&beside(y), "", "1", 0.5), clash, "{y}");
    }
    // It is not there yet, or past it, or never is.
    for t in [0.2, 0.8, -0.5, 1.5, f64::NAN] {
        assert!(!at(&beside(1.0), "", "1", t), "{t}");
    }
    // Where they may meet by design they do not clash, and past that they do.
    assert!(!at(&beside(1.19), "(contact lead post (move (box 4 4 12) 5 1 0))", "1", 0.5));
    assert!(at(&beside(1.0), "(contact lead post (move (box 4 1.6 12) 5 0 0))", "1", 0.5));
    // Drawn so on a condition: a clash only where that holds.
    let last = |y: f64| format!("(move (cylinder-z 0.2 2) 9 {y} 0)");
    let early = "(max 0 (- 0.7 (/ t 1s)))";
    assert!(at(&beside(1.0), "", early, 0.5) && at(&last(1.0), "", "1", 0.9) && !at(&last(1.0), "", early, 0.9));
    let wide = |y: f64| format!("(move (cylinder-z (+ 0.2 wide) 2) 5 {y} 0)");
    // Asked at the size drawn, that size alone is told of. Within an allowance it is a clash only where it is one at every value.
    for (y, clash) in [(1.1, true), (1.19, true), (1.3, false)] {
        assert_eq!(at(&wide(y), "", "1", 0.5), clash, "{y}");
    }
    for (y, allowance, clash) in [(1.1, 0.05, true), (1.19, 0.005, true), (1.19, 0.05, false), (1.22, 0.05, false), (1.3, 0.05, false)] {
        assert_eq!(within(&wide(y), "", "1", 0.5, allowance), clash, "{y} {allowance}");
    }
}

#[test]
fn a_shared_sweep_keeps_a_brief_crossing_and_the_full_allowance() {
    // The quadratic terms cancel. Their ordinary intervals blur even a short piece
    // of the travel past each post. Only one of the posts is safely out of reach.
    // The followers sweep the same places as the slide with little blur.
    // Both trail by 2.5, but the allowance can bring the loose one into reach.
    let src = r#"(import "std")
        (t-span 0 1s) (param end 0)
        (def u (/ t 1s))
        (def x0 (+ (* 128 u) (* 8192 (- (* u (+ u 1)) (+ u (* u u))))))
        (body pin (shape (sphere 0.1)))
        (body follower (shape (sphere 1)))
        (assembly root
          (instance slide pin (at (move x0 0 0)))
          (instance crosses pin (at (move 42.25 (* 64 (- u 0.330078125)) 0)))
          (instance near pin (at (move (+ 130 end) 0 0)))
          (instance far pin (at (move 128.3 0 0)))
          (instance follows follower (at (move (- (* 128 u) 2.5) 0 0)))
          (instance loose follower (at (move (+ (- (* 128 u) 2.5) end) 0 0))))"#;
    let (mut v, _) = planned(src, Some((0., 1.)));
    v.doc.allowances.push((v.doc.param_index("end").unwrap(), 2.));
    let plan = again(&mut v);
    v.known = looks::known(&mut v, &plan.items, &plan.over);
    let mut rigids = looks::Rigids::of(&v, &plan.items);
    let pairs: Vec<_> = (0..plan.candidates.len()).filter(|&k| plan.candidates[k].0 == 0).collect();
    assert_eq!(pairs.len(), 5);
    assert!(plan.askable(&mut v, &pairs, &mut rigids, None).iter().all(Option::is_some));
    let apart = rigids.by_centres(&mut v, &plan, &pairs);
    assert_eq!(apart, [pairs[2], pairs[3]]);
}
