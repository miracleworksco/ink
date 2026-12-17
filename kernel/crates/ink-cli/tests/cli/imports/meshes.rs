use super::*;

fn box_stl(s: &Scratch, name: &str, n: usize) -> String {
    let corner = |i: usize| [0, 1, 2].map(|k| [[-10f32, 10.0], [-15.0, 15.0], [-5.0, 5.0]][k][(i >> k) & 1]);
    let tris: Vec<[usize; 3]> =
        [[0, 2, 6, 4], [1, 5, 7, 3], [0, 4, 5, 1], [2, 3, 7, 6], [0, 1, 3, 2], [4, 6, 7, 5]].iter().flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]]).take(n).collect();
    let mut out = vec![0u8; 80];
    out.extend((tris.len() as u32).to_le_bytes());
    for t in tris {
        out.extend([0f32; 3].into_iter().chain(t.iter().flat_map(|&i| corner(i))).flat_map(f32::to_le_bytes));
        out.extend([0, 0]);
    }
    let path = s.path(name);
    std::fs::write(&path, out).unwrap();
    path
}

fn imported_box(s: &Scratch, rest: &str) -> String {
    box_stl(s, "box.stl", 12);
    s.model("imp.ink", &format!("(import \"std\")\n(body q (shape (import-stl \"box.stl\" (res 0.3))))\n{rest}"))
}

#[test]
fn an_stl_ink_writes_reads_back_as_its_shape_and_queries_name_its_samples() {
    let s = Scratch::new("import-trip");
    let part = s.model("part.ink", "(import \"std\")\n(body p (shape (subtract (box 20 30 10) (cylinder-z 5 20))))\n");
    s.ink(["mesh", &part, "--res", "0.25", "--out", &s.path("part.stl")]).ok();
    let imp = s.model("imp.ink", "(import \"std\")\n(body q (shape (import-stl \"part.stl\" (res 0.5))))\n");
    let d = s.ink(["mass", &imp, "--res", "1"]).ok();
    let v = d["targets"][0]["volume"]["estimate"].as_f64().unwrap();
    let exact = 6000.0 - std::f64::consts::PI * 25.0 * 10.0;
    assert!(((v - exact) / exact).abs() < 5e-3, "STL round trip volume {v} vs {exact}");
    assert!(d["samples"][0]["source"] == "part.stl", "a query on an import names its samples: {}", pretty(&d));
    let d = s.ink(["eval", &imp, "--points", "[[7,0,0],[0,20,0]]"]).ok();
    let t = &d["targets"][0]["results"];
    let col = t["columns"].as_array().unwrap().iter().position(|c| c == "value").unwrap_or_else(|| panic!("no value column: {}", pretty(t)));
    let vals: Vec<f64> = t["rows"].as_array().unwrap().iter().map(|r| r[col].as_f64().unwrap()).collect();
    assert!((vals[0] + 2.0).abs() < 0.05 && (vals[1] - 5.0).abs() < 0.05, "{vals:?}");
}

#[test]
fn an_import_reports_its_sampling_error_measured() {
    let s = Scratch::new("import-error");
    let d = s.ink(["check", &imported_box(&s, "")]).ok();
    let sm = &d["samples"][0];
    let max = sm["measured_error"]["max"].as_f64().unwrap_or(f64::NAN);
    assert!(
        sm["kind"] == "mesh"
            && sm["error_bound"].is_null()
            && 0.0 < max
            && max <= 0.3 * 3f64.sqrt() / 2.0
            && d["warnings"] == json!([])
            && d["bodies"][0]["samples"] == json!(["box.stl"]),
        "{}",
        pretty(&d)
    );
}

#[test]
fn claims_and_pairs_on_an_import_are_measured_on_its_samples() {
    let s = Scratch::new("import-claims");
    let ic = imported_box(
        &s,
        "(body b (shape (box 2 2 2)))\n\
        (require apart (disjoint (shape-of q) (move (shape-of b) 0 10 7)))\n\
        (require apart-0.1 (disjoint (shape-of q) (move (shape-of b) 0 10 6.1)))\n\
        (require plain (disjoint (shape-of b) (move (shape-of b) 0 10 7)))\n\
        (assembly root (instance q q) (instance b b (at (move 0 10 6.1))))\n",
    );
    let d = s.ink(["require", &ic]).ok();
    let a = by_name(&d);
    assert!(
        verdict(&a["apart"]) == "holds estimate"
            && verdict(&a["apart-0.1"]) == "holds estimate"
            && a["apart"]["samples"][0]["source"] == "box.stl"
            && a["apart"]["samples"][0]["res"] == 0.3
            && verdict(&a["plain"]) == "holds"
            && a["plain"].get("samples").is_none(),
        "{}",
        pretty(&d)
    );
    let d = s.ink(["interfere", &ic]).ok();
    let p0 = &d["pairs"][0];
    assert!(verdict(p0) == "holds estimate" && p0["samples"][0]["source"] == "box.stl", "{}", pretty(&d));
}

#[test]
fn an_open_mesh_bounds_no_solid_and_check_says_so() {
    let s = Scratch::new("import-open");
    box_stl(&s, "open.stl", 11);
    let io = s.model(
        "imp-open.ink",
        "(import \"std\")\n(body q (shape (import-stl \"open.stl\" (res 0.3))))\n\
        (require apart (disjoint (shape-of q) (move (box 2 2 2) 0 10 7)))\n",
    );
    let d = s.ink(["check", &io]).ok();
    assert!(warned(&d, &["not closed"]), "{}", pretty(&d));
}

#[test]
fn an_imports_box_is_measured_and_cannot_shape_the_model_at_load_time() {
    let s = Scratch::new("import-bounds");
    box_stl(&s, "box.stl", 12);
    let head = "(import \"std\")\n(def b (bounds (import-stl \"box.stl\" (res 0.3))))\n(def x1 (nth (nth b 1) 0))\n";
    let ib = s.model("imp-bounds.ink", &format!("{head}(body floor (shape (move (box (* 2 x1) (* 2 x1) 1) 0 0 -10)))\n(require wide (volume (shape-of floor) > 300))\n"));
    let d = s.ink(["require", &ib]).ok();
    let w = &by_name(&d)["wide"];
    let kinds: Vec<&Value> = w["samples"].as_array().unwrap().iter().map(|x| &x["kind"]).collect();
    assert!(verdict(w) == "holds estimate" && kinds == [&json!("bounds"), &json!("mesh")], "{}", pretty(&d));
    let ic = s.model("imp-if.ink", &format!("{head}(def n (if (> x1 0) 1 2))\n"));
    let e = s.ink(["check", &ic]).err();
    let m = e["error"]["message"].as_str().unwrap();
    assert!(m.contains("reads sampled data (bounds of (import-stl \"box.stl\" (res 0.3)) at ") && m.contains("imp-if.ink:2)"), "{}", pretty(&e));
    let empty = s.model("empty.ink", "(import \"std\")\n(def lost (grid-bake (sphere 0.1) (res 1)))\n(def d (bounds lost 7))\n(require leak (value (if (> d 5) 1 0) > 0))\n");
    let e = s.ink(["require", &empty]).err();
    assert!(e["error"]["message"].as_str().unwrap().starts_with("bounds found no interior in sampled data (bake of (sphere 0.1)"), "{}", pretty(&e));
}

#[test]
fn a_sampled_res_under_the_grids_floor_is_coarsened_with_a_warning() {
    let s = Scratch::new("sample-floor");
    let facet = |v: [[f64; 3]; 3]| format!("facet normal 0 0 0\nouter loop\n{}endloop\nendfacet\n", v.map(|p| format!("vertex {} {} {}\n", p[0], p[1], p[2])).concat());
    let (a, b, c, e) = ([0.0, 0.0, 0.0], [1000.0, 0.0, 0.0], [0.0, 0.01, 0.0], [0.0, 0.0, 0.01]);
    s.model("skinny.stl", &format!("solid t\n{}{}{}{}endsolid t\n", facet([a, c, b]), facet([a, b, e]), facet([a, e, c]), facet([b, c, e])));
    let m = s.model("floor.ink", "(body b (shape (import-stl \"skinny.stl\" (res 0.001))))\n");
    let d = s.ink(["check", &m]).ok();
    let warned = d["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().unwrap().contains("(res 0.001) is under 1e-4 of the grid's largest extent")));
    assert!(warned && d["samples"][0]["res"].as_f64().is_some_and(|r| r > 0.09), "{}", pretty(&d));
    let ok = s.model("fine.ink", "(import \"std\")\n(body b (shape (grid-bake (box 2 2 2) (res 0.25))))\n");
    let d = s.ink(["check", &ok]).ok();
    assert!(d["warnings"].as_array().is_none_or(|w| w.iter().all(|w| !w.as_str().unwrap().contains("1e-4"))), "{}", pretty(&d));
}
