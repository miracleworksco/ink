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
        (&["std", "model.ink"], "unexpected argument 'model.ink'", Some("ink std NAME")),
        (&["std", "nosuch"], "std has no section or definition called 'nosuch'", Some("ink std --contents")),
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
        (&["require", &moving, &sphere], &format!("unexpected argument '{sphere}'"), Some("usage: ink require")),
        (&["render", &sphere, "--out", &jpg], "render writes a PNG", None),
        (&["mesh", &sphere, "--accuracy", "nan"], "--accuracy must be 0 (uniform) or positive", None),
        (&["mesh", &sphere, "-o", "a.stl", "--out", "b.stl"], "--out takes one value, given 2: 'a.stl', 'b.stl'", Some("a call per value")),
        (
            &["check", &sphere, "--target", "a", "--target", "b"],
            "--target takes one value, given 2",
            Some("only --param and --keys repeat, and check's --name, require's --name, render's --hide"),
        ),
    ];
    for (args, says, hint) in cases {
        refused(args, says, *hint);
    }
    refused(&["check", &moving, "--name", "lat"], "no def named 'lat'", None);
    // A plugin prints JSON only when asked, so callers ask here too.
    for asked in [vec!["require", &moving, "--json"], vec!["bounds", &sphere, "--json"]] {
        assert!(ink(&asked)["error"].is_null(), "{asked:?} is what it prints anyway");
    }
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
        (&["check", &m, "--name", "wid*x"], "no def's name matches 'wid*x'", Some("the nearest: width")),
        (&["bounds", &m, "--target", "pl*x"], "nothing placed, no body and no assembly matches 'pl*x': the nearest: plate", None),
        (&["inspect", &m, "--targets", "rod"], "no body, assembly, or field def named 'rod'. Its bodies and assemblies: plate, pin", None),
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
fn estimated_dimensions_bound_only_the_field_as_drawn() {
    let dir = Scratch::new("field-volume");
    let m = dir.model("block.ink", r#"(import "std") (body block (shape (tag "estimated: feature stock" (box 10 20 30))))"#);
    let d = ink(["mass", &m]);
    let v = &d["targets"][0]["volume"];
    assert!(v.get("bounds").is_none(), "{d}");
    assert!(num(&v["field_bounds"][0]) <= 6000.0 && num(&v["field_bounds"][1]) >= 6000.0, "{d}");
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

/// A 250 mm rail at `--param deep=350`: a mass that reads `deep`, however it was chosen as the file loaded, is the
/// mass there; one that does not scales from the 250 mm it is published for, though the load built the shape.
#[test]
fn a_published_mass_follows_what_chose_it_at_load() {
    let dir = Scratch::new("published-chosen");
    let (long, rail) = ("(if (> deep 300) 530g 380g)", "(body rail (shape (box deep 10 10)))");
    let slide = |mass: &str| format!("(assembly root (attr mass {mass}) (instance a rail))");
    let built = "(body rail (shape (box (if (> deep 300) 350 250) 10 10)))";
    for (text, expected) in [
        (format!("{rail} {}", slide(long)), 530.0),
        (format!("{rail} (def ms (vec 380g 530g)) (def k (if (> deep 300) 1 0)) {}", slide("(nth ms k)")), 530.0),
        (format!("{rail} (let ((m {long})) {})", slide("m")), 530.0),
        (format!("(body (rail (m 1g)) (shape (box deep 10 10)) (attr mass m)) (assembly root (instance a (rail {long})))"), 530.0),
        (format!("{rail} (assembly (slide (m 1g)) (attr mass m) (instance a rail)) (assembly root (instance s (slide {long})))"), 530.0),
        (format!("{rail} {}", slide("380g")), 532.0),
        (format!("{built} {}", slide("380g")), 532.0),
        (format!("{built} {}", slide(long)), 530.0),
    ] {
        let m = dir.model("chosen.ink", &format!("(import \"std\") (param deep 250) {text}"));
        let d = ink(["mass", &m, "--param", "deep=350"]);
        assert!((num(&d["total"]["mass"]) - expected).abs() < 1e-6, "{text}: {d}");
    }
}

/// What a part weighs does not turn on which of two alike is placed first, on an override nothing of it reads, or on
/// another definition's part that stands in its place as published. Two params that made it together are both kept.
#[test]
fn a_published_mass_is_the_same_whoever_else_is_placed_or_overridden() {
    let dir = Scratch::new("published-alike");
    let (rail, size) = ("(body (rail (l 100) (m 1g)) (shape (box l 10 10)) (attr mass m)", "(if (> deep 300) 350 250)");
    let both = |a: &str, b: &str| format!("(assembly root (instance a {a}) (instance b {b} (at (move 0 50 0))))");
    let pick = "(body (rail (l 100)) (shape (box l 10 10)) (attr mass (if (> l 300) 53g 38g)))";
    let (one, other) = ("(rail 250)", format!("(rail {size})"));
    let deeper = format!("{rail} (attr mass-params (data deep 500))) (assembly (slide (l 100)) (instance r (rail l 38g)))");
    let (held, picked) = ("(slide 250)", format!("(slide {size})"));
    let slide = "(param zz 1) (body (rail (l 100)) (shape (box l 10 10))) (assembly (slide (m 10g) (l 100)) (attr mass m) (instance a (rail l)))
                 (assembly root (instance s (slide (if (> deep 300) 12g 10g) 200)))";
    let swapped = "(body (r0 (l 100) (m 1g)) (shape (box l 10 10)) (attr mass m)) (body (r1 (l 100) (m 1g)) (shape (box l 20 10)) (attr mass m))
                   (assembly root (for k (vec (if (> deep 300) 1 0)) (instance a (r$k (if (> deep 300) 140 120) 5g))))";
    let grid = "(param nx 2) (param ny 2) (param w 10)
                (for i (range nx) (for j (range ny) (body p-$i-$j (shape (box w 10 (len (range w)))) (attr mass 5g))))
                (assembly root (for i (range nx) (for j (range ny) (instance p-$i-$j p-$i-$j (at (move (* 60 i) (* 30 j) 0))))))";
    for (text, params, expected) in [
        (format!("{pick} {}", both(one, &other)), &[][..], 190.0),
        (format!("{pick} {}", both(&other, one)), &[], 190.0),
        (format!("{deeper} {}", both(held, &picked)), &[], 38.0 + 38.0 * 250.0 / 350.0),
        (format!("{deeper} {}", both(&picked, held)), &[], 38.0 + 38.0 * 250.0 / 350.0),
        (slide.into(), &[], 20.0),
        (slide.into(), &["zz=2"], 20.0),
        // As if the file said 280: picked, it is the definition's mass still, 38 g at 100 mm.
        (format!("{pick} (assembly root (instance a {other}))"), &["deep=280"], 95.0),
    ] {
        let m = dir.model("alike.ink", &format!("(import \"std\") (param deep 250) {text}"));
        let d = ink(["mass", &m].into_iter().chain(params.iter().flat_map(|p| ["--param", p])));
        assert!((num(&d["total"]["mass"]) - expected).abs() < 1e-6, "{params:?} {text}: {d}");
    }
    // What an override made is in no file as published, so the size its mass is for is not known. Its twins' says
    // nothing of it: a row weighed 80, 80 and 120 g where each was 80.
    let shelves = |size: &str| {
        format!(
            "(param n 2) (for i (range n) (body shelf-$i (shape (box 100 50 (if (> n 2) {size} 150))) (attr mass 120g)))
             (assembly root (for i (range n) (instance s-$i shelf-$i (at (move 0 0 (* 400 i))))))"
        )
    };
    for (text, params, part, names) in [
        (swapped.into(), &["deep=350"][..], "root/a", "with deep as the file has it no such part is made"),
        (grid.into(), &["nx=3", "ny=3", "w=20"], "root/p-2-0", "(attr mass-params (data nx VALUE ny VALUE w VALUE))"),
        (shelves("100"), &["n=3"], "root/s-2", "it is 120 g here, and with n as the file has it no such part is made"),
        (shelves("200"), &["n=3"], "root/s-2", "(attr mass-params (data n VALUE))"),
    ] {
        let m = dir.model("alike.ink", &format!("(import \"std\") (param deep 250) {text}"));
        let args = ["mass", &m].into_iter().chain(params.iter().flat_map(|p| ["--param", p]));
        // Of one part alone it is the whole answer.
        let d = if part == "root/a" { ink_err(args) } else { ink(args) };
        assert!(d["total"]["mass"].is_null(), "{text}: {d}");
        let said = d.to_string();
        assert!(said.contains(part) && said.contains(names), "{part} {text}: {d}");
    }
}

/// At its published 40 mm this rail would push one head's wire aside and not the other's, and that machine does not load.
/// The rail weighs 4 g at 20 mm all the same, as it does by itself. One with a wire in it still asks the machine.
#[test]
fn a_part_weighs_the_same_in_a_machine_its_published_size_does_not_fit() {
    let dir = Scratch::new("published-alone");
    let head = "(t-span 0 1s) (def u (+ 100 (* 8 (/ t 1s))))
        (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly head (instance a socket (at (rot-y 90))) (instance b socket (at (rot-y -90) (move u 0 0)))
         (wiring loom (clearance 0.1) (wire lead a/p b/p (fep-wire 24) (length 130))))";
    let rail = |more: &str| {
        format!(
            r#"(import "std") (param n 4) {more} (body stock (shape (box (* 10 n) 10 10)))
            (assembly rail (attr mass 8g) (for k (if (< n 8) (vec 4) (vec)) (attr mass-params (data n k))) (instance r stock))"#
        )
    };
    let m = dir.model(
        "machine.ink",
        &format!(
            r#"(import "std") (import "rail.ink" as p (n 2)) {head}
            (assembly root (instance first head) (instance next head (at (move 0 400 0))) (instance rail p.rail (at (move 124.5 5.77 0))))"#
        ),
    );
    dir.model("rail.ink", &rail(""));
    let machine = dir.ink(["check", &m, "--param", "p.n=4"]).any();
    assert_eq!(machine["ok"], false, "{machine}");
    let d = dir.ink(["mass", &m, "--target", "root/rail/r"]).ok();
    assert!((num(&d["total"]["mass"]) - 4.0).abs() < 1e-8, "{d}");
    dir.model("rail.ink", &rail(head));
    let d = dir.ink(["mass", &m, "--target", "root/rail/r"]).any();
    assert!(d.to_string().contains("the file does not load"), "{d}");
}

/// What stands before an import can shape the part without a value given it: the design's time span, and a catalog's cited weight.
#[test]
fn a_part_is_weighed_as_published_with_what_the_design_says_before_its_import() {
    let dir = Scratch::new("published-span");
    dir.model(
        "cover.ink",
        r#"(import "std") (t-span 0 1s) (param rows 1)
        (def b (bounds (box-bounds (* 10 (/ t 1s)) (+ 10 (* 10 (/ t 1s))) 0 10 0 10)))
        (body cover (shape (box (- (nth (nth b 1) 0) (nth (nth b 0) 0)) (* 10 (len (range rows))) 10)) (attr mass 100g) (attr mass-params (data rows 2)))"#,
    );
    let m = dir.model("span.ink", r#"(import "std") (t-span 0 4s) (import "cover.ink" as p) (assembly root (instance cover p.cover))"#);
    assert!((num(&dir.ink(["mass", &m]).ok()["total"]["mass"]) - 50.0).abs() < 1e-6);
    dir.model("motor.json", r#"{"mass-g": 60, "source-fields": {"mass-g": "data sheet"}}"#);
    dir.model(
        "unit.ink",
        r#"(import "std") (param m 1g) (param n 2) (param l 20)
        (body unit (shape (box (* 10 (len (range n))) l 10)) (attr mass m) (attr mass-params (data n 4)))"#,
    );
    let m = dir.model(
        "cited.ink",
        r#"(import "std") (def rec (read-json "motor.json")) (import "unit.ink" as p (m (* 1g (get rec "mass-g"))) (l 30)) (assembly root (instance unit p.unit))"#,
    );
    assert!((num(&dir.ink(["mass", &m]).ok()["total"]["mass"]) - 30.0).abs() < 1e-6);
}

/// An assembly built again with its mass as it was weighs the sizes made for that build at its definition's density, and
/// what holds it has the rest.
#[test]
fn an_assembly_built_again_with_the_same_mass_weighs_what_was_made_for_it() {
    let dir = Scratch::new("published-again");
    let rail = "(param deep 250) (body (rail (l 100)) (shape (box l 10 10)))";
    let sized = "(assembly (slide (d 50)) (attr mass 38g) (instance a (rail d)))";
    let outer = "(assembly root (attr mass 300g) (instance s (slide 200)) (instance p rail (at (move 0 40 0))))";
    let read = "(assembly (slide (h 0)) (attr mass 30g) (instance a (rail (if (> deep 300) 350 250)) (at (move h 0 0))))";
    let beside = "(assembly root (attr mass 100g) (instance s (slide 5)) (instance p rail (at (move 0 40 0))))";
    let row = "(assembly root (for i (range 3) (instance s-$i (slide (* 50 (+ i 2)) i) (at (move 0 (* 20 i) 0)))))";
    let moved = sized.replace("(d 50)", "(d 50) (h 0)").replace("(rail d)", "(rail (+ d 50))");
    for (text, params, part, expected) in [
        (format!("{sized} {outer}"), &[][..], "root/s/a", 152.0),
        (format!("{sized} {outer}"), &[], "root/p", 148.0),
        (format!("{read} {beside}"), &["deep=251"], "root/s/a", 30.0),
        (format!("{read} {beside}"), &["deep=251"], "root/p", 70.0),
        (format!("{read} (assembly root (instance s (slide 5)))"), &["deep=251"], "root/s/a", 30.0),
        (format!("{moved} {row}"), &[], "root/s-0/a", 57.0),
        (format!("{moved} {row}"), &[], "root/s-2/a", 95.0),
    ] {
        let m = dir.model("again.ink", &format!("(import \"std\") {rail} {text}"));
        let d = ink(["mass", &m].into_iter().chain(params.iter().flat_map(|p| ["--param", p])));
        let t = d["targets"].as_array().unwrap().iter().find(|t| t["target"] == part).unwrap_or_else(|| panic!("{part}: {d}"));
        assert!((num(&t["mass"]) - expected).abs() < 1e-6, "{part} {params:?} {text}: {d}");
    }
}

#[test]
fn each_assembly_that_states_a_mass_over_one_body_weighs_what_it_states() {
    let dir = Scratch::new("published-twice");
    let a = "(assembly A (attr mass 38g) (instance a rail))";
    let b = "(assembly B (attr mass 50g) (instance a rail))";
    for order in [format!("{a} {b}"), format!("{b} {a}")] {
        let parts = format!(r#"(import "std") (body rail (shape (box 100 10 10))) {order}"#);
        let m = dir.model("twice.ink", &format!("{parts} (assembly root (instance b B))"));
        let d = ink(["mass", &m]);
        assert_eq!(num(&d["total"]["mass"]), 50.0, "{d}");
        assert!(d.get("warnings").is_none(), "{d}");

        // The exact same shape and transform can have distinct weights. Even by-body must
        // identify the placement, and the containing assembly must subtract both shares.
        let m = dir.model(
            "both.ink",
            &format!(
                "{parts}
            (assembly pair (instance a A) (instance b B))
            (body cap (shape (box 10 10 10)))
            (assembly root (attr mass 100g) (instance p pair) (instance c cap (at (move 0 40 0))))
            (require light (integral root/p (by-body root/p density) < 87g))
            (require heavy (integral root/p (attr density) > 89g))"
            ),
        );
        let d = ink(["mass", &m]);
        for (index, (target, mass)) in [("root/p/a/a", 38.0), ("root/p/b/a", 50.0), ("root/c", 12.0)].into_iter().enumerate() {
            assert!((num(&d["targets"][index]["mass"]) - mass).abs() < 1e-8, "{d}");
            let one = ink(["mass", &m, "--target", target]);
            assert!((num(&one["total"]["mass"]) - mass).abs() < 1e-8, "{one}");
        }
        let claims = ink(["require", &m]);
        assert_eq!(claims["counts"]["no"], 2, "{claims}");
        let bare = dir.ink(["mass", &m, "--target", "rail"]).any();
        assert!(bare["total"]["mass"].is_null() && bare["total"]["without_mass"].is_object(), "{bare}");
    }
}

#[test]
fn an_assembly_allocates_its_mass_across_its_own_unweighed_placements() {
    let dir = Scratch::new("published-shares");
    let a = "(assembly A (attr mass 38g) (instance a rail))";
    let b = "(assembly B (attr mass 50g) (instance a rail) (instance b other (at (move 0 20 0))))";
    for order in [format!("{a} {b}"), format!("{b} {a}")] {
        let m = dir.model(
            "pair.ink",
            &format!(
                r#"(import "std")
            (body rail (shape (box 100 10 10))) (body other (shape (box 100 10 10)))
            {order} (assembly root (instance b B))"#
            ),
        );
        let d = ink(["mass", &m]);
        for i in 0..2 {
            assert!((num(&d["targets"][i]["mass"]) - 25.0).abs() < 1e-8, "{d}");
        }
    }
}

#[test]
fn a_part_imported_at_another_size_does_not_keep_its_files_weight() {
    let dir = Scratch::new("published-import");
    dir.model("rail.ink", r#"(import "std") (param l 100) (body rail (shape (box l 10 10)) (attr mass 38g))"#);
    let m = dir.model("longer.ink", r#"(import "rail.ink" (l 250)) (assembly root (instance a rail))"#);
    let d = dir.ink(["mass", &m]).ok();
    assert!((num(&d["total"]["mass"]) - 95.0).abs() < 1e-8, "{d}");
    let d = dir.ink(["mass", &m, "--param", "l=200"]).ok();
    assert!((num(&d["total"]["mass"]) - 76.0).abs() < 1e-8, "{d}");

    // The size may choose geometry while loading. Both copies keep the file's own
    // reference, even when the unit used to set a length differs from that in the file.
    for (shape, mass, config, expected) in [
        ("l", "38g", "", 95.0),
        ("(if (> l 15cm) 250mm 100mm)", "38g", "", 95.0),
        ("l", "(if (> l 15cm) 53g 38g)", "", 53.0),
        ("l", "38g", "(attr mass-params (data l 50))", 190.0),
    ] {
        dir.model(
            "stock.ink",
            &format!(
                r#"(import "std") (param l 10cm)
            (body rail (shape (box {shape} 10 10)))
            (assembly root (attr mass {mass}) {config} (instance a rail))"#
            ),
        );
        let m = dir.model(
            "rails.ink",
            r#"(import "stock.ink" as long (l 250mm))
            (import "stock.ink" as standard) (assembly root (instance a long.root) (instance b standard.root))"#,
        );
        let d = dir.ink(["mass", &m]).ok();
        assert!((num(&d["targets"][0]["mass"]) - expected).abs() < 1e-8, "{d}");
        let standard = if config.is_empty() { 38.0 } else { 76.0 };
        assert!((num(&d["targets"][1]["mass"]) - standard).abs() < 1e-8, "{d}");
    }
}

#[test]
fn a_param_that_only_poses_a_part_leaves_its_weight() {
    let dir = Scratch::new("published-pose");
    // A moving part and an envelope that draws only the exposed length.
    for rod in [
        "(body rod (shape (box 50 10 10)) (attr mass 38g)) (assembly root (instance r rod (at (move out 0 0))))",
        r#"(body rod (shape (box (+ 50 out) 10 10)) (attr mass 38g) (attr mass-params (data out "pose")))"#,
    ] {
        let m = dir.model("rod.ink", &format!(r#"(import "std") (param out 0) {rod}"#));
        let d = ink(["mass", &m, "--param", "out=50"]);
        assert_eq!(num(&d["total"]["mass"]), 38.0, "{d}");
        let m = dir.model("pose.ink", r#"(import "rod.ink" (out 50)) (assembly placed (instance a rod))"#);
        let d = dir.ink(["mass", &m, "--target", "placed"]).ok();
        assert_eq!(num(&d["total"]["mass"]), 38.0, "{d}");
    }
    // This input alone describes a longer solid. It cannot establish that material is
    // hidden inside a case. State the assumption and how to declare the envelope.
    let m = dir.model("rod.ink", r#"(import "std") (param out 0) (body rod (shape (box (+ 50 out) 10 10)) (attr mass 38g))"#);
    let d = ink(["mass", &m, "--param", "out=50"]);
    assert!((num(&d["total"]["mass"]) - 76.0).abs() < 1e-8, "{d}");
    assert!(d["warnings"][0].as_str().is_some_and(|w| w.contains(r#"(data out "pose")"#)), "{d}");
}

#[test]
fn a_published_share_follows_the_same_solid_but_not_a_resize_or_an_ambiguous_source() {
    let dir = Scratch::new("specialized-share");
    for (also, args, expected) in [("", "30", Some(10.0)), ("", "30 20", None), ("", r#"30 10 "brass""#, None), ("(assembly other (attr mass 12g) (instance p plate))", "30", None)]
    {
        let m = dir.model(
            "stage.ink",
            &format!(
                r#"(import "std")
                (body base (shape (box 10 10 10)))
                (body (plate (angle 0) (width 10) (grade "foam")) (shape (box width 10 10)) (attr setting angle) (attr material (data name grade)))
                (assembly weighted (attr mass 10g) (instance b base) (instance p plate))
                {also}
                (assembly root (instance b base) (instance p (plate {args}) (at (move 20 0 0))))"#
            ),
        );
        let d = dir.ink(["mass", &m, "--target", "root"]).any();
        assert!(d.get("error").is_none(), "{d}");
        assert_eq!(d["total"]["mass"].as_f64(), expected, "{d}");
    }
}

#[test]
fn a_published_weight_follows_declared_pose_arguments_but_still_checks_size() {
    let dir = Scratch::new("pose-argument");
    dir.model("spec.json", r#"{"mpn":"slider","mass-g":5,"source-fields":{"mass-g":{"source":"drawing"}}}"#);
    for (args, height, material, verdict) in [
        ("10", "10", "", "yes"),
        ("radius 1cm", "10", "", "yes"),
        ("radius", "radius", "", "not settled"),
        ("radius", "10", r#"(attr material (data name (if (< radius 15) "foam" "brass")))"#, "not settled"),
        ("10 20mm", "10", "", "not settled"),
    ] {
        let m = dir.model(
            "slider.ink",
            &format!(
                r#"(import "std") (def spec (read-json "spec.json")) (param radius 20)
                (body (rod (out 0) (width 10mm)) (shape (box (+ 10 out) width {height}))
                  {material} (attr rating (if (< radius 15) 1 2))
                  (attr mass (* 1g (get spec "mass-g"))) (attr mass-params (data out "pose")))
                (assembly root (instance r (rod {args})))
                (require light (integral root (attr density) < 6g))"#
            ),
        );
        let d = dir.ink(["require", &m, "--param", "radius=10"]).ok();
        assert_eq!(d["requirements"][0]["verdict"], verdict, "{d}");
        assert_eq!(d["warnings"].to_string().contains("unverified"), verdict == "not settled", "{d}");
    }
    let m = dir.model(
        "indirect.ink",
        r#"(import "std") (def spec (read-json "spec.json")) (param size "short")
        (body blank (shape (box (if (== size "long") 200 100) 10 10)))
        (body rail (shape (shape-of blank)) (attr mass (* 1g (get spec "mass-g"))))
        (assembly root (instance bar rail))
        (require light (integral root (attr density) < 6g))"#,
    );
    let d = dir.ink(["require", &m, "--param", "size=long"]).ok();
    assert_eq!(d["requirements"][0]["verdict"], "not settled", "{d}");
    assert!(d["warnings"].to_string().contains("unverified"), "{d}");
}

#[test]
fn a_product_weight_at_a_changed_setting_is_an_estimate_until_the_setting_is_explained() {
    let dir = Scratch::new("product-mass");
    dir.model("spec.json", r#"{"mpn":"slider","mass-g":38,"source-fields":{"mass-g":{"source":"drawing"}}}"#);
    for (extra, expected, verdict) in [("", 38.0, "not settled"), (r#"(attr mass-params (data travel "pose"))"#, 38.0, "yes"), ("(attr mass-params (data travel 5))", 76.0, "no")] {
        let m = dir.model(
            "slider.ink",
            &format!(
                r#"(import "std") (param travel 5)
            (def record (read-json "spec.json")) (def grams (get record "mass-g"))
            (body rod (shape (box (+ 45 travel) 10 10)))
            (assembly root (attr mass (* 1g grams)) {extra} (instance r rod))
            (require light (integral root (attr density) < 50g))"#
            ),
        );
        let d = ink(["mass", &m, "--param", "travel=55"]);
        assert!((num(&d["total"]["mass"]) - expected).abs() < 1e-8, "{d}");
        let claims = ink(["require", &m, "--param", "travel=55"]);
        assert_eq!(claims["requirements"][0]["verdict"], verdict, "{claims}");
        if extra.is_empty() {
            assert!(d["warnings"].to_string().contains("unverified") && d["targets"][0]["mass_bounds"].is_null(), "{d}");
            let check = ink(["check", &m, "--param", "travel=55"]);
            let mass = &check["assemblies"][0]["mass"];
            assert!(mass["met"].is_null() && mass["why"].to_string().contains("unverified"), "{check}");
        }
    }
}

#[test]
fn changing_another_size_does_not_reuse_a_products_weight_as_verified() {
    let dir = Scratch::new("rebuilt-product");
    dir.model("spec.json", r#"{"mpn":"slider","mass-g":38,"source-fields":{"mass-g":{"source":"drawing"}},"mass-params":{}}"#);
    let mass = r#"(attr mass (* 1g (get spec "mass-g")))"#;
    let drive = dir.model(
        "drive.ink",
        &format!(
            r#"(import "std") (def spec (read-json "spec.json"))
        (body (rotor (volts 24)) (shape (box 10 20 30)) (attr voltage volts))
        (assembly (drive (angle 0) (volts 24)) {mass} (instance r (rotor volts) (at (rot-z angle))))
        (assembly root (instance p (drive 30 48)))
        (require light (integral root (attr density) < 25g))"#
        ),
    );
    let claims = ink(["require", &drive]);
    assert_eq!(claims["requirements"][0]["verdict"], "no", "{claims}");
    dir.model("child.ink", r#"(import "std") (param l 100) (body rail (shape (box l 10 10)))"#);
    let size = format!(r#"(param size "short") (body rail (shape (box (if (== size "long") 200 100) 10 10)) {mass})"#);
    dir.model("text.ink", &format!(r#"(import "std") (def spec (read-json "spec.json")) {size}"#));
    for (part, args) in [
        (format!(r#"(import "child.ink" as p) (assembly root {mass} (instance r p.rail))"#), &["--param", "p.l=200"][..]),
        (format!(r#"(param n 100) (import "child.ink" as p (l n)) (assembly root {mass} (instance r p.rail))"#), &["--param", "n=200"][..]),
        (format!("{size} (assembly root (instance r rail))"), &["--param", "size=long"][..]),
        (r#"(import "text.ink" as p (size "long")) (assembly root (instance r p.rail))"#.to_string(), &[][..]),
        (
            format!(
                r#"(param travel 0) (param l 100)
            (body rod (shape (box (+ l travel) 10 10)) {mass} (attr mass-params (data travel "pose")))
            (assembly root (instance r rod))"#
            ),
            &["--param", "l=50"][..],
        ),
        (format!("(body (rod (l 100)) (shape (box l 10 10)) {mass}) (assembly root (instance r (rod 50)))"), &[]),
        (format!("(body (rod (l 100)) (shape (box l 10 10))) (assembly (slide (l 100)) {mass} (instance r (rod l))) (assembly root (instance p (slide 50)))"), &[]),
    ] {
        let m = dir.model(
            "slider.ink",
            &format!(
                r#"(import "std") (def spec (read-json "spec.json")) {part}
            (require light (integral root (attr density) < 25g))"#
            ),
        );
        let claims = dir.ink([&["require", &m][..], args].concat()).ok();
        assert_eq!(claims["requirements"][0]["verdict"], "not settled", "{claims}");
        assert!(claims["warnings"].to_string().contains("unverified"), "{claims}");
    }
}

/// A drive turned, or built at another current, makes its output again: the same solid, whose polygon has an allowance of its own
/// each time it is made. The product is the one the maker weighed. One made another size is not.
#[test]
fn a_product_built_again_with_the_same_solids_keeps_its_makers_weight() {
    let dir = Scratch::new("same-product");
    dir.model("spec.json", r#"{"mpn":"servo","mass-g":38,"source-fields":{"mass-g":{"source":"drawing"}}}"#);
    dir.model(
        "servo.ink",
        r#"(import "std") (def spec (read-json "spec.json"))
        (fn star (r) (polygon (map (lambda (k) (let ((a (* k (/ pi 12))) (q (if (== (- k (* 2 (floor (/ k 2)))) 0) r (* 0.8 r)))) (vec (* q (cos a)) (* q (sin a))))) (range 24))))
        (body case (shape (box 20 20 20)))
        (body (output (amps 1) (r 5)) (shape (extrude-z (star r) 10 20)) (attr current amps))
        (assembly (drive (angle 0) (amps 1) (r 5)) (attr mass (* 1g (get spec "mass-g")))
          (instance case case) (instance output (output amps r) (at (rot-z angle))) (instance output-2 (output amps r) (at (rot-z angle) (rot-x 180))))
        (assembly root (instance d drive))"#,
    );
    for (built, same) in [("(m.drive 30)", true), ("(m.drive 0 0.5)", true), ("(m.drive 30 0.5)", true), ("(m.drive 0 1 6)", false)] {
        let m = dir.model("machine.ink", &format!(r#"(import "std") (import "servo.ink" as m) (assembly root (instance s {built}))"#));
        let d = ink(["mass", &m]);
        assert!((num(&d["total"]["mass"]) - 38.0).abs() < 1e-8, "{built}: {d}");
        assert_eq!(d["targets"].as_array().unwrap().iter().all(|t| t["mass_bounds"].is_array()), same, "{built}: {d}");
        assert_eq!(d.to_string().contains("unverified"), !same, "{built}: {d}");
    }
}

#[test]
fn a_stock_slide_takes_its_published_weight_at_the_explicit_catalog_length() {
    let dir = Scratch::new("stock-slide");
    dir.model("spec.json", r#"{"mpn":"slide","mass-g":380,"source-fields":{"mass-g":{"source":"drawing"}}}"#);
    let length = "(param length 250)";
    let rail = "(shape (box l 20 20))";
    let selected = r#"(param size "short") (param length (if (== size "long") 600 250))"#;
    let grade = r#"(shape (box 250 20 20)) (attr material (data name l))"#;
    // Even an identical number can produce a different solid when an expression differentiates it.
    let derivative = "(shape (box (+ 100 (* 100 (diff l length))) 20 20))";
    for (param, shape, settings, call, stock) in [
        (length, rail, "", "(s.slide 250)", true),
        ("(param length 250mm)", rail, "", "(s.slide 25cm)", true),
        (length, rail, "", "(s.slide 249)", false),
        (length, rail, "", "(s.slide 250.000000000000001)", false),
        (length, rail, "", "(s.slide 250) (swap inner cut)", false),
        (length, "(shape (box l 20 20)) (attr density 3.8g/cm3)", "", "(s.slide 250) (swap inner cut)", false),
        (selected, rail, r#"(size "long")"#, "(s.slide 600)", false),
        (length, derivative, "", "(s.slide 250)", false),
        (r#"(param length "foam")"#, grade, "", r#"(s.slide "brass")"#, false),
    ] {
        dir.model(
            "slide.ink",
            &format!(
                r#"(import "std") (def spec (read-json "spec.json")) {param}
            (body (rail (l length)) {shape})
            (assembly (slide (l length)) (attr mass (* 1g (get spec "mass-g"))) (instance inner (rail l)))"#
            ),
        );
        let m = dir.model(
            "machine.ink",
            &format!(
                r#"(import "std") (import "slide.ink" as s {settings})
            (body cut (shape (box 200 20 20))) (assembly root (instance slide {call}))"#
            ),
        );
        let d = ink(["mass", &m, "--target", "root"]);
        assert!(d["targets"][0]["mass"].is_number(), "{call}: {d}");
        assert_eq!(d["targets"][0]["mass_bounds"].is_array(), stock, "{call}: {d}");
        assert_eq!(d["warnings"].to_string().contains("unverified"), !stock, "{call}: {d}");
    }
}

#[test]
fn an_independent_weight_equal_to_catalog_stock_weighs_the_finished_parts() {
    let dir = Scratch::new("finished-weight");
    dir.model("spec.json", r#"{"mass-g":10,"source-fields":{"mass-g":{"source":"drawing"}}}"#);
    // Both calls produce the same field and units at the same source location.
    // Only the cited one still needs a weight for the changed product.
    let (catalog, independent) = ("(grams listed)", "(grams 10)");
    for (first, second, assumed) in [(catalog, independent, 1), (independent, catalog, 0)] {
        let m = dir.model(
            "kit.ink",
            &format!(
                r#"(import "std")
            (def listed (get (read-json "spec.json") "mass-g"))
            (fn grams (v) (* 1g v))
            (body case (shape (box 10 10 10)))
            (body lid (shape (box 10 10 10)))
            (body light (shape (box 10 10 10)) (attr density 2g/cm3))
            (body heavy (shape (box 10 10 10)) (attr density 9g/cm3))
            (assembly (kit (w (grams listed))) (attr mass w) (instance base case) (instance lid lid (at (move 20 0 0))))
            (assembly root
              (instance a (kit {first}) (swap base light))
              (instance b (kit {second}) (at (move 50 0 0)) (swap base light))
              (instance c (kit 10g) (at (move 100 0 0)) (swap base heavy)))
            (require a (integral root/a (attr density) < 8g))
            (require b (integral root/b (attr density) < 8g))
            (require counterweight (integral root/c (attr density) > 12g))"#
            ),
        );
        let d = ink(["mass", &m]);
        let targets = d["targets"].as_array().unwrap();
        assert_eq!(targets.len(), 6, "{d}");
        for (t, want) in targets.iter().zip([2., 8., 2., 8., 9., 1.]) {
            assert!((num(&t["mass"]) - want).abs() < 1e-8, "{d}");
        }
        let claims = ink(["require", &m]);
        let r = &claims["requirements"];
        assert_eq!(r[assumed]["verdict"], "no", "{claims}");
        assert_eq!(r[1 - assumed]["verdict"], "not settled", "{claims}");
        assert_eq!(r[2]["verdict"], "no", "{claims}");
    }

    // With no new weight, a cut made from ordinary stock retains its density.
    // With an explicit weight, it is a new allocation, even with the same default.
    let m = dir.model(
        "stock.ink",
        r#"(import "std")
        (body bar (shape (box 10 10 10)))
        (body half (shape (box 5 10 10)))
        (assembly (kit (weight 10g)) (attr mass weight) (instance base bar))
        (assembly root (instance a kit (swap base half)) (instance b (kit 10g) (swap base half)))"#,
    );
    let d = ink(["mass", &m]);
    assert!((num(&d["targets"][0]["mass"]) - 5.).abs() < 1e-8 && (num(&d["targets"][1]["mass"]) - 10.).abs() < 1e-8, "{d}");
}

#[test]
fn a_swap_that_leaves_no_share_keeps_the_material_and_flags_the_unused_total() {
    let dir = Scratch::new("unused-weight");
    let m = dir.model(
        "kit.ink",
        r#"(import "std")
        (body base (shape (box 10 10 10)))
        (body replacement (shape (box 10 10 10)) (attr density 2g/cm3))
        (assembly kit (attr mass 10g) (instance base base))
        (assembly root (instance a kit (swap base replacement)))
        (assembly pair (instance kit root) (instance extra replacement (at (move 20 0 0))))
        (require limit (integral root (attr density) < 8g))
        (require part (integral root/a/base (attr density) < 3g))
        (require kits (integral root/* (attr density) < 8g))
        (require kept (integral (shape-of pair (except pair/extra)) (by-body pair density) < 8g))
        (require other (integral (shape-of pair (except pair/kit)) (by-body pair density) < 3g))"#,
    );
    let d = ink(["mass", &m, "--target", "root"]);
    assert!((num(&d["total"]["mass"]) - 2.).abs() < 1e-8 && d["warnings"].to_string().contains("root/a"), "{d}");
    let proof = dir.ink(["check", &m, "--stage", "proof", "--require-proven"]).ok();
    assert_eq!(proof["verdict"], "incomplete", "{proof}");
    let r = &proof["checks"]["requirements"]["requirements"];
    for i in [0, 2, 3] {
        assert!(r[i]["estimated"].to_string().contains("unused") && r[i]["proven"] == false, "{proof}");
    }
    assert!(r[1]["proven"] == true && r[4]["proven"] == true, "{proof}");
}

#[test]
fn a_copy_follows_the_part_that_supplied_its_density_even_after_an_equal_literal() {
    let dir = Scratch::new("copied-weight");
    let m = dir.model(
        "copy.ink",
        r#"(import "std")
        (body stock (shape (box 20 20 20)) (attr density 2g/cm3))
        (body insert (shape (box 10 10 10)) (attr density 2g/cm3))
        (assembly die (attr mass 10g) (instance i insert))
        (fn rho (n) (* 1g/cm3 n))
        (body (copy (r 3g/cm3)) (shape (shape-of die)) (attr density r))
        (body drilled (shape (subtract (shape-of stock) (shape-of die))) (attr density (attr-of stock density)))
        (assembly root (instance a (copy (rho 2))) (instance b (copy (rho (/ (attr-of insert density) 1g/cm3)))))
        (body second (shape (shape-of root/b)) (attr density (attr-of insert density)))
        (require stated (integral root/a (attr density) < 8g))
        (require copied (integral root/b (attr density) < 8g))
        (require cut (integral drilled (attr density) < 15g))
        (require nested (integral second (attr density) < 8g))
        (require via-copy (integral (shape-of die) (by-body root/b density) < 8g))"#,
    );
    let d = ink(["require", &m]);
    let r = &d["requirements"];
    assert!(r[0]["proven"] == true && r[2]["proven"] == true, "{d}");
    for i in [1, 3, 4] {
        assert!(r[i]["estimated"].to_string().contains("unused"), "{d}");
    }
}

#[test]
fn a_stated_mass_that_weighs_nothing_is_said_with_the_answer() {
    let dir = Scratch::new("published-unused");
    let m = dir.model(
        "unused.ink",
        r#"(import "std") (body rail (shape (box 100 10 10))) (assembly A (attr mass 38g) (instance a rail))
           (assembly B (attr mass 50g) (instance a A)) (assembly root (instance b B))"#,
    );
    let d = ink(["mass", &m]);
    assert!(d["warnings"][0].as_str().is_some_and(|w| w.contains("assembly 'B' gives no body a density")), "{d}");
}

#[test]
fn optional_body_refusal_does_not_contradict_itself() {
    let dir = Scratch::new("published-optional");
    let m = dir.model(
        "opt.ink",
        r#"(import "std") (param lid 0)
           (body rail (shape (box 40 20 50)) (attr density 0.1g/cm3))
           (body cap (shape (box 30 30 50)))
           (assembly root (attr mass 300g) (instance r rail)
             (for k (range (if (> lid 0) 1 0)) (instance c cap (at (move 60 0 0)))))"#,
    );
    let d = ink(["mass", &m, "--param", "lid=1"]);
    assert!(d["total"]["mass"].is_null(), "{d}");
    let said = d.to_string();
    assert!(!said.contains("its mass is 300 g"), "self-contradictory refusal: {d}");
    assert!(said.contains("no unweighed body is placed there") && said.contains("(attr mass-params (data lid VALUE))"), "{d}");
}

/// `(attr mass M)` is a part's as it was published, and `ink mass` may weigh it otherwise: 5 g says nothing of the same
/// bar twice as long, of a part with no volume, or of one denser than any material. No claim is decided on it, however it
/// is read, and each says what to ask; the parts themselves may be made by it.
#[test]
fn no_claim_is_decided_on_a_stated_mass() {
    let s = Scratch::new("stated-mass-read");
    let bar = |l: &str| format!("(body (b (l 10)) (shape (box l 10 10)) (attr mass 5g)) (assembly root (instance a (b {l})))");
    let of = "(attr-of root/a mass)";
    let ask = |name: &str, model: &str, claims: &str, args: &[&str]| {
        let m = s.model(&format!("{name}.ink"), &format!("(import \"std\")\n{model}\n{claims}"));
        let r = s.ink([&["require", &m][..], args].concat()).ok();
        // A total that weighs nothing is said with the claims, as `ink mass` says it.
        assert_eq!(r["warnings"], s.ink([&["mass", &m][..], args].concat()).any()["warnings"], "{}", pretty(&r));
        r
    };
    let reads = [
        "(require c (mean root (attr mass) < 6g))".to_string(),
        "(require c (mean root (by-body root mass) < 6g))".into(),
        "(require c (integral root (attr mass) > 100g))".into(),
        format!("(require c (value {of} < 6g))"),
        format!("(require c (value 6g > {of}))"),
        format!("(def m {of}) (def n (* 1 m)) (require c (value n < 6g))"),
        format!("(param m {of}) (require c (value m < 6g))"),
        format!("(def ok (if (< {of} 6g) 1 0)) (require c (value ok > 0))"),
        format!("(require c (value (if (> {of} 6g) 0 1) > 0))"),
        format!("(def word (if (< {of} 6g) \"light\" \"heavy\")) (def ok (if (== word \"light\") 1 0)) (require c (value ok > 0))"),
        format!("(def spec (data m (/ {of} 1g))) (require c (value (get spec \"m\") < 6))"),
        format!("(def n (len (range (floor (/ {of} 1g))))) (require c (value n < 6))"),
        format!("(fn weight () {of}) (require c (value (weight) < 6g))"),
        format!("(def s (if (< {of} 6g) (box 1 1 1) (box 9 9 9))) (require c (volume s < 2))"),
    ];
    for (k, (claim, l)) in reads.iter().flat_map(|c| [(c, "20"), (c, "10")]).enumerate() {
        let r = ask(&format!("read-{k}"), &bar(l), claim, &[]);
        let c = &r["requirements"][0];
        assert_eq!(c["verdict"], "not settled", "{claim}: {}", pretty(&r));
        assert!(c.to_string().contains("(attr density) OP LIMIT"), "{claim}: {}", pretty(&r));
    }
    // The weight, by the same table as `ink mass`.
    let yes_no = |name: &str, model: &str, claims: &str, args: &[&str], yes: u64, no: u64| {
        let r = ask(name, model, claims, args);
        let count = |k: &str| r["counts"][k].as_u64().unwrap_or(0);
        assert_eq!((count("yes"), count("no")), (yes, no), "{name}: {}", pretty(&r));
    };
    let weighs = "(require over (integral root (attr density) > 9.9g)) (require under (integral root (attr density) < 10.1g)) (require light (integral root (attr density) < 6g))";
    yes_no("bar", &bar("20"), weighs, &[], 2, 1);
    // A part made by what another states: its size, its density and its own mass, whatever that other weighs.
    for (name, c) in [
        ("shape", "(shape (box (* 2mm (attr-of b mass)) 10 10)) (attr density 10g/cm3)"),
        ("density", "(shape (box 20 10 10)) (attr density (/ (attr-of b mass) 1cm3))"),
        ("mass", "(shape (box 20 10 10)) (attr mass (* 2 (attr-of b mass)))"),
        ("choice", "(shape (box (if (< (attr-of b mass) 6g) 20 40) 10 10)) (attr density 5g/cm3)"),
    ] {
        let model = format!("(param l 10) (body b (shape (box l 10 10)) (attr mass 5g)) (body c {c}) (assembly root (instance c c))");
        yes_no(name, &model, weighs, &["--param", "l=20"], 2, 1);
        let mass = num(&s.ink(["mass", &s.path(&format!("{name}.ink")), "--param", "l=20"]).ok()["total"]["mass"]);
        assert!((mass - 10.0).abs() < 1e-9, "{name}: {mass}");
    }
    // One part inside another: each is weighed whole, as `ink mass` weighs it, whatever else reads the same densities.
    let nested = "(body h (shape (box 20 20 20)) (attr density 2.7g/cm3) (attr stock 1)) (body p (shape (box 16 16 16)) (attr mass 32g) (attr stock 0.001))
(assembly pair (instance h h) (instance p p)) (assembly root (instance a pair))
(def rho (by-body root density)) (def rho2 (by-body pair density)) (def unused (by-body root stock))";
    let claims = "(require own (integral root (attr density) < 45g)) (require by (integral root (by-body root density) < 45g))
(require named (integral root rho < 45g)) (require other (integral pair rho2 < 45g))";
    yes_no("nested", nested, claims, &[], 0, 4);
    // A field written out by hand is no `by-body`, even where one is the same field.
    let hand = "(def hand (select (- (shape-of root/a/p) (shape-of root/a/h)) 0.001 1))";
    yes_no("hand", &format!("{nested} {hand}"), "(require hand (integral root/a/p hand > 1000))", &[], 1, 0);
}

#[test]
fn a_copy_of_a_stated_mass_is_still_only_a_statement() {
    let s = Scratch::new("copied-mass");
    // The default and the copy are the very same number. Only one reads what the bar states.
    let m = s.model(
        "copy.ink",
        r#"(import "std") (param l 10) (def own 5g)
        (body bar (shape (box l 10 10)) (attr mass own))
        (assembly root (instance a bar))
        (def saved (attr-of root/a mass))
        (body (memo (w own)) (shape (box 10 10 10))
            (attr copied (attr-of root/a mass)) (attr formula (* 1 saved)) (attr passed w)
            (attr density (/ w 1cm3)))
        (body second (shape (box 1 1 1)) (attr copy (attr-of memo copied)))
        (assembly marks (instance line (memo saved)) (instance clean (memo own)))
        (body (relay (cb (let ((held saved)) (lambda () held)))) (shape (box 1 1 1)) (attr copy (cb)))
        (param trial 4g (cases (attr-of memo copied)))
        (require selected (value trial < 6g))
        (require callback (value (attr-of relay copy) < 6g))
        (require copy (value (attr-of second copy) < 6g))
        (require bound (value 6g > (attr-of marks/line formula)))
        (require arg (value (attr-of marks/line passed) < 6g))
        (require field (mean marks/line (attr copied) < 6g))
        (require by (mean marks/line (by-body marks/line passed) < 6g))
        (require literal (value (attr-of marks/clean passed) < 6g))
        (require other (mean marks/clean (attr passed) < 6g))
        (def weights (by-body marks passed saved))
        (require subset (mean marks/clean weights < 6g))
        (require full (mean marks weights < 6g))
        (param nominal saved)
        (body tag (shape (box 10 10 10)) (attr density (/ nominal 1cm3)))
        (require measured (integral tag (attr density) < 6g))
        (require stated (integral tag (attr density) <= nominal))
        (require made (integral marks/line (attr density) < 6g))
        (require explicit (integral marks/line (attr-of marks/line density) < 6g))
        (require weighed (integral root (attr density) < 6g))"#,
    );
    let r = s.ink(["require", &m, "--param", "l=20"]).ok();
    let claims = r["requirements"].as_array().unwrap();
    let claim = |name: &str| claims.iter().find(|c| c["name"] == name).unwrap();
    for name in ["copy", "bound", "arg", "field", "by", "callback", "selected", "full", "stated"] {
        let c = claim(name);
        assert_eq!(c["verdict"], "not settled", "{c}");
        assert!(c["unavailable"].as_str().unwrap().contains("(integral root/a (attr density)"), "{c}");
    }
    assert_eq!(claim("selected")["at_values_result"]["status"], "holds");
    for name in ["literal", "other", "made", "explicit", "subset", "measured"] {
        assert_eq!(claim(name)["verdict"], "yes", "{}", claim(name));
    }
    assert_eq!(claim("weighed")["verdict"], "no", "{}", claim("weighed"));
}

#[test]
fn published_inner_mass_only_cancels_over_the_same_bodies_at_the_same_size() {
    let dir = Scratch::new("nested-mass");
    let configuration = dir.model("wide.json", r#"{"w":20}"#);
    // The part file publishes the weight of the pair. Taking just one of its bodies
    // into another design retains its share, without counting the full pair.
    let pair = r#"(import "std") (param w 10)
        (body a (shape (box w 2 2))) (body b (shape (box 10 2 2)))
        (assembly pair (attr mass 0.020g) (instance a a) (instance b b (at (move 0 10 0))))"#;
    dir.model("pair.ink", pair);
    // Within one file the two sibling assemblies assign the same bare body independently.
    let local = dir.model(
        "local.ink",
        &format!(
            "{pair} (body extra (shape (box 2 2 2)))
        (assembly outer (attr mass 0.050g) (instance a a) (instance p extra (at (move 0 20 0))))"
        ),
    );
    let d = ink(["mass", &local, "--target", "outer/p"]);
    assert!((num(&d["total"]["mass"]) - 0.050 * 8.0 / (40.0 + 8.0)).abs() < 1e-9, "{d}");
    let model = |children: &str, config: &str| {
        dir.model(
            "nested.ink",
            &format!(
                r#"
        (import "std") (import "pair.ink") (body extra (shape (box 2 2 2)))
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

#[test]
fn a_density_limit_keeps_the_model_result_and_qualifies_the_product() {
    let dir = Scratch::new("weigh-product");
    // Same density as the literal below. The sensor's mass includes a lead absent from the drawing.
    dir.model("sensor.json", r#"{"mpn":"P","mass-g":5.1,"electrical":{"termination":"2 m PVC lead"}}"#);
    let m = dir.model(
        "slide.ink",
        r#"(import "std") (t-span 0 1s)
        (body sensor (shape (box 10 10 10)) (attr density 5g/cm3) (attr spec (read-json "sensor.json")))
        (assembly root (instance s sensor (at (move (* 20mm/s t) 0 0))))
        (def field (by-body root density))
        (param copied (attr-of root/s density))
        (require limit (integral root (attr density) < 5.05g))
        (require named (integral root field < 5.05g))
        (require via-param (integral root copied < 5.05g))
        (require center (mean root z (weight (attr density)) < 10mm))
        (require math (integral root 5g/cm3 < 5.05g))"#,
    );
    let r = dir.ink(["require", &m]).ok();
    assert_eq!(r["verdict"], "passed_on_estimates", "{r}");
    for c in r["requirements"].as_array().unwrap() {
        if c["name"] == "math" {
            assert_eq!(c["strength"], "proven", "{c}");
        } else {
            let note = c["estimated"].to_string();
            assert!(c["strength"] == "estimated" && note.contains("5.1 g") && note.contains("2 m PVC lead"), "{c}");
        }
    }
    let proof = dir.ink(["check", &m, "--stage", "proof", "--require-proven"]).ok();
    assert_eq!(proof["verdict"], "incomplete", "{proof}");
    assert!(proof["blockers"].to_string().contains("limit"), "{proof}");
}

#[test]
fn a_products_other_bodies_only_count_when_weighed_with_it() {
    let dir = Scratch::new("partial-weight");
    dir.model("part.json", r#"{"mass-g":7,"source-fields":{"mass-g":{"source":"drawing"}},"geometry":{"offset":0}}"#);
    let m = dir.model(
        "assembly.ink",
        r#"(import "std") (param offset 0)
        (body part (shape (move (box 10 10 10) offset 0 0)) (attr spec (read-json "part.json")) (attr density 5g/cm3))
        (body spare (shape (box 10 10 10)))
        (assembly root (instance a part) (instance b spare (at (move 40 0 0))) (attr mass 7g))
        (def field (shape-of root/a))
        (body copy (shape (shape-of part)) (attr density (attr-of part density)))
        (require copied (integral copy (attr density) < 6g))
        (require partial (integral root/a (attr density) < 6g))
        (require named (integral field (by-body root/a density) < 6g))
        (require bare (integral (shape-of part) (attr-of part density) < 6g))
        (require whole (integral root (attr density) < 8g))"#,
    );
    let r = dir.ink(["require", &m, "--param", "offset=1"]).ok();
    for c in r["requirements"].as_array().unwrap() {
        assert_eq!(c["estimated"].to_string().contains("7 g"), c["name"] != "whole", "{c}");
        assert_eq!(c["status"], "holds", "{c}");
    }
}

#[test]
fn a_material_part_and_a_cut_from_it_do_not_share_a_catalog_weight() {
    let dir = Scratch::new("cut-product");
    dir.model("bar.json", r#"{"mpn":"B","mass-g":6,"source-fields":{"mass-g":{"source":"drawing"}},"mass-params":{"size":10}}"#);
    dir.model("bar.ink", r#"(import "std") (def record (read-json "bar.json")) (param size 5) (body bar (shape (box size 10 10)) (attr material "aluminum-6061"))"#);
    let m = dir.model(
        "use.ink",
        r#"(import "std") (import "bar.ink" as cut) (import "bar.ink" as full (size 10))
        (assembly root (instance c cut.bar) (instance f full.bar (at (move 20 0 0))))
        (require cut-ok (integral root/c (attr density) < 1.5g))
        (require as-sold (integral root/f (attr density) < 3g))
        (require material (integral root/f (get (material (attr-of root/f material)) "density") < 3g))
        (require both (integral root (attr density) < 5g))"#,
    );
    let d = dir.ink(["mass", &m, "--keys", "mass"]).ok();
    assert!(d["total"]["mass_scope"].to_string().contains("6 g") && d["targets"][0].get("mass_scope").is_none(), "{d}");
    let r = dir.ink(["require", &m]).ok();
    for c in r["requirements"].as_array().unwrap() {
        let cut = c["name"] == "cut-ok";
        assert_eq!(c["proven"], cut, "{c}");
        assert!(c["value_bounds"].is_array() && c["status"] == "holds", "{c}");
    }
}

#[test]
fn omitted_cable_or_leads_is_reported_by_ink_mass() {
    let dir = Scratch::new("omitted-leads");
    // 1. Head-only published mass below record's full cabled mass (like EVC001).
    dir.model("head.json", r#"{"mass-g": 74.9, "electrical": {"cable-length-mm": 2000}, "estimated": {"leads": "2 m PUR cable omitted."}}"#);
    let m1 = dir.model(
        "head.ink",
        r#"(import "std")
(def spec (read-json "head.json"))
(body conn (shape (box 10 10 20)) (attr mass 20.7g) (attr spec spec))
(assembly root (instance conn conn))"#,
    );
    let d1 = ink(["mass", &m1, "--keys", "mass"]);
    let omit1 = d1["targets"][0]["omits"].as_str().expect("target reports omitted cable even with --keys");
    assert!(omit1.contains("2 m cable") && omit1.contains("20.7 g") && omit1.contains("74.9 g"), "{omit1}");
    assert!(d1["total"]["omits"].as_array().is_some_and(|a| a.len() == 1 && a[0].as_str().unwrap().contains("74.9 g")), "{}", pretty(&d1));

    // 2. Density-weighed body with unrouted `(leads ...)` and no `mass-g`; stays silent once routed with `(supplied)`.
    let m2 = dir.model(
        "unrouted.ink",
        r#"(import "std")
(body sensor (shape (box 10 10 10)) (attr density 2g/cm3)
  (port cable (at (move 0 0 5)) (pins a) (leads (pvc-wire 24) 2000mm "red")))
(assembly root (instance s sensor))"#,
    );
    let d2 = ink(["mass", &m2]);
    let omit2 = d2["targets"][0]["omits"].as_str().expect("unrouted leads reported");
    assert!(omit2.contains("2 m leads on port 'cable'"), "{omit2}");

    let wired = r#"(import "std")
(body sensor (shape (box-bounds -5 5 -5 5 -5 5)) (attr density 2g/cm3)
  (port cable (at (move 0 0 5)) (pins a) (lead 2) (leads (pvc-wire 24) 200mm "red")))
(body lug (shape (box-bounds -5 5 -5 5 -5 5)) (attr density 2g/cm3)
  (port p (at (rot-x 180) (move 0 0 -5)) (pins a) (lead 2)))
(assembly root
  (instance s sensor)
  (instance l lug (at (move 0 0 80)))
  (wiring w (wire lead s/cable/a l/p/a (supplied))))"#;
    let m2_wired = dir.model("routed.ink", wired);
    let d2w = ink(["mass", &m2_wired]);
    assert!(d2w["total"].get("omits").is_none(), "routed supplied leads are weighed, so no omission: {}", pretty(&d2w));

    assert!(d2w["total"].get("mass_scope").is_none(), "{}", pretty(&d2w));
    let sensor = ink(["mass", &m2_wired, "--target", "root/s"]);
    assert!(sensor["total"]["mass_scope"].to_string().contains("200 mm leads"), "{sensor}");

    let partial = dir.model("partial.ink", &wired.replace("(pins a)", "(pins a b) (pitch 2mm)").replace("\"red\"", "\"red\" \"black\""));
    let only_one = ink(["mass", &partial]);
    assert!(only_one["total"]["omits"].to_string().contains("200 mm leads on cable/b"), "{only_one}");

    // 3. Published mass matching full cabled record weight (ordinary motor with leads) stays silent.
    dir.model("full.json", r#"{"mass-g": 150, "electrical": {"lead-length-mm": 300}}"#);
    let m3 = dir.model(
        "full.ink",
        r#"(import "std")
(def spec (read-json "full.json"))
(body motor (shape (box 20 20 30)) (attr mass 150g) (attr spec spec)
  (port coils (at (move 0 0 15)) (pins a) (leads (pvc-wire 24) 300mm "red")))
(assembly root (instance m motor))"#,
    );
    let d3 = ink(["mass", &m3]);
    assert!(d3["total"].get("omits").is_none() && d3["targets"][0].get("omits").is_none(), "{}", pretty(&d3));

    // 4. Published mass that explicitly excludes leads (like T-MOTOR MN2212 or Victor SPX).
    dir.model("nol.json", r#"{"mass-g": 54, "estimated": {"leads": "T-MOTOR publishes 54 g without cable (65 g with cable)."}}"#);
    let m4 = dir.model(
        "nol.ink",
        r#"(import "std")
(def spec (read-json "nol.json"))
(body motor (shape (box 20 20 20)) (attr mass 54g) (attr spec spec))
(assembly root (instance m motor))"#,
    );
    let d4 = ink(["mass", &m4]);
    let omit4 = d4["targets"][0]["omits"].as_str().expect("mass without cable reported");
    assert!(omit4.contains("without cable"), "{omit4}");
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
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the void count")]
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
    let expected = |cmd: &str, plugin: &str| match plugin {
        "drawings" | "step" => format!(
            "`ink {cmd}` needs the {plugin} plugin. Use the CLI bundled with the desktop download at https://inkbuild.com/download. It runs offline with the app closed. Look for resources/ink/bin/ink.exe on Windows, Contents/Resources/ink/bin/ink on macOS or resources/ink/bin/ink on Linux."
        ),
        _ => format!("`ink {cmd}` requires the {plugin} plugin, available at https://inkbuild.com."),
    };
    for cmd in ["verify", "draw", "drawing", "step", "bom", "buy", "hw", "export"] {
        let d = s.ink([cmd]).err();
        assert_eq!(d["error"]["message"], format!("unknown command '{cmd}'"));
        let hint = d["error"]["hint"].as_str().unwrap();
        assert!(hint.contains("https://inkbuild.com") && !hint.contains("plugins install"), "{hint}");
        if cmd != "export" {
            let plugin = if matches!(cmd, "draw" | "drawing") { "drawings" } else { cmd };
            assert_eq!(hint, expected(cmd, plugin));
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
    for (cmd, action, plugin, spaced) in [
        ("verify.dfm", "dfm", "verify", "ink verify dfm"),
        ("verify.wall", "wall", "verify", "ink verify wall"),
        ("verify.fastener-fit", "fastener-fit", "verify", "ink verify fastener-fit"),
        ("step.export", "export", "step", "ink step export"),
    ] {
        let d = s.ink([cmd]).err();
        let hint = d["error"]["hint"].as_str().unwrap();
        assert_eq!(d["error"]["message"], format!("unknown command '{cmd}'"));
        assert_eq!(hint, format!("{} If it provides `{action}`, use `{spaced}`.", expected(plugin, plugin)));
    }
    for bad in ["frobnicate.bar", "check.xyz", "slice.export", "render.export", "verify.--help"] {
        let d = s.ink([bad]).err();
        assert!(d["error"]["message"] == format!("unknown command '{bad}'") && d["error"]["hint"].as_str().unwrap().starts_with("commands:"), "{d}");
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
    let m = sphere();
    let d = ink(["ray", &m, "--from", "[0,0,50]", "--dir", "[0,0,-1]"]);
    assert!(fields.len() == 3 && fields.iter().all(|f| f.strip_prefix("nearest.").is_some_and(|k| d["nearest"].get(k).is_some())), "{line}: {}", pretty(&d["nearest"]));
    let picked = ink(["ray", &m, "--from", "[0,0,50]", "--dir", "[0,0,-1]", "--keys", &fields.join(",")]);
    for f in &fields {
        let k = f.strip_prefix("nearest.").unwrap();
        assert_eq!(picked["nearest"][k], d["nearest"][k], "{f}");
    }
}

#[test]
fn ray_accepts_bare_triples_like_eval() {
    let m = sphere();
    let expected = ink(["ray", &m, "--from", "[-50,0,0]", "--dir", "[1,0,0]"]);
    assert_eq!(ink(["ray", &m, "--from", "-50,0,0", "--dir", "1,0,0"])["nearest"], expected["nearest"]);
    for bad in ["1,0", "1,0,0,0", "1,0,NaN", "0,0,0"] {
        ink_err(["ray", &m, "--from", "[-50,0,0]", "--dir", bad]);
    }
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
    // A coarser look finds the same surface as exactly.
    assert_eq!(ink(["ray", &m, "--from", "[-10,0,0]", "--dir", "[1,0,0]", "--accuracy", "0.001"])["nearest"], *h);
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
    let bare = s.ink(["ray", &m, "--from", "[0,0,50]", "--dir", "[0,0,1]", "--keys", "point"]).err();
    assert!(bare["error"]["message"] == "--keys: no record has 'point'" && bare["error"]["hint"].as_str().is_some_and(|h| h.contains("nearest.point")), "{}", pretty(&bare));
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
        (body bracket (shape (sheet-folded S)) (attr material "aluminum-5052"))
        (body flat (shape (sheet-flat S)) (mark bend (sheet-bend-lines S)))"#,
    );
    // The sheet states OSH Cut's stock, so its tooling judges it. The generic least radius, one thickness, does not
    // hold there. A sheet of another alloy, or a caller who asks for the generic rules, still gets them.
    let auto = ink(["check", &m]);
    assert_eq!(auto["press_brake"]["parts"]["bracket"]["rules"], "OSH Cut 5052-H32 0.063 in");
    assert_eq!(auto["coverage"]["manufacturing"]["state"], "passed", "{}", pretty(&auto));
    let source = std::fs::read_to_string(&m).unwrap();
    // Drawn tighter than that tooling forms, the finding names the radius to use, not only the generic least.
    let tight = s.model("tight.ink", &source.replace("0.9906", "0.6"));
    assert!(brake_detail(&ink(["check", &tight])).ends_with("OSH Cut 5052-H32 0.063 in tooling forms 0.9906 mm"), "{}", brake_detail(&ink(["check", &tight])));
    // A steel part on the same sheet keeps the generic rules, whichever comes first.
    let both = s.model("both.ink", &format!("{source}\n(body plate (shape (sheet-folded S)) (attr material \"steel\"))"));
    let both = ink(["check", &both]);
    let rules = |part: &str| both["press_brake"]["parts"][part]["rules"].clone();
    assert_eq!((rules("bracket"), rules("plate")), (json!("OSH Cut 5052-H32 0.063 in"), json!("generic air bending")), "{}", pretty(&both));
    assert_eq!(both["coverage"]["manufacturing"]["state"], "failed");
    // The flat, drawn first and with no material, does not speak for the part.
    let flat = s.model("flat.ink", &source.replace("(body bracket ", "(body blank (shape (sheet-flat S)))\n(body bracket ").replace("aluminum-5052", "aluminum-5052-h32-sheet"));
    let flat = ink(["check", &flat]);
    assert_eq!(flat["press_brake"]["parts"]["bracket"]["rules"], "OSH Cut 5052-H32 0.063 in", "{}", pretty(&flat));
    let steel = s.model("steel.ink", &source.replace("aluminum-5052", "steel"));
    for generic in [ink(["check", &m, "--brake-profile", "standard"]), ink(["check", &steel])] {
        assert_eq!(generic["press_brake"]["parts"]["bracket"]["rules"], "generic air bending");
        assert_eq!(generic["coverage"]["manufacturing"]["state"], "failed", "{}", pretty(&generic));
    }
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

/// A plain `ink check` answers for the bends of each native sheet it reports. A blank with chamfered or rounded corners,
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

    for outline in [chamfered, "(move (rounded-rect-2d 90 120 6) 45 60 0)"] {
        let (d, code) = sheet(outline, clear);
        let part = &d["press_brake"]["parts"]["bracket"];
        assert!(part["issues"] == json!([]) && part["steps"].as_array().is_some_and(|s| s.len() == 1), "{}", pretty(part));
        assert!(d["verdict"] == "passed" && d["coverage"]["manufacturing"] == json!({"state": "passed", "reason": "press_brake"}) && code == Some(0), "{}", pretty(&d));
    }

    // One diagonal chamfer mixed with three circular corners still has no verified split.
    let (d, code) = sheet("(polygon (vec (vec 4 0) (vec 90 0 0 6) (vec 90 120 0 6) (vec 0 120 0 6) (vec 0 4)))", clear);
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

#[test]
fn a_non_finite_placement_still_names_the_first_bad_instance() {
    let s = Scratch::new("bad-placement");
    let file = s.model(
        "bad.ink",
        r#"(import "std")
        (param n 1e200)
        (body pin (shape (box 2 2 2)))
        (assembly root (instance a pin)
          (instance b pin (at (move (* n n) 0 0)))
          (instance c pin (at (move 0 (* n n) 0))))"#,
    );
    let result = ink_err(["check", &file, "--stage", "edit", "--deadline-ms", "60000"]);
    assert_eq!(result["error"]["message"], "root/b has a non-finite placement");
}

/// A value that is refused has no number behind it: each of these once gave one, or a picture, and said nothing of it.
#[test]
fn a_refused_target_is_said_by_every_command_and_the_others_still_answered() {
    let s = Scratch::new("refused-target");
    let model = |shape: &str, at: &str, density: &str| {
        format!(
            "(import \"std\")\n(t-span 0 1s)\n(param w 5)\n(def no (estimate-when 0 0 \"stop unavailable\"))\n(def yes (estimate-when 1 1 \"never said\"))\n\
             (body bad (shape {shape}) (attr density {density}))\n(body good (shape (box (+ 1 yes) 2 2)) (attr density 1g/cm3))\n\
             (assembly root (instance b bad (at (move {at} 0 0))) (instance g good (at (move (+ 5 (/ t 1s)) 0 0))))\n"
        )
    };
    let out = |name: &str| s.path(name);
    let (stl, tmf, glb, png, dxf) = (out("a.stl"), out("a.3mf"), out("a.glb"), out("a.png"), out("a.dxf"));
    // Each command, and what of its answer is of all the targets together.
    let asks: Vec<(Vec<&str>, &str)> = vec![
        (vec!["bounds"], "/union"),
        (vec!["mass"], "/total/mass"),
        (vec!["eval", "--points", "[[0,0,0]]"], ""),
        (vec!["ray", "--from", "[-10,0,0]", "--dir", "[1,0,0]"], "/nearest"),
        (vec!["slice", "--axis", "z", "--at", "0", "--res", "0.2", "--out", &dxf], "/area"),
        (vec!["mesh", "--res", "0.3", "--out", &stl], ""),
        (vec!["mesh", "--res", "0.3", "--out", &tmf], ""),
        (vec!["mesh", "--res", "0.3", "--out", &glb], ""),
        (vec!["render", "--res", "0.3", "--size", "64", "--out", &png], ""),
        (vec!["components", "--res", "0.3"], ""),
        (vec!["print-check", "--res", "0.3"], "/printable"),
        (vec!["inspect", "--bounds"], "/targets/0/union"),
    ];
    let shapes = [
        ("select", model("(select no (box 3 2 2) (box 2 2 2))", "0", "1g/cm3")),
        ("size", model("(box (+ 2 no) 2 2)", "0", "1g/cm3")),
        ("union", model("(min (box 2 2 2) (move (box (+ 1 no) 1 1) 0 3 0))", "0", "1g/cm3")),
        ("place", model("(box 2 2 2)", "no", "1g/cm3")),
        ("place, moving", model("(box 2 2 2)", "(+ no (/ t 1s))", "1g/cm3")),
        ("upstream", model("(box (estimate-when 2 (> (+ 1 no) 0) \"downstream\") 2 2)", "0", "1g/cm3")),
    ];
    for (what, text) in &shapes {
        let m = s.model("refused.ink", text);
        for (ask, whole) in &asks {
            let args = |more: &[&'static str]| -> Vec<String> { [ask[0], &m].iter().chain(&ask[1..]).chain(more).map(|x| x.to_string()).collect() };
            let d = ink(args(&[]));
            let gone = &d["not_available"];
            assert!(gone.as_array().is_some_and(|g| g.len() == 1) && gone[0]["target"] == "root/b" && gone[0]["reason"] == "stop unavailable", "{what}, {ask:?}: {}", pretty(&d));
            assert!(d.pointer(whole).is_some_and(|v| whole.is_empty() || v.is_null()), "{what}, {ask:?}: {whole} of what is not all there: {}", pretty(&d));
            // What is left out of a file is said in the file, which goes on without this answer.
            if let Some((_, out)) = ask.iter().zip(&ask[1..]).find(|(o, _)| **o == "--out") {
                let bytes = std::fs::read(out).unwrap();
                match out.rsplit('.').next().unwrap() {
                    "png" => assert!(d["height"].as_u64() > d["width"].as_u64(), "{what}: no strip under the picture: {}", pretty(&d)),
                    "3mf" => assert!(super::zip::entries(&bytes).iter().any(|(_, f)| String::from_utf8_lossy(f).contains("Not shown: b (no answer")), "{what}"),
                    _ => assert!(String::from_utf8_lossy(&bytes).contains("Not shown: b (no answer"), "{what}, {ask:?}"),
                }
            }
            assert!(ask[0] == "render" || d.to_string().contains("root/g"), "{what}, {ask:?}: the other target's answer: {}", pretty(&d));
            if !matches!(ask[0], "inspect" | "render") {
                let alone = ink_err(args(&["--target", "root/b"]));
                assert_eq!(alone["error"]["message"], "'root/b' is not available: stop unavailable", "{what}, {ask:?}");
            }
        }
        let apart = ink_err(["distance", &m, "root/b", "root/g"]);
        assert_eq!(apart["error"]["message"], "'root/b' is not available: stop unavailable", "{what}");
        let hidden = ink(["render", &m, "--hide", "b", "--res", "0.3", "--size", "64", "--out", &png]);
        assert!(hidden["not_available"].is_null() && hidden["height"] == 64, "{what}: a part not drawn");
        assert_eq!(ink(["render", &m, "--no-note", "--res", "0.3", "--size", "64", "--out", &png])["height"], 64, "{what}");
    }
    // One that applies is there for every command, not only for the first that thought to ask.
    let given = s.model("given.ink", &model("(box 2 2 2)", "(estimate-when -10 1 \"\")", "(estimate-when 1g/cm3 1 \"\")"));
    assert!((num(&ink(["bounds", &given])["targets"][0]["max"][0]) + 9.0).abs() < 0.2);
    assert!((num(&ink(["mass", &given])["targets"][0]["center_of_mass"][0]) + 10.0).abs() < 1e-3);
    assert!((num(&ink(["distance", &given, "root/b", "root/g"])["distance"]["upper_witness"]) - 13.0).abs() < 1e-3);
    let instance = |m: &str| ink(["check", m])["assemblies"][0]["instances"][0].clone();
    assert_eq!(instance(&given)["translation"][0], -10.0);
    let unplaced = instance(&s.model("place.ink", &shapes[3].1));
    assert!(unplaced["translation"][0].is_null() && unplaced["not_available"] == "stop unavailable", "{unplaced}");
    let frames = &ink(["check", &s.path("place.ink"), "--stage", "edit", "--deadline-ms", "60000"])["checks"]["frames"];
    assert!(frames["verdict"] == "unknown" && frames["not_available"][0]["target"] == "root/b", "{frames}");
    // Refused only later: a picture of now has it, an animation cannot.
    let late = s.model("late.ink", &model("(box 2 2 2)", "(+ (/ t 1s) (estimate-when 0 (< (/ t 1s) 0.55) \"stop unavailable\"))", "1g/cm3"));
    assert!(ink(["render", &late, "--res", "0.3", "--size", "64", "--out", &png])["not_available"].is_null());
    assert_eq!(ink(["mesh", &late, "--res", "0.3", "--out", &glb])["not_available"][0]["reason"], "at t = 0.55: stop unavailable");
    assert!(String::from_utf8_lossy(&std::fs::read(&glb).unwrap()).contains("Not shown: b (no answer over the motion)"));
    let swells = s.model("swells.ink", &model("(box (+ 2 (/ t 1s) (estimate-when 0 (< (/ t 1s) 0.55) \"stop unavailable\")) 2 2)", "0", "1g/cm3"));
    assert_eq!(ink(["mesh", &swells, "--res", "0.3", "--out", &glb])["not_available"][0]["target"], "root/b");
    // A branch not taken is not read, and a density only by what weighs.
    for (what, text) in [("branch", model("(select (- w 3) (box (+ 2 no) 2 2) (box 2 2 2))", "0", "1g/cm3")), ("density", model("(box 2 2 2)", "0", "(+ 1g/cm3 (* 1g/cm3 no))"))] {
        let m = s.model("unread.ink", &text);
        for (ask, _) in asks.iter().filter(|(ask, _)| what == "branch" || ask[0] != "mass") {
            let d = ink([ask[0], &m].iter().chain(&ask[1..]));
            assert!(d["not_available"].is_null() && !d.to_string().contains("stop unavailable"), "{what}, {ask:?}: {}", pretty(&d));
        }
    }
}
