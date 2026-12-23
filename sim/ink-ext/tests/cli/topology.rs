use crate::any_has;
use crate::common::*;
use serde_json::Value;

/// A study and a topology imported under a namespace once asked the document for themselves by the names
/// they were written with: "no study named 'working' (the document's study names: dut.working)".
#[test]
fn a_study_and_a_topology_imported_under_a_namespace_run_by_their_kept_names() {
    let s = Scratch::new("topology-namespace");
    let own = s.model(
        "design.ink",
        "(import \"std\")\n(def bar (move (box 60 10 10) 30 0 0))\n\
         (study working (shape bar) (elastic (material \"aluminum-6061\")) (fix wall (- x 1)) (load tip (force 0 0 -50N) (region (- 59 x))) (res 2.5))\n\
         (topology lighter (study working) (volume-fraction 0.5) (iterations 8))\n\
         (def kept (study-field lighter density))\n(require strong (min-safety-factor working > 2.2))\n",
    );
    let direct = s.ink(["require", &own]).ok();
    let wrapper = s.model("wrapper.ink", "(import \"std\")\n(import \"design.ink\" as dut)\n(require margin (min-safety-factor dut.working > 2.2))\n");
    let d = s.ink(["require", &wrapper]).ok();
    let (own, imported) = (&direct["requirements"][0], &d["requirements"][0]);
    assert!(own["verdict"] == "yes" && imported["verdict"] == "yes" && own["value"] == imported["value"], "{}\n{}", pretty(&direct), pretty(&d));
}

#[test]
fn a_topology_out_of_iterations_says_it_had_not_settled_unless_keep_fills_its_budget() {
    let s = Scratch::new("topology-layout");
    let lay = s.model(
        "layout.ink",
        "(import \"std\")\n(def domain (move (box 12 1 4) 6 0.5 2))\n\
         (study mbb (shape domain) (elastic (E 1MPa) (nu 0.3)) (fix sym (- x 0.25) (dofs x)) (fix roller (max (- 11.75 x) (- z 0.25)) (dofs z))\n\
         \x20 (load top (force 0 0 -1N) (region (max (- x 0.25) (- 3.75 z)))) (res 1))\n\
         (topology s (study mbb) (volume-fraction 0.5) (iterations 3) (filter 1.5))\n\
         (topology full (study mbb) (volume-fraction 0.3) (iterations 3) (keep (- z 3)))\n",
    );
    let d = s.ink(["topology", &lay, "--name", "s"]).ok();
    assert!(
        d["accuracy"].is_null()
            && d["estimate"].as_str().is_some_and(|e| e.contains("not a bound"))
            && d["method"].as_str().is_some_and(|m| m.contains("local search") && m.contains("not the extracted part's")),
        "{}",
        pretty(&d)
    );
    let t = &d["results"];
    assert!(
        num(&t["iterations"]) == 3.0 && t["settled"] == false && any_has(&d["warnings"], "had not settled"),
        "a topology out of iterations counts its updates and says it had not settled: {}\n{}",
        pretty(t),
        pretty(&d["warnings"])
    );
    let w = s.ink(["topology", &lay, "--name", "full"]).ok()["warnings"].clone();
    assert!(
        any_has(&w, "nothing is left to optimize") && !any_has(&w, "give it more iterations"),
        "a topology whose keep fills its budget says so, not to give it more iterations: {}",
        pretty(&w)
    );
}

#[test]
fn an_imported_topology_lays_out_its_own_study() {
    let s = Scratch::new("topology-imported");
    let study = |load: &str| {
        format!(
            "(def domain (move (box 12 1 4) 6 0.5 2))\n(study mbb (shape domain) (elastic (E 1MPa) (nu 0.3)) (fix sym (- x 0.25) (dofs x)) (fix roller (max (- 11.75 x) (- z 0.25)) (dofs z))\n\
             \x20 (load top (force 0 0 {load}) (region (max (- x 0.25) (- 3.75 z)))) (res 1))\n"
        )
    };
    let child = s.model("child.ink", &format!("(import \"std\")\n{}(topology layout (study mbb) (volume-fraction 0.5) (iterations 3) (filter 1.5))\n", study("-1N")));
    let own = s.ink(["topology", &child, "--name", "layout"]).ok();
    let compliance = |d: &Value| d["results"]["compliance_nmm"].as_f64().unwrap_or(f64::NAN);
    for parent in ["(import \"child.ink\" as child)\n".to_string(), format!("(import \"std\")\n(import \"child.ink\" as child)\n{}", study("-10N"))] {
        let p = s.model("parent.ink", &parent);
        let d = s.ink(["topology", &p, "--name", "child.layout"]).ok();
        assert!(compliance(&d) == compliance(&own) && compliance(&own).is_finite(), "{parent}\nown: {}\nimported: {}", pretty(&own), pretty(&d));
    }
}

#[test]
fn a_layout_says_where_its_part_buckles_at_its_loads() {
    let s = Scratch::new("topology-buckle");
    let column = |force: &str| {
        format!(
            "(import \"std\")\n(def domain (move (box 80 6 6) 40 0 0))\n\
             (study press (shape domain) (elastic (E 2000MPa) (nu 0.3)) (fix base (- x 1)) (load top (force -{force} 0 0) (region (- 79 x))) (res 1))\n\
             (topology column (study press) (volume-fraction 0.4) (iterations 30))\n"
        )
    };
    let heavy = s.ink(["topology", &s.model("heavy.ink", &column("800N")), "--name", "column"]).ok();
    let factor = &heavy["results"]["part_buckling_factor"];
    assert!(num(&factor[0]) > 0.0 && num(&factor[1]) < 0.05 && any_has(&heavy["warnings"], "its part buckles: the loads may reach its linear buckling load"), "{}", pretty(&heavy));
    let light = s.ink(["topology", &s.model("light.ink", &column("0.1N")), "--name", "column"]).ok();
    assert!(num(&light["results"]["part_buckling_factor"][0]) > 1.0 && !any_has(&light["warnings"], "buckle"), "{}", pretty(&light));
}

#[test]
fn a_topology_whose_solve_does_not_converge_is_an_error() {
    let s = Scratch::new("topology-not-converged");
    let f = s.model(
        "layout.ink",
        "(import \"std\")\n(study mbb (shape (move (box 12 1 4) 6 0.5 2)) (elastic (E 1MPa) (nu 0.4999999)) (fix wall (- x 0.25))\n\
         \x20 (load top (force 0 0 -1N) (region (- 3.75 z))) (res 1))\n\
         (topology s (study mbb) (volume-fraction 0.5) (iterations 1))\n",
    );
    let r = s.ink(["topology", &f]).run();
    let d = r.json();
    assert!(r.code == Some(1) && d["ok"] == false && d.get("results").is_none(), "{:?}: {}", r.code, pretty(&d));
    let says = |key: &str, parts: &[&str]| {
        let text = d["error"][key].as_str().unwrap_or_default();
        assert!(parts.iter().all(|p| text.contains(p)), "{key}: {text}");
    };
    says("message", &["topology 's' failed on cells of 1", "did not reach its tolerance", "relative residual"]);
    says("hint", &["ink solve FILE --study mbb", "--res MM"]);
}
