use super::*;

#[test]
fn a_single_number_can_cost_a_whole_motion_on_either_side_of_a_comparison() {
    let w = Scratch::new("rms-cost");
    let file = w.model(
        "cost.ink",
        r#"(import "std") (gravity 0 0 -10m/s2) (t-span 0 1s)
        (param drag 6 (cases 4))
        (body cart (shape (box 10 10 10)) (attr mass 10g))
        (assembly (stage (d 0)) (instance cart cart (at) (slide x d) (effort-limits -7N 7N)))
        (assembly root (instance j (stage (* t 10mm/s))))
        (load pull root/j/cart (force (* -1N drag (/ t 1s)) 0 0))
        (def demand (effort-rms root/j/cart))
        (require reserve (value demand < 7N))
        (require folded (value (* 0 demand (diff t t)) < 7N))
        (require split (value (* 0 demand) < (real (+ 7N (* 0N (diff t t))))))
        (require guarded (value (estimate-when 5 (> (* 0 (diff (+ (/ demand 1N) (/ t 1s)) t)) -1) "motor") > 0))
        (require unused (value (* 0 demand) < 7N))
        (require bound (value 7N > (+ 1N demand)))
        (require through (value (estimate-when 5 (> demand 0N) "motor") > 0))
        (require wall (min-thickness (shape-of cart) > (* 1mm (/ demand 1N))) (res 5))
        (require plain (value (estimate-when drag 1 "by hand") < 10))"#,
    );
    let d = w.ink(["check", &file]).ok();
    for name in ["reserve", "bound", "folded", "split", "guarded", "through", "wall"] {
        let cost = &claim(&d, name)["cost_estimate"];
        assert!(cost["class"].is_null() && s(&cost["basis"]).contains("effort-rms") && s(&cost["basis"]).contains("at most 2 times"), "{cost}");
    }
    for name in ["plain", "unused"] {
        assert_eq!(claim(&d, name)["cost_estimate"]["class"], "under a second");
    }
}

#[test]
fn rms_of_a_linear_load_and_the_limit_it_clears() {
    let w = Scratch::new("rms-ramp");
    let file = w.model(
        "ramp.ink",
        r#"(import "std") (gravity 0 0 -10m/s2) (t-span 0 1s)
        (body cart (shape (box 10 10 10)) (attr mass 10g))
        (assembly (stage (d 0)) (instance cart cart (at) (slide x d) (effort-limits -7N 7N)))
        (assembly root (instance j (stage (* t 10mm/s))))
        (load drag root/j/cart (force (* -6N (/ t 1s)) 0 0))
        (require clear (value (effort-rms root/j/cart) < 7N))
        (require overload (value (effort-rms root/j/cart) < 3.464N))"#,
    );
    let a = w.ink(["effort", &file]).ok()["actuators"][0].clone();
    let d = w.ink(["require", &file]).any();
    let (rms, band) = (n(&a["rms"]), n(&a["rms_band"]));
    assert!(close(rms, 12f64.sqrt(), 1e-10) && band > 0.0, "{a}");
    let clear = claim(&d, "clear");
    assert!(clear["status"] == "holds" && close(n(&clear["value"]), rms + band, 1e-12), "{clear}");
    assert_eq!(claim(&d, "overload")["status"], "fails", "{d}");
}

#[test]
fn a_slide_names_the_friction_its_effort_omits() {
    let w = Scratch::new("slide-friction");
    let file = w.model(
        "slide.ink",
        r#"(import "std")
        (gravity 0 0 -10m/s2) (t-span 0 1s)
        (body cart (shape (box 110 110 110)) (attr mass 10000g))
        (assembly (stage (d 0)) (instance cart cart (at) (slide x d) (effort-limits -7N 7N)))
        (assembly root (instance j (stage (* t 10mm/s))))
        (require continuous (value (effort-rms root/j/cart) < 7N))"#,
    );
    let effort = w.ink(["effort", &file]).ok();
    let friction = s(&effort["friction_left_out"]);
    assert!(friction.ends_with("root/j/cart"), "{effort}");
    let d = w.ink(["require", &file]).ok();
    for name in ["effort-limits:root/j/cart", "continuous"] {
        let r = claim(&d, name);
        assert!(r["verdict"] == "yes" && strs(&r["left_out"]) == [friction] && s(&r["headline"]).contains(friction), "{r}");
    }
}

#[test]
fn one_slide_moves_after_its_peak_and_one_stays_put() {
    let w = Scratch::new("slides");
    let file = w.model(
        "slides.ink",
        r#"(import "std")
        (gravity 0 0 -10m/s2) (t-span 0 1s)
        (body cart (shape (box 110 110 110)) (attr mass 10000g))
        (assembly (stage (d 0)) (instance cart cart (at) (slide x d) (effort-limits -7N 7N)))
        (assembly root (instance j (stage (* t t 5mm/s2))) (instance k (stage 0) (at (move 200 0 0))))
        (load drag root/k/cart (force -0.1N 0 0))"#,
    );
    let d = w.ink(["effort", &file]).ok();
    let (a, b) = (&d["actuators"][0], &d["actuators"][1]);
    assert!(a["peak"]["rate"] == 0.0 && b["peak"]["rate"] == 0.0 && a["nonzero_rate"] == true && b["nonzero_rate"] == false, "{d}");
    let note = s(&d["friction_left_out"]);
    assert!(note.contains("root/j/cart. It counts no holding friction at rest") && note.ends_with("root/k/cart"), "{note}");
}

#[test]
fn an_actuator_stating_no_limit_is_worked_out_and_claims_nothing() {
    let w = Scratch::new("dyn-actuator");
    let limited = w.ink(["effort", &w.model("limited.ink", EFFORT)]).ok();
    let f = w.model("actuator.ink", &EFFORT.replace("(effort-limits -150N*mm 150N*mm)", "(actuator)"));
    let d = w.ink(["effort", &f]).ok();
    let (a, b) = (&d["actuators"][0], &limited["actuators"][0]);
    assert!(a["path"] == "root/p/bar" && close(n(&a["peak"]["effort"]), n(&b["peak"]["effort"]), 1e-3) && close(n(&a["rms"]), n(&b["rms"]), 1e-2), "{}\n{}", pretty(a), pretty(b));
    assert!(n(&b["margin"]["margin"]) < 0.0 && a["margin"].is_null(), "{}\n{}", pretty(a), pretty(b));
    let asked = w.ink(["require", &f]).ok();
    assert!(asked["requirements"].as_array().unwrap().is_empty() && s(&asked["nothing_required"]).starts_with("nothing was asked"), "{}", pretty(&asked));
    let check = w.ink(["check", &w.model("still.ink", &EFFORT.replace("(effort-limits -150N*mm 150N*mm)", "(actuator)").replace("(gravity 0 0 -9.81m/s2)\n", "")), "--load"]).ok();
    assert!(check["not_checked"].is_null() || strs(&check["not_checked"]).is_empty(), "{}", pretty(&check));
    let g = w.model("gives.ink", &EFFORT.replace("(effort-limits -150N*mm 150N*mm)", "(actuator -150N*mm 150N*mm)"));
    let d = w.ink(["effort", &g]).ok();
    assert!(d["actuators"][0]["margin"] == b["margin"] && d["actuators"][0]["peak"] == b["peak"], "{}\n{}", pretty(&d["actuators"][0]), pretty(b));
    assert!(w.ink(["require", &g]).ok()["requirements"].as_array().unwrap().is_empty());
    let e = w.ink(["check", &w.model("bad.ink", &EFFORT.replace("(effort-limits -150N*mm 150N*mm)", "(actuator 150N*mm)"))]).err()["error"].clone();
    assert!(s(&e["message"]).starts_with("usage: (actuator [LO HI])"), "{}", pretty(&e));
}

#[test]
fn unchecked_effort_limits_prevent_a_guarantee() {
    let w = Scratch::new("unchecked-effort");
    let motor = w.model(
        "motor.ink",
        "(gravity 0 0 0) (body block (shape (max (- (abs x) 1) (- (abs y) 1) (- (abs z) 1))) (attr density 1g/cm3))
        (assembly (axis (position 0)) (instance block block (at) (slide x position) (effort-limits 1N 2N)))
        (assembly root (instance a (axis 0)))",
    );
    let limit = "effort-limits:root/a/block";
    assert_eq!(claim(&w.ink(["require", &motor]).ok(), limit)["status"], "fails");
    let parent = w.model("parent.ink", r#"(import "motor.ink") (require control (value 1 > 0))"#);
    for args in [vec![], vec!["--name", limit]] {
        let run = w.ink([&["require", &parent][..], &args].concat()).run();
        assert_eq!(run.code, Some(3));
        let d = run.json();
        assert_eq!(strs(&d["not_checked"]), [limit]);
        assert_eq!(claim(&d, limit)["status"], "unknown");
        assert!(s(&claim(&d, limit)["declared_at"]).ends_with("motor.ink:2"));
        assert_eq!(d["all_yes"], false);
        assert_eq!(d["all_proven"], false);
    }
    let check = w.ink(["check", &parent, "--load"]).ok();
    let d = w.ink(["require", &parent]).ok();
    assert_eq!(strs(&d["not_checked"]), [limit]);
    assert_eq!(d["not_checked"], check["not_checked"]);
    assert_eq!(d["not_checked_note"], check["not_checked_note"]);
    assert_eq!(d["all_yes"], false);
    assert_eq!(d["all_proven"], false);
    assert_eq!(claim(&d, "control")["status"], "holds");
    let only = w.ink(["require", &parent, "--name", "control"]).ok();
    assert_eq!(only["all_proven"], true);
    let missing = w.ink(["require", &parent, "--name", limit]).ok();
    assert_eq!(strs(&missing["not_checked"]), [limit]);
    assert_eq!(missing["all_yes"], false);
    assert!(missing.get("no_claims").is_none());
    assert_eq!(claim(&missing, limit)["status"], "unknown");
    assert_eq!(missing["counts"], serde_json::json!({"not settled": 1}));
    let collision = w.model("duplicate.ink", &format!(r#"(import "motor.ink") (require {limit} (value 1 > 0))"#));
    assert!(s(&w.ink(["require", &collision]).err()["error"]["message"]).contains(limit));
}

#[test]
fn unplaced_effort_limits_are_listed_where_declared() {
    let w = Scratch::new("unplaced-effort");
    let axis = "(gravity 0 0 -9.81m/s2) (body block (shape (max (- (abs x) 1) (- (abs y) 1) (- (abs z) 1))) (attr density 1g/cm3))
        (assembly (axis (position 0)) (instance block block (at) (slide x position) (effort-limits -1N 1N)))";
    let listed = |check: &Value| -> Vec<String> {
        check["effort_limits_not_placed"]
            .as_array()
            .map_or(vec![], |rows| rows.iter().map(|r| format!("{}/{} {}", s(&r["assembly"]), s(&r["instance"]), s(&r["declared_at"]))).collect())
    };
    let alone = w.model("axis.ink", axis);
    let check = w.ink(["check", &alone, "--load"]).ok();
    let rows = listed(&check);
    assert!(rows.len() == 1 && rows[0].starts_with("axis/block ") && rows[0].ends_with("axis.ink:2"), "{check}");
    assert!(check.get("not_checked").is_none() && check["requirements"].as_array().is_none_or(Vec::is_empty), "{check}");
    let beside = w.model(
        "beside.ink",
        &format!(
            "{axis}\n(assembly spare (instance b block (at) (slide x 0) (effort-limits -2N 2N)) (instance x (axis 2)) (instance y (axis 5)))\n\
             (assembly root (instance a (axis 0)) (instance c (axis 5)))"
        ),
    );
    let check = w.ink(["check", &beside, "--load"]).ok();
    let mut rows = listed(&check);
    rows.sort();
    assert!(rows.len() == 2 && rows[0].starts_with("spare/b ") && rows[0].ends_with("beside.ink:3"), "{check}");
    assert!(rows[1].starts_with("spare/x/block ") && rows[1].ends_with("beside.ink:2"), "{check}");
    let claims: Vec<&str> = check["requirements"].as_array().unwrap().iter().map(|c| s(&c["name"])).collect();
    assert_eq!(claims, ["effort-limits:root/a/block", "effort-limits:root/c/block"]);
    let asymmetric = w.model("asymmetric.ink", &format!("{axis}\n(assembly spare (instance x (axis 0)))\n(assembly root (instance a (axis 2)))"));
    let check = w.ink(["check", &asymmetric, "--load"]).ok();
    let rows = listed(&check);
    assert!(rows.len() == 1 && rows[0].starts_with("axis/block ") && rows[0].ends_with("asymmetric.ink:2"), "{check}");
    let wrapped = w.model("wrapped.ink", &format!("{axis}\n(assembly (wrapper (p 0)) (instance x (axis p)))\n(assembly root (instance a (wrapper 2)))"));
    let check = w.ink(["check", &wrapped, "--load"]).ok();
    assert!(check.get("effort_limits_not_placed").is_none(), "{check}");
    let wrapped_nondefault = w.model("wrapped_nondefault.ink", &format!("{axis}\n(assembly (wrapper (p 1)) (instance x (axis p)))\n(assembly root (instance a (wrapper 2)))"));
    let check = w.ink(["check", &wrapped_nondefault, "--load"]).ok();
    assert!(check.get("effort_limits_not_placed").is_none(), "{check}");
    let importer = w.model("importer.ink", r#"(import "axis.ink" as m) (assembly spare (instance a (m.axis 5))) (require control (value 1 > 0))"#);
    let check = w.ink(["check", &importer, "--load"]).ok();
    assert!(check.get("effort_limits_not_placed").is_none(), "{check}");
}

#[test]
fn own_effort_limits_include_a_motor_placed_without_arguments() {
    let w = Scratch::new("imported-effort");
    w.model(
        "motor.ink",
        r#"(import "std")
        (body weight (shape (box 100 100 100)) (attr density 1g/cm3))
        (assembly motor (instance shaft weight (at) (slide z 0) (effort-limits -2N 2N)))
        (require imported (value 0 > 1))"#,
    );
    let model = w.model(
        "caller.ink",
        r#"(import "motor.ink" as m) (gravity 0 0 -9.81m/s2)
        (param count 1 (cases 2)) (assembly root (for i (range count) (instance m-$i m.motor)))
        (require local (value 1 > 0))"#,
    );
    let inventory = w.ink(["check", &model, "--load"]).ok();
    assert_eq!(claim(&inventory, "effort-limits:root/m-0/shaft")["own"], true);
    let run = w.ink(["require", &model]).run();
    assert_eq!(run.code, Some(3));
    let d = run.json();
    let motor = claim(&d, "effort-limits:root/m-0/shaft");
    assert_eq!(motor["status"], "unknown");
    assert!(s(&motor["unavailable"]).contains("reads no coordinate"), "{motor}");
    let added = claim(&d, "effort-limits:root/m-1/shaft");
    assert_eq!(added["at_values"], false);
    assert_eq!(added["cases"][0]["status"], "unknown");
    assert_eq!(d["imported_not_run"], 1);
    assert_eq!(d["counts"], serde_json::json!({"yes": 1, "not settled": 2}));
    assert_eq!(d["all_yes"], false);
    assert_eq!(d["all_proven"], false);
}

#[test]
fn unchecked_effort_limits_at_a_declared_case_prevent_a_guarantee() {
    let w = Scratch::new("unchecked-case");
    let m = w.model(
        "conditional.ink",
        "(param count 0 (cases 1 2)) (param lower 2) (body block (shape 1))
        (assembly root (for i (range count) (instance j-$i block (at) (slide x 0) (optional (effort-limits (* 1N lower) 1N)))))
        (require control (value 1 > 0))",
    );
    assert!(w.ink(["check", &m, "--load"]).ok().get("not_checked").is_none());
    let d = w.ink(["require", &m, "--keys", "name,status"]).ok();
    assert_eq!(strs(&d["not_checked"]), ["effort-limits:root/j-0", "effort-limits:root/j-1"]);
    assert_eq!(d["all_proven"], false);
    assert_eq!(d["all_yes"], false);
    assert_eq!(w.ink(["require", &m, "--param", "count=0"]).ok()["all_proven"], true);
}

#[test]
fn unchecked_effort_limits_leave_a_previously_holding_row_unknown() {
    let w = Scratch::new("unchecked-gravity-case");
    let model = w.model(
        "main.ink",
        "(param env 1 (cases 0)) (for i (range env) (gravity 0 0 0))
        (body b (shape (max (- (abs x) 1) (- (abs y) 1) (- (abs z) 1))) (attr density 1g/cm3))
        (assembly (axis (position 0)) (instance j b (at) (slide x position) (effort-limits -1N 1N)))
        (assembly root (instance a (axis 0)))",
    );
    let d = w.ink(["require", &model]).ok();
    let row = claim(&d, "effort-limits:root/a/j");
    assert_eq!(row["status"], "unknown");
    assert_eq!(row["at_values_result"]["status"], "holds");
    assert_eq!(row["cases"][0]["status"], "unknown");
    assert!(s(&row["cases"][0]["not_checked"]).contains("gravity"));
    assert_eq!(d["counts"], serde_json::json!({"not settled": 1}));
    assert_eq!(d["all_yes"], false);
}

#[test]
fn a_failing_effort_limits_row_agrees_with_effort_on_the_worst_margin() {
    let sc = Scratch::new("dyn-effort-worst-witness");
    for (name, shape) in [("box", "(move (box 20 300 10) 0 150 0)"), ("cyl", "(move (rotate-x (cylinder-z 8 300) 90) 0 150 0)")] {
        let f = sc.model(
            &format!("pendulum-{name}.ink"),
            &format!(
                r#"(import "std")
(gravity 0 0 -9.81m/s2)
(t-span 0 2s)
(body bar (shape {shape}) (attr density 2.7g/cm3))
(assembly (pendulum (angle 0)) (instance bar bar (at (rot-x -90)) (turn z angle) (effort-limits -100N*mm 100N*mm)))
(assembly root (instance p (pendulum (* 60 (sin (* 180deg/s t))))))"#
            ),
        );
        let req = sc.ink(["require", &f]).any();
        let eff = sc.ink(["effort", &f]).ok();
        let row = claim(&req, "effort-limits:root/p/bar");
        let margin = &eff["actuators"][0]["margin"];
        assert_eq!(verdict(row), "fails estimate", "{name}: {}", pretty(row));
        let want = n(&margin["margin"]);
        let got = n(&row["value"]);
        let t_req = n(&row["t"]);
        let t_eff = n(&margin["t"]);
        assert!(
            close(got, want, 1e-3) && (t_req % 1.0 - 0.5).abs() < 0.02 && (t_eff % 1.0 - 0.5).abs() < 0.02,
            "{name}: require ({got} at t={t_req}) vs effort ({want} at t={t_eff}):\n{}\n{}",
            pretty(row),
            pretty(margin)
        );
    }
}
