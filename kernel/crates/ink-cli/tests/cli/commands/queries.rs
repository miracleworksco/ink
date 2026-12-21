use super::*;
use serde_json::json;
use std::collections::HashMap;

#[test]
fn an_error_in_a_model_says_its_line() {
    let s = Scratch::new("arity");
    let bad = s.model("bad.ink", "(import \"std\")\n(body b (shape (sphere 1 2)))\n");
    let d = ink_err(["check", &bad]);
    assert!(d["error"]["at"]["line"] == 2, "{}", pretty(&d));
}

#[test]
fn a_cell_size_or_moment_that_is_not_a_finite_positive_number_is_refused() {
    let sphere = sphere();
    for v in ["0", "-1", "inf", "nan"] {
        let e = &ink_err(["require", &sphere, "--res", v])["error"];
        assert!(e["message"].as_str().unwrap().contains(&format!("--res expects a cell size above 0, got '{v}'")), "--res {v}: {}", pretty(e));
    }
    for v in ["nan", "inf"] {
        let e = &ink_err(["check", &sphere, "--t", v])["error"];
        assert!(e["message"].as_str().unwrap().contains(&format!("--t expects a moment, a finite number of seconds, got '{v}'")), "--t {v}: {}", pretty(e));
    }
}

fn refused(args: &[&str], says: &str, hint: Option<&str>) {
    let e = &ink_err(args)["error"];
    assert!(
        e["message"].as_str().unwrap().contains(says) && hint.is_none_or(|h| e["hint"].as_str().unwrap_or("").contains(h)),
        "ink {}: wanted {says:?} (hint {hint:?}):\n{}",
        args.join(" "),
        pretty(e)
    );
}

#[test]
fn an_option_a_command_does_not_read_or_reads_once_given_twice_or_a_stray_argument_is_refused() {
    let s = Scratch::new("options");
    let moving = s.model("moving-value.ink", "(require late (value t < 0.5s))\n");
    let sphere = sphere();
    let d = ink(["require", &moving, "--t-span", "0:1"]);
    assert_eq!(verdict(&d["requirements"][0]), "fails", "--t-span is read: {}", pretty(&d));
    // Comma syntax (`0,1` and `0s,1s`) works identically to colon syntax (`0s:1s`).
    for span in ["0,1", "0s,1s", "0s:1s"] {
        let d = ink(["require", &moving, "--t-span", span]);
        assert_eq!(verdict(&d["requirements"][0]), "fails", "--t-span {span} is read: {}", pretty(&d));
    }
    let jpg = s.path("x.jpg");
    let cases: &[(&[&str], &str, Option<&str>)] = &[
        (&["require", &moving, "--tspan", "0:1"], "unknown option --tspan for 'require'", Some("did you mean '--t-span'?")),
        (&["require", &moving, "--params", "r=2"], "unknown option --params for 'require'", Some("did you mean '--param'?")),
        (&["std", "extra"], "unexpected argument 'extra'", Some("ink std --section NAME")),
        (&["spec", "model.ink"], "unexpected argument 'model.ink'", Some("ink spec --section NAME; use ink check FILE")),
        (&["help", "--typo"], "unknown option --typo for 'help'", Some("'help' takes no options")),
        (&["help", "requir"], "no command 'requir'", Some("did you mean 'require'?")),
        (&["mesh", &sphere, "--format", "stl"], "unknown option --format for 'mesh'", Some("'mesh' writes .stl, .3mf or .glb, by --out's extension")),
        (&["render", &sphere, "--format", "png"], "unknown option --format for 'render'", Some("'render' writes .png, by --out's extension")),
        (&["render", &sphere, "--clean", "-o"], "--out (-o) takes a file, given none", Some("-o FILE: 'render' writes .png")),
        (&["mesh", &sphere, "-o", "--res", "2"], "--out (-o) takes a file, given none", Some("-o FILE: 'mesh' writes .stl, .3mf or .glb")),
        (&["mesh", &sphere, "--fromat", "stl"], "unknown option --fromat for 'mesh'", Some("'mesh' takes --compact --timeout --param --t --nominal --target --out --res")),
        (&["require", &moving, "--timeout", "0"], "--timeout expects seconds above 0", None),
        (&["require", &moving, "--timeout", "-2"], "--timeout expects seconds above 0", None),
        (&["require", &moving, "--timeout", "nope"], "--timeout nope: 'nope' is not a number: write a time like 5s, 5ms or 5min", None),
        (&["require", &moving, "--timeout", "5mm"], "--timeout takes a time", None),
        (&["spec", "--section", "nosuch"], "no section of the reference is called 'nosuch'", Some("ink spec --contents")),
        (&["check", &moving, "--res", "1"], "unknown option --res for 'check'", Some("--res is an option of")),
        (&["require", &moving, "--json"], "unknown option --json for 'require'", Some("'require' returns JSON by default. Omit --json")),
        (&["interfere", &sphere, "--json"], "unknown option --json for 'interfere'", Some("'interfere' returns JSON by default. Omit --json")),
        (&["spec", "--json"], "unknown option --json for 'spec'", Some("--json is an option of doctor, not of 'spec'")),
        (&["require", &moving, &sphere], &format!("unexpected argument '{sphere}'"), Some("usage: ink require")),
        (&["render", &sphere, "--out", &jpg], "render writes a PNG", None),
        (&["mesh", &sphere, "--accuracy", "nan"], "--accuracy must be 0 (uniform) or positive", None),
        (&["mesh", &sphere, "-o", "a.stl", "--out", "b.stl"], "--out takes one value, given 2: 'a.stl', 'b.stl'", Some("a call per value")),
        (
            &["render", &sphere, "--target", "a", "--target", "b"],
            "--target takes one value, given 2",
            Some("only --param and --keys repeat, and check's --name, require's --name, render's --hide"),
        ),
    ];
    for (args, says, hint) in cases {
        refused(args, says, *hint);
    }
    refused(&["check", &moving, "--name", "lat"], "no def named 'lat'", None);
    let stl = s.path("short.stl");
    let d = ink(["mesh", &sphere, "--res", "2", "-o", &stl]);
    assert!(d["out"] == stl.as_str() && std::fs::metadata(&stl).is_ok_and(|m| m.len() > 84), "{}", pretty(&d));
    let h = Ink::new(["help", "require"]).text();
    assert!(h.starts_with("usage: ink require <file.ink> [options]") && h.contains("  --imports ") && h.contains("  --param ") && h.contains("  --timeout "), "{h}");
}

#[test]
fn a_bad_option_value_or_name_says_which_and_how_to_fix_it() {
    let s = Scratch::new("bad-input");
    let m =
        s.model("parts/m.ink", "(import \"std\")\n(param width 40)\n(param label \"default\")\n(body plate (shape (box width width 5)))\n(body pin (shape (cylinder-z 2 10)))\n");
    std::fs::create_dir_all(s.path("parts/sub.ink")).unwrap();
    let (dir, png) = (s.path("parts"), s.path("x.png"));
    let ok = ink(["check", &m, "--param", "label=12:30:00"]);
    assert_eq!(ok["params"][1]["value"], "12:30:00", "{}", pretty(&ok));
    let cases: &[(&[&str], &str, Option<&str>)] = &[
        (&["check", &m, "--t", "abc"], "--t abc: 'abc' is not a number: write a", None),
        (&["check", &m, "--timeout", "5mmm"], "--timeout 5mmm: unknown unit 'mmm' in '5mmm': did you mean 'mm'?", None),
        (&["render", &m, "--cut", "z=abc", "-o", &png], "--cut z=abc: 'abc' is not a number", None),
        (&["check", &m, "--param", "=3"], "--param expects name=value or name=lo:hi, got '=3'", None),
        (&["check", &m, "--param", "width=1:2:3"], "--param width=1:2:3: a range is lo:hi, with one ':'", None),
        (&["check", &m, "--param", "depth=3"], "unknown param 'depth'. Its params: width, label", None),
        (&["bounds", &m, "--target", "rod"], "no body, assembly, or field def named 'rod'. Its bodies and assemblies: plate, pin", None),
        (&["check", &m, "--name", "widht"], "no def named 'widht'", Some("did you mean 'width'?")),
        (&["check", &m, "--name", "width"], "no def named 'width'", Some("'width' is a param, not a def")),
        (&["eval", &m, "--points", "[[0,0,0],[1,2]]"], "--points must be [x,y,z]", Some("point 1 (from 0) is [1,2]")),
        (&["eval", &m, "--points", "[1,\"bad\",3]"], "--points must be [x,y,z]", Some("coordinate 1 (from 0) is \"bad\"")),
        (&["eval", &m, "--points", "[1,2]"], "--points must be [x,y,z]", Some("got 2 elements ([1,2])")),
        (&["check", &dir], "cannot read", Some(&format!("{dir} is a directory: name a model file in it (1 .ink: \"{dir}/m.ink\")"))),
        (&["check", "/"], "cannot read", Some("/ is a directory, with no .ink file in it: name a model file")),
        // Finer than this ran on without end: the quadtree's side doubled past i64.
        (&["slice", &m, "--target", "plate", "--res", "1e-300"], "--res 1e-300 gives 4e301 cells across 'plate'; the limit is 4.61e18", Some("give --res 8.69e-18 or coarser")),
        (&["components", &m, "--target", "plate", "--res", "1e-300"], "res 1e-300 gives 4e301 cells across the shape; the limit is 20000", Some("give res 0.00201 or coarser")),
        (&["std", "--section", "boxx"], "std has no section or definition called 'boxx'", Some("did you mean 'box'?")),
    ];
    for (args, says, hint) in cases {
        refused(args, says, *hint);
    }
}

#[test]
fn a_mesh_of_empty_targets_names_them_and_why() {
    let s = Scratch::new("empty-mesh");
    let m = s.model("apart.ink", "(import \"std\")\n(body set (shape (max (box 2 2 2) (move (box 2 2 2) 10 0 0))))\n");
    refused(&["mesh", &m, "--out", &s.path("set.stl")], "nothing to mesh: every target is empty (set)", Some("a union is their min"));
}

#[test]
fn assert_keys_pick_each_claims_fields() {
    let s = Scratch::new("assert-keys");
    let m = s.model("two.ink", "(import \"std\")\n(param w 4)\n(require wide (value w > 3))\n(require solid (subset (box 1 1 1) (box 2 2 2)))\n");
    let d = ink(["require", &m, "--keys", "status"]);
    assert!(d["requirements"] == json!([{"name": "wide", "status": "holds"}, {"name": "solid", "status": "holds"}]) && d["all_yes"] == true, "{}", pretty(&d));
    refused(&["require", &m, "--keys", "statu"], "--keys: no record has 'statu'", Some("keys here: name, verdict"));
}

#[test]
fn check_polygon_level_keeps_the_chord_and_disc() {
    let s = Scratch::new("check-polygon-level");
    let m = s.model("arc.ink", "(def path (vec (vec -2 0 .25) (vec 2 0 0) (vec 0 4 0)))\n(def flat (vec (vec 0 0 0) (vec 1 0 0) (vec 0 1 0)))\n");
    let d = ink(["check", &m, "--name", "path", "--polygon-level", "0.5"]);
    let terms = d["polygon_level"]["region"]["all"].as_array().unwrap();
    assert!(terms.iter().any(|a| a["any"][0]["half_plane"]["offset"] == 0.5 && a["any"][1]["disc"]["radius"] == 4.75), "{}", pretty(&d));
    refused(&["check", &m, "--polygon-level", "0.5"], "--polygon-level needs --name", None);
    refused(&["check", &m, "--name", "flat", "--polygon-level", "0.5"], "expected a polygon with circular arcs", None);
    let moving = s.model("moving.ink", "(def path (vec (vec -2 0 (+ .25 (/ t 1s))) (vec 2 0 0) (vec 0 4 0)))\n");
    refused(&["check", &moving, "--name", "path", "--polygon-level", "0.5"], "a polygon's points must be known at load time", None);
}

#[test]
fn check_names_one_defs_value_whole() {
    let s = Scratch::new("check-name");
    let m = s.model("defs.ink", "(param w 40)\n(def half (/ w 2))\n(def many (map (lambda (i) (* i half)) (range 200)))\n");
    let d = ink(["check", &m, "--name", "half", "--param", "w=10"]);
    assert!(d["name"] == "half" && d["value"] == 5.0, "{}", pretty(&d));
    let both = ink(["check", &m, "--name", "half", "--name", "many", "--param", "w=10"]);
    let values = both["values"].as_array().unwrap();
    assert!(values.len() == 2 && values[0]["name"] == "half" && values[0]["value"] == 5.0 && values[1]["name"] == "many" && values[1]["value"][199] == 995.0, "{}", pretty(&both));
    refused(&["check", &m, "--name", "half", "--name", "hlf"], "no def named 'hlf'", None);
    let listed = ink(["check", &m]);
    let many = ink(["check", &m, "--name", "many"]);
    assert!(listed["defs"][1]["value"]["items"] == 200 && many["value"].as_array().map(Vec::len) == Some(200) && many["value"][199] == 3980.0, "{}", pretty(&many));
    let found = s.model(
        "found.ink",
        "(import \"std\")\n(def baked (grid-bake (sphere 2) (res 1)))\n(def b (bounds baked))\n\
         (def beside (at (move (nth (nth b 1) 0) 0 0)))\n",
    );
    let b = ink(["check", &found, "--name", "b"]);
    let kinds: Vec<&Value> = b["samples"].as_array().map_or(vec![], |x| x.iter().map(|x| &x["kind"]).collect());
    assert!(kinds == [&json!("bounds"), &json!("bake")], "{}", pretty(&b));
    let beside = ink(["check", &found, "--name", "beside"]);
    assert!(beside["samples"][0]["kind"] == "bounds" && beside["value"]["frame"]["origin"][0].as_f64().is_some(), "{}", pretty(&beside));
}

#[test]
fn a_claims_corner_is_a_point_or_a_vec_of_three_numbers() {
    let s = Scratch::new("corners");
    let m = s.model(
        "corners.ink",
        "(import \"std\")\n(def part (box 20 20 10))\n(def b (bounds part))\n(require listed (within part (-11 -11 -6) (11 11 6)))\n\
        (require vec (within part (vec -11 -11 -6) (vec 11 11 6)))\n(require boxed (within part (nth b 0) (nth b 1)))\n\
        (require called (within part ((lambda () (vec -11 -11 -6))) (vec 11 11 6)))\n",
    );
    let d = ink(["require", &m]);
    assert!(d["all_yes"] == true && d["requirements"].as_array().map(Vec::len) == Some(4), "{}", pretty(&d));
    let bad = s.model("short.ink", "(import \"std\")\n(require a (within (box 1 1 1) (vec 1 2) (1 1 1)))\n");
    refused(&["check", &bad], "expected a point, (x y z) or a vec of three numbers, got a vec of 2", None);
}

#[test]
fn eval_reads_points_from_a_file_beyond_what_argv_could_hold() {
    let s = Scratch::new("eval-file");
    let pts: Vec<Value> = (0..50000).map(|i| json!([i as f64 * 0.01, 0, 0])).collect();
    let path = s.model("points.json", &Value::Array(pts).to_string());
    let d = ink(["eval", &sphere(), "--points", &format!("@{path}")]);
    let n = d["targets"][0]["results"]["rows"].as_array().map_or(0, Vec::len);
    assert_eq!(n, 50000, "results for 50000 points");
}

#[test]
fn eval_keys_pick_nested_fields_and_compact_makes_a_table() {
    let sphere = sphere();
    let base = ["eval", &sphere, "--points", "[[3,4,0],[0,0,0]]", "--param", "r=10", "--keys"];
    let want = json!({"columns": ["value", "d_dparams.r"], "rows": [[-5.0, -1.0], [-10.0, -1.0]]});
    let out = Ink::new([&base[..], &["value,d_dparams", "--compact"][..]].concat()).text();
    let t: Value = serde_json::from_str(&out).unwrap();
    let t = &t["targets"][0]["results"];
    assert!(*t == want && out.matches('\n').count() == 4, "--keys picks keys, nested; --compact: a row per line: {out}");
    let d = ink([&base[..], &["value,d_dparams.r"][..]].concat());
    assert!(d["targets"][0]["results"] == want, "the same table without --compact: {}", pretty(&d["targets"][0]["results"]));
    let e = &ink_err(["eval", &sphere, "--points", "[[0,0,0]]", "--keys", "value,d_dparams.q"])["error"];
    assert!(*e == json!({"message": "--keys d_dparams.q: no param 'q'", "hint": "its params: r"}), "a rate of no param lists the params: {}", pretty(e));
    let e = &ink_err(["eval", &sphere, "--points", "[[0,0,0]]", "--keys", "valeu"])["error"];
    assert!(
        e["hint"].as_str().unwrap_or("").starts_with("did you mean 'value'? keys here: point, value, inside"),
        "an unknown key names the nearest, then the keys: {}",
        pretty(e)
    );
}

/// A target's rates are of the params that move it at one of the points (r
/// here, k there), and those --keys names (w, read nowhere); --all-params,
/// every param's.
#[test]
fn eval_rates_are_of_the_params_that_move_it() {
    let s = Scratch::new("eval-rates");
    let m = s.model("rates.ink", "(import \"std\")\n(param r 10)\n(param w 4)\n(param k 2)\n(body ball (shape (max (sphere r) (- 0 (+ x k)))))\n");
    let table = |pts: &str, extra: &[&str]| ink([&["eval", &m, "--points", pts, "--keys", "value,d_dparams"][..], extra].concat())["targets"][0]["results"].clone();
    let (one, two) = ("[[0,0,9]]", "[[0,0,9],[0,0,0]]");
    assert_eq!(table(one, &[]), json!({"columns": ["value", "d_dparams.r"], "rows": [[-1.0, -1.0]]}), "k is read but does not move it here, w is not read");
    assert_eq!(table(two, &[]), json!({"columns": ["value", "d_dparams.r", "d_dparams.k"], "rows": [[-1.0, -1.0, 0.0], [-2.0, 0.0, -1.0]]}));
    let all = json!({"columns": ["value", "d_dparams.r", "d_dparams.w", "d_dparams.k"], "rows": [[-1.0, -1.0, 0.0, 0.0], [-2.0, 0.0, 0.0, -1.0]]});
    assert_eq!(table(two, &["--all-params"]), all);
    let w = ink(["eval", &m, "--points", one, "--keys", "value,d_dparams.w"])["targets"][0]["results"].clone();
    assert_eq!(w, json!({"columns": ["value", "d_dparams.w"], "rows": [[-1.0, 0.0]]}), "a rate --keys names is answered, 0 or not");
}

/// Eval's targets are evaluated and tabled at once: each as it is alone, in
/// order, and a key no record has refused naming the keys asked before it.
#[test]
fn eval_of_every_target_is_each_target_evaluated_alone() {
    let s = Scratch::new("eval-targets");
    let m = s.model(
        "many.ink",
        "(import \"std\")\n(param r 10)\n(param w 4)\n\
         (body ball (shape (sphere r)) (attr guess (* r 2)) (attr label \"ball\") (attr spec (data name \"M3\" len 12)) (attr reach (- x r)))\n\
         (body cut (shape (subtract (box 20 20 20) (cylinder-z 4 30))) (attr info (data kind \"plate\")))\n\
         (body joined (shape (min (sphere 5) (move (box w w w) 6 0 0))))\n(body common (shape (max (sphere 8) (box 10 10 10))))\n\
         (body bent (shape (let ((k (* 0.1 w))) (warp (box 6 6 6) (+ x (* k y)) y z))))\n(body row (shape (repeat-x (box 2 2 2) 5)))\n\
         (body moving (shape (move (sphere 2) (* 10 (/ t 1s)) 0 0)))\n\
         (body odd (shape (max (box 12 12 12) (+ (box 10 10 10) (tag ratio (/ y (max x 0)))))))\n",
    );
    let pts = "[[0,0,0],[3,4,0],[12,0,0],[-7,1,2.5],[2,0,0],[5,0.5,0.25],[0,1,0]]";
    let names = ["ball", "cut", "joined", "common", "bent", "row", "moving", "odd"];
    for extra in [&[][..], &["--t", "0.3", "--param", "w=3"][..], &["--keys", "value,grad,attrs,d_dparams.w"][..]] {
        let all = ink([&["eval", &m, "--points", pts][..], extra].concat());
        let targets = all["targets"].as_array().unwrap();
        assert_eq!(targets.iter().map(|t| t["target"].as_str().unwrap()).collect::<Vec<_>>(), names, "{extra:?}");
        for (t, name) in targets.iter().zip(names) {
            let one = ink([&["eval", &m, "--points", pts, "--target", name][..], extra].concat());
            assert!(one["targets"][0] == *t, "{name} {extra:?}: alone\n{}\namong all\n{}", pretty(&one["targets"][0]), pretty(t));
        }
    }
    let d = ink(["eval", &m, "--points", pts, "--t", "0.3"]);
    let row = |target: usize, point: usize| d["targets"][target]["results"]["rows"][point].clone();
    let cols = &d["targets"][0]["results"]["columns"];
    assert!(
        *cols == json!(["point", "value", "inside", "grad", "d_dt", "d_dparams.r", "attrs.guess", "attrs.label", "attrs.reach"])
            && row(0, 1) == json!([[3.0, 4.0, 0.0], -5.0, true, [0.6000000000000001, 0.8, 0.0], 0.0, -1.0, 20.0, "ball", -7.0]),
        "a sphere's value, gradient, rates and attributes at (3, 4, 0), its data attribute left out unnamed: {}",
        pretty(&d["targets"][0]["results"])
    );
    assert!(num(&row(6, 5)[4]) < -9.0 && num(&row(6, 5)[4]) > -10.0, "moving at 10 mm/s, read from beside it: {}", pretty(&row(6, 5)));
    let undefined = &d["targets"][7]["results"]["undefined"];
    assert!(*undefined == json!([[0, ["division by zero in 'ratio'"]], [3, ["division by zero in 'ratio'"]], [6, ["division by zero in 'ratio'"]]]), "{}", pretty(undefined));
    refused(
        &["eval", &m, "--points", pts, "--keys", "value,attrs.spec"],
        "--keys: no record has 'attrs.spec'",
        Some("keys here: point, value, inside, grad, d_dt, attrs, d_dparams, attrs.spec, attrs.info. A dot"),
    );
}

#[test]
fn an_extrusion_bevels_the_ends_it_is_given() {
    let s = Scratch::new("chamfer-ends");
    let m = s.model(
        "c.ink",
        "(import \"std\")\n(def g (rect-2d 20 20))\n\
         (body top (shape (extrude-z-chamfer g 0 10 1.5)))\n(body bottom (shape (extrude-z-chamfer-ends g 0 10 1.5 0)))\n\
         (body both (shape (extrude-z-chamfer-ends g 0 10 1.5 1.5)))\n(body top-ends (shape (extrude-z-chamfer-ends g 0 10 0 1.5)))\n\
         (body square (shape (extrude-z-chamfer-ends g 0 10 0 0)))\n(body plain (shape (extrude-z g 0 10)))\n\
         (body moving (shape (extrude-z-chamfer-ends g 0 10 (* 1.5 (/ t 1s)) (* -1 (/ t 1s)))))\n",
    );
    let d = ink(["eval", &m, "--t", "1", "--points", "[[9.8,0,0.2],[9.8,0,9.8],[9,0,0.5],[0,5,5]]", "--keys", "value"]);
    let values: HashMap<String, Vec<f64>> = d["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["target"].as_str().unwrap().to_string(), t["results"]["rows"].as_array().unwrap().iter().map(|r| num(&r[0])).collect()))
        .collect();
    let inside = |k: &str| values[k][..2].iter().map(|v| *v < 0.0).collect::<Vec<_>>();
    assert_eq!([inside("top"), inside("bottom"), inside("both"), inside("square")], [[true, false], [false, true], [false, false], [true, true]], "{values:?}");
    assert!((values["bottom"][2]).abs() < 1e-12 && values.values().all(|v| (v[3] + 5.0).abs() < 1e-12), "on the bevel's face, and a distance inside: {values:?}");
    assert!(values["top-ends"] == values["top"] && values["square"] == values["plain"] && values["moving"] == values["bottom"], "{values:?}");
}

#[test]
fn bounds_of_a_target_enclose_its_shape() {
    let d = ink(["bounds", &shelf(), "--target", "bracket"]);
    let b = &d["targets"][0];
    assert!(num(&b["min"][0]) <= -17.0 && num(&b["max"][2]) >= 45.0 && num(&b["max"][2]) < 46.0, "{}", pretty(b));
}

#[test]
fn a_curved_bodys_volume_estimate_is_close() {
    let d = ink(["mass", &sphere(), "--res", "0.2"]);
    let v = &d["targets"][0]["volume"];
    let exact = 4.0 / 3.0 * std::f64::consts::PI * 20f64.powi(3);
    assert!((num(&v["estimate"]) - exact).abs() / exact < 1e-3, "{}", pretty(v));
}

#[test]
fn published_mass_is_exact_when_inertia_is_requested() {
    let dir = Scratch::new("published-mass-inertia");
    let m = dir.model(
        "part.ink",
        r#"(import "std")
        (body block (shape (subtract (box 27 45.4 10) (move (cylinder-x 4 50) 0 0 -2) (move (cylinder-z 1.5 5) 10 10 3))) (attr mass 54g))
        (assembly root (instance b block))"#,
    );
    let mass_only = ink(["mass", &m, "--keys", "mass"]);
    let with_inertia = ink(["mass", &m, "--keys", "mass,center_of_mass,inertia"]);
    assert!((num(&mass_only["targets"][0]["mass"]) - 54.0).abs() <= 1e-12, "{mass_only}");
    assert!((num(&with_inertia["targets"][0]["mass"]) - 54.0).abs() <= 1e-12, "{with_inertia}");
    assert!((num(&with_inertia["total"]["mass"]) - 54.0).abs() <= 1e-12, "{with_inertia}");
}

#[test]
fn published_density_carries_the_known_bodys_mass_bounds() {
    let dir = Scratch::new("published-remainder");
    let m = dir.model(
        "mass.ink",
        r#"(import "std")
        (body ball (shape (sphere 10)) (attr density 0.001g/mm3))
        (body plug (shape (box 2 2 2)))
        (assembly root (attr mass 4.19g) (instance b ball) (instance p plug (at (move 12 0 0))))"#,
    );
    let d = ink(["mass", &m, "--target", "root"]);
    let plug = &d["targets"][1];
    assert_eq!(plug["target"], "root/p");
    let (lo, hi) = (num(&plug["mass_bounds"][0]), num(&plug["mass_bounds"][1]));
    let exact = 4.19 - 4.0 * std::f64::consts::PI / 3.0;
    assert!(lo <= exact && exact <= hi && hi - lo < 0.1 * exact, "{plug}");
    let estimate = num(&plug["mass"]);
    assert!(lo <= estimate && estimate <= hi && plug.get("spread").is_none(), "{plug}");
}

#[test]
fn published_inner_mass_only_cancels_over_the_same_bodies_at_the_same_size() {
    let dir = Scratch::new("nested-mass");
    let configuration = dir.model("wide.json", r#"{"w":20}"#);
    let model = |children: &str, config: &str| {
        dir.model(
            "nested.ink",
            &format!(
                r#"
        (import "std") (param w 10)
        (body a (shape (box w 2 2))) (body b (shape (box 10 2 2))) (body extra (shape (box 2 2 2)))
        (assembly pair (attr mass 0.020g) (instance a a) (instance b b (at (move 0 10 0))))
        (assembly outer (attr mass 0.050g) {config} {children} (instance p extra (at (move 0 20 0))))"#
            ),
        )
    };
    let wide = format!(r#"(attr mass-params (read-json "{configuration}"))"#);
    for (children, config, expected) in
        [("(instance p1 pair) (instance p2 pair (at (move 30 0 0)))", "", 0.010), ("(instance a a)", "", 0.040), ("(instance pair pair)", wide.as_str(), 0.020)]
    {
        let m = model(children, config);
        let d = ink(["mass", &m, "--target", "outer/p"]);
        let p = &d["targets"][0];
        let (lo, hi) = (num(&p["mass_bounds"][0]), num(&p["mass_bounds"][1]));
        assert!(lo <= expected && expected <= hi && hi - lo < expected * 0.2, "{p}");
    }
}

#[test]
fn published_mass_feasibility_needs_separated_bounds() {
    let dir = Scratch::new("published-feasibility");
    for (shape, total) in [("(subtract (box 20 20 20) (sphere 8))", "5.855"), ("(sphere 10)", "4.189")] {
        let m = dir.model(
            "mass.ink",
            &format!(
                r#"(import "std")
            (body known (shape {shape}) (attr density 0.001g/mm3)) (body plug (shape (box 1 1 1)))
            (assembly root (attr mass {total}g) (instance b known) (instance p plug (at (move 12 0 0))))"#
            ),
        );
        let d = ink(["check", &m]);
        let mass = &d["assemblies"][0]["mass"];
        assert!(mass.get("met").is_some(), "{d}");
        if total == "5.855" {
            assert_ne!(mass["met"], true, "{d}");
        } else {
            assert_eq!(mass["met"], true, "{d}");
        }
    }
}

#[test]
fn a_published_remainder_encloses_the_mass_left_by_a_ball_and_its_fasteners() {
    let dir = Scratch::new("published-fasteners");
    let known = 0.001 * std::f64::consts::PI * (4.0 / 3.0 * 1000.0 + 4.0 * (2.0 * 0.4_f64.powi(2) + 0.5_f64.powi(2)));
    let remainder = 0.025;
    let total = known + remainder;
    let model = dir.model(
        "fasteners.ink",
        &format!(
            r#"(import "std")
            (body ball (shape (sphere 10)) (attr density 0.001g/mm3))
            (body pin (shape (cylinder-z 0.4 4)) (attr density 0.001g/mm3))
            (body bolt (shape (cylinder-z 0.5 4)) (attr density 0.001g/mm3))
            (body plug (shape (box 3 3 3)))
            (assembly root (attr mass {total}g) (instance b ball)
              (instance p1 pin (at (move 12 0 0))) (instance p2 pin (at (move 14 0 0)))
              (instance s bolt (at (move 16 0 0))) (instance p plug (at (move 20 0 0))))"#
        ),
    );
    let check = ink(["check", &model]);
    assert_eq!(check["assemblies"][0]["mass"]["met"], true, "{check}");
    let measured = ink(["mass", &model, "--target", "root/p"]);
    let plug = &measured["targets"][0];
    let (lo, hi) = (num(&plug["mass_bounds"][0]), num(&plug["mass_bounds"][1]));
    assert!(lo <= remainder && remainder <= hi && hi - lo <= 0.06 * remainder, "{plug}");
}

#[test]
fn an_outer_mass_reports_an_undecided_inner_mass_through_a_deforming_share() {
    let dir = Scratch::new("nested-mass-feasibility");
    // The known body weighs 5.8553394 g (a 20 mm cube less a ball of radius 8 at 0.001 g/mm3): 5.855 g is proven
    // outweighed, 5.85534 g straddles the boundary and propagates unresolved, and 5.900 g is met.
    for (total, inner_met, root_met) in [("5.855g", json!(false), Value::Null), ("5.85534g", Value::Null, Value::Null), ("5.900g", json!(true), json!(true))] {
        let model = dir.model(
            "nested.ink",
            &format!(
                r#"(import "std")
                (t-span 0 1s)
                (body known (shape (subtract (box 20 20 20) (sphere 8))) (attr density 0.001g/mm3))
                (body plug (shape (box (+ 3 (* 1mm/s t)) 3 3)))
                (body extra (shape (box 10 10 10)))
                (assembly inner (attr mass {total})
                  (instance b known) (instance p plug (at (move 12 0 0))))
                (assembly root (attr mass 9g)
                  (instance inside inner) (instance e extra (at (move 24 0 0))))"#
            ),
        );
        let check = ink(["check", &model]);
        let assemblies = check["assemblies"].as_array().unwrap();
        let mass = |name| &assemblies.iter().find(|a| a["name"] == name).unwrap()["mass"];
        assert_eq!(mass("inner")["met"], inner_met, "{check}");
        assert_eq!(mass("root")["met"], root_met, "{check}");
        if inner_met == json!(false) {
            assert!(mass("inner")["why"].as_str().unwrap().contains("more than its published 5.855 g"), "{check}");
        }
        if inner_met.is_null() {
            assert!(mass("inner")["why"].as_str().unwrap().contains("straddle"), "{check}");
        }
        if root_met.is_null() {
            assert!(mass("root")["why"].as_str().unwrap().contains("unresolved inner mass (inner.mass-density)"), "{check}");
        }
    }
}

#[test]
fn a_sheet_far_wider_than_thick_is_measured_within_its_bounds() {
    let dir = Scratch::new("thin-sheet");
    for shape in ["(box 150 150 0.25)", "(rotate-y (box 150 150 0.25) 30)"] {
        let m = dir.model("sheet.ink", &format!("(import \"std\")\n(body p (shape {shape}) (attr density 2.7g/cm3))\n"));
        let d = ink(["mass", &m]);
        let t = &d["targets"][0];
        let (mass, bounds) = (num(&t["mass"]), &t["mass_bounds"]);
        assert!(t.get("unsettled").is_none() && num(&bounds[0]) <= 15.1875 && 15.1875 <= num(&bounds[1]), "{shape}: {}", pretty(t));
        assert!((mass / 15.1875 - 1.0).abs() <= 0.02 && t.get("spread").is_none(), "{shape}: {}", pretty(t));
    }
}

#[test]
fn an_unbounded_targets_mass_has_no_bounds() {
    let dir = Scratch::new("unbounded-mass");
    let m = dir.model("half.ink", "(body half (shape x) (attr density 0.001g/mm3))\n");
    let d = ink(["mass", &m]);
    let t = &d["targets"][0];
    assert!(t["unbounded"] == true && t.get("mass_bounds").is_none() && t["volume"]["estimate"].is_null(), "{}", pretty(t));
}

#[test]
fn an_empty_instance_measured_once_gives_no_spread() {
    let dir = Scratch::new("empty-instance");
    let m = dir.model("empty.ink", "(import \"std\")\n(body gone (shape (max (sphere 1) (move (sphere 1) 5 0 0))))\n(assembly root (instance g gone))\n");
    let d = ink(["mass", &m, "--res", ".1"]);
    assert!(d["targets"].as_array().unwrap().iter().all(|t| t.get("spread").is_none()), "{}", pretty(&d));
}

#[test]
fn a_mass_key_no_target_has_is_refused() {
    let sphere = sphere();
    refused(&["mass", &sphere, "--res", "2", "--keys", "mass,absent"], "--keys: no record has 'absent'", Some("center_of_mass"));
    let d = ink(["mass", &sphere, "--res", "2", "--keys", "volume"]);
    let t = &d["targets"][0];
    assert!(t["target"].is_string() && t["volume"].is_object() && t.get("mass").is_none(), "{}", pretty(&d));
}

const ARM: [&str; 8] = ["slice", "", "--target", "bracket", "--axis", "z", "--at", "42"];

fn arm(extra: &[&str]) -> Value {
    let shelf = shelf();
    let mut args = ARM.to_vec();
    args[1] = &shelf;
    args.extend_from_slice(extra);
    ink(args)
}

#[test]
fn a_slice_gives_its_loops_areas_and_bounds_and_points_only_when_asked() {
    let d = arm(&[]);
    let want = 34.0 * 40.0 - 2.0 * std::f64::consts::PI * 2.75f64.powi(2);
    assert!((num(&d["area"]) - want).abs() < 2.0, "arm slice area {} vs {want}", d["area"]);
    let loops = records(&d["loops"]);
    let kinds: Vec<&str> = loops.iter().map(|l| l["kind"].as_str().unwrap()).collect();
    assert!(kinds.iter().filter(|k| **k == "outer").count() == 1 && kinds.iter().filter(|k| **k == "hole").count() == 2 && kinds.len() == 3, "outer and 2 holes: {kinds:?}");
    assert!(loops.iter().all(|l| l.get("points").is_none() && l["min"].as_array().map(Vec::len) == Some(2)), "{}", pretty(&d["loops"]));
    let t = arm(&["--keys", "kind,points", "--compact"]);
    let t = &t["loops"];
    assert!(
        t["columns"] == json!(["kind", "points"])
            && t["rows"].as_array().unwrap().iter().all(|r| r[1].as_array().is_some_and(|p| p.len() >= 4 && p[0].as_array().map(Vec::len) == Some(2))),
        "{}",
        pretty(t)
    );
    // --accuracy 0 keeps the points as sampled. Its fit's searches took their resolution from the accuracy, and
    // at 0 never ended: the command hung, past any --timeout.
    let u = arm(&["--keys", "kind,points", "--accuracy", "0", "--compact"]);
    let (sampled, simplified) = (u["loops"]["rows"].as_array().unwrap(), t["rows"].as_array().unwrap());
    assert_eq!(sampled.len(), 3, "{}", pretty(&u["loops"]));
    for (a, b) in sampled.iter().zip(simplified) {
        assert!(
            a[0] == b[0] && a[1].as_array().unwrap().len() >= b[1].as_array().unwrap().len(),
            "kept as sampled: {} points, simplified {}",
            a[1].as_array().unwrap().len(),
            b[1].as_array().unwrap().len()
        );
    }
}

#[test]
fn a_dxf_slice_is_one_closed_polyline_per_loop_at_the_models_accuracy() {
    let s = Scratch::new("dxf");
    let dxf = s.path("bracket.dxf");
    let d = arm(&["--out", &dxf]);
    assert!(d["res"] == 0.05 && d["accuracy"] == 0.025, "{}", pretty(&d));
    let text = std::fs::read_to_string(&dxf).unwrap();
    let lines: Vec<&str> = text.split('\n').collect();
    let pairs: Vec<(&str, &str)> = lines.as_chunks::<2>().0.iter().map(|&[a, b]| (a, b)).collect();
    let (mut polys, mut verts) = (vec![], vec![]);
    for (k, &p) in pairs.iter().enumerate() {
        if p == ("0", "POLYLINE") {
            polys.push(pairs[k + 1..k + 6].iter().copied().collect::<std::collections::HashMap<_, _>>());
        }
        if p == ("0", "VERTEX") {
            verts.push((pairs[k + 2].1.trim().parse::<f64>().unwrap(), pairs[k + 3].1.trim().parse::<f64>().unwrap()));
        }
    }
    let mm = pairs.windows(2).any(|w| w[0].1 == "$INSUNITS" && w[1].0 == "70");
    assert!(
        polys.len() == 3 && polys.iter().all(|p| p.get("8") == Some(&"bracket") && p.get("70") == Some(&"1")) && mm && pairs.last() == Some(&("0", "EOF")),
        "polylines {polys:?}, $INSUNITS {mm}, last {:?}",
        pairs.last()
    );
    let loops = records(&d["loops"]);
    let (b0, b1) = (&loops[0]["min"], &loops[0]["max"]);
    let inside = |x: f64, y: f64| num(&b0[0]) - 1e-9 <= x && x <= num(&b1[0]) + 1e-9 && num(&b0[1]) - 1e-9 <= y && y <= num(&b1[1]) + 1e-9;
    assert!(!verts.is_empty() && verts.iter().all(|&(x, y)| inside(x, y)), "vertices outside the outline's bounds {b0} {b1}");
}

fn dxf_entities(path: &str) -> Vec<(String, HashMap<String, String>)> {
    let text = std::fs::read_to_string(path).unwrap();
    let lines: Vec<&str> = text.split('\n').collect();
    let mut ents: Vec<(String, HashMap<String, String>)> = vec![];
    for &[c, v] in lines.as_chunks::<2>().0 {
        if c == "0" {
            ents.push((v.to_string(), HashMap::new()));
        } else if let Some(e) = ents.last_mut() {
            e.1.entry(c.to_string()).or_insert_with(|| v.to_string());
        }
    }
    ents
}

fn marked_box(s: &Scratch, name: &str, mark: &str) -> String {
    s.model(name, &format!("(import \"std\")\n(body flat (shape (box 40 20 2)) {mark})\n"))
}

#[test]
fn a_mark_sharing_a_cut_layer_is_refused() {
    let s = Scratch::new("dxf-clash");
    let out = s.path("clash.dxf");
    for mark in ["(mark flat (vec x -1))", "(mark FLAT (vec x -1))"] {
        let m = marked_box(&s, "clash.ink", mark);
        refused(&["slice", &m, "--target", "flat", "--out", &out], "would share DXF layer FLAT", Some("rename the mark"));
    }
}

#[test]
fn a_mark_ends_at_its_parts_bounds() {
    let s = Scratch::new("dxf-mark-bounds");
    let m = marked_box(&s, "scribe.ink", "(mark scribe (vec x -1))");
    let d = ink(["slice", &m, "--target", "flat", "--keys", "kind,points"]);
    let marks: Vec<Value> = records(&d["loops"]).into_iter().filter(|l| l["kind"] == "mark").collect();
    let ys: Vec<f64> = marks.iter().flat_map(|l| l["points"].as_array().unwrap().iter().map(|p| num(&p[1])).collect::<Vec<_>>()).collect();
    let (lo, hi) = ys.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &y| (a.min(y), b.max(y)));
    assert!(marks.len() == 1 && (lo + 10.0).abs() < 0.1 && (hi - 10.0).abs() < 0.1, "the mark from y {lo} to {hi}: {}", pretty(&d));
}

#[test]
fn a_curved_marks_dashes_run_on_across_its_vertices() {
    let s = Scratch::new("dxf-mark-circle");
    let m = s.model("circle.ink", "(import \"std\")\n(body flat (shape (box 60 60 2)) (mark circle (vec (- (len2 x y) 20) -1)))\n");
    let out = s.path("circle.dxf");
    ink(["slice", &m, "--target", "flat", "--out", &out]);
    let ents = dxf_entities(&out);
    let flags: Vec<(&str, &str)> = ents.iter().filter(|(t, _)| t == "POLYLINE").map(|(_, e)| (e["8"].as_str(), e["70"].as_str())).collect();
    assert_eq!(flags, [("flat", "1"), ("circle", "129")], "the outline closed; the mark closed, its linetype continuous");
}

const GRID_X: &str = "-0.019531249999989342";

#[test]
fn a_field_touching_zero_on_grid_corners_is_reported_and_one_crossing_there_draws_one() {
    let s = Scratch::new("dxf-mark-corner");
    for (g, lines) in [(format!("(neg (square (- x {GRID_X})))"), 0), (format!("(- x {GRID_X})"), 1)] {
        let m = marked_box(&s, "corner.ink", &format!("(mark m (vec {g} -1))"));
        let out = s.path("corner.dxf");
        let d = ink(["slice", &m, "--target", "flat", "--at", "0", "--res", "0.125", "--out", &out]);
        let on: Vec<(String, String)> = dxf_entities(&out).into_iter().filter(|(t, _)| t == "POLYLINE" || t == "LINE").map(|(t, e)| (t, e["8"].clone())).collect();
        let marks = on.iter().filter(|(_, l)| l == "m").count();
        let reported = !d["unresolved"].is_null();
        assert!(on.iter().all(|(t, l)| l == "m" && t == "LINE" || l == "flat" && t == "POLYLINE"), "{g}: {on:?}");
        assert!(if lines == 0 { marks == 0 || reported } else { marks == lines && !reported }, "{g}: {on:?} {}", pretty(&d));
    }
}

#[test]
fn an_outline_touching_zero_on_grid_corners_is_one_loop_or_reported() {
    let s = Scratch::new("slice-corner");
    let m = s.model("slit.ink", &format!("(import \"std\")\n(body flat (shape (max (box 40 20 2) (neg (square (- x {GRID_X}))))))\n"));
    let d = ink(["slice", &m, "--target", "flat", "--at", "0", "--res", "0.125"]);
    let kinds: Vec<Value> = records(&d["loops"]).iter().map(|l| l["kind"].clone()).collect();
    assert!(kinds == [json!("outer")] && (num(&d["area"]) - 800.0).abs() < 1.0 || !d["unresolved"].is_null(), "{}", pretty(&d));
}

#[test]
fn a_mark_in_the_slice_plane_draws_nothing_and_leaves_the_cut() {
    let s = Scratch::new("dxf-mark-plane");
    let m = marked_box(&s, "plane.ink", "(mark level (vec z -1))");
    let out = s.path("plane.dxf");
    let d = ink(["slice", &m, "--target", "flat", "--at", "0", "--out", &out]);
    let ents = dxf_entities(&out);
    let on: Vec<(&str, &str)> = ents.iter().filter(|(t, _)| t == "POLYLINE" || t == "LINE").map(|(t, e)| (t.as_str(), e["8"].as_str())).collect();
    assert!(on == [("POLYLINE", "flat")] && d["loop_count"] == 1, "{on:?}: {}", pretty(&d));
}

#[test]
fn a_sheets_dxf_has_its_bend_lines_dashed_on_a_layer_of_their_own() {
    let s = Scratch::new("dxf-bends");
    let m = s.model(
        "u.ink",
        "(import \"std\")\n\
         (def S (sheet (polygon (vec (vec 0 0) (vec 60 0) (vec 60 40) (vec 0 30))) (vec (move (circle-2d 2) 10 15 0)) 2 0.4\n\
           (vec (sheet-bend (vec 30 50) (vec 30 0) 90 2) (sheet-bend (vec 45 50) (vec 45 0) 90 2))))\n\
         (body flat (shape (sheet-flat S)) (mark bend (sheet-bend-lines S)))\n",
    );
    let dxf = s.path("u.dxf");
    let d = ink(["slice", &m, "--target", "flat", "--out", &dxf]);
    let ents = dxf_entities(&dxf);
    let f = |e: &HashMap<String, String>, c: &str| e[c].trim().parse::<f64>().unwrap();
    let layer = |n: &str| ents.iter().find(|(t, e)| t == "LAYER" && e.get("2").map(String::as_str) == Some(n)).map(|(_, e)| e["6"].as_str());
    let polys: Vec<&str> = ents.iter().filter(|(t, _)| t == "POLYLINE").map(|(_, e)| e["8"].as_str()).collect();
    let mut bends: Vec<[f64; 4]> = ents.iter().filter(|(t, e)| t == "LINE" && e["8"] == "bend").map(|(_, e)| [f(e, "10"), f(e, "20"), f(e, "11"), f(e, "21")]).collect();
    bends.iter_mut().for_each(|b| {
        if b[1] > b[3] {
            *b = [b[2], b[3], b[0], b[1]]
        }
    });
    bends.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let near = |a: f64, b: f64| (a - b).abs() < 0.05;
    let at = |b: &[f64; 4], x, top| near(b[0], x) && near(b[2], x) && near(b[1], 0.0) && near(b[3], top);
    assert!(
        polys == ["flat", "flat"]
            && layer("flat") == Some("CONTINUOUS")
            && layer("bend") == Some("DASHED")
            && bends.len() == 2
            && at(&bends[0], 30.0, 35.0)
            && at(&bends[1], 45.0, 37.5),
        "outline and hole on flat, a dashed line per bend: polylines {polys:?}, bends {bends:?}\n{}",
        pretty(&d)
    );
    let marks: Vec<_> = records(&d["loops"]).into_iter().filter(|l| l["kind"] == "mark").collect();
    assert!(marks.len() == 2 && marks.iter().all(|l| l["mark"] == "bend" && l["closed"] == false), "{}", pretty(&d));

    let cut = s.path("cut.dxf");
    let clean = ink(["slice", &m, "--target", "flat", "--cut-only", "--out", &cut]);
    assert_eq!(clean["loop_count"], 2);
    assert!((num(&clean["area"]) - (2100.0 - 4.0 * std::f64::consts::PI)).abs() < 0.01, "{}", pretty(&clean));
    let entities = dxf_entities(&cut);
    assert_eq!(entities.iter().filter(|(t, e)| t == "POLYLINE" && e["8"] == "flat").count(), 2);
    assert!(!entities.iter().any(|(t, e)| t == "LINE" || e.get("2").is_some_and(|v| v == "bend")));
    let empty = s.path("empty.dxf");
    ink_err(["slice", &m, "--cut-only", "--at", "100", "--out", &empty]);
    assert!(!std::path::Path::new(&empty).exists());
}

#[test]
fn components_count_solids_even_of_a_sheet_thinner_than_its_sizes_res() {
    let d = ink(["components", &shelf(), "--target", "bracket", "--res", "0.3"]);
    assert!(d["targets"][0]["solids"] == 1, "the bracket is one solid: {}", pretty(&d));
    let s = Scratch::new("components-sheet");
    let sheet = s.model("sheet.ink", "(import \"std\")\n(body sheet (shape (box 235 235 0.5)))\n");
    let d = ink(["components", &sheet]);
    let t = &d["targets"][0];
    assert!(t["solids"] == 1 && num(&t["res"]) < 1.0, "{}", pretty(t));
}

#[test]
#[ignore = "slow: owed for a change to the void count"]
fn faces_meeting_flush_are_no_surface_to_a_void_count() {
    let s = Scratch::new("flush-voids");
    let m = s.model(
        "flush.ink",
        "(import \"std\")\n\
         (body pocket (shape (subtract (move (box 40 40 10) 20 20 5) (move (box 20 20 5) 20 20 7.5))))\n\
         (body turned (shape (min (revolve-z (polygon (vec (vec 0 0) (vec 4.5 0) (vec 4.5 18) (vec 0 18)))) \
           (revolve-z (polygon (vec (vec 4.5 16.5) (vec 7.5 16.5) (vec 7.5 17.5) (vec 4.5 17.5)))) (extrude-z (circle-2d 6) 9.5 16.5))))\n",
    );
    let d = ink(["components", &m, "--target", "pocket"]);
    assert!(d["targets"][0]["cavities"] == 0, "{}", pretty(&d["targets"][0]["proven"]));
    let d = ink(["components", &m, "--target", "turned"]);
    let c = &d["targets"][0]["proven"]["cavities"];
    assert!(d["targets"][0]["cavities"] == 0 && c["set_aside"]["cells"].as_u64().is_some_and(|n| n > 0), "{}", pretty(c));
}

#[test]
fn a_name_whose_only_zero_is_inside_the_metal_is_not_seen() {
    let s = Scratch::new("buried-rod");
    let m = s.model(
        "rod.ink",
        "(import \"std\")\n\
         (body part (shape (min (tag sleeve (subtract (cylinder-z 5 20) (cylinder-z 2 30))) (tag rod (cylinder-z 2 20)) \
           (tag cap (move (cylinder-z 5 2) 0 0 10)) (tag cap (move (cylinder-z 5 2) 0 0 -10)))))\n",
    );
    let d = ink(["check", &m]);
    let w = d["warnings"].to_string();
    assert!(w.contains("'rod' was not seen"), "{}", pretty(&d["warnings"]));
}

#[test]
fn missing_commands_point_to_the_build_that_provides_them() {
    let s = Scratch::new("plugin-commands");
    for cmd in ["verify", "draw", "drawing", "step", "bom", "buy", "hw", "export"] {
        let d = s.ink([cmd]).err();
        assert_eq!(d["error"]["message"], format!("unknown command '{cmd}'"));
        let hint = d["error"]["hint"].as_str().unwrap();
        assert!(hint.contains("https://inkbuild.com") && !hint.contains("plugins install"), "{hint}");
        if cmd != "export" {
            let plugin = if matches!(cmd, "draw" | "drawing") { "drawings" } else { cmd };
            assert_eq!(hint, format!("`ink {cmd}` requires the {plugin} plugin, available at https://inkbuild.com."));
        }
    }
    for cmd in ["solve", "flow", "effort", "topology"] {
        let d = s.ink([cmd]).err();
        assert!(d["error"]["hint"].as_str().unwrap().contains("cargo build --release` in sim/"), "{d}");
    }
    for topic in ["cnc", "staged-access"] {
        let help = s.ink(["help", topic]).text();
        assert!(help.contains("Requires the verify plugin, available at https://inkbuild.com."), "{help}");
    }
}

#[test]
fn what_left_since_0_1_says_what_to_write_now() {
    let s = Scratch::new("left-since-0-1");
    let m = s.model("m.ink", "(body b (shape (- x 1)))\n");
    for (cmd, says) in [("assert", "`ink assert` is now `ink require`"), ("optimize", "`ink optimize` left in 0.2")] {
        let d = s.ink([cmd, &m]).err();
        assert!(d["error"]["message"] == format!("unknown command '{cmd}'") && d["error"]["hint"].as_str().unwrap().starts_with(says), "{}", pretty(&d));
    }
    for form in ["solve", "optimize"] {
        let d = s.ink(["check", &s.model("f.ink", &format!("(body b (shape (- x 1)))\n({form} s (minimize 1))\n"))]).err();
        assert!(d["error"]["hint"].as_str().unwrap().starts_with(&format!("({form} ...) left in 0.2")), "{}", pretty(&d));
    }
}

#[test]
fn every_command_s_help_flag_prints_its_usage() {
    for (cmd, section, result) in [("spec", "Tour", "## Tour"), ("std", "box", "(fn box ")] {
        let args = [cmd, "--section", section];
        let example = format!("ink {}", args.join(" "));
        assert!(Ink::new(["help", cmd]).text().contains(&example), "missing {example}");
        assert!(Ink::new(args).text().contains(result), "{example}");
    }
    let eval = Ink::new(["help", "eval"]).text();
    for flag in ["--all-params", "--target", "--points", "--keys", "--t ", "--param"] {
        assert!(eval.starts_with("usage: ink eval <file.ink> [options]") && eval.contains(&format!("  {flag}")), "{flag}: {eval}");
    }
    let model = sphere();
    for args in [&["eval", "--help"][..], &["eval", "-h"], &["eval", &model, "--help"], &["eval", &model, "--points", "[[0,0,0]]", "-h"]] {
        assert_eq!(Ink::new(args).text(), eval, "ink {}", args.join(" "));
    }
    // The kernel binary has no package commands.
    let help = Ink::new(["help"]).text();
    assert!(help.ends_with("ink spec --section Tour\n"));
    let listed = |heading: &str| -> Vec<String> {
        // A section's lines are indented (a name at 2, its options' line further), to its end.
        let section = help.split(&format!("\n{heading}:\n")).nth(1).unwrap_or_else(|| panic!("{heading} in help"));
        let lines = section.lines().take_while(|l| l.starts_with("  "));
        lines.filter(|l| l.as_bytes().get(2).is_some_and(|c| *c != b' ')).filter_map(|l| l.split_whitespace().next()).map(str::to_string).collect()
    };
    assert!(!help.contains("package commands:"));
    let own = listed("commands");
    assert!(own.len() > 15 && ["eval", "require", "render", "mcp"].iter().all(|c| own.iter().any(|o| o == c)), "{own:?}");
    for name in own.iter().map(String::as_str).filter(|n| !matches!(*n, "help" | "parts")) {
        let usage = Ink::new(["help", name]).text();
        for flag in ["--help", "-h"] {
            assert_eq!(Ink::new([name, flag]).text(), usage, "ink {name} {flag}");
        }
    }
    assert_eq!(Ink::new(["help", "--help"]).text(), help);
    assert_eq!(Ink::new(["help", "-h"]).text(), help);
    assert_eq!(Ink::new(["--help", "eval"]).text(), eval);
}

#[test]
fn version_names_the_kernel() {
    let v = Ink::new(["--version"]).text();
    assert_eq!(v, format!("ink {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn ray_gives_the_fields_its_help_lists() {
    let help = Ink::new(["help"]).text();
    let line = help.lines().find(|l| l.trim_start().starts_with("ray ")).expect("ray in help");
    let fields: Vec<&str> = line.rsplit(':').next().unwrap().trim_end().trim_end_matches('.').split(',').map(str::trim).collect();
    let d = ink(["ray", &sphere(), "--from", "[0,0,50]", "--dir", "[0,0,-1]"]);
    assert!(fields.len() == 3 && fields.iter().all(|f| d["nearest"].get(*f).is_some()), "{line}: {}", pretty(&d["nearest"]));
}

#[test]
fn a_ray_from_inside_says_so_at_its_origin() {
    let s = Scratch::new("ray-inside");
    let m = s.model("box.ink", "(import \"std\")\n(body b (shape (box 4 6 8)))\n");
    let d = ink(["ray", &m, "--from", "[0,0,0]", "--dir", "[1,0,0]"]);
    let h = &d["nearest"];
    assert!(h["starts_inside"] == true && num(&h["t"]) == 0.0 && h["normal"].is_null(), "{}", pretty(&d));
    let d = ink(["ray", &m, "--from", "[-10,0,0]", "--dir", "[1,0,0]"]);
    let h = &d["nearest"];
    assert!((num(&h["t"]) - 8.0).abs() < 1e-6 && (num(&h["normal"][0]) + 1.0).abs() < 1e-6 && h.get("starts_inside").is_none(), "{}", pretty(&d));
}

#[test]
fn ray_batch_all_miss_and_mixed_keep_requested_columns() {
    let s = Scratch::new("ray-batch-miss");
    let m = s.model("box.ink", "(import \"std\")\n(body b (shape (box 4 6 8)))\n");
    let keys = "nearest.t,nearest.point,nearest.normal,nearest.name,nearest.path";
    let want_cols = json!(["nearest.t", "nearest.point", "nearest.normal", "nearest.name", "nearest.path"]);

    // All-miss batch (multiple and single ray) keeps every requested dotted column.
    let miss_two = ink(["ray", &m, "--rays", "[[[0,0,50],[0,0,1]],[[10,0,50],[0,0,1]]]", "--keys", keys, "--compact"]);
    assert_eq!(miss_two["rays"], json!({"columns": want_cols, "rows": [[null, null, null, null, null], [null, null, null, null, null]]}));
    let miss_one = ink(["ray", &m, "--rays", "[[[0,0,50],[0,0,1]]]", "--keys", keys]);
    assert_eq!(miss_one["rays"], json!({"columns": want_cols, "rows": [[null, null, null, null, null]]}));

    // Miss-before-hit keeps the requested column order even with interleaved non-dotted keys.
    let miss_first = ink(["ray", &m, "--rays", "[[[0,0,50],[0,0,1]],[[-10,0,0],[1,0,0]]]", "--keys", "nearest.t,from,nearest.point"]);
    let t = &miss_first["rays"];
    assert_eq!(t["columns"], json!(["nearest.t", "from", "nearest.point"]), "{}", pretty(t));
    assert_eq!(t["rows"][0], json!([null, [0.0, 0.0, 50.0], null]), "{}", pretty(t));
    assert!((num(&t["rows"][1][0]) - 8.0).abs() < 1e-6 && t["rows"][1][1] == json!([-10.0, 0.0, 0.0]), "{}", pretty(t));

    // Optional hit fields have a position even when the first ray starts outside.
    let optional = ink(["ray", &m, "--rays", "[[[-10,0,0],[1,0,0]],[[0,0,0],[1,0,0]],[[0,0,50],[0,0,1]]]", "--keys", "nearest.starts_inside,from,nearest.t,nearest.rounding"]);
    assert_eq!(optional["rays"]["columns"], json!(["nearest.starts_inside", "from", "nearest.t", "nearest.rounding"]));
    let rows = &optional["rays"]["rows"];
    assert!(rows[0][0].is_null() && (num(&rows[0][2]) - 8.0).abs() < 1e-6);
    assert_eq!(rows[1][0], true);
    assert_eq!(rows[2], json!([null, [0.0, 0.0, 50.0], null, null]));

    // Unqualified `--keys nearest` and no `--keys` on all-miss keep `nearest` as null.
    let parent = ink(["ray", &m, "--rays", "[[[0,0,50],[0,0,1]]]", "--keys", "nearest"]);
    assert_eq!(parent["rays"], json!({"columns":["nearest"],"rows":[[null]]}));
    let no_keys = ink(["ray", &m, "--rays", "[[[0,0,50],[0,0,1]]]"]);
    assert_eq!(no_keys["rays"]["columns"], json!(["from", "dir", "max", "nearest", "hits"]));
    assert!(no_keys["rays"]["rows"][0][3].is_null() && no_keys["rays"]["rows"][0][4] == json!([]));

    // Single ray (`--from`/`--dir`) keeps `"nearest": null` on miss with or without `--keys`.
    let single_miss = ink(["ray", &m, "--from", "[0,0,50]", "--dir", "[0,0,1]", "--keys", keys]);
    assert!(single_miss["nearest"].is_null() && single_miss.get("from").is_none(), "{}", pretty(&single_miss));
    let single_miss_all = ink(["ray", &m, "--from", "[0,0,50]", "--dir", "[0,0,1]"]);
    assert!(single_miss_all["nearest"].is_null() && single_miss_all["hits"] == json!([]), "{}", pretty(&single_miss_all));
}

#[test]
fn ray_hit_columns_do_not_depend_on_which_ray_missed() {
    let s = Scratch::new("ray-hit-keys");
    let m = s.model("box.ink", "(import \"std\") (body b (shape (box 4 6 8)))");
    let miss = "[[[0,0,50],[0,0,1]]]";
    let first = "[[[0,0,50],[0,0,1]],[[-10,0,0],[1,0,0]]]";
    let last = "[[[-10,0,0],[1,0,0]],[[0,0,50],[0,0,1]]]";
    let table = |rays: &str, keys: &str| ink(["ray", &m, "--rays", rays, "--keys", keys])["rays"].take();
    let default = |rays: &str| ink(["ray", &m, "--rays", rays])["rays"].take();
    assert_eq!(default(first)["columns"], default(last)["columns"]);
    let keys = "nearest,from,nearest.t";
    assert_eq!(table(miss, keys), table(miss, "nearest,from"));
    for keys in [keys, "nearest,nearest.starts_inside", "nearest.t,from,nearest"] {
        let a = table(first, keys);
        let b = table(last, keys);
        assert_eq!(a["columns"], b["columns"]);
        assert_eq!(a["rows"][0], b["rows"][1]);
        assert_eq!(a["rows"][1], b["rows"][0]);
    }
    assert_eq!(table(first, keys)["columns"], table(last, "nearest,from")["columns"]);
}

#[test]
fn ray_misses_never_hide_a_typo_in_a_hit_column() {
    let s = Scratch::new("ray-hit-typo");
    let m = s.model("box.ink", "(import \"std\") (body b (shape (box 4 6 8)))");
    let typo = s.ink(["ray", &m, "--from", "[0,0,50]", "--dir", "[0,0,1]", "--keys", "nearest.tt"]).err();
    assert!(typo["error"]["hint"].as_str().is_some_and(|h| h.contains("nearest.t")), "{}", pretty(&typo));
    for rays in ["[]", "[[[0,0,50],[0,0,1]]]", "[[[0,0,50],[0,0,1]],[[10,0,50],[0,0,1]]]", "[[[-10,0,0],[1,0,0]],[[0,0,50],[0,0,1]]]"] {
        for key in ["nearest.bogus", "nearest.t,nearest.bogus", "nearest.t,nearest.t.sub", "nearest.normal.x", "nearest."] {
            let d = s.ink(["ray", &m, "--rays", rays, "--keys", key]).err();
            assert!(d["error"]["message"].as_str().is_some_and(|msg| msg.contains("nearest.")), "{}", pretty(&d));
        }
    }
}

#[test]
fn an_error_follows_compact_as_an_answer_does() {
    let s = Scratch::new("compact-error");
    let bad = s.model("bad.ink", "(body b (shape (sphre 2)))\n");
    for args in [vec!["check", bad.as_str(), "--compact"], vec!["check", "no-such-file.ink", "--compact"], vec!["check", bad.as_str(), "--bogus", "1", "--compact"]] {
        let text = Ink::new(&args).run().stdout;
        assert!(text.trim_end().lines().count() == 1 && text.starts_with("{\"ok\":false"), "{args:?}: {text}");
    }
}

#[test]
fn a_mark_s_undecided_samples_reach_the_slice_s_report() {
    let s = Scratch::new("mark-unresolved");
    let m = s.model("marks.ink", "(import \"std\")\n(body p (shape (box 12 12 12)) (mark line (vec (min 0 (- 1e-12 (abs (- x y)))) -1)))\n");
    let d = ink(["slice", &m, "--axis", "z", "--at", "0.3", "--res", "1"]);
    assert!(d["unresolved"]["samples"].as_u64().is_some_and(|n| n > 0), "{}", pretty(&d));
}

#[test]
fn the_window_cannot_prove_a_remote_sealed_cavity_absent() {
    let s = Scratch::new("window-cavities");
    let model = s.model(
        "void.ink",
        r#"(import "std")
        (def cavity (move (sphere 100) 1000 0 0))
        (body control (shape (subtract (sphere 1800) cavity)))
        (body part (shape (subtract (twist-z (sphere 1800) 0.1) cavity)))
        (body steep (shape (subtract (twist-z (sphere 1800) 1) cavity)))
        (body runaway (shape (subtract (twist-z (sphere 1800) (* 1e100 1e100 1e100 1e5)) cavity)))"#,
    );
    let count = |body| s.ink(["components", &model, "--target", body, "--res", "50"]);
    // A twist keeps the ball within its own radius, so its cavity past the window is counted as the plain ball's is.
    // The cos/sin squared sum folds to the untwisted norm on the tape, so a
    // steep twist (`steep`, 10× the shallow one) reads the cavity as the shallow
    // one does.
    for body in ["control", "part", "steep"] {
        let d = count(body).ok();
        let proof = &d["targets"][0]["proven"]["cavities"];
        assert!(proof["at_least"] == 1 && proof["at_most"] == 1, "{body}: {d}");
    }
    let b = s.ink(["bounds", &model, "--target", "steep"]).ok();
    let (lo, hi) = (&b["targets"][0]["min"], &b["targets"][0]["max"]);
    assert!((0..3).all(|k| (num(&lo[k]) + 1800.0).abs() < 1e-3 && (num(&hi[k]) - 1800.0).abs() < 1e-3), "{b}");
    // Its angle overflows above z = 1797.7: the ball's axis fills those planes, and no window holds it.
    assert!(value_at(&model, "runaway", &json!([30000, -9000, 1799]), &[]) < 0.0);
    let d = count("runaway").err();
    let why = d["error"]["message"].as_str().unwrap();
    assert!(why.contains("runaway") && why.contains("not proven bounded") && why.contains("window"), "{d}");
    assert!(d.get("targets").is_none(), "{d}");
}

#[test]
fn components_use_a_placed_bodys_bound_in_world_coordinates() {
    let s = Scratch::new("placed-components");
    let model = s.model(
        "placed.ink",
        r#"(import "std")
        (body part (shape (max (slab-z 70 100) (- (abs y) 20) (- (abs (* z x)) 3000))))
        (assembly root (instance mounted part (at (move 1000 0 0) (rot-y 31) (rot-x 37))))"#,
    );
    let out = s.path("placed.stl");
    let mesh = s.ink(["mesh", &model, "--res", "2", "--out", &out]).ok();
    assert_eq!(mesh["objects"][0]["shells"], 1, "{mesh}");
    let data = s.ink(["components", &model, "--res", "2"]).ok();
    let target = &data["targets"][0];
    assert!(target["solids"] == 1 && target["shells"][0]["min"][0].as_f64().unwrap() > 500.0, "{data}");
    let cut = s.ink(["slice", &model, "--axis", "x", "--res", "2"]).ok();
    assert!(cut["loop_count"] == 1 && cut["at"].as_f64().unwrap() > 500.0, "{cut}");
    let out = s.path("cut.png");
    let image = s.ink(["render", &model, "--cut", "x=895", "--res", "2", "--size", "96", "--out", &out]).ok();
    assert_eq!(image["legend"][0]["target"], "root/mounted", "{image}");
}

#[test]
fn check_press_brake_reports_the_native_sheet_once() {
    let s = Scratch::new("check-brake");
    let m = s.model(
        "bracket.ink",
        r#"(import "std")
        (def S (sheet (rect-2d 80 40) (vec) 1.6002 0.4 (vec (sheet-bend (vec 0 20) (vec 0 -20) -90 0.9906))))
        (body bracket (shape (sheet-folded S)))
        (body flat (shape (sheet-flat S)) (mark bend (sheet-bend-lines S)))"#,
    );
    let d = ink(["check", &m, "--brake-profile", "oshcut-5052", "--die-opening", "10"]);
    let parts = &d["press_brake"]["parts"];
    assert_eq!(parts.as_object().unwrap().len(), 1);
    let report = &parts["bracket"];
    assert_eq!(report["issues"], json!([]), "{report}");
    assert_eq!(report["opening_mm"], 10.0);
    assert_eq!(report["bends"][0]["direction"], "DOWN");
    assert_eq!(report["bends"][0]["angle_deg"], 90.0);
    assert_eq!(report["bends"][0]["inside_radius_mm"], 0.9906);
    assert_eq!(report["steps"], json!([{"bend":1,"tool":"straight_left"}]));
    assert!(ink(["check", &m, "--load"])["press_brake"].is_null());
    refused(&["check", &m, "--brake-profile", "unknown"], "--brake-profile expects", None);
}

#[test]
fn check_press_brake_names_the_segmented_punch_for_a_perpendicular_wall() {
    let s = Scratch::new("check-brake-corner");
    let m = s.model(
        "corner.ink",
        r#"(import "std")
        (def S (sheet (polygon (vec (vec 0 -25) (vec 50 -25) (vec 50 10)
          (vec 85 10) (vec 85 60) (vec 0 60))) (vec) 2 0.4 (vec
          (sheet-bend (vec 50 0) (vec 0 0) 90 2)
          (sheet-bend (vec 60 60) (vec 60 10) 90 2))))
        (body corner (shape (sheet-folded S)))"#,
    );
    let d = ink(["check", &m]);
    let p = &d["press_brake"]["parts"]["corner"];
    assert_eq!(p["issues"], json!([]), "{p}");
    assert_eq!(p["steps"].as_array().unwrap().len(), 2);
    assert!(p["steps"][0]["segmented"].is_null());
    assert_eq!(p["steps"][1]["segmented"], true, "{p}");
    for step in p["steps"].as_array().unwrap() {
        let mark = &p["bends"][step["bend"].as_u64().unwrap() as usize - 1];
        assert_eq!(mark["direction"], "UP");
        assert_eq!(mark["angle_deg"], 90.);
        assert_eq!(mark["inside_radius_mm"], 2.);
    }
}

/// A plain `ink check` answers for the bends of each native sheet it reports. A blank with chamfered corners,
/// its outline given by name, is planned as one written in place is. A blank the planner cannot read has no
/// plan, which is no pass: the verdict and the manufacturing coverage both stay open. A finding fails both.
#[test]
fn check_press_brake_is_no_pass_without_a_verified_plan() {
    let s = Scratch::new("check-brake-verdict");
    let chamfered = "(polygon (vec (vec 4 0) (vec 86 0) (vec 90 4) (vec 90 116) (vec 86 120) (vec 4 120) (vec 0 116) (vec 0 4)))";
    let clear = "(move (circle-2d 2.5) 45 20 0) (move (circle-2d 2.5) 45 100 0)";
    let sheet = |outline: &str, holes: &str| {
        let m = s.model(
            "bracket.ink",
            &format!(
                "(import \"std\")\n(def outline {outline})\n\
                 (def S (sheet outline (vec {holes}) 2 0.4 (vec (sheet-bend (vec 0 60) (vec 90 60) 90 2))))\n\
                 (body bracket (shape (sheet-folded S)) (attr material \"aluminum-5052\"))\n\
                 (body bracket-flat (shape (sheet-flat S)) (mark bend (sheet-bend-lines S)) (attr material \"aluminum-5052\"))\n"
            ),
        );
        let d = ink(["check", &m]);
        let code = s.ink(["check", &m, "--require-proven"]).run().code;
        (d, code)
    };
    let brake = |d: &Value| d["blockers"].as_array().unwrap().iter().find(|b| b["check"] == "press_brake").map(|b| b["reason"].clone());

    let (d, code) = sheet(chamfered, clear);
    let part = &d["press_brake"]["parts"]["bracket"];
    assert!(part["issues"] == json!([]) && part["steps"].as_array().is_some_and(|s| s.len() == 1), "{}", pretty(part));
    assert!(d["verdict"] == "passed" && d["coverage"]["manufacturing"] == json!({"state": "passed", "reason": "press_brake"}) && code == Some(0), "{}", pretty(&d));

    let (d, code) = sheet("(move (rounded-rect-2d 90 120 6) 45 60 0)", clear);
    let part = &d["press_brake"]["parts"]["bracket"];
    assert!(part["steps"] == json!([]) && part["issues"][0].as_str().is_some_and(|i| i.starts_with("Unverified:")), "{}", pretty(part));
    assert!(d["verdict"] == "incomplete" && brake(&d) == Some(json!("unknown")) && code == Some(3), "{}", pretty(&d));
    assert_eq!(d["coverage"]["manufacturing"], json!({"state": "incomplete", "reason": "press_brake"}), "{}", pretty(&d));
    assert!(d["coverage_line"].as_str().unwrap().starts_with("incomplete: manufacturing"), "{}", pretty(&d));

    // A hole on the bend line is a finding, not a gap in what was read.
    let (d, code) = sheet(chamfered, "(move (circle-2d 2.5) 45 64 0)");
    let issues = &d["press_brake"]["parts"]["bracket"]["issues"];
    assert!(issues.as_array().is_some_and(|i| !i.is_empty()), "{}", pretty(&d));
    assert!(d["verdict"] == "failed" && brake(&d) == Some(json!("failed")) && code == Some(3), "{}", pretty(&d));
    assert_eq!(d["coverage"]["manufacturing"], json!({"state": "failed", "reason": "press_brake"}), "{}", pretty(&d));
    // Its blocker says the finding.
    let detail = brake_detail(&d);
    assert!(detail.starts_with("bracket: ") && issues.as_array().unwrap().iter().any(|i| detail == format!("bracket: {}", i.as_str().unwrap())), "{detail}: {}", pretty(&d));
}

/// The m07 shroud: a 0.063 in 5052 U, 8 mm between its 56 mm flanges, under OSH Cut's tooling. Between its bends'
/// zones it has 7.30 mm of flat, and any 12.80 mm V-die needs 7.74 beside the second bend: a finding, not a gap.
/// Its web 0.5 mm wider, 7.80 mm, is under only what the assumed die needs, and the plan stays open.
#[test]
fn check_press_brake_fails_a_channel_too_narrow_for_any_die() {
    let s = Scratch::new("check-brake-channel");
    let shroud = |inner: f64| {
        let m = s.model(
            "shroud.ink",
            &format!(
                r#"(import "std")
(def sth 1.6002) (def srad 0.9906) (def sk 0.4)
(def sba (* 0.5 pi (+ srad (* sk sth))))
(def flange (+ (- 56 sth srad) (* 0.5 sba)))
(def v2 (+ flange (- (+ {inner} sba) (* 2 srad))))
(def S (sheet (rect-2d 94 (+ v2 flange)) (vec) sth sk
              (vec (sheet-bend (vec 47 (- flange (* 0.5 (+ v2 flange)))) (vec -47 (- flange (* 0.5 (+ v2 flange)))) 90 srad)
                   (sheet-bend (vec -47 (- v2 (* 0.5 (+ v2 flange)))) (vec 47 (- v2 (* 0.5 (+ v2 flange)))) 90 srad))))
(body shroud (shape (sheet-folded S)) (attr material "aluminum-5052"))"#
            ),
        );
        ink(["check", &m, "--brake-profile", "oshcut-5052"])
    };
    let brake = |d: &Value| d["blockers"].as_array().unwrap().iter().find(|b| b["check"] == "press_brake").map(|b| b["reason"].clone());
    let d = shroud(8.0);
    assert!(d["verdict"] == "failed" && brake(&d) == Some(json!("failed")), "{}", pretty(&d));
    let issues = d["press_brake"]["parts"]["shroud"]["issues"].as_array().unwrap();
    assert!(issues.iter().any(|i| i.as_str().is_some_and(|i| i.contains("has 7.30 mm of flat on the die, under the 7.74 mm the 12.80 mm V-die needs"))), "{}", pretty(&d));
    assert!(brake_detail(&d).contains("7.74 mm"), "{}", brake_detail(&d));
    let d = shroud(8.5);
    assert!(d["verdict"] == "incomplete" && brake(&d) == Some(json!("unknown")), "{}", pretty(&d));
}

fn brake_detail(d: &Value) -> String {
    d["blockers"].as_array().unwrap().iter().find(|b| b["check"] == "press_brake").and_then(|b| b["detail"].as_str()).unwrap_or_default().to_string()
}

/// A bend whose strokes the planner can neither clear nor prove colliding (the V die's shoulder under a skewed
/// flange) leaves the plan open, not failed: the witness lines that say so are no finding. Beside a part with a
/// finding, the check fails on the finding alone, and each blocker says its part's words.
#[test]
fn check_press_brake_is_incomplete_where_clearance_is_unresolved() {
    let s = Scratch::new("check-brake-unresolved");
    let skew = r#"(import "std")
        (def skew (sheet (polygon (vec (vec 0 0) (vec 30 0) (vec 33.41054 5.52982) (vec 48.58946 0.47018) (vec 55 0) (vec 100 0)
                                       (vec 100 30) (vec 65 30) (vec 56.58946 24.47018) (vec 41.41054 29.52982) (vec 35 30) (vec 0 30)))
                         (vec (move (circle-2d 2.5) 80 15 0)) 2 0.4
                         (vec (sheet-bend (vec 50 30) (vec 40 0) 90 2))))
        (body skew-flat (shape (sheet-flat skew)) (mark bend (sheet-bend-lines skew)))
"#;
    let d = ink(["check", &s.model("skew.ink", skew)]);
    let issues = d["press_brake"]["parts"]["skew-flat"]["issues"].as_array().cloned().unwrap_or_default();
    assert!(issues[0].as_str().is_some_and(|i| i.starts_with("Unverified:")) && issues[1].as_str().is_some_and(|i| i.contains(": clearance unresolved,")), "{}", pretty(&d));
    assert!(d["verdict"] == "incomplete" && d["blockers"][0]["reason"] == "unknown", "{}", pretty(&d));
    assert_eq!(d["coverage"]["manufacturing"], json!({"state": "incomplete", "reason": "press_brake"}), "{}", pretty(&d));
    assert_eq!(brake_detail(&d), format!("skew-flat: {} ({})", issues[0].as_str().unwrap(), issues[1].as_str().unwrap()));

    let hemmed = format!(
        "{skew}(def hem (sheet (polygon (vec (vec 0 0) (vec 64.82743 0) (vec 64.82743 30) (vec 0 30))) (vec) 2 0.4 (vec (sheet-bend (vec 50 30) (vec 50 0) 180 1))))\n(body hemmed (shape (sheet-folded hem)))\n"
    );
    let d = ink(["check", &s.model("both.ink", &hemmed)]);
    let blockers: Vec<_> = d["blockers"].as_array().unwrap().iter().filter(|b| b["check"] == "press_brake").collect();
    assert!(d["verdict"] == "failed" && blockers.len() == 2, "{}", pretty(&d));
    let finding = d["press_brake"]["parts"]["hemmed"]["issues"][0].as_str().unwrap();
    assert!(!finding.starts_with("Unverified:"), "{}", pretty(&d));
    for (reason, subject, detail) in
        [("failed", "hemmed", format!("hemmed: {finding}")), ("unknown", "skew-flat", format!("skew-flat: {} ({})", issues[0].as_str().unwrap(), issues[1].as_str().unwrap()))]
    {
        let b = blockers.iter().find(|b| b["reason"] == reason).unwrap_or_else(|| panic!("{reason}: {}", pretty(&d)));
        assert!(b["subject"] == json!([subject]) && b["detail"] == detail, "{}", pretty(b));
    }
}

#[test]
fn check_exposes_declared_param_units() {
    let s = Scratch::new("param-units");
    let sub = s.model("sub.ink", "(param tilt 0deg)\n(body b (shape (box 10 10 10)))\n");
    let m = s.model(
        "units.ink",
        r#"(import "std")
        (import "sub.ink")
        (param theta 0deg)
        (param phi 0rad)
        (param phi_one 1rad)
        (param width 10mm)
        (param span 1in)
        (param reach 0.5m)
        (param hot 212degF)
        (param lean -20deg)
        (param bare 5)
        (param weird (* 1mm 1s))
        (def swing (ranged 0deg 90deg))
        (body pin (shape (box width width 5)))
        (assembly root
          (instance p pin (at) (slide x (* 30 (sin theta)))))"#,
    );
    let _ = sub;
    let d = s.ink(["check", &m, "--load", "--imports"]).cwd(&s).ok();
    let params = d["params"].as_array().unwrap();
    let find = |name: &str| params.iter().find(|p| p["name"] == name).unwrap_or_else(|| panic!("missing param {name}: {}", pretty(&d)));

    assert_eq!(find("theta")["unit"], "deg", "{}", pretty(find("theta")));
    assert_eq!(find("theta")["default"], 0.0);
    // `unit` names the units the reported numbers are in (the quantity's canonical unit), not the
    // unit the model happened to write: 1rad reports 57.3 deg, never 57.3 "rad".
    assert_eq!(find("phi")["unit"], "deg", "{}", pretty(find("phi")));
    assert_eq!(find("phi")["default"], 0.0);
    assert_eq!(find("phi_one")["unit"], "deg", "{}", pretty(find("phi_one")));
    assert!((find("phi_one")["default"].as_f64().unwrap() - 180.0 / std::f64::consts::PI).abs() < 1e-6);
    assert_eq!(find("width")["unit"], "mm", "{}", pretty(find("width")));
    assert_eq!(find("width")["default"], 10.0);
    assert_eq!(find("span")["unit"], "mm", "{}", pretty(find("span")));
    assert_eq!(find("span")["default"], 25.4);
    assert_eq!(find("reach")["unit"], "mm", "{}", pretty(find("reach")));
    assert_eq!(find("reach")["default"], 500.0);
    assert_eq!(find("hot")["unit"], "degC", "{}", pretty(find("hot")));
    assert!((find("hot")["default"].as_f64().unwrap() - 100.0).abs() < 1e-9, "{}", pretty(find("hot")));
    assert_eq!(find("lean")["unit"], "deg", "{}", pretty(find("lean")));
    assert_eq!(find("lean")["default"], -20.0);
    assert!(find("bare").get("unit").is_none(), "unitless param must omit unit: {}", pretty(find("bare")));
    assert!(find("weird").get("unit").is_none(), "unknown compound quantity must omit unit: {}", pretty(find("weird")));
    assert_eq!(find("tilt")["unit"], "deg", "imported param must report unit: {}", pretty(find("tilt")));

    let ranged = params.iter().find(|p| p["ranged"] == json!([0.0, 90.0])).unwrap_or_else(|| panic!("missing ranged param: {}", pretty(&d)));
    assert_eq!(ranged["unit"], "deg", "ranged param must report unit: {}", pretty(ranged));

    // Confirm degree-typed param evaluates (* 30 (sin theta)) in degrees (10.26), not radians (27.39).
    let at20 = s.ink(["check", &m, "--load", "--param", "theta=20deg"]).cwd(&s).ok();
    let joint_val = at20["assemblies"][0]["instances"][0]["joint"]["value"].as_f64().unwrap();
    assert!((joint_val - 30.0 * 20.0_f64.to_radians().sin()).abs() < 1e-6, "got {joint_val}: {}", pretty(&at20));
    let theta20 = at20["params"].as_array().unwrap().iter().find(|p| p["name"] == "theta").unwrap();
    assert_eq!(theta20["unit"], "deg");
    assert_eq!(theta20["value"], 20.0);
}

#[test]
fn check_reports_canonical_units_on_numeric_defs() {
    let s = Scratch::new("def-units");
    s.model("sub.ink", "(def tilt 30deg)");
    let m = s.model(
        "units.ink",
        r#"(import "std")
        (import "sub.ink")
        (def phi 1rad)
        (def span 1in)
        (def hot 100degF)
        (def bare 30)
        (def weird (* 1mm 1s))
        (param a 0)
        (body pin (shape (box 5 5 5)))
        (assembly root
          (instance p pin (at) (slide x (* a (cos tilt)))))"#,
    );
    let d = s.ink(["check", &m, "--load", "--imports", "--param", "a=20"]).cwd(&s).ok();
    let defs = d["defs"].as_array().unwrap();
    let find = |name: &str| defs.iter().find(|v| v["name"] == name).unwrap_or_else(|| panic!("missing def {name}: {}", pretty(&d)));
    for (name, value, unit) in [("tilt", 30.0, "deg"), ("phi", 1.0_f64.to_degrees(), "deg"), ("span", 25.4, "mm"), ("hot", (100.0 - 32.0) * 5.0 / 9.0, "degC")] {
        let def = find(name);
        assert_eq!(def["unit"], unit, "{def}");
        assert!((def["value"].as_f64().unwrap() - value).abs() < 1e-6, "{def}");
    }
    assert_eq!(find("bare"), &json!({"name": "bare", "value": 30.0}));
    assert!(find("weird").get("unit").is_none());
    let drive = d["assemblies"][0]["instances"][0]["joint"]["value"].as_f64().unwrap();
    assert!((drive - 20.0 * 30.0_f64.to_radians().cos()).abs() < 1e-6, "{drive}");
}
