use crate::common::ROOT;
use std::process::Command;

fn asked(words: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ink")).arg("require").args(words).arg("--plain").current_dir(ROOT).output().unwrap();
    (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap() + &String::from_utf8(out.stderr).unwrap())
}

fn require(file: &str) -> (i32, String) {
    asked(&[&format!("{ROOT}/{file}")])
}

fn require_stdout(path: &str) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ink")).args(["require", path, "--plain"]).output().unwrap();
    (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap())
}

fn line<'a>(text: &'a str, start: &str) -> &'a str {
    text.lines().map(str::trim_start).find(|l| l.starts_with(start)).unwrap_or_else(|| panic!("no line '{start}' in\n{text}"))
}

#[test]
fn a_rated_bar_is_answered_by_its_study() {
    let (code, said) = require("ink-study/tests/data/rated-beam.ink");
    assert_eq!(code, 3, "{said}");
    assert!(line(&said, "strong-and-stiff:").starts_with("strong-and-stiff: NO, estimated"), "{said}");
    assert_eq!(line(&said, "yield on"), "yield on root/bar: NO, estimated  (aluminum-6061: yield 240 MPa)");
    assert_eq!(line(&said, "max-stress on"), "max-stress on root/bar: 304.896 MPa, between 248.468 and 343.041 MPa, estimated  (ink solve --study press)");
    assert_eq!(line(&said, "sag on"), "sag on root/bar: YES, estimated  (the shelf under it: 4 mm away)");
    assert_eq!(line(&said, "max-displacement on"), "max-displacement on root/bar: 2.937 mm, between 2.932 and 2.941 mm, estimated  (ink solve --study press)");
    assert!(said.contains("note: its grid error about 25.94 MPa (three grids converging faster than their elements can: 303 on cells of 1 mm, 296.2 on cells of 2 mm)"), "{said}");
}

#[test]
fn a_rated_arm_is_answered_by_its_motion() {
    let (code, said) = require("ink-effort/tests/data/rated-arm.ink");
    assert_eq!(code, 3, "{said}");
    assert!(line(&said, "motor-ok:").starts_with("motor-ok: NO, estimated"), "{said}");
    assert_eq!(line(&said, "motor-torque on"), "motor-torque on root/j/arm: YES, estimated, at 42 values of t  (arm.ink: (effort-limits -150 150))");
    assert_eq!(line(&said, "the size of peak-torque on"), "the size of peak-torque on root/j/arm: 106.904 N*mm, between 106.904 and 111.18 N*mm, estimated  (ink effort on root)");
    assert!(line(&said, "weak-motor on").starts_with("weak-motor on root/j/arm: NO, estimated"), "{said}");
    let out = Command::new(env!("CARGO_BIN_EXE_ink")).args(["require", &format!("{ROOT}/ink-effort/tests/data/rated-arm.ink")]).current_dir(ROOT).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let bb = &v["requirements"][0]["books_balanced"];
    assert!(bb["forces"].as_u64().unwrap_or(0) > 0 && bb["moments"].as_u64().unwrap_or(0) > 0, "expected books_balanced > 0 in {v}");
}

#[test]
fn two_assemblies_are_each_answered_over_their_own_motion() {
    let (code, said) = require("ink-effort/tests/data/two-arms.ink");
    assert_eq!(code, 3, "{said}");
    assert!(line(&said, "swing-ok:").starts_with("swing-ok: NO, estimated") && line(&said, "raised-ok:").starts_with("raised-ok: YES, estimated"), "{said}");
    assert!(line(&said, "weak-motor on swing/j/arm").starts_with("weak-motor on swing/j/arm: NO, estimated"), "{said}");
    assert!(line(&said, "weak-motor on raised/j/arm").starts_with("weak-motor on raised/j/arm: YES, estimated"), "{said}");
    assert!(said.contains("the size of peak-torque on swing/j/arm: 106.904 N*mm, between 106.904 and 111.18 N*mm, estimated  (ink effort on swing)"), "{said}");
    assert!(said.contains("the size of peak-torque on raised/j/arm: 26.18 N*mm, between 26.18 and 27.228 N*mm, estimated  (ink effort on raised)"), "{said}");
}

#[test]
fn what_a_design_states_is_held_beside_the_solvers_and_one_that_asks_nothing_says_nothing() {
    let beam = std::fs::read_to_string(format!("{ROOT}/ink-study/tests/data/rated-beam.ink")).unwrap();
    let dir = env!("CARGO_TARGET_TMPDIR");
    std::fs::copy(format!("{ROOT}/ink-study/tests/data/rated-beam.json"), format!("{dir}/rated-beam.json")).unwrap();
    let stated = beam.replace("(instance bar bar (at))", "(instance bar bar (at) (fact max-stress 200MPa) (fact max-displacement 3.5mm))");
    assert_ne!(stated, beam);
    let stated_path = format!("{dir}/require-stated.ink");
    std::fs::write(&stated_path, stated).unwrap();
    let (code, said) = require_stdout(&stated_path);
    assert!(code == 3 && line(&said, "strong-and-stiff:").starts_with("strong-and-stiff: not settled: sources disagree"), "{said}");
    assert!(said.contains("require-stated.ink:21: 200 MPa\n") && said.contains("note: ink solve --study press: 304.896 MPa, between 248.468 and 343.041 MPa\n"), "{said}");
    assert!(line(&said, "sag on root/bar:").starts_with("sag on root/bar: YES"), "{said}");
    let asks_nothing: String = beam.lines().filter(|l| !l.starts_with("(require ")).map(|l| format!("{l}\n")).collect();
    assert_ne!(asks_nothing.len(), beam.len());
    let nothing_path = format!("{dir}/require-nothing.ink");
    std::fs::write(&nothing_path, asks_nothing).unwrap();
    assert_eq!(require_stdout(&nothing_path), (0, String::new()));
}

#[test]
fn claims_are_answered_with_how_much_they_cover() {
    let asserts = |file: &str| require_stdout(&format!("{ROOT}/{file}"));
    let (code, said) = asserts("examples/beam.ink");
    assert_eq!(code, 3, "{said}");
    assert!(line(&said, "stiff-enough:").starts_with("stiff-enough: YES, estimated  (") && line(&said, "stiff-enough:").ends_with("beam.ink:24)"), "{said}");
    assert!(line(&said, "strong-enough:").starts_with("strong-enough: NO, estimated  ("), "{said}");
    assert!(said.contains("\n  note: (max-displacement press < 4)\n") && said.contains("\n  with: value 2.937, grid error 0.004\n"), "{said}");
    let (code, said) = asserts("examples/arm.ink");
    assert!(code == 0 && line(&said, "effort-limits:root/j/arm:").starts_with("effort-limits:root/j/arm: YES, estimated, at 42 values of t  ("), "{said}");
    assert!(line(&said, "effort-limits:root/j/arm:").contains("friction of these"), "{said}");
    assert_eq!(require("examples/arm.ink"), (0, said));
    let (_, said) = asserts("ink-effort/tests/data/rated-arm.ink");
    assert!(
        said.starts_with("PLACEMENT")
            && line(&said, "motor-ok:").starts_with("motor-ok: NO, estimated")
            && line(&said, "effort-limits:root/j/arm:").starts_with("effort-limits:root/j/arm: YES, estimated, at 42 values of t"),
        "{said}"
    );
}

#[test]
fn what_an_outside_read_found() {
    let (_, said) = asked(&["ink-effort/tests/data/rated-arm.ink", "--t-span", "0:0.1"]);
    let top = line(&said, "motor-torque on");
    assert!(top.starts_with("motor-torque on root/j/arm: YES, estimated, at ") && !top.contains("at 42 values of t"), "{said}");
    let (code, said) = asked(&["ink-effort/tests/data/rated-arm.ink", "--t", "0.5"]);
    assert!(code == 1 && said.starts_with("ink require answers a requirement of ratings over the file's (t-span) or --t-span A:B, not at one moment"), "{said}");
    let (code, said) = asked(&["ink-study/tests/data/two-loads.ink"]);
    assert!(code == 3 && line(&said, "yield on").starts_with("yield on root/bar: not settled: the band reaches across the limit"), "{said}");
    assert!(line(&said, "max-stress on").starts_with("max-stress on root/bar: 304.896 MPa, between 248.468 and 343.041 MPa, estimated  (ink solve --study press)"), "{said}");
    assert!(line(&said, "sag on").starts_with("sag on root/bar: YES, estimated"), "{said}");
    let (code, said) = asked(&["ink-effort/tests/data/speed-crossed.ink"]);
    assert!(code == 3 && line(&said, "free-speed on").starts_with("free-speed on root/j/arm: NO, estimated, at "), "{said}");
    let (_, said) = asked(&["ink-effort/tests/data/frame-torque.ink"]);
    assert!(line(&said, "bad-frame on").starts_with("bad-frame on root/j/arm: not available: nothing states it or offers it"), "{said}");
    assert!(line(&said, "cross-axis on").starts_with("cross-axis on root/j/arm: YES, estimated"), "{said}");
    let (code, said) = asked(&["ink-effort/tests/data/speed-notch.ink"]);
    assert!(code == 3 && line(&said, "pull-out on").starts_with("pull-out on root/j/arm: not settled: the band reaches across the limit"), "{said}");
    assert!(line(&said, "speed on").contains(" deg/s, between ") && said.contains("note: its band reaches to its speed at the moments before and after"), "{said}");
}

#[test]
fn an_unknown_is_of_the_kind_its_solver_says() {
    let dir = env!("CARGO_TARGET_TMPDIR");
    let said = |name: &str, src: &str| {
        let path = format!("{dir}/{name}");
        std::fs::write(&path, src).unwrap();
        require_stdout(&path)
    };
    let arm = std::fs::read_to_string(format!("{ROOT}/examples/arm.ink")).unwrap();
    let weightless = arm.replace(" (attr material \"aluminum-6061\")", "");
    assert_ne!(weightless, arm);
    let (code, text) = said("kind-no-mass.ink", &weightless);
    assert!(code == 3 && line(&text, "effort-limits:root/j/arm:").starts_with("effort-limits:root/j/arm: not settled: the design lacks something  ("), "{text}");
    assert!(text.contains("note: these moving bodies have no mass: arm"), "{text}");
    let lift = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body rotor (shape (cylinder-z 3 10)) (attr density 7.8g/cm3))
        (body (blk (h 0)) (shape (move (box 50 50 50) 100 0 (+ 25 h))) (attr density 7.85g/cm3))
        (assembly (lift (z 0)) (instance r rotor (at) (turn z (* 45 z)) (effort-limits -1N*mm 1N*mm)) (instance b (blk z)))
        (assembly root (instance l (lift (* 50 (/ t 1s) (/ t 1s)))))"#;
    let (code, text) = said("kind-left-out.ink", lift);
    assert!(code == 3 && line(&text, "effort-limits:root/l/r:").starts_with("effort-limits:root/l/r: not available: outside what its source covers  ("), "{text}");
    assert!(text.contains("note: its effort leaves out bodies whose shape moves with what moves it"), "{text}");
}

#[test]
fn a_torque_on_a_frame_across_the_joint_is_not_the_joints() {
    let (_, said) = asked(&["ink-effort/tests/data/frame-torque.ink"]);
    assert!(!line(&said, "cross-axis on").starts_with("cross-axis on root/j/arm: NO"), "{said}");
}

#[test]
fn a_part_bolted_to_a_belted_carriage_has_its_own_load() {
    let dir = env!("CARGO_TARGET_TMPDIR");
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(body drum (shape (cylinder-z 10 10)) (attr density 2.7g/cm3))
(body cart (shape (box 40 40 20)) (attr mass 200g))
(body block (shape (move (box 30 30 30) 0 0 25)) (attr mass 200g))
(assembly (rig (angle 0))
  (instance m drum (at) (turn z angle) (effort-limits -1000N*mm 1000N*mm))
  (instance c cart (at (move 100 10 0)) (slide x (* 10mm (/ angle 1rad))))
  (instance s block (frame-of c))
  (relate m c (belt-span (vec (vec 0 10 0) (vec (+ 100 (* 10 (/ angle 1rad))) 10 0)) 10N 0.95)))
(assembly root (instance r (rig (* 1rad/s t))))
(require seat (value (abs (nth (reaction root/r/s) 2)) < 2N))
"#;
    let path = format!("{dir}/bolted.ink");
    std::fs::write(&path, src).unwrap();
    let (_, said) = asked(&[&path]);
    assert!(line(&said, "seat:").starts_with("seat: YES"), "{said}");
    assert!(said.contains("value 1.962"), "{said}");
}

#[test]
fn a_held_loop_weighs_on_its_motor_however_true_its_carriage_runs() {
    // A 172.8 g carriage hung on a belt's or a chain's run, square with it and 3 um out of line over 190 mm: the path from
    // clamp to clamp then changes by nothing to speak of as it goes, and the loop, as much of it either side, weighs on neither.
    let dir = env!("CARGO_TARGET_TMPDIR");
    let wheel = |teeth: &str| format!("(shape (subtract (extrude-z {teeth} -1.397 1.397) (cylinder-z 2.5 10))) (attr density 2.7g/cm3)");
    for (name, r, teeth, member, stations) in [
        ("chain", "(sync-pitch-r 6.35 16)", "(roller-sprocket-2d ANSI-25 16)", "(chain ANSI-25)", "(sprocket motor 16) (sprocket far 16) (clamp car (vec 0 0 0)) (links 76)"),
        (
            "belt",
            "(sync-pitch-r 2 20)",
            "(gt-pulley-teeth-2d 20 2 0)",
            "(timing-belt gt2-2mm 2.5)",
            "(pulley motor 20) (pulley far 20) (clamp car (vec 0 0 0)) (teeth 210) (fit 2) (attr density 1.31g/cm3)",
        ),
    ] {
        for out in ["0", "0.003"] {
            let at = if name == "chain" { "(roller-chain-r 6.35 16)" } else { r };
            let src = format!(
                "(import \"std\") (gravity 0 -9.81m/s2 0)\n(def r {r})\n(body wheel {})\n(body block (shape (box 40 40 40)) (attr density 2.7g/cm3))\n\
                 (assembly (lift (up 0))\n  (instance motor wheel (at (rot-z 90)) (turn z (* (/ 180 pi) (/ up r))) (effort-limits -1N*m 1N*m))\n  \
                 (instance far wheel (at (rot-z 90) (move {out} 190.5 0)))\n  (instance car block (at (move {at} 63.5 0)) (slide y up))\n  \
                 (drive loop {member} {stations}))\n(assembly root (instance l (lift 0)))\n",
                wheel(teeth)
            );
            let path = format!("{dir}/held-{name}-{out}.ink");
            std::fs::write(&path, src).unwrap();
            let (_, said) = asked(&[&path]);
            let l = line(&said, "effort-limits:root/l/motor:");
            assert!(l.starts_with("effort-limits:root/l/motor: YES") && !said.contains("leaves out"), "{name} {out}: {said}");
            assert!(l.contains("no holding friction at rest") && l.contains("root/l/car"), "{l}");
        }
    }
}

/// A number with no result, chosen by or standing in what a solve works from, leaves no yes of what it works out; one that
/// is nowhere in what is solved takes none away.
#[test]
fn nothing_worked_out_is_proven_of_a_number_with_no_result() {
    let dir = format!("{}/no-result-solved", env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&dir).unwrap();
    let verdicts = |name: &str, text: &str| -> Vec<(String, String)> {
        let path = format!("{dir}/{name}.ink");
        std::fs::write(&path, format!("(param none 0)\n{text}")).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_ink")).args(["require", &path]).output().unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{name}: {}", String::from_utf8_lossy(&out.stderr)));
        v["requirements"].as_array().unwrap().iter().map(|r| (r["name"].as_str().unwrap().to_string(), r["verdict"].as_str().unwrap().to_string())).collect()
    };
    const RIG: &str = "(import \"std\")\n(gravity 0m/s2 0m/s2 -9.81m/s2)\n(t-span 0 1s)
        (body base (shape (box 10 10 10)) (attr density 1g/cm3))
        (body car (shape (move (box 10 10 10) 0 0 20)) (attr mass MASS))
        (assembly (rig (q 0)) (instance base base) (instance s car (at) (slide z q) (effort-limits -1N 1N)))
        (assembly root (instance r (rig (* SPEED (/ t 1s)))))
        (require rms (value (effort-rms root/r/s) < 51N))
        (require react (value (nth (reaction root/r/base (at)) 2) < 52N))\n";
    let rig = |mass: &str, speed: &str, more: &str| RIG.replace("MASS", mass).replace("SPEED", speed) + more;
    let (chosen, raw) = ("(if (/ none none) 2 1)", "(+ 1 (/ none none))");
    for (name, model) in [
        ("mass-chosen", rig(&format!("(* 1g {chosen})"), "2", "")),
        ("mass", rig(&format!("(* 1g {raw})"), "2", "")),
        ("speed-chosen", rig("1g", chosen, "")),
        ("speed", rig("1g", raw, "")),
    ] {
        let said = verdicts(name, &model);
        assert!(said.len() == 3 && said.iter().all(|v| v.1 == "not available"), "{name}: {said:?}");
    }
    // A load with no value for half the span, or for all of it, is none: the solve would read it as 0.
    let pushed = |force: &str| rig("1g", "2", "").replace("(effort-limits -1N 1N)))", &format!("(effort-limits -1N 1N)) (load push s (force 0 0 (* 1N {force}))))"));
    for (name, force, want) in
        [("never", "(sqrt (- -1 (/ t 1s)))", "not available"), ("half", "(sqrt (- 0.5 (/ t 1s)))", "not available"), ("always", "(sqrt (- 1.5 (/ t 1s)))", "yes")]
    {
        let said = verdicts(name, &pushed(force));
        assert!(said.iter().filter(|v| !v.0.starts_with("effort-limits")).all(|v| v.1 == want), "{name}: {said:?}");
    }
    let said = verdicts("plain", &rig("1g", "2", &format!("(def unused {raw})")));
    assert!(said.len() == 3 && said.iter().all(|v| v.1 == "yes"), "{said:?}");
    let example = |file: &str, from: &str, to: &str| {
        let text = std::fs::read_to_string(format!("{ROOT}/examples/{file}")).unwrap();
        assert!(text.contains(from));
        text.replace(from, to).replace("(read-json \"", &format!("(read-json \"{ROOT}/examples/"))
    };
    for number in [chosen, raw] {
        let heat = verdicts("heat", &example("two-materials-heat.ink", "(power 2W)", &format!("(power (* 2W {number}))")));
        assert!(heat.iter().all(|v| v.1 == "not available"), "{number}: {heat:?}");
        let loads = verdicts("loads", &example("slider-loads.ink", "(attr mass 1500g)", &format!("(attr mass (* 1500g {number}))")));
        assert!(loads.iter().any(|v| v.0 == "pan-bearings") && loads.iter().all(|v| v.1 != "yes" || v.0 == "camera-over-thrust"), "{number}: {loads:?}");
    }
    // A rating stated of a part rests on that part, not on what stands beside it; a load worked out rests on both.
    std::fs::write(format!("{dir}/rated.json"), r#"{"push":{"ordered":[{"read":"radial-load","on":"shaft"},{"number":100,"unit":"N"}],"from":"a test"}}"#).unwrap();
    const RATED: &str = "(import \"std\")
        (body rated (shape (box 10 10 10)) (attr ratings (read-json \"rated.json\")) (frame shaft (at)))
        (body cube (shape (box 10 10 10)))
        (assembly root (instance a rated (fact radial-load shaft (* 50N OWN))) (instance b cube (at (move (* 30 BESIDE) 0 0))))
        (require ok (within-ratings root/a))\n";
    for (name, own, beside, more, want) in [
        ("beside", "1", raw, "", "yes"),
        ("beside-chosen", "1", chosen, "", "not available"),
        ("beside-weighed", "1", raw, "(gravity 0 0 -9.81m/s2)", "not available"),
        ("its-own-chosen", chosen, "1", "", "not available"),
    ] {
        let said = verdicts(name, &(RATED.replace("OWN", own).replace("BESIDE", beside) + more));
        assert!(said.len() == 1 && said[0].1 == want, "{name}: {said:?}");
    }
    // A choice in a formula of a rating, read only when the rating is asked.
    let formula = |k: &str| {
        RATED
            .replace("OWN", "1")
            .replace("BESIDE", "1")
            .replace("(read-json \"rated.json\"))", &format!("(read-json \"eq.json\")) (attr derives (vec (vec \"eq\" (lambda (radial-load) (* radial-load {k})) 1N)))"))
            .replace("radial-load shaft", "radial-load")
    };
    std::fs::write(format!("{dir}/eq.json"), r#"{"push":{"ordered":[{"read":"eq"},{"number":100,"unit":"N"}],"from":"a test"}}"#).unwrap();
    for (name, k, want) in [("formula", "1", "yes"), ("formula-raw", raw, "not available"), ("formula-chosen", chosen, "not available")] {
        let said = verdicts(name, &formula(k));
        assert!(said.len() == 1 && said[0].1 == want, "{name}: {said:?}");
    }
    // Whether a solver was read for one rating says nothing of the next: the same answers in either order.
    std::fs::write(format!("{dir}/speed.json"), r#"{"spin":{"ordered":[{"read":"speed"},{"number":720,"unit":"deg/s"}],"from":"a test"}}"#).unwrap();
    let two = |asks: [&str; 2]| {
        let mut said = verdicts(
            asks[0],
            &format!(
                "(import \"std\")\n(t-span 0 1s)
            (body wheel (shape (cylinder-z 10 5)) (attr mass 10g) (attr ratings (read-json \"speed.json\")))
            (body base (shape (box 5 5 5)) (attr mass 10g))
            (body rated (shape (box 5 5 5)) (attr ratings (read-json \"rated.json\")) (frame shaft (at)))
            (assembly (rig (q 0deg)) (instance b base) (instance w wheel (at) (turn z q)))
            (assembly root (instance o rated (at (move 50 0 0)) (fact radial-load shaft 50N)) (instance r (rig (* 360deg {raw} (/ t 1s)))))
            (require {0} (within-ratings root/{0}))\n(require {1} (within-ratings root/{1}))",
                asks[0], asks[1]
            )
            .replace("(require r ", "(require r-w ")
            .replace("root/r)", "root/r/w)"),
        );
        said.sort();
        said
    };
    let want = [("o".to_string(), "yes".to_string()), ("r-w".to_string(), "not available".to_string())];
    assert_eq!((two(["o", "r"]).as_slice(), two(["r", "o"]).as_slice()), (&want[..], &want[..]));
}

fn effort_under_load(load: &str) -> serde_json::Value {
    let s = crate::common::Scratch::new("reads-none");
    let path = s.model(
        "load.ink",
        &format!(
            r#"(import "std") (param none 0) (gravity 0m/s2 0m/s2 -9.81m/s2) (t-span 0 1s)
            (body base (shape (box 10 10 10)) (attr mass 10g))
            (body car (shape (move (box 10 10 10) 0 0 20)) (attr mass 5g))
            (assembly (rig (q 0)) (instance base base) (instance s car (at) (slide z q) (actuator)) (load push s (force 0 0 (* -1N {load}))))
            (assembly root (instance r (rig (* 2 (/ t 1s)))))
            (require c (value (effort-rms root/r/s) < 9N))"#
        ),
    );
    s.ink(["require", &path]).ok()["requirements"][0].take()
}

#[test]
fn a_number_a_solve_cannot_read_is_not_its_0() {
    // The same 50 N, with and without an overflowing factor. Both used to leave only gravity.
    let lost = "(* 50 (* (exp (- none 800)) (exp (- 800 none))))";
    let e = "(exp (- none 800))";
    let grow = |x: &str| format!("(* 50 (* (* {x} (exp (- 400 none))) (exp (- 400 none))))");
    let split = grow(e);
    // exp(-745) rounds up to a nonzero subnormal. The true 7 N clears the limit, the rounded load does not.
    let subnormal = "(* 7 (* (* (exp (- none 745)) (exp (- 445 none))) (exp (- 300 none))))";
    let gap = "(+ 1 (* 1e-3 (sqrt (- (abs (- (/ t 1s) 0.50001)) 0.0001))))";
    for (load, why) in [
        (lost, "zero times infinity"),
        (&split, "underflow"),
        (&grow(&format!("(+ {e} {e})")), "underflow"),
        (&grow(&format!("(max {e} 0)")), "underflow"),
        (&grow("(/ 1 (exp (- 800 none)))"), "overflow"),
        (&format!("(select (neg {e}) 50 1)"), "underflow"),
        (&format!("(select (neg {e}) {split} 0)"), "underflow"),
        (&grow(&format!("(select (- (/ t 1s) 0.5) {e} 0)")), "underflow"),
        (&format!("(select (neg {e}) (* 50 (/ t 1s)) 0)"), "underflow"),
        (&format!("(* 50 (/ (atan2 {e} {e}) 1rad))"), "underflow"),
        (&format!("(* 50 (/ (atan2 0 (neg {e})) 1rad))"), "underflow"),
        (&format!("(* 3 (/ (- 3rad (atan2 (neg {e}) -1)) 1rad))"), "underflow"),
        (&format!("(* 50 (pow (neg {e}) 0.5))"), "underflow"),
        (&format!("(pow (- none 1) {e})"), "underflow"),
        (subnormal, "underflow"),
        (gap, "sqrt of a negative"),
        (&format!("(select (- (/ t 1s) 0.2) {split} 1)"), "underflow"),
        (&format!("(+ (exp (- (/ t 1s) 800)) {})", gap.replace("0.50001", "0.61123").replace("0.0001", "1e-10")), "sqrt of a negative"),
    ] {
        let row = effort_under_load(load);
        assert_eq!(row["verdict"], "not available", "{load}: {row}");
        assert!(row["unavailable"].as_str().unwrap().contains(why), "{load}: {row}");
    }
    for load in [
        "(* 50 (exp (- none 800)))",
        &format!("(* {e} (exp (- 200 none)))"),
        &grow(&format!("(- (+ (* 2 {e}) {e}) (* 3 {e}))")),
        &grow(&format!("(* {e} (- (+ (+ none 0.1) 0.2) 0.3))")),
        &format!("(pow (neg {e}) 2)"),
        &format!("(/ (atan2 0 {e}) 1rad)"),
        &format!("(select (neg {e}) (+ none 1) 1)"),
        &format!("(select none {lost} 1)"),
        "(sqrt (square (- (/ t 1s) 0.5)))",
    ] {
        assert_eq!(effort_under_load(load)["verdict"], "yes", "{load}");
    }
    assert_eq!(effort_under_load("(* 50 (* (exp (- none 200)) (exp (- 200 none))))")["verdict"], "no");
}

#[test]
#[ignore]
fn an_undefined_load_can_fall_before_the_first_probe() {
    let row = effort_under_load("(+ 1 (* 1e-3 (sqrt (- (abs (- (/ t 1s) 1e-50)) 1e-52))))");
    assert_ne!(row["verdict"], "yes", "{row}");
}

/// A moving tool meets a guard that stands still: told in half a second, and once in 70. The limit is far above the one
/// and well below the other. It stands here and not with the kernel's, as the arm says how its servos drive its joints.
#[test]
fn a_tool_that_meets_a_guard_is_told_so_in_seconds() {
    let check = |model: &str| {
        let checks = crate::common::ink(["require", model, "--name", "tool-clears-guard", "--timeout", "30"]);
        assert_eq!((&checks["verdict"], &checks["requirements"][0]["t"]), (&serde_json::json!("failed"), &serde_json::json!(4.5)), "{}", crate::common::pretty(&checks));
    };
    let s = crate::common::Scratch::new("tool-clears-guard");
    let model = s.model(
        "guard.ink",
        r#"(import "std")
(t-span 0 12s)
(body tool (shape (box 8 12 6)))
(body bearing (shape (extrude-z (ring-2d 2 5) -2 2)))
(body guard (shape (box 4 20 10)))
(def travel (* 10mm/s t))
(assembly root
  (instance tool tool (at (move 0 0 5)) (slide x travel))
  (instance bearing bearing (at) (slide x travel))
  (instance guard guard (at (move 45 0 0))))
(require tool-clears-guard (disjoint (min (shape-of root/tool) (shape-of root/bearing)) (shape-of root/guard)))"#,
    );
    check(&model);

    // The public checkout includes the catalog crates. Only the full checkout ships the assemblies.
    let assemblies = format!("{ROOT}/../catalog/assemblies");
    if std::fs::exists(&assemblies).unwrap() {
        check(&format!("{assemblies}/robot-arm/pick-and-place-guard.ink"));
    }
}

#[test]
fn lowering_without_screw_efficiency_cannot_settle_motor_torque() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    let file = dir.join("lowering.ink");
    std::fs::write(
        dir.join("lowering.json"),
        r#"{
      "at-speed":{"ordered":[{"read":"torque"},{"number":167,"unit":"N*mm"}],"sizes":true,"from":"test motor"},
      "peak":{"ordered":[{"read":"peak-torque"},{"number":167,"unit":"N*mm"}],"sizes":true,"from":"test motor"}
    }"#,
    )
    .unwrap();
    // At 8 mm per turn a 90 N load gives 114.59 N mm without friction.
    // At 25% efficiency the motor has to push down with twice that torque.
    let brake = "(load hinder root/z/motor (torque 0 0 120N*mm))";
    let counter = "(instance more more (at (move 0 0 -160)) (slide z (* (/ angle 360deg) -8mm))) (relate motor more (lead-screw -8 1))";
    for (kg, efficiency, rpm, extra, answer) in [
        (9, "", -60, "", "not settled"),
        (9, "", 60, "", "YES"),
        (16, "", -60, "", "not settled"),
        (9, "0.25", -60, "", "NO"),
        (16, "0.8", -60, "", "YES"),
        // The screw still drives the rotor when the rotor has its own opposing load.
        (9, "", -60, brake, "not settled"),
        (9, "0.25", -60, brake, "NO"),
        (9, "", -60, counter, "not settled"),
        (9, "0.25", -60, counter, "NO"),
    ] {
        let (second, resistance) = if extra == brake { ("", brake) } else { (extra, "") };
        std::fs::write(
            &file,
            format!(
                r#"
(import "std")
(gravity 0 0 -10m/s2)
(t-span 0 1s)
(body rotor (shape (cylinder-z 4 10)) (attr mass 1g) (attr ratings (read-json "lowering.json")))
(body nut (shape (box 130 130 130)) (attr mass {kg}kg))
(body more (shape (box 130 130 130)) (attr mass 10kg))
(assembly (lift (angle 0))
 (instance motor rotor (at) (turn z angle) (effort-limits -167N*mm 167N*mm))
 (instance nut nut (at (move 0 0 120)) (slide z (* (/ angle 360deg) 8mm)))
 {second}
 (relate motor nut (lead-screw 8 {efficiency})))
(assembly root (instance z (lift (* {rpm}rpm t))))
{resistance}
(require lift-ok (within-ratings root/z/motor))
"#
            ),
        )
        .unwrap();
        let (_, text) = asked(&[file.to_str().unwrap()]);
        for key in ["at-speed on root/z/motor", "peak on root/z/motor"] {
            assert!(line(&text, &format!("{key}:")).starts_with(&format!("{key}: {answer}")), "{text}");
        }
        if efficiency.is_empty() && rpm < 0 {
            assert!(text.contains("brakes or must push") && !text.contains("least the motion"), "{text}");
        }
    }
}

/// By hand: 4 kg × 10 m/s² = 40 N, 26 mm out, on a shaft made for 28 N at 20 mm. Drawing the wheel in the motor's own file, whose
/// record has the file's name, does not make it the motor's.
#[test]
fn a_wheel_drawn_in_the_motors_own_file_still_loads_its_shaft() {
    let dir = crate::common::Scratch::new("own-wheel");
    dir.model("motor.json", r#"{"motor":{},"geometry":{"key-width":5,"key-length":22},"mechanical":{"max-radial-load-N":28,"max-radial-load-offset-mm":20}}"#);
    let motor = r#"(import "std")
(body shaft (shape (move (cylinder-z 2 16) 0 0 8)) (attr mass 2g) (frame mount (at)) (attr spec (read-json "motor.json")))
(body flywheel (shape (cylinder-z 95 20)) (attr mass 4kg))
"#;
    let use_it = r#"(import "std") (import "motor.ink" as mot) (gravity 0 0 -10m/s2) (t-span 0 1s)
"#;
    for (parts, placed) in [
        ("(assembly (drive (a 0deg)) (instance s shaft (at (rot-x 90)) (turn z a) (actuator)) (instance w flywheel (frame-of s (move 0 0 26))))", "(mot.drive a)"),
        ("(assembly pair (instance s shaft) (instance w flywheel (frame-of s (move 0 0 26))))", "mot.pair (at (rot-x 90)) (turn z a) (actuator)"),
        // The pair a level further in.
        ("(assembly pair (instance s shaft) (instance w flywheel (at (move 0 0 26)))) (assembly wrap (instance p pair))", "mot.wrap (at (rot-x 90)) (turn z a) (actuator)"),
        // A second motor's body hung on the first one's shaft: it says it is a motor, and weighs what it weighs.
        (
            "(body other (shape (cylinder-z 95 20)) (attr mass 4kg) (attr spec (read-json \"motor.json\"))) (assembly pair (instance s shaft) (instance w other (at (move 0 0 26))))",
            "mot.pair (at (rot-x 90)) (turn z a) (actuator)",
        ),
        ("(assembly pair (instance w flywheel (at (move 0 0 26))) (instance s shaft))", "mot.pair (at (rot-x 90)) (turn z a) (actuator)"),
    ] {
        dir.model("motor.ink", &format!("{motor}{parts}"));
        let machine = dir.model("machine.ink", &format!("{use_it}(assembly (stage (a 0deg)) (instance m {placed})) (assembly root (instance d (stage (* 6deg (/ t 1s)))))"));
        let run = dir.ink(["check", &machine, "--stage", "proof"]).run();
        let report = run.json();
        let shaft = &report["checks"]["load"]["motors"][0]["shaft_load"];
        assert_eq!((run.code, shaft["status"].as_str()), (Some(3), Some("failed")), "{report}");
        assert!((shaft["peak_N"].as_f64().unwrap() - 40.).abs() < 0.1 && shaft["peak_bending_N_mm"].as_f64().unwrap() > 1000., "{shaft}");
    }
}

#[test]
fn proof_checks_the_side_pull_even_when_no_rating_was_asked() {
    let dir = crate::common::Scratch::new("shaft");
    dir.model("ldo.json", r#"{"motor":{},"mechanical":{"max-radial-load-N":28,"max-radial-load-offset-mm":20}}"#);
    let model = r#"(import "std")
(gravity 0 0 0)
(t-span 0 1s)
(body motor (shape (move (cylinder-z 2 16) 0 0 8)) (attr mass 2g) (frame mount (at)) (attr spec (read-json "ldo.json")))
(body wheel (shape (cylinder-z 5 2)) (attr mass 1g))
(assembly (stage (a 0deg))
 (instance m motor (at (rot-x 90)) (turn z a) (actuator))
 (instance p wheel (frame-of m (move 0 0 17)))
 (instance i wheel (at (rot-x 90) (move 100 -17 0)) (turn z a))
 (relate p i (belt-drive 5 5 PULL 1)))
(assembly root (instance drive (stage (* 1deg (/ t 1s)))))"#;
    let ask = |src: &str, pull: &str| {
        let file = dir.model("drive.ink", &src.replace("PULL", pull));
        let run = dir.ink(["check", &file, "--stage", "proof"]).run();
        let report = run.json();
        (run.code, report["checks"]["load"]["motors"][0]["shaft_load"].clone(), report)
    };
    let (code, shaft, report) = ask(model, "10N");
    assert_eq!((code, shaft["status"].as_str()), (Some(0), Some("estimated")), "{report}");
    assert_eq!(shaft["offset_mm"], 17.);
    let cases = model.replace("(assembly (stage", "(param pull 10 (cases 10 100))\n(assembly (stage");
    let (code, shaft, report) = ask(&cases, "(* 1N pull)");
    assert_eq!((code, shaft["status"].as_str()), (Some(3), Some("failed")), "{report}");
    assert_eq!(shaft["case"]["pull"].as_f64(), Some(100.));
    assert!((shaft["peak_N"].as_f64().unwrap() - 200.).abs() < 1e-8, "{shaft}");
    assert!(shaft["detail"].as_str().unwrap().contains("where pull is 100"), "{shaft}");
    let (_, shaft, _) = ask(&cases.replace("cases 10 100", "cases 10 12"), "(* 1N pull)");
    assert_eq!(shaft["status"], "estimated", "{shaft}");
    assert!((shaft["peak_N"].as_f64().unwrap() - 24.).abs() < 1e-8, "{shaft}");
    let idler = "(instance i wheel (at (rot-x 90) (move 100 -17 0)) (turn z a))";
    let bare_drive = model.replace("(relate p i (belt-drive 5 5 PULL 1))", "");
    let drum = bare_drive.replace(idler, "");
    let side = format!("{drum}\n(load s root/drive/p (force 60N 0N 0N))");
    let hoist = bare_drive.replace("(gravity 0 0 0)", "(gravity 0 0 -9.81m/s2)").replace(
        idler,
        "(instance b wheel (at (move 5 -17 -100)) (slide z (* 5 (deg->rad (/ a 1deg)))))
         (relate p b (cable-span (vec (vec 5 -17 0) (vec 5 -17 -95)) 0N 1))",
    );
    let hoist = format!("{hoist}\n(load w root/drive/b (force 0N 0N -50N))");
    for (file, force) in [(&side, 60.), (&hoist, 50.)] {
        let (code, shaft, report) = ask(file, "");
        assert_eq!((code, shaft["status"].as_str()), (Some(3), Some("failed")), "{report}");
        assert!((shaft["peak_N"].as_f64().unwrap() - force).abs() < 0.1, "{shaft}");
    }
    for light in [drum.replace("(gravity 0 0 0)", "(gravity 0 0 -9.81m/s2)"), side.replace("60N", "10N")] {
        let (_, shaft, report) = ask(&light, "");
        assert_eq!(shaft["status"], "estimated", "{report}");
        assert!((18.0..=20.0).contains(&shaft["reach_mm"].as_f64().unwrap()), "{shaft}");
    }
    let heavy = drum.replace("(gravity 0 0 0)", "(gravity 0 0 -9.81m/s2)").replace("cylinder-z 5 2", "cylinder-z 120 2").replace("mass 1g", "mass 1000g");
    let (_, shaft, report) = ask(&heavy, "");
    assert_eq!(shaft["status"], "estimated", "{report}");
    assert!(report["headline"].as_str().unwrap().contains("over a quarter"), "{report}");
    for unclear in [
        drum.replace("0 0 17", "0 0 20"),
        bare_drive.replace(idler, "(instance q wheel (frame-of m (move 0 0 13)))"),
        format!("{drum}\n(load twist root/drive/p (torque 1N*mm 0 0))"),
        format!("{drum}\n(load x root/drive/p (force 1N 0 0)) (load z root/drive/p (force 0 0 1N))"),
    ] {
        let (_, shaft, report) = ask(&unclear, "");
        assert_eq!(shaft["status"], "unknown", "{report}");
    }
    // The arm's centre is 30 mm off axis. At 46 turns/s its 10 g pull
    // with m r w² = 25.06 N, even though its balanced component is zero.
    let arm = drum.replace("(cylinder-z 5 2)", "(move (box 60 8 4) 30 0 0)").replace("mass 1g", "mass 10g").replace("0 0 17", "0 0 10").replace("* 1deg", "* 16560deg");
    let (_, shaft, report) = ask(&arm, "");
    let imbalance = 0.010 * 0.030 * (46. * std::f64::consts::TAU).powi(2);
    assert_eq!(shaft["status"], "estimated", "{report}");
    assert!((shaft["peak_N"].as_f64().unwrap() - imbalance).abs() < 0.1, "{shaft}");
    assert!(report["headline"].as_str().unwrap().contains("over a quarter"), "{report}");
    let (_, shaft, report) = ask(&arm.replace("16560deg", "27000deg"), "");
    assert_eq!(shaft["status"], "unknown", "{report}");
    assert!(shaft["peak_N"].as_f64().unwrap() >= 66., "{shaft}");
    let link = drum.replace(r#"(attr spec (read-json "ldo.json"))"#, "").replace("(actuator)", "(effort-limits -1000N*mm 1000N*mm)");
    let (_, shaft, report) = ask(&link, "");
    assert!(shaft.is_null(), "{report}");
    dir.model("bare.json", r#"{"motor":{}}"#);
    for load in ["(torque 0 40N*mm 0)", "(torque 0 (* 40N*mm (/ t 1s)) 0)", "(force 0 5N 0)"] {
        let axial = format!("{drum}\n(load axial root/drive/p {load})");
        let (_, shaft, report) = ask(&axial, "");
        assert_eq!(shaft["status"], "estimated", "{report}");
        let (_, _, report) = ask(&axial.replace("ldo.json", "bare.json"), "");
        assert!(!report["headline"].as_str().unwrap().contains("pull on motors"), "{report}");
    }
    let offset = format!("{drum}\n(load thrust root/drive/p (force 0 5N 0) (at (at (move 5 -17 0))))");
    let (_, shaft, report) = ask(&offset, "");
    assert_eq!(shaft["status"], "unknown", "{report}");
    let unrated = drum.replace("ldo.json", "bare.json").replace("(assembly root", "(assembly root (instance spare (stage 0deg) (at (move 100 0 0)))");
    let (_, shaft, report) = ask(&unrated, "");
    assert_eq!(shaft["status"], "unknown", "{report}");
    assert!(!report["headline"].as_str().unwrap().contains("pull on motors"), "{report}");
    assert!(!report["coverage_line"].as_str().unwrap().contains("shaft load"), "{report}");
    assert!(
        report["not_checked"].as_array().unwrap().iter().any(|r| {
            let ask = r["ask"].as_str().unwrap();
            ask.contains("root/drive/m") && ask.contains("root/spare/m") && ask.contains("shaft")
        }),
        "{report}"
    );
    let (_, shaft, report) = ask(&side.replace("ldo.json", "bare.json"), "");
    assert_eq!(shaft["status"], "unknown", "{report}");
    assert!(report["headline"].as_str().unwrap().contains("pull on motors"), "{report}");
    // At rest and at both ends the two runs together pull with 20 N. Midway they pull with 40 N.
    let (code, shaft, report) = ask(model, "(+ 10N (* 40N (/ t 1s) (- 1 (/ t 1s))))");
    assert_eq!((code, shaft["status"].as_str()), (Some(3), Some("failed")), "{report}");
    assert!(shaft["peak_N"].as_f64().unwrap() > 39.);
    assert_eq!(report["blockers"][0]["subject"][0], "root/drive/m");
    let (_, shaft, report) = ask(&model.replace("frame mount", "frame shaft-shoulder"), "10N");
    assert_eq!(shaft["status"], "estimated", "{report}");
    // The screw rides the wheel. A separate load on the screw must still be counted.
    dir.model("screw.json", r#"{"kind":"set screw"}"#);
    let locked = model
        .replace(
            "(assembly (stage",
            r#"(body screw (shape (cylinder-z 1 2)) (attr mass 0.04g) (attr spec (read-json "screw.json")))
(assembly (stage"#,
        )
        .replace("(instance i wheel", "(instance lock screw (frame-of p (move 4 0 2))) (instance i wheel");
    let (_, shaft, report) = ask(&locked, "10N");
    assert_eq!(shaft["status"], "estimated", "{report}");
    let (_, shaft, report) = ask(&format!("{locked}\n(load extra root/drive/lock (force 0 0 1N))"), "10N");
    assert_eq!(shaft["status"], "unknown", "{report}");
    // A family reference neither clears a small pull nor fails a large one.
    dir.model("reference.json", r#"{"motor":{},"mechanical":{"radial-load-reference":{"load-N":28,"offset-mm":20,"applies-to":"standard motors"}}}"#);
    for (pull, ratio) in [("7N", "0.50 times"), ("28N", "2.00 times")] {
        let (code, shaft, report) = ask(&model.replace("ldo.json", "reference.json"), pull);
        assert_eq!((code, shaft["status"].as_str()), (Some(0), Some("unknown")), "{report}");
        let detail = shaft["detail"].as_str().unwrap();
        assert!(detail.contains(ratio) && detail.contains("unconfirmed") && detail.contains("standard motors"), "{shaft}");
        assert!(shaft.get("limit_N").is_none());
    }
    // Turning through the same angle on the same axis does not attach a pulley to a shaft.
    let separate = model.replace("(frame-of m (move 0 0 17))", "(at (rot-x 90) (move 0 -17 0)) (turn z a)");
    let (_, shaft, report) = ask(&separate, "20N");
    assert_eq!(shaft["status"], "unknown", "{report}");
    assert!(shaft["detail"].as_str().unwrap().contains("root/drive/p") && shaft["detail"].as_str().unwrap().contains("40.00 N"), "{shaft}");
    for (gap, nearby) in [("0.01", true), ("0.5", true), ("40", false)] {
        let (_, shaft, report) = ask(&separate.replace("move 0 -17 0", &format!("move {gap} -17 0")), "50N");
        assert_eq!(shaft["status"], "unknown", "{report}");
        assert_eq!(shaft["detail"].as_str().unwrap().contains("100.00 N"), nearby, "{shaft}");
        assert_eq!(report["headline"].as_str().unwrap().contains("pull on motors"), nearby, "{report}");
    }
    let train = separate
        .replace("(instance p wheel", "(instance q wheel (at (rot-x 90) (move 0 -25 0)) (turn z a)) (instance p wheel")
        .replace("(relate p i", "(relate m q (shaft-coupling)) (relate q p (shaft-coupling)) (relate p i");
    let (_, shaft, report) = ask(&train, "20N");
    assert_eq!(shaft["status"], "unknown", "{report}");
    assert!(report["headline"].as_str().unwrap().contains("pull on motors") && shaft["detail"].as_str().unwrap().contains("wheel"), "{report}");
    let alongside = separate.replace("(instance p wheel", "(instance extra wheel (frame-of m (move 0 0 12))) (instance p wheel");
    let (_, shaft, report) = ask(&alongside, "20N");
    assert_eq!(shaft["status"], "unknown", "{report}");
    assert!(shaft["detail"].as_str().unwrap().contains("40.00 N"), "{shaft}");
    dir.model("belt.json", r#"{"geometry":{"pitch":2,"teeth":324,"pitch-length":648}}"#);
    let drawn = separate.replace("(relate p i (belt-drive 5 5 PULL 1))", "").replace("(attr mass 1g)", r#"(attr mass 1g) (attr spec (read-json "belt.json"))"#);
    let (_, shaft, report) = ask(&drawn, "");
    assert_eq!(shaft["status"], "unknown", "{report}");
    assert!(shaft["detail"].as_str().unwrap().contains("drawn"), "{shaft}");
    // A drag chain guides wires. Only the torque coupling raises the shaft question here.
    dir.model("belt.json", r#"{"chain":{"mass-g-per-m":200},"geometry":{"pitch":20,"bend-radii":[38]}}"#);
    let (_, shaft, report) = ask(&drawn, "");
    assert!(shaft.is_null(), "{report}");
    let screw = model.replace("100 -17 0", "0 -27 0").replace("(belt-drive 5 5 PULL 1)", "(shaft-coupling)");
    let coupled = screw.replace("(instance p wheel (frame-of m (move 0 0 17)))", "").replace("relate p i", "relate m i");
    for src in [coupled.clone(), coupled.replace("ldo.json", "bare.json")] {
        let (_, shaft, report) = ask(&src, "");
        assert_eq!(shaft["status"], "unknown", "{report}");
        assert!(shaft["detail"].as_str().unwrap().contains("torque only"), "{shaft}");
        assert!(!report["headline"].as_str().unwrap().contains("pull on motors"), "{report}");
    }
    let (_, shaft, report) = ask(&screw, "");
    assert_eq!(shaft["status"], "unknown", "{report}");
    assert!(shaft["detail"].as_str().unwrap().contains("torque only"), "{shaft}");
    let (_, shaft, report) = ask(&format!("{screw}\n(load s root/drive/p (force 60N 0N 0N))"), "");
    assert_eq!(shaft["status"], "failed", "{report}");
    // A 3:4:5 cable leaves the shaft 17 mm from the flange. Its other end is 92 mm out.
    // The 50 N tension pulls 40 N sideways. Only the local tangent point sets the offset.
    for (ends, a, b) in [("p i", "0 -17 0", "100 -92 0"), ("i p", "100 -92 0", "0 -17 0")] {
        let cable = model.replace("(relate p i (belt-drive 5 5 PULL 1))", &format!("(relate {ends} (cable-span (vec (vec {a}) (vec {b})) PULL 1))"));
        let (_, shaft, report) = ask(&cable, "50N");
        assert_eq!(shaft["status"], "failed", "{report}");
        for (key, expected) in [("installed_N", 40.), ("installed_bending_N_mm", 680.), ("offset_mm", 17.)] {
            assert!((shaft[key].as_f64().unwrap() - expected).abs() < 1e-8, "{shaft}");
        }
    }
    // A moving tangent reaches past the rated station even though the mean arm stays under 20 mm.
    let travel =
        model.replace("(cylinder-z 5 2)", "(subtract (cylinder-z 5 10) (cylinder-z 2.1 12))").replace("(body motor", "(def plane (- -17 (* 4 (/ t 1s)))) (body motor").replace(
            "(relate p i (belt-drive 5 5 PULL 1))",
            r#"
 (relate i p (cable-span (vec (vec 100 -17 -5) (vec 0 -17 -5)) PULL 1))
 (relate p i (cable-span (vec (vec 0 plane 5) (vec 100 plane 5)) PULL 1))"#,
        );
    let (_, shaft, report) = ask(&travel, "5N");
    assert_eq!(shaft["status"], "unknown", "{report}");
    assert_eq!(shaft["offset_mm"], 21.);
    assert!((shaft["peak_bending_N_mm"].as_f64().unwrap() - 190.).abs() < 1e-8, "{shaft}");
    // Opposing belts at one station cancel. On separate wheels they can hide
    // 120 N of shear and 600 N mm of bending behind a zero reaction at the face.
    let opposed = model.replace(
        "(relate p i (belt-drive 5 5 PULL 1))",
        r#"
 (instance left wheel (at (rot-x 90) (move -100 -17 0)) (turn z a))
 (relate p i (belt-drive 5 5 PULL 1))
 (relate p left (belt-drive 5 5 PULL 1))"#,
    );
    let (_, shaft, report) = ask(&opposed, "10N");
    assert_eq!(shaft["status"], "estimated", "{report}");
    let split = opposed
        .replace("(instance left wheel", "(instance q wheel (frame-of m (move 0 0 12))) (instance left wheel")
        .replace("-100 -17", "-100 -12")
        .replace("relate p left", "relate q left");
    let (_, shaft, report) = ask(&split, "20N");
    assert_eq!(shaft["status"], "unknown", "{report}");
    assert!(shaft["detail"].as_str().unwrap().contains("40.00 N shear"), "{shaft}");
    let wheels = model
        .replace(
            "(instance p wheel (frame-of m (move 0 0 17)))",
            r#"
 (instance p wheel (frame-of m (move 0 0 5)))
 (instance middle wheel (frame-of m (move 0 0 10)))
 (instance outer wheel (frame-of m (move 0 0 15)))
 (instance left wheel (at (rot-x 90) (move -100 -10 0)) (turn z a))
 (instance far wheel (at (rot-x 90) (move 100 -15 0)) (turn z a))
 (relate middle left (belt-drive 5 5 (* 2 PULL) 1))
 (relate outer far (belt-drive 5 5 PULL 1))"#,
        )
        .replace("100 -17 0", "100 -5 0");
    for pull in ["60N", "(+ 1N (* 59N (/ t 1s)))"] {
        let (_, shaft, report) = ask(&wheels, pull);
        assert_eq!(shaft["status"], "unknown", "{report}");
        assert!(shaft["detail"].as_str().unwrap().contains("120.00 N shear and 600.00 N mm bending"), "{shaft}");
    }
    let bare = model.replace(r#"(attr spec (read-json "ldo.json"))"#, "");
    let (code, shaft, report) = ask(&bare, r#""unknown""#);
    assert_eq!((code, shaft["status"].as_str()), (Some(0), Some("unknown")), "{report}");
    assert!(report["not_checked"].as_array().unwrap().iter().any(|r| r["ask"].as_str().unwrap().contains("root/drive/m") && r["why_not"].as_str().unwrap().contains("tension")));
    let limited = bare.replace("(actuator)", "(effort-limits -1000N*mm 1000N*mm)");
    // Without tension the separate torque claim is already open.
    for (pull, missing, exit) in [("10N", "max-radial-load-N", 0), (r#""unknown""#, "tension", 3)] {
        let (code, shaft, report) = ask(&limited, pull);
        assert_eq!((code, shaft["status"].as_str()), (Some(exit), Some("unknown")), "{report}");
        assert!(shaft["detail"].as_str().unwrap().contains(missing), "{shaft}");
        if exit == 3 {
            assert_eq!(report["blockers"].as_array().unwrap().len(), 1);
            assert_eq!(report["blockers"][0]["subject"][0], "effort-limits:root/drive/m");
        }
    }

    let (_, shaft, _) = ask(model, "(+ 20N (* 80N (/ t 1s) (- 1 (/ t 1s))))");
    assert!(shaft["peak_N"].as_f64().unwrap() > 79., "{shaft}");
    let still = model.replace("(* 1deg (/ t 1s))", "0deg");
    let rising = "(+ 10N (* 4N (/ t 1s)))";
    let (_, shaft, _) = ask(&still.replace("(t-span 0 1s)", ""), rising);
    assert_eq!(shaft["status"], "unknown", "{shaft}");
    assert!(shaft["detail"].as_str().unwrap().contains("t-span"));
    dir.model("other.ink", "(t-span 0 2s) (def extra 1)");
    let (_, shaft, _) = ask(&format!(r#"(import "other.ink" as other) {model}"#), rising);
    assert!((shaft["peak_N"].as_f64().unwrap() - 28.).abs() < 1e-8, "{shaft}");
}
