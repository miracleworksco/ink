//! std's `(shaft-coupling)`: the example reads it, it answers exactly as the relation written out does, it refuses a loss,
//! a pretension or a stiffness saying why, and a file's own `shaft-coupling` still shadows it.
use super::*;

const EXAMPLE: &str = "examples/shaft-coupling.ink";

/// The relation std's `(shaft-coupling)` stands for, written out as a file wrote it before std had one.
const BY_HAND: &str = r#"(fn hand-coupling ()
  (lambda (fa fb sa sb)
    (let ((o (get fa "origin")) (ax (get fa "z")))
      (relation shaft-coupling (couple (vec (vec "torque" o ax) (vec "torque" o (neg ax))) 0)))))
"#;

fn example() -> String {
    std::fs::read_to_string(root(EXAMPLE)).unwrap()
}

/// The example with its relation `relate` and its definitions `defs` after its span.
fn with(relate: &str, defs: &str) -> String {
    let src = example();
    assert!(src.contains("(t-span 0 1s)\n") && src.contains("(relate rotor drum (shaft-coupling))"), "{src}");
    src.replace("(t-span 0 1s)\n", &format!("(t-span 0 1s)\n{defs}")).replace("(relate rotor drum (shaft-coupling))", &format!("(relate rotor drum {relate})"))
}

fn effort(w: &Scratch, f: &str, t: f64) -> Value {
    let mut d = w.ink(["effort", f, "--t", &t.to_string()]).ok();
    d.as_object_mut().unwrap().remove("ms");
    d
}

/// Each requirement's name, status and value: what a design reads of them.
fn answers(d: &Value) -> Vec<(String, String, Value)> {
    d["requirements"].as_array().unwrap().iter().map(|r| (s(&r["name"]).to_string(), verdict(r), r["value"].clone())).collect()
}

/// By hand (the example's header): each joint holds its own part's weight (0.14 kg and 1 kg at 9.81), the motor passes the whole
/// effort, (10080 + 450000) g mm² x 2000 deg/s², and the coupling the drum's 450000 g mm² of it, nothing the other way.
#[test]
fn the_example_reads_stds_shaft_coupling_and_every_answer_is_the_hand_ones() {
    let w = Scratch::new("dyn-std-shaft-coupling");
    let f = w.model("shaft-coupling.ink", &example());
    assert!(!example().contains("(fn shaft-coupling"), "the example reads std's, not its own");
    let d = w.ink(["require", &f]).ok();
    assert!(d["all_yes"] == true && d["counts"]["yes"] == 4, "{}", pretty(&d));
    let alpha = 2000f64.to_radians();
    let e = effort(&w, &f, 0.5);
    let a = &e["actuators"][0];
    assert!(a["path"] == "root/h/rotor" && close(n(&a["effort"]), 1e-6 * (10080.0 + 450_000.0) * alpha, 1e-9), "{}", pretty(a));
    let c = &e["couplings"][0];
    let tq = c["torques"].as_array().unwrap();
    assert!(s(&c["relation"]).ends_with("(shaft-coupling)") && tq.len() == 2, "{}", pretty(c));
    assert!(close(n(&tq[0]), 1e-6 * 450_000.0 * alpha, 1e-9) && n(&tq[1]) == 0.0, "the drum's need one way, nothing back: {}", pretty(c));
    for (path, kg, mz) in [("root/h/rotor", 0.14, n(&a["effort"])), ("root/h/drum", 1.0, 0.0)] {
        let r = by(&e["reactions"], "path", path);
        let f: Vec<f64> = r["force"].as_array().unwrap().iter().map(n).collect();
        let weight = (f[0] * f[0] + f[1] * f[1]).sqrt();
        assert!(close(weight, kg * 9.81, 1e-6) && f[2] == 0.0, "{path} carries its own weight alone: {}", pretty(r));
        assert!((n(&r["moment"][2]) - mz).abs() <= 1e-9 * n(&a["effort"]), "{path}'s joint about the axis: {}", pretty(r));
    }
}

/// std's kind and the relation written out give the same effort, reactions and torques at every moment read, and the same
/// answer to every requirement, the motor's effort limits too (within 40 N mm, and failing at 15 under its 16.06).
#[test]
fn stds_shaft_coupling_answers_exactly_as_the_relation_written_out() {
    let w = Scratch::new("dyn-std-shaft-coupling-same");
    for (tag, limits) in [("roomy", "(effort-limits -40N*mm 40N*mm)"), ("tight", "(effort-limits -15N*mm 15N*mm)")] {
        let bounded = |src: String| src.replace("(effort-limits -40N*mm 40N*mm)", limits);
        let std = w.model(&format!("std-{tag}.ink"), &bounded(example()));
        let hand = w.model(&format!("hand-{tag}.ink"), &bounded(with("(hand-coupling)", BY_HAND)));
        for t in [0.0, 0.25, 0.5, 1.0] {
            let (a, b) = (effort(&w, &std, t), effort(&w, &hand, t));
            assert!(same(&a, &b), "{tag}, t {t}: std's\n{}\nagainst by hand\n{}", pretty(&a), pretty(&b));
        }
        let (a, b) = (answers(&w.ink(["require", &std]).any()), answers(&w.ink(["require", &hand]).any()));
        assert_eq!(a, b, "{tag}: std's against by hand");
        let limit = a.iter().find(|r| r.0 == "effort-limits:root/h/rotor").unwrap_or_else(|| panic!("{a:?}"));
        let want = if tag == "roomy" { "holds" } else { "fails" };
        assert!(limit.1.starts_with(want), "{tag}: {limit:?}");
    }
}

/// A shaft coupling passes its torque whole and is rigid: std's, given an efficiency or a stiffness, says why it takes none.
#[test]
fn stds_shaft_coupling_refuses_an_efficiency_or_a_stiffness_saying_why() {
    let w = Scratch::new("dyn-std-shaft-coupling-refuses");
    for (name, relate, why) in [
        ("lossy.ink", "(shaft-coupling 0.98)", "give no efficiency"),
        ("lossy2.ink", "(shaft-coupling 0.98 0.9)", "give no efficiency"),
        ("pretension.ink", "(shaft-coupling (held 10N))", "holds no pretension"),
        ("stiff.ink", "(shaft-coupling (tensile-stiffness 1000N))", "torsional stiffness is not modelled"),
    ] {
        let f = w.model(name, &with(relate, ""));
        let e = w.ink(["effort", &f]).err()["error"].clone();
        assert!(s(&e["message"]).contains(why), "{relate}: {}", pretty(&e));
    }
}

/// A file importing the example under a namespace once failed to load: the example's `(tension root/h/rotor
/// root/h/drum)` was looked for among `dut.root`'s relations by the path as written.
#[test]
fn a_file_importing_the_example_under_a_namespace_reads_its_frames() {
    let w = Scratch::new("dyn-std-shaft-coupling-imported");
    w.model("design.ink", &example());
    let wrapper = w.model(
        "wrapper.ink",
        "(import \"std\")\n(import \"design.ink\" as dut)\n(t-span 0 1s)\n(require origin (value (norm (get (frame-of dut.root/h/drum) \"origin\")) <= 1e-6))\n",
    );
    let d = w.ink(["require", &wrapper]).ok();
    assert!(d["all_proven"] == true && d["counts"]["yes"] == 1 && d["imported_not_run"] == 3, "{}", pretty(&d));
    // Its own run still passes the torque: the paths it wrote are its own file's.
    let d = w.ink(["require", &w.model("design.ink", &example())]).ok();
    assert!(d["all_yes"] == true && d["counts"]["yes"] == 4 && d.get("imported_not_run").is_none(), "{}", pretty(&d));
    // A load the imported file puts on its own root is not this file's, and is still said where this file places its part.
    w.model("loaded.ink", &format!("{}(load pay root/h/drum (force 0 -5N 0))\n", example()));
    let lift = w.model(
        "lift.ink",
        "(import \"std\")\n(import \"loaded.ink\" as dut)\n(gravity 0 -9.81m/s2 0)\n(t-span 0 1s)\n\
         (assembly (lift (a 0)) (instance drum dut.drum (at) (turn z a) (effort-limits -40N*mm 40N*mm)))\n(assembly root (instance l (lift (* 90 (/ t 1s)))))\n",
    );
    let left = w.ink(["check", &lift, "--load"]).ok()["loads_not_applied"].clone();
    assert!(left[0]["name"] == "pay" && left[0]["on"] == "dut.root/h/drum" && left[0]["here"] == serde_json::json!(["root/l/drum"]), "{}", pretty(&left));
}

/// A file defining its own `shaft-coupling` (here taking an argument std's refuses) reads its own, without conflict.
#[test]
fn a_files_own_shaft_coupling_shadows_stds() {
    let w = Scratch::new("dyn-std-shaft-coupling-shadow");
    let own = BY_HAND.replace("(fn hand-coupling ()", "(fn shaft-coupling (k)").replace("(relation shaft-coupling", "(relation own-coupling");
    let f = w.model("own.ink", &with("(shaft-coupling 1)", &own));
    let d = w.ink(["require", &f]).ok();
    assert!(d["all_yes"] == true && d["counts"]["yes"] == 4, "{}", pretty(&d));
    let e = effort(&w, &f, 0.5);
    let c = &e["couplings"][0];
    assert!(s(&c["relation"]).ends_with("(own-coupling)"), "the file's own relation: {}", pretty(c));
    let std = effort(&w, &w.model("std.ink", &example()), 0.5);
    assert!(same(&c["torques"], &std["couplings"][0]["torques"]) && same(&e["actuators"], &std["actuators"]), "{}\n{}", pretty(&e), pretty(&std));
    let check = w.ink(["check", &f]).ok();
    assert!(check["warnings"].as_array().is_none_or(|ws| ws.is_empty()), "no conflict: {}", pretty(&check));
}
