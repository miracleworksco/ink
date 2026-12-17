use super::*;

const WITHDRAW: &str = "(import \"std\")\n(def out (ranged 0 50))\n(def tool (move (cylinder-z 3 20) 0 0 (+ 10 out)))\n\
(def ledge (move (box 20 20 4) 6 0 43))\n(require withdraws (disjoint tool ledge))\n";

fn msg(d: &Value) -> String {
    d["error"]["message"].as_str().unwrap_or("").to_string()
}

#[test]
fn a_ranged_value_stays_ranged_under_nominal_and_refuses_a_param_where_claims_are_answered() {
    let s = Scratch::new("withdraw");
    let w = s.model("withdraw.ink", WITHDRAW);
    let (a, b) = (ink(["require", &w]), ink(["require", &w, "--nominal"]));
    let (a, b) = (&a["requirements"][0], &b["requirements"][0]);
    let out = num(&b["params"]["out"]);
    assert!(
        verdict(a) == "fails"
            && verdict(b) == "fails"
            && 21.0 < out
            && out < 45.0
            && b["param_spans"].as_object().map(|o| o.len()) == Some(1)
            && nums(&b["param_spans"]["out"]) == Some(vec![0.0, 50.0]),
        "{}\n{}",
        pretty(a),
        pretty(b)
    );
    for c in ["require", "interfere"] {
        let e = &ink_err([c, &w, "--param", "out=25"])["error"];
        assert!(e["message"].as_str().unwrap_or("").contains("'out' is (ranged 0 50)") && e["hint"].as_str().unwrap_or("").contains("ink eval"), "{c}: {}", pretty(e));
    }
    let inside = |p: &[&str]| {
        let mut args = vec!["eval", &w, "--target", "tool", "--points", "[[0,0,35]]"];
        args.extend_from_slice(p);
        records(&ink(args)["targets"][0]["results"])[0]["inside"].clone()
    };
    assert!(inside(&[]) == false && inside(&["--param", "out=25"]) == true, "eval at the witness's value, then at out=25");
    let far = msg(&ink_err(["eval", &w, "--param", "out=80"]));
    assert!(far.contains("lies in [0, 50]"), "{far}");
}

/// A manual once printed a 30 x 30 x 4 plate's bounds, 31 x 31 x 5, as its size: the answer now says what its box is.
#[test]
fn bounds_says_its_box_is_an_outer_envelope() {
    let s = Scratch::new("bounds-envelope");
    let d = ink(["bounds", &s.model("plate.ink", "(import \"std\")\n(body plate (shape (box 30 30 4)))\n")]);
    let (t, num) = (&d["targets"][0], |v: &Value| v.as_f64().unwrap());
    let cell = num(&t["cell"]);
    for (axis, true_size) in [30.0, 30.0, 4.0].into_iter().enumerate() {
        let size = num(&t["size"][axis]);
        assert!(size > true_size && size <= true_size + 2.0 * cell, "axis {axis}: {size} about a part of {true_size} on cells of {cell}");
    }
    let said = d["envelope"].as_str().unwrap();
    assert!(said.starts_with("outer: each box encloses its target") && said.contains("Not the part's dimensions") && !said.contains("  "), "{said}");
}

/// A local `thread-iso` once replaced std's with nothing said: a tapped hole became a 0.1 mm sphere.
#[test]
fn check_lists_the_std_names_a_file_gives_its_own_meaning() {
    let s = Scratch::new("replaces-std");
    let own = s.model("own.ink", "(import \"std\")\n(fn thread-iso (d p) (sphere 0.1))\n(def gt2-2mm 9)\n(fn mine (a) a)\n(body tap (shape (thread-iso 3 0.5)))\n");
    let d = ink(["check", &own]);
    assert_eq!(d["replaces_std"], serde_json::json!(["gt2-2mm", "thread-iso"]), "{}", pretty(&d));
    let plain = s.model("plain.ink", "(import \"std\")\n(fn mine (a) a)\n(body tap (shape (thread-iso 3 0.5)))\n");
    let d = ink(["check", &plain]);
    assert!(d["ok"] == true && d.get("replaces_std").is_none(), "{}", pretty(&d));
    // Its own names alone: not what a file it imports defines (listed with --imports), and none where std is not imported.
    let over = s.model("over.ink", "(import \"std\")\n(import \"own.ink\")\n(def here2 1)\n");
    assert_eq!(ink(["check", &over, "--imports"])["replaces_std"], serde_json::json!(["here2"]));
    let bare = s.model("bare.ink", "(fn thread-iso (d p) (- (hypot x y z) d))\n(def gt2-2mm 9)\n");
    assert!(ink(["check", &bare]).get("replaces_std").is_none());
}

#[test]
fn check_lists_a_ranges_span_warns_of_its_use_at_load_and_shows_it_at_its_at() {
    let s = Scratch::new("ranged-check");
    let c = s.model(
        "cond.ink",
        "(import \"std\")\n(def out (ranged 0 50 10))\n(def tool (check (value (- 40 out) > 0) (move (cylinder-z 3 20) 0 0 (+ 10 out))))\n\
(def ledge (move (box 20 20 4) 6 0 43))\n(require withdraws (disjoint tool ledge))\n(def n (len (range (floor (/ out 10)))))\n",
    );
    let (at, hi) = (ink(["check", &c]), ink(["check", &c, "--param", "out=45"]));
    let ranged: Vec<Option<Vec<f64>>> = at["params"].as_array().unwrap().iter().map(|p| nums(&p["ranged"])).collect();
    let warns = |d: &Value| d["warnings"].as_array().map_or(vec![], |w| w.iter().map(|x| x.as_str().unwrap().to_string()).collect::<Vec<_>>());
    let (wa, wh) = (warns(&at), warns(&hi));
    assert!(ranged == [Some(vec![0.0, 50.0])], "its range: {}", pretty(&at["params"]));
    assert!(wa.iter().any(|x| x.contains("'out' is (ranged lo hi), but its value is used at load time")), "{wa:?}");
    assert!(wh.len() == wa.len() + 1, "its condition fails at --param out=45: {wh:?} vs {wa:?}");
    let shown = ink(["eval", &c, "--target", "tool", "--points", "[[0,0,25]]"]);
    assert!(records(&shown["targets"][0]["results"])[0]["inside"] == true, "shown at its at (10): {}", pretty(&shown));
}

#[test]
fn nothing_narrows_a_ranged_value_neither_another_name_nor_a_4th_view_element() {
    let s = Scratch::new("ranged-narrow");
    let old = s.model(
        "old-view.ink",
        "(import \"std\")\n(param s 0 (tol 0 1))\n(def c (subtract (box 20 20 20) (box 12 12 12)))\n\
(require a (empty (hidden c (box 20 20 20) (clear-air c (box 20 20 20) 0.5) (vec (vec 0 0 1 s)))))\n",
    );
    let eo = msg(&ink_err(["check", &old]));
    assert!(eo.contains("drop its 4th element"), "{eo}");
    let al = s.model("alias.ink", "(import \"std\")\n(def u (ranged 0 1))\n(def u2 u)\n(def n (if (< u 0.5) 0 1))\n(def s (sphere (+ 1 n u)))\n");
    let r = value_at(&al, "s", &serde_json::json!([0, 0, 0]), &["--param", "u=0.9"]);
    let e = msg(&ink_err(["eval", &al, "--target", "s", "--points", "[[0,0,0]]", "--param", "u2=0.9"]));
    assert!((r + 2.9).abs() < 1e-9, "--param u=0.9 reaches n (load time): {r}");
    assert!(e.contains("another name for the (ranged lo hi) 'u'"), "{e}");
}

#[test]
fn a_claims_generated_range_name_leaves_param_to_the_param_of_its_name() {
    let s = Scratch::new("ranged-names");
    let t = s.model("travel.ink", "(require travel (value (ranged 0 1) <= 1))\n(param travel 10)\n(def reading travel)\n");
    let o = serde_json::json!([0, 0, 0]);
    let r = value_at(&t, "reading", &o, &["--param", "travel=0.75"]);
    let mut names: Vec<String> = ink(["check", &t])["params"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect();
    names.sort();
    let generated = s.model("gen.ink", "(import \"std\")\n(def r (sphere (+ 1 (ranged 0 1))))\n");
    let looked = [value_at(&generated, "r", &o, &[]), value_at(&generated, "r", &o, &["--param", "r 0=0.5"])];
    assert!(r == 0.75 && names == ["travel", "travel 0"] && looked == [-1.0, -1.5], "{r} {names:?} {looked:?}");
}

#[test]
fn an_access_claim_fails_under_nominal_its_views_named_by_the_claim() {
    let d = ink(["require", &root("examples/machining-access.ink"), "--nominal", "--name", "t-slot-reaches"]);
    let a = &d["requirements"][0];
    let mut params: Vec<&str> = a["params"].as_object().unwrap().keys().map(String::as_str).collect();
    params.sort();
    assert!(verdict(a) == "fails" && params == ["t-slot-reaches 0", "t-slot-reaches 1"], "{}", pretty(a));
}

#[test]
fn distance_answers_at_the_values_asked_not_over_a_range() {
    let s = Scratch::new("ranged-distance");
    let dm = s.model(
        "dist.ink",
        "(import \"std\")\n(def out (ranged 0 50))\n(def tool (move (cylinder-z 3 20) 0 0 (+ 10 out)))\n\
(def ledge (move (box 20 20 4) 30 0 43))\n(def n (len (range (floor (/ out 10)))))\n",
    );
    for (x, want) in [(0, 27.0), (50, 17.69)] {
        let d = ink(["distance", &dm, "--a", "tool", "--b", "ledge", "--param", &format!("out={x}")]);
        let d = &d["distance"];
        assert!(num(&d["lower_proven"]) <= want && want <= num(&d["upper_witness"]), "out={x}: {want} not in {}", pretty(d));
    }
}
