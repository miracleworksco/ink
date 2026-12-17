//! Units and material inputs through a flow's form: the language's checks,
//! read where a flow's pressure and fluid take them (the release's
//! studies.rs checks the same through a heat study).

use crate::common::*;

/// A message holding each of `parts`.
#[track_caller]
fn message_has(v: &serde_json::Value, parts: &[&str]) {
    let m = v.as_str().unwrap_or_default();
    assert!(parts.iter().all(|p| m.contains(p)), "{m:?} lacks one of {parts:?}");
}

#[test]
fn flow_pressure_uses_the_unit_carried_by_the_value() {
    let s = Scratch::new("pressure-values");
    let flow = "(flow feed (shape (box 8 4 4)) (fluid oil) (inlet in (region (+ x 3)) (flow-rate 10mm3/s)) (outlet out (region (- 3 x)) (pressure EXPR)) (res 1))";
    s.model("f.ink", "(fn identity (p) p)");
    let model = |decl: &str, expr: &str| s.model("flow.ink", &format!("(import \"std\") (import \"f.ink\") (param p {decl}) {}", flow.replace("EXPR", expr)));
    let m = model("0.1bar", "(+ (identity p) 0.001MPa)");
    let d = s.ink(["check", &m, "--param", "p=20000"]).err();
    message_has(&d["error"]["message"], &["0.1bar", "p=20000"]);
    s.ink(["check", &m, "--param", "p=20000Pa"]).ok();
    let m = model("20000", "(+ (identity p) 0.001MPa)");
    let d = s.ink(["check", &m]).err();
    // A bare number beside a pressure says no unit: refused where they are added, not read as MPa.
    message_has(&d["error"]["message"], &["'+' takes values of one quantity", "(identity p) is a bare number"]);
    // A bare number times a pressure is that pressure scaled, said in its unit: 20000 times 2 MPa is 40000 MPa as
    // written, not a bare 40000 (the language's one arithmetic for units: kernel IR, Units).
    s.ink(["check", &model("20000", "(* p 2MPa)")]).ok();
    for expr in ["(* 2 p)", "(+ p 0)", "(max p 0)"] {
        s.ink(["check", &model("20bar", expr)]).ok();
    }
    let m = model("0.01MPa", "(+ p 0.001MPa)");
    message_has(&s.ink(["check", &m, "--param", "p=20000"]).err()["error"]["message"], &["0.01MPa", "p=20000 a unit"]);
    let m = model("0", "(identity p)");
    s.ink(["check", &m, "--param", "p=1MPa"]).ok();
    let d = s.ink(["check", &m, "--param", "p=1mm"]).err();
    message_has(&d["error"]["message"], &["pressure", "written 1mm", "--param p"]);
    // A bare branch beside a pressure is refused where it is written, not read as MPa at some value of p.
    let d = s.ink(["check", &model("1", "(select p 2 2MPa)")]).err();
    message_has(&d["error"]["message"], &["'select' takes values of one quantity", "2 is a bare number"]);
    let report = s.model("cases.ink", &format!(r#"(import "std") (param p 0MPa (cases (+ 2MPa 0.01))) {} (require active (value 1 > 0))"#, flow.replace("EXPR", "p")));
    let d = s.ink(["require", &report]).err();
    message_has(&d["error"]["message"], &["'+' takes values of one quantity", "0.01 is a bare number"]);
}

#[test]
fn flow_checks_the_material_input_in_the_claims_scope() {
    let s = Scratch::new("flow-transport-units");
    let flow =
        "(flow f (shape (box 8 4 4)) (fluid (viscosity prop) (density 1000kg/m3)) (inlet i (region (+ x 3)) (flow-rate 10mm3/s)) (outlet o (region (- 3 x)) (pressure 0)) (res 1))";
    let m = s.model("bad.ink", &format!("(import \"std\") (param prop 10000000000Pa*s) {flow}"));
    message_has(&s.ink(["check", &m]).err()["error"]["message"], &["prop=10000000000", "Pa*s", "0.0000001..1000000000"]);
    let form = flow.replace("(viscosity prop)", "(viscosity 1cP) (capacity prop)");
    for value in ["0", "0.0005", "4184000"] {
        let m = s.model("capacity.ink", &format!("(import \"std\") (param prop {value}J/kg/K) {form}"));
        message_has(&s.ink(["check", &m]).err()["error"]["message"], &[&format!("prop={value}"), "0.001..20000", "J/kg/K"]);
    }
    let m = s.model("capacity.ink", &format!("(import \"std\") (param prop 4184J/kg/K) {form}"));
    s.ink(["check", &m]).ok();
}

/// An inlet's speed may be a profile, a field of x y z, which says its
/// unit: one worked out of bare numbers, one of another quantity, one
/// changing in time and one not known at load time are refused where they
/// are written.
#[test]
fn an_inlet_profile_says_its_unit_and_holds_still() {
    let s = Scratch::new("inlet-profile-units");
    let model = |speed: &str| {
        s.model(
            "p.ink",
            &format!("(import \"std\") (flow p (shape (max (- (len2 y z) 2) (- (abs x) 4))) (fluid oil) (inlet in (region (+ x 3.5)) (speed {speed})) (outlet out (region (- 3.5 x))) (res 0.25))"),
        )
    };
    s.ink(["check", &model("(* 20mm/s (- 1 (/ (square (len2 y z)) 4)))")]).ok();
    s.ink(["check", &model("20mm/s")]).ok();
    let d = s.ink(["check", &model("(* 20 (- 1 (/ (square (len2 y z)) 4)))")]).err();
    message_has(&d["error"]["message"], &["speed takes a speed", "is a bare number"]);
    let d = s.ink(["check", &model("(* 20mm (- 1 (/ (square (len2 y z)) 4)))")]).err();
    message_has(&d["error"]["message"], &["speed"]);
    let d = s.ink(["check", &model("(* 20mm/s (+ 1 (/ t 1s)))")]).err();
    message_has(&d["error"]["message"], &["steady", "not of the time t"]);
    let d = s.ink(["check", &model("(* 20mm/s (+ 1 (/ t 1s)) (- 1 (/ (square y) 4)))")]).err();
    message_has(&d["error"]["message"], &["steady"]);
    // a param is known at load time; a conditional estimate is not (its
    // marker has no value then: the lattice would read it as 0), whatever
    // its condition, as a port's pressure refuses one
    let m = s.model(
        "q.ink",
        "(import \"std\") (param u 20mm/s) (flow p (shape (max (- (len2 y z) 2) (- (abs x) 4))) (fluid oil) (inlet in (region (+ x 3.5)) (speed (* u (- 1 (/ (square (len2 y z)) 4))))) (outlet out (region (- 3.5 x))) (res 0.25))",
    );
    s.ink(["check", &m]).ok();
    for when in ["(< 0 1)", "(< 1 0)", "(> (/ t 1s) 0)"] {
        for value in ["(* 20mm/s (- 1 (/ (square (len2 y z)) 4)))", "20mm/s"] {
            let d = s.ink(["check", &model(&format!("(estimate-when {value} {when} \"r\")"))]).err();
            message_has(&d["error"]["message"], &["known at load time"]);
        }
    }
}
