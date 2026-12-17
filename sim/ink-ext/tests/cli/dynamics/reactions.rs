use super::*;

#[test]
fn a_reaction_claim_reads_in_a_turning_frame_i_alpha_plus_omega_cross_i_omega() {
    let w = Scratch::new("dyn-reaction-plate");
    let f = w.model(
        "plate.ink",
        concat!(
            "(import \"std\")\n(gravity 0 0 0)\n",
            "(body plate (shape (box 300 200 5)) (attr density 2.7g/cm3)\n  (frame diag (axes (origin 0 0 0) (x 0 0 1) (z -300 -200 0))))\n",
            "(assembly (spinner (a 0)) (instance plate plate (at (rot-x 30) (rot-z 20)) diag (turn z a) (effort-limits -1e6N*mm 1e6N*mm)))\n",
            "(assembly root (instance s (spinner (rad->deg (+ (* 100 (/ t 1s)) (* 25 (/ t 1s) (/ t 1s)))))))\n",
            "(def r (reaction root/s/plate (frame-of root/s/plate)))\n",
            "(require mx (value (nth r 3) > 0))\n(require my (value (nth r 4) > 0))\n(require mz (value (nth r 5) > 0))\n"
        ),
    );
    let i = ink(["mass", &f, "--target", "plate", "--keys", "inertia"])["targets"][0]["inertia"].clone();
    let h = 300f64.hypot(200.0);
    let u = [300.0 / h, 200.0 / h, 0.0];
    let iu: Vec<f64> = (0..3).map(|a| (0..3).map(|b| n(&i[a][b]) * u[b]).sum()).collect();
    let cross = [u[1] * iu[2] - u[2] * iu[1], u[2] * iu[0] - u[0] * iu[2], u[0] * iu[1] - u[1] * iu[0]];
    let want: Vec<f64> = (0..3).map(|k| 1e-6 * (50.0 * iu[k] + 100f64.powi(2) * cross[k])).collect();
    let d = w.ink(["require", &f]).ok();
    let mz = claim(&d, "mz");
    assert!(
        ["mx", "my", "mz"].iter().all(|c| verdict(claim(&d, c)) == "holds estimate")
            && mz["accuracy"].is_null()
            && strs(&mz["solved_inputs"]).contains(&"reaction:root/s/plate.mz"),
        "{}",
        pretty(&d)
    );
    let raw = w.model("plate-turned.ink", &std::fs::read_to_string(&f).unwrap().replace(") > 0))", ") < 0))"));
    let d = w.ink(["require", &raw]).any();
    let got: Vec<f64> = ["mx", "my", "mz"].iter().map(|c| n(&claim(&d, c)["value"])).collect();
    assert!(got.iter().zip(&want).all(|(g, w)| close(*g, *w, 1e-6)), "got {got:?}, want {want:?}");
}

fn arm(period: f64) -> String {
    format!(
        concat!(
            "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(t-span 0 2s)\n",
            "(body base (shape (move (box 120 80 20) 0 0 10)) (attr density 2.7g/cm3))\n",
            "(body link (shape (move (box 150 10 10) 75 0 0)) (attr density 2.7g/cm3) (frame tip (at (move 150 0 0))))\n",
            "(body block (shape (box 20 20 20)) (attr density 7.85g/cm3))\n",
            "(assembly (arm (theta 0))\n  (instance base base)\n  (instance link link (at (move 0 0 100)) (turn y theta) (effort-limits -1e5N*mm 1e5N*mm))\n  (instance block block (frame-of link tip)))\n",
            "(assembly root (instance a (arm (* 60 (sin (/ (* 2 pi (/ t 1s)) {}))))))\n",
            "(load payload root/a/link (force 0 0 -0.981N) (at (frame-of root/a/link tip)))\n",
            "(def foot (max (- (abs x) 60) (- (abs y) 40)))\n(def p (zmp (reaction root (at))))\n",
            "(require stands (value (warp foot (nth p 0) (nth p 1) 0) < 0))\n"
        ),
        period
    )
}

#[test]
fn effort_gives_each_joints_reaction_carrying_what_rides_it_and_the_load_on_it() {
    let w = Scratch::new("dyn-reaction-arm");
    let slow = w.model("slow.ink", &arm(4.0));
    let d = w.ink(["effort", &slow, "--t", "0"]).ok();
    let paths: Vec<&str> = d["reactions"].as_array().unwrap().iter().map(|x| s(&x["path"])).collect();
    let (link_r, root_r) = (by(&d["reactions"], "path", "root/a/link"), by(&d["reactions"], "path", "root"));
    let (block, link) = (7.85e-3 * 8000.0 * 1e-3, 2.7e-3 * 15000.0 * 1e-3);
    let om = 60f64.to_radians() * 2.0 * PI / 4.0;
    assert!(
        paths == ["root", "root/a/link"]
            && close(n(&link_r["force"][0]), -(block * 150.0 + link * 75.0) * om * om / 1000.0, 0.02)
            && close(n(&link_r["force"][2]), (block + link) * 9.81 + 0.981, 0.02)
            && root_r.get("units").is_none()
            && d.get("reactions_note").is_none(),
        "{}",
        pretty(&d["reactions"])
    );
    let fast = w.model("fast.ink", &arm(0.4));
    let d = w.ink(["effort", &fast]).ok();
    let pk = by(&d["reactions"], "path", "root/a/link");
    let whole = |p: &Value| ["t", "force", "moment"].iter().all(|k| p.get(k).is_some());
    assert!(whole(&pk["peak_force"]) && whole(&pk["peak_moment"]) && pk["peak_force"]["moment"].as_array().is_some_and(|m| m.len() == 3), "{}", pretty(pk));
}

#[test]
fn the_zero_moment_point_stays_on_the_foot_slowly_not_fast_nor_lifted() {
    let w = Scratch::new("dyn-reaction-zmp");
    let slow = w.model("slow.ink", &arm(4.0));
    let fast = w.model("fast.ink", &arm(0.4));
    let lift = w.model("lift.ink", &arm(4.0).replace("(force 0 0 -0.981N)", "(force 0 0 1000N)"));
    let st = |f: &str| claim(&w.ink(["require", f]).ok(), "stands").clone();
    let (sl, fa, li) = (st(&slow), st(&fast), st(&lift));
    assert!(verdict(&sl) == "holds estimate" && n(&sl["value"]) < 0.0 && sl["accuracy"].is_null() && n(&sl["motion"]["steps"]) > 16.0, "slow: {}", pretty(&sl));
    assert!(verdict(&fa) == "fails estimate" && n(&fa["value"]) > 0.0 && (0.0..=2.0).contains(&n(&fa["t"])), "fast: {}", pretty(&fa));
    assert!(verdict(&li) == "fails estimate" && li["value"].is_null(), "lifted: {}", pretty(&li));
}

#[test]
fn an_imported_files_reaction_claim_is_answered_in_that_file_not_here() {
    let w = Scratch::new("dyn-reaction-import");
    w.model("slow.ink", &arm(4.0));
    let top = w.model("top.ink", "(import \"std\")\n(import \"slow.ink\" as s)\n(assembly root (instance a s.root))\n");
    let c = claim(&w.ink(["require", &top, "--imports"]).ok(), "s.stands").clone();
    assert!(verdict(&c) == "unknown" && s(&c["unavailable"]).contains("check the imported file itself"), "{}", pretty(&c));
}

#[test]
fn a_reaction_its_claims_would_refuse_has_no_numbers_saying_why() {
    let w = Scratch::new("dyn-reaction-refused");
    let gate = w.model(
        "gate.ink",
        &(arm(4.0)
            + concat!(
                "(body leaf (shape (move (box 60 4 80) 30 0 -40)) (attr density 2.7g/cm3))\n",
                "(assembly (flap (angle 0)) (instance leaf leaf (at (move 0 0 120)) (turn y angle)))\n",
                "(assembly top (instance a (arm 0)) (instance g (flap (* 20 (sin (* 180deg/s t)))) (at (move 0 200 0))))\n"
            )),
    );
    let r = w.ink(["effort", &gate, "--target", "top", "--t", "0.25"]).ok()["reactions"].clone();
    let (top, joint) = (by(&r, "path", "top"), by(&r, "path", "top/a/link"));
    assert!(top["force"].is_null() && s(&top["refused"]).contains("no actuator supplies") && !joint["force"].is_null(), "unpowered: {}", pretty(&r));
    let floor = w.model("floor.ink", &(arm(4.0) + "(body ground (shape (+ z 50)) (attr density 1g/cm3))\n(assembly top (instance a (arm 0)) (instance g ground))\n"));
    let r = w.ink(["effort", &floor, "--target", "top", "--t", "0"]).ok()["reactions"].clone();
    let top = by(&r, "path", "top");
    assert!(strs(&top["unbounded"]) == ["top/g"] && top["force"].is_null() && s(&top["refused"]).contains("not proven bounded"), "unbounded: {}", pretty(top));
}

#[test]
fn a_reaction_names_what_moves_with_its_joint_unseparated() {
    let w = Scratch::new("dyn-reaction-loose");
    let loose = arm(4.0).replace("(instance block block (frame-of link tip))", "(instance block block (at (move 150 0 100) (rot-y theta)))");
    let f = w.model("loose.ink", &loose);
    let r = w.ink(["effort", &f, "--t", "0.5"]).ok()["reactions"].clone();
    assert!(strs(&by(&r, "path", "root/a/link")["moves_with"]) == ["root/a/block"] && by(&r, "path", "root").get("moves_with").is_none(), "{}", pretty(&r));
    let g = w.model("loose-claim.ink", &(loose + "(require link-fz (value (nth (reaction root/a/link) 2) > 0))\n"));
    let c = claim(&w.ink(["require", &g]).ok(), "link-fz").clone();
    assert!(verdict(&c) == "unknown" && s(&c["unavailable"]).contains("root/a/block") && s(&c["unavailable"]).contains("moves_with"), "{}", pretty(&c));
}

const DISC: &str = concat!(
    "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(t-span 0 1s)\n",
    "(body disc (shape (subtract (cylinder-z 50 10) (move (cylinder-z 5 20) 30 0 0))) (attr density 7.85g/cm3))\n",
    "(assembly (spinner (a 0)) (instance disc disc (at (rot-x 90)) (turn z a) (effort-limits -1e4N*mm 1e4N*mm)))\n",
    "(assembly root (instance s (spinner (* 360 100 (/ t 1s)))))\n",
);

#[test]
fn a_reaction_over_the_span_read_with_a_group_round_gives_the_bound_of_its_departure() {
    let w = Scratch::new("dyn-reaction-disc");
    let f = w.model("disc.ink", DISC);
    let d = w.ink(["effort", &f]).ok();
    let r = by(&d["reactions"], "path", "root/s/disc");
    let m = 7.85e-3 * PI * 25.0 * 10.0 * 30.0 * (2.0 * PI * 100.0f64).powi(2) * 1e-6;
    assert!(close(n(&r["bound"]["force"]), m, 0.02) && n(&r["bound"]["moment"]) > 0.0 && r.get("units").is_none(), "want {m}: {}", pretty(r));
}

#[test]
fn a_reaction_or_load_lacking_what_it_rests_on_is_refused_naming_it() {
    let w = Scratch::new("dyn-reaction-lacking");
    let base = "(body base (shape (move (box 120 80 20) 0 0 10)) (attr density 2.7g/cm3))";
    let bare = w.model("bare.ink", &arm(4.0).replace(base, "(body base (shape (move (box 120 80 20) 0 0 10)))"));
    let c = claim(&w.ink(["require", &bare]).ok(), "stands").clone();
    assert!(verdict(&c) == "unknown" && s(&c["unavailable"]).contains("root/a/base") && s(&c["unavailable"]).contains("no mass"), "massless base: {}", pretty(&c));
    let refusal = |name: &str, text: String| w.ink(["check", &w.model(name, &text)]).err()["error"].clone();
    let e = refusal("nowhere.ink", arm(4.0).replace("root/a/link (force", "root/a/lnk (force"));
    assert!(s(&e["message"]).contains("no instance root/a/lnk") && s(&e["hint"]).contains("root/a/link"), "a load placed nowhere: {}", pretty(&e));
    let e = refusal("weightless.ink", arm(4.0).replace("(gravity 0 0 -9.81m/s2)", ""));
    assert!(s(&e["message"]).contains("gravity") && s(&e["hint"]).contains("(gravity 0 0 -9.81m/s2)"), "without gravity: {}", pretty(&e));
    let e = refusal("forceless.ink", arm(4.0).replace("(force 0 0 -0.981N)", ""));
    assert!(s(&e["message"]).contains("force") && s(&e["hint"]).contains("(load NAME PATH"), "a load of nothing: {}", pretty(&e));
}

#[test]
fn a_load_is_stated_once_and_listed() {
    let w = Scratch::new("dyn-load-once");
    let at_tip = "(load payload root/a/link (force 0 0 -0.981N) (at (frame-of root/a/link tip)))";
    let twice = w.model("twice.ink", &arm(4.0).replace(at_tip, &format!("{at_tip}\n{at_tip}")));
    let e = w.ink(["check", &twice]).err()["error"].clone();
    assert!(s(&e["message"]).contains("the load 'payload' is already stated, at line 12") && s(&e["hint"]).contains("one load, one name"), "{}", pretty(&e));
    let effort = |name: &str, text: String| n(&w.ink(["effort", &w.model(name, &text), "--t", "0"]).ok()["actuators"][0]["effort"]);
    let (moving, still) = (effort("tip.ink", arm(4.0)), effort("still.ink", arm(4.0).replace("(at (frame-of root/a/link tip))", "(at (move 150 0 100))")));
    assert!(close(moving, still, 1e-9) && moving.abs() > 100.0, "{moving} {still}");
    let d = w.ink(["check", &w.model("listed.ink", &arm(4.0)), "--load"]).ok();
    assert!(same(&d["gravity"], &serde_json::json!([0, 0, -9.81])) && d["supports"].as_array().unwrap().is_empty(), "{}", pretty(&d));
    assert!(
        same(&d["loads"], &serde_json::json!([{"name": "payload", "on": "root/a/link", "force_N": [0, 0, -0.981], "torque_Nmm": [0, 0, 0], "line": 12}])),
        "{}",
        pretty(&d["loads"])
    );
}

#[test]
fn supports_are_named_by_a_form_and_a_default_pose_is_a_pose() {
    let w = Scratch::new("dyn-supports");
    let slider = include_str!("../../../../examples/slider-loads.ink");
    std::fs::write(w.join("slider-loads.json"), include_str!("../../../../examples/slider-loads.json")).unwrap();
    let named = serde_json::json!([{"reaction": "root/s/c", "by": ["root/s/c"]}, {"reaction": "root/s/pan", "by": ["root/s/ba", "root/s/bb", "root/s/th"]}]);
    let listed = |name: &str, text: &str| w.ink(["check", &w.model(name, text), "--load"]).ok()["supports"].clone();
    assert!(same(&listed("as-written.ink", slider), &named), "{}", pretty(&listed("as-written.ink", slider)));
    let unread = slider.replace("\n  (supports pan ba bb th))", ")");
    assert_ne!(unread, slider);
    assert!(!unread.contains("(supports "), "{unread}");
    let top = format!("{unread}(supports root/s/pan root/s/ba root/s/bb root/s/th)\n");
    assert!(same(&listed("top.ink", &top), &named), "{}", pretty(&listed("top.ink", &top)));
    let by_expr = format!("{unread}(def pan (reaction root/s/pan (by root/s/ba root/s/bb root/s/th)))\n");
    assert!(same(&listed("by-expr.ink", &by_expr), &named), "{}", pretty(&listed("by-expr.ink", &by_expr)));
    let e = w.ink(["check", &w.model("alone.ink", &format!("{unread}(supports root/s/pan)\n"))]).err()["error"].clone();
    assert!(s(&e["message"]).contains("supports names the parts that hold it") && s(&e["hint"]).starts_with("(supports PATH S ...)"), "{}", pretty(&e));
    // The camera is placed on the shaft with no joint: its supports once loaded, and only a bearing's rating said
    // "the run reads no reaction of root/s/camera".
    let rigid = slider.replace("(supports pan ba bb th)", "(supports camera ba bb th)");
    let e = w.ink(["check", &w.model("rigid.ink", &rigid)]).err()["error"].clone();
    assert!(
        s(&e["message"]).starts_with("supports names a joint, and root/s/camera is placed with none") && s(&e["hint"]) == "the joints under root: root/s/c, root/s/pan",
        "{}",
        pretty(&e)
    );

    let held = w.model("held.ink", &EFFORT.replace("(instance p (pendulum (* 60 (sin (* 180deg/s t)))))", "(instance p pendulum)"));
    let (d, written) = (
        w.ink(["effort", &held, "--t", "0"]).ok(),
        w.ink(["effort", &w.model("zero.ink", &EFFORT.replace("(pendulum (* 60 (sin (* 180deg/s t))))", "(pendulum 0)")), "--t", "0"]).ok(),
    );
    assert!(
        d["actuators"][0]["path"] == "root/p/bar" && d["actuators"][0]["effort"] == written["actuators"][0]["effort"] && d["reactions"] == written["reactions"],
        "{}",
        pretty(&d)
    );
}

#[test]
fn a_reactions_bound_is_written_exactly() {
    let w = Scratch::new("dyn-reaction-bound");
    let f = w.model(
        "reaction.ink",
        "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(t-span 0 2s)\n(body disc (shape (subtract (cylinder-z 50 10) (move (cylinder-z 5 20) 30 0 0))) (attr density 7.85g/cm3))\n\
(assembly (spinner (a 0)) (instance disc disc (at (rot-x 90)) (turn z a) (effort-limits -1e4N*mm 1e4N*mm)))\n(assembly root (instance s (spinner (* 360 100 (/ t 1s)))))",
    );
    let d = w.ink(["effort", &f]).ok();
    let bounds: Vec<f64> = d["reactions"].as_array().unwrap().iter().flat_map(|r| [&r["bound"]["force"], &r["bound"]["moment"]]).filter_map(Value::as_f64).collect();
    let rounded = |v: f64| format!("{v:.9e}").parse::<f64>().unwrap();
    assert!(!bounds.is_empty() && bounds.iter().all(|&b| b != rounded(b)), "bounds written to 10 digits: {bounds:?}");
}
