use super::*;
use serde_json::json;
use std::collections::HashMap;
use std::f64::consts::PI;

const BALL: f64 = 4.0 / 3.0 * PI * 8000.0;

fn f(v: &Value, k: &str) -> f64 {
    num(&v[k])
}

#[test]
fn a_painted_part_is_cut_at_its_paint_only_where_the_file_holds_paint() {
    let s = Scratch::new("stl-paint");
    let shape = "(shape (move (box 20 20 10) 0 0 5))";
    let painted = s.model("painted.ink", &format!("(import \"std\")\n(body b {shape} (attr color (select (- z 5.3) (vec 1 0 0) (vec 0 0 1))))\n"));
    let plain = s.model("plain.ink", &format!("(import \"std\")\n(body b {shape})\n"));
    let made = |model: &str, out: &str| ink(["mesh", model, "--res", "1", "--out", &s.path(out)])["objects"][0].clone();
    let (stl, bare) = (made(&painted, "painted.stl"), made(&plain, "plain.stl"));
    assert!(stl["watertight"] == true && stl["shells"] == 1 && stl["triangles"] == bare["triangles"], "an STL holds no paint: {}", pretty(&stl));
    // What holds paint is cut where it steps and stays closed there: the step's vertices are shared, each
    // triangle's corner on it with its own side's colour.
    let (tmf, glb) = (made(&painted, "painted.3mf"), made(&painted, "painted.glb"));
    for (o, what) in [(&tmf, "3MF"), (&glb, "GLB")] {
        assert!(o["watertight"] == true && o["boundary_edges"] == 0 && o["shells"] == 1, "a painted {what} is closed along its paint: {}", pretty(o));
    }
    check_pair(&s, &[&painted, "--res", "1"], 2, [("painted.3mf", &json!([tmf])), ("painted.stl", &json!([stl]))]);
    let files = super::zip::entries(&std::fs::read(s.path("painted.3mf")).unwrap());
    let model = std::str::from_utf8(&files.iter().find(|(n, _)| n == "3D/3dmodel.model").unwrap().1).unwrap();
    let colour: Vec<&str> = tags(model, "m:color").iter().map(|c| c["color"]).collect();
    assert!(colour.iter().all(|c| ["#FF0000", "#0000FF"].contains(c)) && colour.contains(&"#FF0000") && colour.contains(&"#0000FF"), "a 3MF holds the paint: {colour:?}");
    let (vertices, triangles) = (tags(model, "vertex"), tags(model, "triangle"));
    assert_eq!(vertices.len() as u64, tmf["vertices"].as_u64().unwrap(), "the 3MF's vertices are the answer's");
    let corner = |t: &HashMap<&str, &str>, k: usize| (t[["v1", "v2", "v3"][k]].parse::<usize>().unwrap(), colour[t[["p1", "p2", "p3"][k]].parse::<usize>().unwrap()]);
    let mut at: HashMap<usize, Vec<&str>> = HashMap::new();
    for t in &triangles {
        let c = [0, 1, 2].map(|k| corner(t, k));
        assert!(c[0].1 == c[1].1 && c[1].1 == c[2].1, "a triangle of two colours: {t:?}");
        let z = |k: usize| vertices[c[k].0]["z"].parse::<f64>().unwrap();
        let (low, high) = ((0..3).map(z).fold(f64::INFINITY, f64::min), (0..3).map(z).fold(f64::NEG_INFINITY, f64::max));
        assert!(if c[0].1 == "#FF0000" { high < 5.3 + 1e-4 } else { low > 5.3 - 1e-4 }, "a {} triangle from z = {low} to {high}", c[0].1);
        c.iter().for_each(|&(v, colour)| at.entry(v).or_default().push(colour));
    }
    let both = at.values().filter(|c| c.contains(&"#FF0000") && c.contains(&"#0000FF")).count();
    assert!(both >= 4, "{both} vertices shared by a red and a blue triangle");
}

fn check_pair(s: &Scratch, args: &[&str], jobs: usize, files: [(&str, &Value); 2]) -> Value {
    let paths = files.map(|(file, _)| s.path(&format!("pair/{file}")));
    let mut cmd = vec!["mesh"];
    cmd.extend_from_slice(args);
    cmd.extend(["-o", &paths[0], "--out", &paths[1]]);
    let log = s.path("pair.progress");
    let answer = s.ink(cmd).env("INK_PROGRESS", &log).env("INK_NO_CACHE", "1").ok();
    let made = std::fs::read_to_string(log).unwrap().lines().filter(|line| serde_json::from_str::<Value>(line).unwrap()["status"] == "made").count();
    assert_eq!(made, jobs);
    assert_eq!(answer["outputs"].as_array().unwrap().len(), 2);
    for (i, (file, expected)) in files.into_iter().enumerate() {
        let report = &answer["outputs"][i];
        assert_eq!(report["out"], paths[i]);
        assert_eq!(report["distinct_meshes"], 1);
        let bytes = std::fs::read(&paths[i]).unwrap();
        assert_eq!(report["bytes"], bytes.len());
        assert!(bytes == std::fs::read(s.path(file)).unwrap(), "{file} changed");
        assert_eq!(&report["objects"], expected);
        assert_eq!(report.get("print_check").is_some(), args.contains(&"--print-check"));
    }
    answer
}

#[test]
fn print_advice_uses_each_files_placed_rounded_triangles_without_remeshing() {
    let s = Scratch::new("print-placed");
    let model = s.model(
        "paint.ink",
        r#"(import "std")
        (body b (shape (move (box 10.1234567 5 2.234567) 0 0 1)) (attr color (select (- z 1.3) (vec 1 0 0) (vec 0 0 1))))
        (assembly root (instance low b (at (move 1 2 24.1122334455)))
                       (instance high b (at (rot-y 90) (move 0 0 300.1234567))))"#,
    );
    let export = |file: &str| ink(["mesh", &model, "--res", "0.5", "-o", &s.path(file)]);
    let (tmf, stl) = (export("b.3mf"), export("b.stl"));
    assert!(tmf.get("print_check").is_none() && stl.get("print_check").is_none());
    let pair = check_pair(&s, &[&model, "--res", "0.5", "--print-check"], 2, [("b.3mf", &tmf["objects"]), ("b.stl", &stl["objects"])]);
    assert_ne!(tmf["objects"][0]["triangles"], stl["objects"][0]["triangles"]);
    for i in 0..2 {
        let targets = &pair["outputs"][i]["print_check"]["targets"];
        let objects = &pair["outputs"][i]["objects"];
        for k in 0..2 {
            assert_eq!(targets[k]["target"], objects[k]["target"]);
            assert_eq!(targets[k]["triangles"], objects[k]["triangles"]);
            assert_eq!(targets[k]["status"], "clear", "{targets}");
            assert_eq!(targets[k]["z_min"], objects[k]["mesh_extents"]["min"][2]);
        }
        assert!(num(&targets[0]["bed_contact_area"]) > 50.0 && num(&targets[1]["bed_contact_area"]) < 12.0);
    }
    assert_eq!(tmf["objects"][0]["mesh_extents"]["min"][2], 24.1122334455 - 0.11728);
    assert_ne!(tmf["objects"][0]["mesh_extents"]["min"][2], stl["objects"][0]["mesh_extents"]["min"][2]);
}

#[test]
fn print_advice_keeps_lost_detail_and_uncertainty_separate_from_fdm_issues() {
    let s = Scratch::new("print-detail");
    let fin = s.model("fin.ink", r#"(import "std") (body fin (shape (min (box 20 20 4) (move (box 0.3 10 10) 0.35 0 5))))"#);
    for (res, detail) in [("1", "loss_detected"), ("0.5", "unverified")] {
        let d = ink(["mesh", &fin, "--res", res, "--print-check", "-o", &s.path("fin.stl")]);
        let obj = &d["objects"][0];
        let t = &d["print_check"]["targets"][0];
        assert_eq!(num(&obj["mesh_extents"]["max"][2]) < 3.0, res == "1");
        assert_eq!(num(&obj["unresolved"]["material"]) > 0.0, res == "1");
        assert!(t["detail"] == detail && t["status"] == "review" && t["issues"] == json!([]), "{d}");
    }
}

#[test]
fn print_advice_does_not_pass_a_part_collapsed_by_stl_precision() {
    let s = Scratch::new("print-collapse");
    let m = s.model("far.ink", r#"(import "std") (body b (shape (box 2 3 4))) (assembly root (instance far b (at (move 100000000 100000000 100000000))))"#);
    let d = ink(["mesh", &m, "--res", "0.5", "--print-check", "-o", &s.path("far.stl"), "-o", &s.path("far.3mf")]);
    ink_err(["mesh", &m, "--res", "0.5", "--strict", "-o", &s.path("far.stl")]);
    assert_eq!(d["outputs"][0]["objects"][0]["vertices"], 0);
    assert_eq!(d["outputs"][0]["watertight"], false);
    assert_eq!(d["outputs"][1]["watertight"], true);
    let t = |i: usize| &d["outputs"][i]["print_check"]["targets"][0];
    assert!(t(0)["status"] == "unchecked" && t(0)["unread"].is_string(), "{d}");
    assert!(t(1)["unread"].is_null() && num(&t(1)["bed_contact_area"]) > 5.9, "{d}");
}

#[test]
fn strict_mesh_rejects_confirmed_loss_before_replacing_either_file() {
    let s = Scratch::new("strict-mesh");
    let model = s.model(
        "fins.ink",
        r#"(import "std")
        (body fin (shape (min (box 20 20 4) (move (box 0.3 10 10) 0.35 0 5))))
        (assembly root (instance left fin) (instance right fin (at (move 30 0 0))))"#,
    );
    let (stl, tmf) = (s.path("fins.stl"), s.path("fins.3mf"));
    let d = ink(["mesh", &model, "--res", "1", "-o", &stl]);
    assert_eq!(d["watertight"], true);
    assert_eq!(d["distinct_meshes"], 1);
    assert!(num(&d["objects"][0]["unresolved"]["material"]) > 0.0);
    let previous = b"existing STL";
    std::fs::write(&stl, previous).unwrap();
    for outputs in [vec!["-o", &stl], vec!["-o", &tmf], vec!["-o", &tmf, "-o", &stl]] {
        let d = ink_err(["mesh", &model, "--res", "1", "--strict"].into_iter().chain(outputs));
        let message = d["error"]["message"].as_str().unwrap();
        assert!(message.contains("'root/left' (+ 1 more instance)") && message.contains("material") && message.contains("smaller --res"), "{message}");
        assert_eq!(std::fs::read(&stl).unwrap(), previous);
        assert!(!s.join("fins.3mf").exists());
        assert_eq!(std::fs::read_dir(&s).unwrap().count(), 2);
    }

    // Finer sampling recovers the fin. Uncertain cells alone remain advisory.
    let d = ink(["mesh", &model, "--strict", "--res", "0.5", "-o", &stl, "-o", &tmf]);
    for report in d["outputs"].as_array().unwrap() {
        let u = &report["objects"][0]["unresolved"];
        assert_eq!(u["material"], 0);
        assert!(num(&u["cells"]) > 0.0 && report["warnings"].is_array());
    }
    assert_ne!(std::fs::read(&stl).unwrap(), previous);
    assert!(s.join("fins.3mf").exists());
}

#[test]
fn strict_mesh_writes_the_same_glb_for_a_closed_sphere() {
    let s = Scratch::new("strict-glb");
    let out = s.path("ball.glb");
    let normal = ink(["mesh", &sphere(), "--res", "2", "-o", &out]);
    let bytes = std::fs::read(&out).unwrap();
    std::fs::remove_file(&out).unwrap();
    let strict = ink(["mesh", &sphere(), "--res", "2", "-o", &out, "--strict"]);
    assert_eq!(strict["objects"], normal["objects"]);
    assert_eq!(strict["watertight"], true);
    assert_eq!(std::fs::read(out).unwrap(), bytes);
}

#[test]
fn invalid_print_options_leave_the_destination_alone() {
    let s = Scratch::new("print-options");
    let out = s.model("old.stl", "old");
    let m = sphere();
    for args in [&["--print-check", "--layer-height", "0"][..], &["--bead-width", "1"], &["--print-check", "--max-overhang", "90"]] {
        let mut cmd = vec!["mesh", &m, "-o", &out];
        cmd.extend_from_slice(args);
        ink_err(cmd);
    }
    assert_eq!(std::fs::read(out).unwrap(), b"old");
    let glb = s.path("out.glb");
    ink_err(["mesh", &sphere(), "--print-check", "-o", &glb]);
    assert!(!s.join("out.glb").exists());
}

#[test]
fn paired_prints_refuse_bad_destinations_before_replacing_a_file() {
    let s = Scratch::new("pair-errors");
    let first = s.model("keep.stl", "previous");
    let dir = s.path("folder.3mf");
    std::fs::create_dir(&dir).unwrap();
    for second in [&dir, &s.path("new/../folder.3mf"), &s.path("other.glb"), &s.path("keep.stl/child.3mf"), &s.path("other.stl")] {
        ink_err(["mesh", &sphere(), "--res", "2", "-o", &first, "-o", second]);
        assert_eq!(std::fs::read(&first).unwrap(), b"previous");
    }
    assert_eq!(std::fs::read_dir(&s).unwrap().count(), 2);
    let nested = s.path("new/part.3mf");
    ink_err(["mesh", &sphere(), "--target", "absent", "-o", &first, "-o", &nested]);
    assert!(!s.join("new").exists());
    ink_err(["mesh", &sphere(), "-o", &s.path("new/part.stl"), "-o", &dir]);
    assert!(!s.join("new").exists());
    ink_err(["mesh", &sphere(), "-o", &s.path("folder.3mf/../part.stl"), "-o", &s.path("part.stl/other.3mf")]);
    ink_err(["mesh", &sphere(), "-o", &s.path("new/../part.stl"), "-o", &s.path("part.stl/other.3mf")]);
    assert!(!s.join("part.stl").exists());
    assert!(!s.join("new").exists());
}

#[cfg(unix)]
#[test]
fn paired_prints_only_traverse_existing_directories_before_dot_dot() {
    let s = Scratch::new("pair-parent");
    let first = s.model("keep.stl", "previous");
    let second = s.path("new/other.3mf");
    ink_err(["mesh", &sphere(), "--res", "2", "-o", &s.path("new/../keep.stl"), "-o", &second]);
    assert_eq!(std::fs::read(&first).unwrap(), b"previous");
    assert!(!s.join("new").exists());
    std::fs::create_dir(s.join("new")).unwrap();
    ink(["mesh", &sphere(), "--res", "2", "-o", &s.path("new/../keep.stl"), "-o", &second]);
    assert!(std::fs::metadata(first).unwrap().len() > 84);
    assert!(std::fs::metadata(second).unwrap().len() > 0);
}

#[cfg(unix)]
#[test]
fn paired_prints_reject_a_broken_parent_link_before_making_it_resolve() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let s = Scratch::new("pair-parent-link");
    let old = s.model("keep.3mf", "previous");
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o444)).unwrap();
    symlink("new/..", s.join("alias")).unwrap();
    let first = s.path("new/part.stl");
    let second = s.path("alias/keep.3mf");
    for (a, b) in [(&first, &second), (&second, &first)] {
        ink_err(["mesh", &sphere(), "--res", "2", "-o", a, "-o", b]);
        assert!(!s.join("new").exists());
        assert_eq!(std::fs::read(&old).unwrap(), b"previous");
    }
}

#[cfg(unix)]
#[test]
fn paired_prints_preserve_existing_modes_and_respect_umask_for_new_files() {
    use std::os::unix::fs::PermissionsExt;
    let s = Scratch::new("pair-modes");
    let old = s.model("group.stl", "previous");
    let new = s.path("new.3mf");
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o660)).unwrap();
    let result = std::process::Command::new("sh")
        .args(["-c", r#"umask 077 && exec "$@""#, "sh", INK, "mesh", &sphere(), "--res", "2", "-o", &old, "-o", &new])
        .env("INK_NO_PLUGINS", "1")
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let mode = |p| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(old), 0o660);
    assert_eq!(mode(new), 0o600);
}

#[test]
fn an_stl_is_closed_says_how_it_was_made_and_matches_the_answer() {
    let s = Scratch::new("stl");
    let stl = s.path("sphere.stl");
    let d = ink(["mesh", &sphere(), "--res", "1", "--out", &stl]);
    let o = &d["objects"][0];
    let (n, bad_edges, vol) = stl_edges(&stl);
    assert_eq!(n as u64, o["triangles"].as_u64().unwrap(), "STL triangles vs the answer's");
    assert_eq!(bad_edges, 0, "a closed 2-manifold (edges not shared by two triangles)");
    assert!((vol - BALL).abs() / BALL < 5e-3, "STL volume {vol} vs {BALL}: its coordinates are the model's");
    let head = String::from_utf8_lossy(&std::fs::read(&stl).unwrap()[..80]).into_owned();
    assert!(head.starts_with("ink ball: res 1 dev ") && head.contains("(sampled)"), "header: {head}");
    let dev = &o["deviation"];
    assert!((f(dev, "simplified_within") - 1.0 / 30.0).abs() < 1e-9 && f(o, "triangles") * 2.0 < f(o, "uniform_triangles"), "{}", pretty(o));
    assert!(f(dev, "simplification") <= f(dev, "simplified_within") && 0.0 < f(dev, "max") && f(dev, "max") < 0.1 && dev["beyond"] == 0, "{}", pretty(dev));
    assert!(o["unresolved"]["cells"] == 0, "no features thinner than res: {}", pretty(&o["unresolved"]));
}

fn extents(points: impl Iterator<Item = [f64; 3]>) -> Value {
    let (mut min, mut max) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in points {
        for i in 0..3 {
            min[i] = min[i].min(p[i]);
            max[i] = max[i].max(p[i]);
        }
    }
    json!({"min": min, "max": max})
}

#[test]
fn print_extents_measure_the_exported_triangles_of_each_placed_lid() {
    let help = Ink::new(["help", "mesh"]).text();
    assert!(help.contains("mesh_extents") && help.contains("root/lid") && help.contains("assembled"), "{help}");
    let s = Scratch::new("mesh-extents");
    // An L has no vertex at its box's far corner. Turning the box would overstate max Y.
    let model = s.model(
        "lids.ink",
        r#"(import "std")
        (body lid (shape (min (box-bounds 0 10.1234567 0 3 0 2) (box-bounds 0 3 0 8 0 2))))
        (assembly root (instance lid lid (at (move 0 0 24)))
                       (instance turned lid (at (rot-z 33) (move 20 -4 7))))"#,
    );
    let export = |target: &str, file: &str| ink(["mesh", &model, "--target", target, "--res", "0.5", "--out", &s.path(file)]);
    for (target, z) in [("lid", 0.0), ("root/lid", 24.0)] {
        let d = export(target, "lid.stl");
        let e = &d["objects"][0]["mesh_extents"];
        assert!((num(&e["min"][2]) - z).abs() < 1e-6 && (num(&e["max"][2]) - z - 2.0).abs() < 1e-6, "{target}: {e}");
    }
    let stl = export("root", "both.stl");
    let triangles = ink::grid::read_stl(&std::fs::read(s.path("both.stl")).unwrap()).unwrap();
    let mut tris = triangles.into_iter();
    assert_eq!(stl["distinct_meshes"], 1);
    for object in stl["objects"].as_array().unwrap() {
        let points = tris.by_ref().take(acc(&object["triangles"])).flatten();
        assert_eq!(object["mesh_extents"], extents(points), "{}", object["target"]);
    }
    assert_eq!(tris.len(), 0);

    let tmf = export("root", "both.3mf");
    let pair = check_pair(&s, &[&model, "--target", "root", "--res", "0.5", "--print-check"], 1, [("both.stl", &stl["objects"]), ("both.3mf", &tmf["objects"])]);
    let warning = "root/lid starts 17 mm above the bed";
    assert!(pair["outputs"][0]["warnings"].to_string().contains(warning), "{pair}");
    assert!(!pair["outputs"][1]["warnings"].to_string().contains(warning));
    assert!(!stl["warnings"].to_string().contains(warning));
    for output in pair["outputs"].as_array().unwrap() {
        for i in 0..2 {
            assert_eq!(output["print_check"]["targets"][i]["z_min"], output["objects"][i]["mesh_extents"]["min"][2]);
        }
    }
    let files = super::zip::entries(&std::fs::read(s.path("both.3mf")).unwrap());
    let xml = std::str::from_utf8(&files.iter().find(|(n, _)| n == "3D/3dmodel.model").unwrap().1).unwrap();
    assert_eq!(bodies(xml, "object").len(), 1);
    let verts: Vec<_> = tags(xml, "vertex").iter().map(|v| ["x", "y", "z"].map(|k| v[k].parse::<f64>().unwrap())).collect();
    let triangles = tags(xml, "triangle");
    let items = tags(xml, "item");
    assert_eq!(items.len(), 2);
    for (i, item) in items.iter().enumerate() {
        let object = &tmf["objects"][i];
        assert_eq!(object["target"], item["partnumber"]);
        let t: Vec<f64> = item["transform"].split_whitespace().map(|x| x.parse().unwrap()).collect();
        let points = triangles.iter().flat_map(|tri| ["v1", "v2", "v3"].map(|k| verts[tri[k].parse::<usize>().unwrap()]));
        let placed = points.map(|[x, y, z]| std::array::from_fn(|j| x * t[j] + y * t[j + 3] + z * t[j + 6] + t[j + 9]));
        assert_eq!(object["mesh_extents"], extents(placed), "{}", object["target"]);
    }
}

#[test]
fn print_extents_are_null_without_triangles() {
    let s = Scratch::new("empty-extents");
    let model = s.model("touch.ink", r#"(import "std") (body face (shape (max (box 4 4 2) (move (box 4 4 2) 0 0 2))))"#);
    let d = ink(["mesh", &model, "--res", "0.5", "--out", &s.path("face.stl"), "--print-check"]);
    assert_eq!(d["print_check"]["targets"][0]["status"], "unchecked");
    let object = &d["objects"][0];
    assert!(object["triangles"] == 0 && object.get("mesh_extents") == Some(&Value::Null), "{d}");
}

#[test]
fn accuracy_0_meshes_uniformly() {
    let s = Scratch::new("stl-uniform");
    let stl = s.path("sphere.stl");
    let d = ink(["mesh", &sphere(), "--res", "1", "--accuracy", "0", "--out", &stl]);
    let o = &d["objects"][0];
    assert!(o["triangles"] == o["uniform_triangles"] && f(&o["deviation"], "simplification") == 0.0, "{}", pretty(o));
}

#[test]
fn a_deviation_past_the_accuracy_asked_is_warned_of_and_the_answer_claims_no_accuracy() {
    let s = Scratch::new("phone");
    let phone = s.model(
        "phone.ink",
        "(import \"std\")\n(body phone (shape (min (extrude-z (rounded-rect-2d 71.45 149.61 12) 0 8.25)\n\
  (move (extrude-z (rounded-rect-2d 44.42 45.74 9) -2.05 0.05) 12.71 51.13 0))))\n",
    );
    let d = ink(["mesh", &phone, "--res", "0.6", "--accuracy", "0.02", "--out", &s.path("phone.stl")]);
    let o = &d["objects"][0];
    let w: Vec<&str> = d["warnings"].as_array().map_or(vec![], |w| w.iter().filter_map(Value::as_str).filter(|x| x.contains("more than --accuracy 0.02")).collect());
    assert!(
        o.get("accuracy").is_none() && f(&o["deviation"], "max") > 0.1 && f(&o["deviation"], "simplified_within") == 0.02 && w.len() == 1 && w[0].contains("bounds only"),
        "{}",
        pretty(&d)
    );
}

/// How far a mesh lies from its shape is kept with it, for the next export. Whatever changes the shape, the mesh or where
/// it is placed is measured for itself: each answer from one shared cache, first and found again, is the one no cache gives.
#[test]
fn a_kept_deviation_is_only_ever_of_its_own_shape_mesh_and_placement() {
    let s = Scratch::new("kept-deviation");
    let part = |r: &str, at: &str| {
        format!(
            "(import \"std\")\n(param w 14)\n(body b (shape (subtract (box w 10 6) (cylinder-z {r} 20) (rotate-x (cylinder-z 1 20) 65))))\n(assembly root (instance i b (at {at})))\n"
        )
    };
    let here = "(move 0 0 0)";
    let base = ["--res", "0.7"];
    let cases: [(&str, String, &[&str]); 10] = [
        ("as it is", part("3", here), &base),
        ("a hair wider bore", part("3.0001", here), &base),
        ("another size", part("3", here), &["--res", "0.7", "--param", "w=14.25"]),
        ("a finer mesh", part("3", here), &["--res", "0.5"]),
        ("a tighter tolerance", part("3", here), &["--res", "0.7", "--accuracy", "0.004"]),
        ("a looser tolerance", part("3", here), &["--res", "0.7", "--accuracy", "0.09"]),
        ("no simplifying", part("3", here), &["--res", "0.7", "--accuracy", "0"]),
        ("moved far", part("3", "(move 5000 0 0)"), &base),
        ("turned", part("3", "(rot-z 31) (move 40 0 0)"), &base),
        ("mirrored", part("3", "(mirror-x) (move 40 0 0)"), &base),
    ];
    let (cache, log) = (s.path("cache"), s.path("progress"));
    let mut seen = Vec::new();
    for round in ["first", "again"] {
        for (what, src, options) in &cases {
            let model = s.model("part.ink", src);
            for file in ["part.stl", "part.3mf"] {
                let out = s.path(file);
                let ask = || {
                    s.ink(["mesh", &model, "--out", &out].into_iter().chain(options.iter().copied()))
                        .env_remove("INK_NO_CACHE")
                        .env("INK_CACHE_DIR", &cache)
                        .env("INK_PROGRESS", &log)
                };
                _ = std::fs::remove_file(&log);
                let (kept, bytes) = (ask().ok(), std::fs::read(&out).unwrap());
                let found = std::fs::read_to_string(&log).unwrap().contains(r#""status":"cached""#);
                assert!(found || round == "first", "{what}, {file}: its mesh is found the second time");
                let (fresh, measured) = (ask().env("INK_NO_CACHE", "1").ok(), std::fs::read(&out).unwrap());
                let (kept, fresh) = (&kept["objects"][0], &fresh["objects"][0]);
                assert!(fresh["deviation"]["max"].is_number(), "{what}: {}", pretty(fresh));
                assert_eq!(kept, fresh, "{what}, {file}, {round}");
                assert!(bytes == measured, "{what}, {file}, {round}: the file differs");
                if file == "part.stl" && round == "first" {
                    seen.push((*what, fresh["deviation"].clone()));
                }
            }
        }
    }
    // Were two of these the same, one read back for the other would go unseen here.
    for (i, (a, x)) in seen.iter().enumerate() {
        for (b, y) in &seen[..i] {
            assert_ne!(x, y, "{a} and {b} are told apart");
        }
    }
}

/// `ink print-check` makes the same mesh and measures nothing of it: an export that finds that mesh measures it.
#[test]
fn a_mesh_kept_without_its_deviation_is_measured_when_exported() {
    let s = Scratch::new("unmeasured-mesh");
    let model = s.model("part.ink", "(import \"std\")\n(body b (shape (subtract (box 14 10 6) (cylinder-z 3 20))))\n");
    let (cache, log, out) = (s.path("cache"), s.path("progress"), s.path("part.stl"));
    let kept = |args: &[&str]| s.ink(args).env_remove("INK_NO_CACHE").env("INK_CACHE_DIR", &cache).env("INK_PROGRESS", &log);
    kept(&["print-check", &model, "--res", "0.7"]).run();
    std::fs::remove_file(&log).unwrap();
    let export = ["mesh", &model, "--res", "0.7", "--out", &out];
    let fresh = s.ink(export).env("INK_NO_CACHE", "1").ok()["objects"][0].clone();
    for _ in 0..2 {
        assert_eq!(kept(&export).ok()["objects"][0], fresh);
    }
    let log = std::fs::read_to_string(&log).unwrap();
    assert!(log.matches(r#""status":"cached""#).count() == 2 && !log.contains(r#""status":"made""#), "both exports find print-check's mesh: {log}");
}

#[test]
fn a_smooth_union_is_meshed_whole() {
    let s = Scratch::new("smooth-union");
    let coin = s.model("coin.ink", "(import \"std\")\n(body coin (shape (extrude-z (smooth-union (circle-2d 20) (move (circle-2d 6) 0 22 0) 3) 0 3)))\n");
    let d = ink(["mesh", &coin, "--out", &s.path("coin.stl")]);
    let quiet = d.get("warnings").is_none_or(|w| w.as_array().is_some_and(Vec::is_empty));
    assert!(d["objects"][0]["unresolved"]["cells"] == 0 && quiet, "{}", pretty(&d));
}

#[test]
fn a_smooth_union_is_its_polynomial_with_its_slopes() {
    let s = Scratch::new("smooth-union-slopes");
    let m = s.model(
        "both.ink",
        "(import \"std\")\n(param k 1)\n(fn switched (a b k)\n  (let ((h (clamp (+ 0.5 (/ (* 0.5 (- b a)) k)) 0 1)) (m (min a b)))\n\
         (select (- (abs (- a b)) k) (min m (max (- m (* 0.25 k)) (- (mix b a h) (* k h (- 1 h))))) m)))\n\
         (def a (- (len3 x y z) 2))\n(def b (* (+ 1 (* 0.1 (/ t 1s))) (- (len3 (- x 2.5) y z) 1)))\n\
         (body new (shape (min (smooth-union x y k) (move (smooth-union a b (* 0.7 k)) 0 0 10))))\n\
         (body old (shape (min (switched x y k) (move (switched a b (* 0.7 k)) 0 0 10))))\n",
    );
    let mut seed = 7u64;
    let mut r = |lo: f64, hi: f64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        lo + (hi - lo) * (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut pts = vec![json!([1, 0, 0]), json!([0, 1, 0]), json!([0, 0, 0]), json!([0.5, 0.5, 0]), json!([-1, 0, 0])];
    pts.extend((0..400).map(|_| json!([r(-3.0, 5.0), r(-3.0, 3.0), r(-2.0, 12.0)])));
    let pts = Value::Array(pts).to_string();
    let rows =
        |t: &str| ink(["eval", &m, "--target", t, "--points", &pts, "--t", "0.5", "--keys", "value,grad,d_dt,d_dparams", "--all-params"])["targets"][0]["results"]["rows"].clone();
    let (new, old) = (rows("new"), rows("old"));
    let leaves = |v: &Value| v.as_array().unwrap().iter().flat_map(|c| c.as_array().cloned().unwrap_or_else(|| vec![c.clone()])).map(|x| num(&x)).collect::<Vec<f64>>();
    for (i, (a, b)) in new.as_array().unwrap().iter().zip(old.as_array().unwrap()).enumerate() {
        let (a, b) = (leaves(a), leaves(b));
        assert!(a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-12), "point {i}: {a:?} vs {b:?}");
        let g = (a[1] * a[1] + a[2] * a[2] + a[3] * a[3]).sqrt();
        assert!(g <= 1.05 + 1e-12, "point {i}: |grad| {g}");
    }
}

#[test]
fn mesh_warns_of_an_empty_target_it_leaves_out() {
    let s = Scratch::new("mixed-empty");
    let mixed =
        s.model("mixed-empty.ink", "(import \"std\") (body ball (shape (sphere 1))) (body absent (shape 1))\n(assembly root (instance ball ball) (instance absent absent))\n");
    let d = ink(["mesh", &mixed, "--res", "0.5", "--out", &s.path("mixed.stl")]);
    let warned = d["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().unwrap().contains("root/absent: empty target")));
    assert!(d["objects"].as_array().unwrap().len() == 1 && warned, "{}", pretty(&d));
}

fn tags<'a>(xml: &'a str, name: &str) -> Vec<HashMap<&'a str, &'a str>> {
    let open = format!("<{name}");
    let mut out = vec![];
    let mut rest = xml;
    while let Some(i) = rest.find(&open) {
        rest = &rest[i + open.len()..];
        if !rest.starts_with([' ', '>', '/']) {
            continue;
        }
        let end = rest.find('>').unwrap();
        let mut attrs = HashMap::new();
        let mut a = &rest[..end];
        while let Some(eq) = a.find("=\"") {
            let key = a[..eq].trim();
            let close = a[eq + 2..].find('"').unwrap();
            attrs.insert(key, &a[eq + 2..eq + 2 + close]);
            a = &a[eq + 3 + close..];
        }
        out.push(attrs);
        rest = &rest[end..];
    }
    out
}

fn bodies<'a>(xml: &'a str, name: &str) -> Vec<(&'a str, &'a str)> {
    let (open, close) = (format!("<{name} "), format!("</{name}>"));
    let mut out = vec![];
    let mut rest = xml;
    while let Some(i) = rest.find(&open) {
        let tag_end = i + rest[i..].find('>').unwrap();
        let end = tag_end + rest[tag_end..].find(&close).unwrap();
        out.push((&rest[i..=tag_end], &rest[tag_end + 1..end]));
        rest = &rest[end..];
    }
    out
}

#[test]
fn a_3mf_has_a_mesh_per_distinct_body_and_an_item_per_instance() {
    let s = Scratch::new("3mf");
    let tmf = s.path("shelf.3mf");
    let d = ink(["mesh", &shelf(), "--res", "1", "--accuracy", "0", "--out", &tmf]);
    let files = super::zip::entries(&std::fs::read(&tmf).unwrap());
    let mut names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    names.sort();
    assert_eq!(names, ["3D/3dmodel.model", "[Content_Types].xml", "_rels/.rels"], "3MF parts");
    let model = std::str::from_utf8(&files.iter().find(|(n, _)| n == "3D/3dmodel.model").unwrap().1).unwrap();
    let objects = bodies(model, "object");
    let items = tags(model, "item");
    assert!(
        objects.len() as u64 == d["distinct_meshes"].as_u64().unwrap() && items.len() as u64 == d["instances"].as_u64().unwrap() && items.len() == 11,
        "objects {}, items {}: {}",
        objects.len(),
        items.len(),
        pretty(&d)
    );
    let groups: HashMap<&str, usize> = bodies(model, "m:colorgroup").iter().map(|(tag, body)| (tags(tag, "m:colorgroup")[0]["id"], tags(body, "m:color").len())).collect();
    for (tag, body) in &objects {
        let pid = tags(tag, "object")[0]["pid"];
        let nv = tags(body, "vertex").len();
        assert_eq!(groups.get(pid), Some(&nv), "object {tag}: a colour per vertex");
        for t in tags(body, "triangle") {
            for k in ["v1", "v2", "v3", "p1", "p2", "p3"] {
                let i: usize = t[k].parse().unwrap();
                assert!(i < nv, "{tag}: {k} = {i} of {nv} vertices");
            }
        }
    }
    let moved = items.iter().filter(|i| i.contains_key("transform")).count();
    assert!(moved >= 8, "instances carry transforms: {moved}");
    let desc = model.split("<metadata name=\"Description\">").nth(1).map(|r| &r[..r.find('<').unwrap()]);
    assert!(desc.is_some_and(|t| t.contains(" res ") && t.contains(" dev ")), "Description metadata: {desc:?}");
    assert!(d["objects"].as_array().unwrap().iter().all(|o| o["watertight"] == true), "{}", pretty(&d["objects"]));
}

fn tracks(g: &Glb) -> HashMap<(u64, String), Value> {
    let a = &g.json["animations"][0];
    a["channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|ch| ((ch["target"]["node"].as_u64().unwrap(), ch["target"]["path"].as_str().unwrap().to_string()), a["samplers"][ch["sampler"].as_u64().unwrap() as usize].clone()))
        .collect()
}

fn acc(v: &Value) -> usize {
    v.as_u64().unwrap() as usize
}

// A viewer's node transforms, in Ink mm before the common Z-up to Y-up root.
fn check_glb_mirrors(src: &str, rotating: bool) {
    use ink::v3::{add, cross, dot, norm, normal, scale, sub};
    let s = Scratch::new("glb-mirrors");
    let path = s.model("tabs.ink", src);
    let out = s.path("tabs.glb");
    let report = ink(["mesh", &path, "--res", "0.2", "--accuracy", "0.02", "--out", &out]);
    assert_eq!(report["watertight"], true);
    let doc = ink::load_file(std::path::Path::new(&path)).unwrap();
    let g = Glb::read(&out);
    let nodes = g.json["nodes"].as_array().unwrap();
    let track = tracks(&g);
    let primitive = |n: &Value| &g.json["meshes"][acc(&n["mesh"])]["primitives"][0];
    let vectors = |p: &Value, attr: &str| g.floats(acc(&p["attributes"][attr])).iter().map(|v| [v[0], v[1], v[2]].map(f64::from)).collect::<Vec<_>>();
    let plain = nodes.iter().find(|n| n["name"] == "root/plain").unwrap();
    let local = vectors(primitive(plain), "POSITION");
    assert!(!local.is_empty());
    for part in &doc.assemblies.last().unwrap().instances {
        let name = format!("root/{}", part.name);
        let i = nodes.iter().position(|n| n["name"] == name).unwrap();
        let node = &nodes[i];
        let tr = track.get(&(i as u64, "translation".into())).unwrap_or_else(|| panic!("{name} lost its translation"));
        let times = g.floats(acc(&tr["input"]));
        let translations = g.floats(acc(&tr["output"]));
        let rotations = if rotating {
            let rot = &track[&(i as u64, "rotation".into())];
            assert_eq!(rot["input"], tr["input"]);
            g.floats(acc(&rot["output"]))
        } else {
            let q = node["rotation"].as_array().unwrap().iter().map(|v| num(v) as f32).collect::<Vec<_>>();
            assert_eq!(q, [0., 0., 0., 1.]);
            vec![q; times.len()]
        };
        assert!(node["scale"].is_null() && node["matrix"].is_null());
        let p = primitive(node);
        let positions = vectors(p, "POSITION");
        let normals = vectors(p, "NORMAL");
        assert_eq!(positions.len(), local.len());
        // Weld coincident vertices split for shading before counting edges.
        let mut weld = HashMap::new();
        let mut tris = Vec::new();
        let mut volume = 0.;
        for t in g.indices(acc(&p["indices"])).as_chunks::<3>().0 {
            let ids = [t[0], t[1], t[2]].map(|j| j as usize);
            let xyz = ids.map(|j| positions[j]);
            let face = normal(xyz);
            volume += dot(xyz[0], face) / 6.;
            assert!(ids.iter().all(|&j| dot(face, normals[j]) > 0.), "{name} has an inverted normal");
            tris.push(xyz.map(|v| {
                let next = weld.len() as u32;
                *weld.entry(v.map(f64::to_bits)).or_insert(next)
            }));
        }
        assert_eq!(ink::mesh::edge_counts(&tris), (0, 0));
        assert!(volume > 0., "{name} signed volume {volume}");
        // Proper rotations preserve the above winding and edge incidence at every key.
        for t in [0., 0.5, 1.] {
            assert!(times.iter().any(|v| v[0] == t));
        }
        for (k, time) in times.iter().enumerate() {
            let t = f64::from(time[0]);
            if !rotating && ![0., 0.5, 1.].contains(&t) {
                continue;
            }
            let ctx = doc.ctx(&[], t).unwrap();
            let eval = |id| doc.scalar(id, &ctx);
            let native = ink::rigid::Rigid { r: part.at.r.map(|row| row.map(eval)), t: part.at.t.map(eval) };
            assert_eq!(node["mesh"] == plain["mesh"], native.det() > 0.);
            let translation = std::array::from_fn(|j| f64::from(translations[k][j]));
            if !rotating {
                assert_eq!(translation[1], 40. * t);
            }
            let q = &rotations[k];
            let axis = [q[0], q[1], q[2]].map(f64::from);
            let w = f64::from(q[3]);
            let len2 = dot(axis, axis) + w * w;
            assert!((len2 - 1.).abs() < 1e-6);
            for (&v, &original) in positions.iter().zip(&local) {
                let turned = add(v, scale(cross(axis, add(cross(axis, v), scale(v, w))), 2. / len2));
                let error = norm(sub(add(turned, translation), native.apply(original)));
                assert!(error < 1e-6, "{name} at {t}s: {error} mm");
            }
        }
    }
    assert_eq!(g.json["meshes"].as_array().unwrap().len(), 2);
}

#[test]
fn glb_two_tabs_share_a_body_and_both_travel_40_mm() {
    check_glb_mirrors(
        r#"(import "std")
        (t-span 0 1s)
        (body tab (shape (box-bounds 0 8 -2 2 0 3)))
        (assembly root
          (instance plain tab (at (move 5 0 0)) (slide y (* 40mm (/ t 1s))))
          (instance reflected tab (at (mirror-x) (move -5 0 0)) (slide y (* 40mm (/ t 1s)))))"#,
        false,
    );
}

#[test]
fn glb_turns_before_after_and_between_mirrors_match_native_placements() {
    check_glb_mirrors(
        r#"(import "std")
        (t-span 0 1s)
        (def u (/ t 1s))
        (def angle (* 210deg u))
        (body tab (shape (box-bounds 0 2 -1 1 0 1)))
        (assembly root
          (instance plain tab (at (rot-z angle) (move 0 0 u)))
          (instance before tab (at (mirror-x) (rot-z angle) (move 4 0 u)))
          (instance after tab (at (rot-z angle) (mirror-x) (move -4 0 u)))
          (instance twice tab (at (mirror-x) (rot-z angle) (mirror-x) (move 0 4 u))))"#,
        true,
    );
}

#[test]
fn a_glb_moves_each_instance_over_the_span_and_is_made_again_from_the_cache() {
    let s = Scratch::new("glb-motion");
    let glb = s.path("slider-crank.glb");
    let crank = root("benchmarks/10-slider-crank.ink");
    let d = ink(["mesh", &crank, "--res", "1", "--out", &glb]);
    let data = std::fs::read(&glb).unwrap();
    let u = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
    assert!(&data[..4] == b"glTF" && u(4) == 2 && u(8) as usize == data.len() && &data[16..20] == b"JSON", "GLB header {:?}", &data[..20]);
    let g = Glb::read(&glb);
    let nodes = g.json["nodes"].as_array().unwrap();
    let top = nodes.iter().find(|n| n["name"] == "ink").unwrap();
    let parts: HashMap<&str, u64> = top["children"].as_array().unwrap().iter().map(|k| (nodes[acc(k)]["name"].as_str().unwrap(), k.as_u64().unwrap())).collect();
    let mut names: Vec<_> = parts.keys().copied().collect();
    names.sort();
    let meshes = g.json["meshes"].as_array().unwrap();
    assert!(names == ["root/crank", "root/frame", "root/rod", "root/slider"] && meshes.len() == 4, "a node per instance, a mesh per body: {names:?}, {} meshes", meshes.len());
    for m in meshes {
        for pr in m["primitives"].as_array().unwrap() {
            let nv = g.json["accessors"][acc(&pr["attributes"]["POSITION"])]["count"].as_u64().unwrap() as u32;
            let ix = g.indices(acc(&pr["indices"]));
            assert!(ix.len().is_multiple_of(3) && ix.iter().all(|&i| i < nv), "{}: indices in range", m["name"]);
        }
    }
    let track = tracks(&g);
    let slider = &track[&(parts["root/slider"], "translation".to_string())];
    let times: Vec<f32> = g.floats(acc(&slider["input"])).iter().map(|t| t[0]).collect();
    let at = |t: f32| (0..times.len()).min_by(|&a, &b| (times[a] - t).abs().total_cmp(&(times[b] - t).abs())).unwrap();
    let slide = g.floats(acc(&slider["output"]));
    assert!((slide[at(0.0)][0] - 90.0).abs() < 1e-3 && (slide[at(0.5)][0] - 50.0).abs() < 1e-3, "slider at 0 and 0.5: {:?} {:?}", slide[at(0.0)], slide[at(0.5)]);
    let q = &g.floats(acc(&track[&(parts["root/crank"], "rotation".to_string())]["output"]))[at(0.25)];
    let h = 0.5f32.sqrt();
    assert!((q[2].abs() - h).abs() < 1e-3 && (q[3].abs() - h).abs() < 1e-3, "crank a quarter turn about z at 0.25: {q:?}");
    assert!(!track.contains_key(&(parts["root/frame"], "translation".to_string())), "the frame does not move");
    if !no_cache() {
        let again = s.path("again.glb");
        let d2 = ink(["mesh", &crank, "--res", "1", "--out", &again]);
        assert!(d2["meshes_made"] == 0 && std::fs::read(&again).unwrap() == data, "every mesh from the cache, the same file: {}", pretty(&d2));
    }
    assert!(d["objects"].as_array().unwrap().iter().all(|o| o.get("mesh_extents").is_none()));
}

#[test]
fn a_finish_varying_over_a_body_is_a_few_primitives_not_one_per_value() {
    let s = Scratch::new("glb-rough");
    let rough = s.model("rough.ink", "(import \"std\")\n(body ball (shape (sphere 10)) (attr roughness (/ (+ x 10) 20)))\n(assembly root (instance b ball))\n");
    let glb = s.path("rough.glb");
    ink(["mesh", &rough, "--out", &glb]);
    let g = Glb::read(&glb);
    let prims: usize = g.json["meshes"].as_array().unwrap().iter().map(|m| m["primitives"].as_array().unwrap().len()).sum();
    assert!((2..=17).contains(&prims), "roughness 0 to 1 over a ball is at most 17 primitives (to 1/16): {prims}");
}

#[test]
fn a_clear_body_is_a_transmission_material_and_an_opaque_one_has_no_extension() {
    let s = Scratch::new("glb-clear");
    let glb = |name: &str, attr: &str| {
        let m = s.model(&format!("{name}.ink"), &format!("(import \"std\")\n(body box (shape (box 10 10 10)) {attr})\n(assembly root (instance b box))\n"));
        let out = s.path(&format!("{name}.glb"));
        ink(["mesh", &m, "--res", "1", "--out", &out]);
        Glb::read(&out).json
    };
    let tr = |j: &Value| -> Vec<f64> {
        j["materials"].as_array().unwrap().iter().map(|m| m["extensions"]["KHR_materials_transmission"]["transmissionFactor"].as_f64().unwrap_or(0.0)).collect()
    };
    let opaque = glb("opaque", "");
    assert!(opaque.get("extensionsUsed").is_none() && tr(&opaque) == [0.0], "opaque: no extension: {}", opaque["materials"]);
    let clear = glb("clear", "(attr transmission 0.8)");
    assert!(clear["extensionsUsed"] == serde_json::json!(["KHR_materials_transmission"]) && tr(&clear) == [0.8125], "clear: {} {}", clear["extensionsUsed"], clear["materials"]);
    let half = glb("half", "(attr transmission (select x 0 0.8))");
    let mut t = tr(&half);
    t.sort_by(f64::total_cmp);
    assert!(t == [0.0, 0.8125] && half["meshes"][0]["primitives"].as_array().unwrap().len() == 2, "half clear: {}", half["materials"]);
}

#[test]
fn max_res_meshes_each_part_no_coarser_and_a_small_one_at_its_own_finer_res() {
    let s = Scratch::new("glb-max-res");
    let sizes = s.model("sizes.ink", "(import \"std\")\n(body big (shape (min (box 200 200 20) (move (box 0.3 50 10) 0 0 15))))\n(body small (shape (move (sphere 2) 0 0 30)))\n(assembly root (instance a big) (instance b small))\n");
    let d = ink(["mesh", &sizes, "--out", &s.path("sizes.glb"), "--max-res", "1"]);
    let r: HashMap<&str, f64> = d["objects"].as_array().unwrap().iter().map(|o| (o["target"].as_str().unwrap(), f(o, "res"))).collect();
    assert!(r["root/a"] == 1.0 && r["root/b"] < 0.1, "{r:?}");
}

fn on_ladder(r: f64) -> bool {
    let l = 4.0 * r.log2();
    (l - l.round()).abs() < 1e-6
}

#[test]
fn a_thin_sheet_far_from_a_speck_is_drawn_at_a_res_on_the_ladder() {
    let s = Scratch::new("glb-sheet");
    for dz in ["0.3", "0.6", "1.1"] {
        let sheet = s.model(&format!("sheet{dz}.ink"), &format!("(import \"std\")\n(body s (shape (min (move (box 40 30 0.5) 0 0 {dz}) (move (sphere 1) 300 300 300))))\n"));
        let d = ink(["mesh", &sheet, "--out", &s.path("sheet.glb")]);
        let o = &d["objects"][0];
        assert!(f(o, "mesh_area") > 2400.0 && on_ladder(f(o, "res")), "{dz} mm up: {}", pretty(o));
    }
}

#[test]
fn a_face_of_no_thickness_or_a_gap_that_thins_to_nothing_is_not_drawn_finer() {
    let s = Scratch::new("glb-shell");
    let shell = s.model("shell.ink", "(import \"std\")\n(def ghost (move (box 10 10 10) 30 0 0))\n(body b (shape (min (box 20 20 20) (subtract ghost ghost))))\n");
    let d = s.ink(["mesh", &shell, "--out", &s.path("shell.glb")]).env("XDG_CACHE_HOME", s.path("cache")).ok();
    assert!(d["meshes_made"] == 1 && on_ladder(f(&d["objects"][0], "res")), "{}", pretty(&d));
    let cup = s.model("cup.ink", "(import \"std\")\n(body cup (shape (min (subtract (box 10 10 6) (move (sphere 2.1) 0 0 0.1)) (sphere 2))))\n");
    let d = ink(["mesh", &cup, "--out", &s.path("cup.glb")]);
    let o = &d["objects"][0];
    assert!(f(o, "res") > 0.07 && f(&o["unresolved"], "cells") > 0.0, "kept at its own res, its unresolved cells said: {}", pretty(o));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the mesher's bricks or budget")]
fn a_toothed_belt_looped_round_a_large_box_is_drawn_whole() {
    let s = Scratch::new("glb-belt");
    let belt = s.model(
        "belt.ink",
        "(import \"std\")\n(def back (subtract (cylinder-z 150 6) (cylinder-z 149.37 7)))\n\
         (body belt (shape (min back (repeat-polar (move (box 0.75 1.2 6) 148.995 0 0) 471))))\n\
         (body block (shape (box 400 400 20)))\n(assembly root (instance a belt (at (move 0 0 30))) (instance b block))\n",
    );
    let d = ink(["mesh", &belt, "--out", &s.path("belt.glb")]);
    let o = d["objects"].as_array().unwrap().iter().find(|o| o["target"] == "root/a").unwrap();
    assert!(o["shells"] == 1, "{}", pretty(o));
}

#[test]
fn a_film_thinner_than_the_budget_affords_is_reported_and_its_glb_stays_within_the_budget() {
    let s = Scratch::new("glb-film");
    let film = s.model("film.ink", "(import \"std\")\n(body b (shape (min (box 30 30 30) (move (box 40 40 0.02) 0 0 40))))\n");
    let d = ink(["mesh", &film, "--out", &s.path("film.glb")]);
    let o = &d["objects"][0];
    let u = &o["unresolved"];
    let warned = d["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("could not rule out material"));
    assert!(f(o, "uniform_triangles") < 4.6e6 && f(u, "undecided_at_least") > 0.0 && warned, "{}", pretty(&d));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to how ink mesh sizes its grid and search to the budget")]
fn a_res_finer_than_the_budget_pays_for_is_refused_and_reported() {
    let s = Scratch::new("glb-refused");
    let m = s.model("loose.ink", "(import \"std\")\n(body b (shape (min (sphere 0.1) (max (box 1 1 1) (+ 0.000001 (- (* 2 x) (+ x x)))))))\n");
    let d = ink(["mesh", &m, "--res", "0.0001", "--out", &s.path("loose.glb")]);
    let u = &d["objects"][0]["unresolved"];
    assert!(f(u, "refused") == 0.0001 && f(&d["objects"][0], "res") > 0.001 && !u["regions"].as_array().unwrap().is_empty(), "{}", pretty(&d["objects"][0]));
}

#[test]
fn a_parts_mesh_made_in_one_model_is_found_in_another_and_progress_says_so() {
    let s = Scratch::new("glb-progress");
    s.model("ring.ink", "(import \"std\")\n(def band (subtract (cylinder-z 8 4) (cylinder-z 6 5)))\n(body ring (shape (min band (tag spoke (box 14 1 2)))))\n");
    let one = s.model("one.ink", "(import \"ring.ink\" as r)\n(assembly root (instance a r.ring))\n");
    let two = s.model(
        "two.ink",
        "(import \"std\")\n(body own (shape (tag lump (sphere 3))))\n(import \"ring.ink\" as r)\n(assembly root (instance o own (at (move 20 0 0))) (instance a r.ring))\n",
    );
    let cache = s.path("cache");
    let mut lines = vec![];
    for m in [&one, &two] {
        let progress = format!("{m}.progress");
        s.ink(["mesh", m, "--out", &m.replace(".ink", ".glb")]).env("INK_PROGRESS", &progress).env("XDG_CACHE_HOME", &cache).ok();
        lines.push(std::fs::read_to_string(&progress).unwrap().lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).collect::<Vec<_>>());
    }
    let done: HashMap<String, String> =
        lines[1].iter().filter_map(|l| Some((l["done"].as_str()?.split(" at res ").next().unwrap().to_string(), l["status"].as_str().unwrap_or("").to_string()))).collect();
    let total = lines[1].iter().any(|l| l["of"] == "meshes" && l["total"] == 2);
    let mut parts: Vec<&str> = done.keys().map(String::as_str).collect();
    parts.sort();
    assert!(total && parts == ["own", "r.ring"], "how many meshes, then each as it is made or found (INK_PROGRESS): {:?}", lines[1]);
    if !no_cache() {
        assert!(done["r.ring"] == "cached", "the ring's view mesh, made in one.ink, is found in two.ink, which numbers its names otherwise: {done:?}");
    }
}

#[test]
fn a_body_built_with_arguments_says_which_it_is_an_instance_of() {
    let s = Scratch::new("glb-rods");
    let rods = s.model("rods.ink", "(import \"std\")\n(body (rod (h 10)) (shape (box 2 2 h)))\n(assembly root (instance a rod) (instance b (rod 20) (at (move 5 0 0))))\n");
    let glb = s.path("rods.glb");
    ink(["mesh", &rods, "--out", &glb]);
    let g = Glb::read(&glb);
    let ex: HashMap<&str, &Value> =
        g.json["nodes"].as_array().unwrap().iter().filter_map(|n| Some((n["name"].as_str().filter(|s| s.starts_with("root/"))?, &n["extras"]))).collect();
    assert!(ex["root/a"].get("of").is_none() && ex["root/b"]["of"] == "rod" && ex["root/b"]["body"] != ex["root/a"]["body"], "{ex:?}");
}

#[test]
fn a_chain_on_a_path_is_a_node_per_link_moving_smoothly_round_its_sprockets() {
    let s = Scratch::new("glb-chain");
    let glb = s.path("chain.glb");
    ink(["mesh", &fixture("chain.ink"), "--res", "0.5", "--out", &glb]);
    let g = Glb::read(&glb);
    let nodes = g.json["nodes"].as_array().unwrap();
    let links: Vec<u64> = (0..nodes.len() as u64).filter(|&k| nodes[k as usize]["name"].as_str().is_some_and(|n| n.starts_with("root/link-"))).collect();
    let nmesh = g.json["meshes"].as_array().unwrap().len();
    assert!(links.len() == 32 && nmesh == 3, "a node per link: {} links, {nmesh} meshes", links.len());
    let track = tracks(&g);
    let dist = |a: &[f32], b: &[f32]| (0..3).map(|i| ((a[i] - b[i]) as f64).powi(2)).sum::<f64>().sqrt();
    let mut step = 0.0f64;
    for &k in &links {
        let out = g.floats(acc(&track[&(k, "translation".to_string())]["output"]));
        step = out.windows(2).map(|w| dist(&w[0], &w[1])).fold(step, f64::max);
    }
    assert!(step < 0.7, "every link moves at most 20 mm/s / 30 between samples: {step}");
    let l0 = nodes.iter().position(|n| n["name"] == "root/link-0").unwrap() as u64;
    let tr = &track[&(l0, "translation".to_string())];
    let times: Vec<f32> = g.floats(acc(&tr["input"])).iter().map(|t| t[0]).collect();
    let i = (0..times.len()).min_by(|&a, &b| (times[a] - 1.0).abs().total_cmp(&(times[b] - 1.0).abs())).unwrap();
    let p0 = &g.floats(acc(&tr["output"]))[i];
    let (rp, rho) = (6.35 / 2.0 / (PI / 16.0).sin(), 16.0 * 6.35 / (2.0 * PI));
    let a = PI / 2.0 + 20.0 / rho;
    let off = ((p0[0] as f64 - rp * a.cos()).powi(2) + (p0[1] as f64 - rp * a.sin()).powi(2)).sqrt();
    assert!(off < 1e-3, "link 0 20 mm round sprocket A at t 1: {p0:?}, {off} off");
}

#[test]
fn the_window_cannot_cut_off_a_twisted_part_in_an_export() {
    let s = Scratch::new("window-export");
    // `part` crosses the window's face and is proven whole past it. `runaway`'s angle overflows above
    // z = 1.8, where sin and cos read 0 and the box's axis fills the plane: it has no bound to prove.
    let model = s.model(
        "edge.ink",
        r#"(import "std")
        (body part (shape (move (twist-z (box 20 20 40) 2) 495 0 0)))
        (body runaway (shape (move (twist-z (box 20 20 40) (* 1e100 1e100 1e100 1e8)) 495 0 0)))"#,
    );
    assert!(value_at(&model, "part", &json!([505, 0, 15]), &[]) < 0.0);
    assert!(value_at(&model, "runaway", &json!([5000, 700, 15]), &[]) < 0.0);
    for (cmd, ext) in [("mesh", "stl"), ("mesh", "3mf"), ("mesh", "glb"), ("render", "png"), ("slice", "dxf")] {
        let out = s.path(&format!("edge.{ext}"));
        s.ink([cmd, &model, "--target", "part", "--res", "1", "--out", &out]).ok();
        assert!(std::path::Path::new(&out).exists(), "{cmd} {ext}");
        let out = s.path(&format!("runaway.{ext}"));
        let d = s.ink([cmd, &model, "--target", "runaway", "--res", "1", "--out", &out]).err();
        let why = d["error"]["message"].as_str().unwrap();
        assert!(why.contains("runaway") && why.contains("not proven bounded") && why.contains("window"), "{d}");
        assert!(!std::path::Path::new(&out).exists());
    }
    let (triangles, bad_edges, volume) = stl_edges(&s.path("edge.stl"));
    assert!(triangles > 0 && bad_edges == 0 && (volume - 16000.0).abs() < 160.0, "{triangles}, {bad_edges}, {volume}");
}

#[test]
fn an_export_cannot_drop_an_instance_missing_from_the_window() {
    let s = Scratch::new("window-instances");
    let model = s.model(
        "outside.ink",
        r#"(import "std")
        (body ball (shape (sphere 10)))
        (body far (shape (- 1000 x)))
        (assembly root (instance good ball) (instance outside far))"#,
    );
    for (cmd, name, options) in [("mesh", "mixed.glb", &[][..]), ("render", "cut.png", &["--cut", "x=0"][..])] {
        let out = s.path(name);
        std::fs::write(&out, b"previous export").unwrap();
        let mut args = vec![cmd, &model, "--res", "2", "--out", &out];
        args.extend(options);
        let d = s.ink(args).err();
        let why = d["error"]["message"].as_str().unwrap();
        assert!(why.contains("root/outside") && why.contains("not proven bounded"), "{d}");
        assert_eq!(std::fs::read(out).unwrap(), b"previous export");
    }
}

#[test]
fn a_twisted_box_exports_whole_at_the_origin_and_after_a_move() {
    let s = Scratch::new("twist-export");
    for x in [0, 100] {
        let model = s.model("twist.ink", &format!(r#"(import "std") (body part (shape (move (twist-z (box 20 20 40) 2) {x} 0 0)))"#));
        let out = s.path("part.stl");
        s.ink(["mesh", &model, "--res", "1", "--out", &out]).ok();
        let (triangles, bad_edges, volume) = stl_edges(&out);
        assert!(triangles > 0 && bad_edges == 0 && (volume - 16000.0).abs() < 160.0, "{x}: {triangles}, {bad_edges}, {volume}");
    }
}

#[test]
fn a_twisted_sphere_exports_and_counts_cavities_inside_and_across_the_window() {
    let s = Scratch::new("twist-sphere-export");
    let model = s.model(
        "sphere.ink",
        r#"(import "std")
        (body solid (shape (move (twist-z (sphere 300) 1) 100 0 0)))
        (body hollow (shape (move (twist-z (subtract (sphere 300) (sphere 100)) 1) 100 0 0)))
        (body crossing (shape (move (twist-z (sphere 300) 1) 200.001 0 0)))
        (body far (shape (twist-z (sphere 1800) 1)))"#,
    );
    let b = s.ink(["bounds", &model, "--target", "solid"]).ok();
    assert!(b["targets"][0].get("unbounded").is_none(), "{b}");

    let out = s.path("solid.stl");
    s.ink(["mesh", &model, "--target", "solid", "--res", "20", "--out", &out]).ok();
    let (triangles, bad_edges, volume) = stl_edges(&out);
    let expected = 4.0 / 3.0 * std::f64::consts::PI * 300f64.powi(3);
    assert!(triangles > 0 && bad_edges == 0 && (volume - expected).abs() < 0.01 * expected, "{triangles}, {bad_edges}, {volume}");

    let c = s.ink(["components", &model, "--target", "hollow", "--res", "25"]).ok();
    let proof = &c["targets"][0]["proven"]["cavities"];
    assert!(proof["at_least"] == 1 && proof["at_most"] == 1, "{c}");

    // 0.001 mm past the window's face, and a ball 3.6 m across: each is whole.
    let b = s.ink(["bounds", &model, "--target", "crossing"]).ok();
    let (reach, cell) = (b["targets"][0]["max"][0].as_f64().unwrap(), b["targets"][0]["cell"].as_f64().unwrap());
    assert!(b["targets"][0].get("unbounded").is_none() && (500.001..500.001 + 3.0 * cell).contains(&reach), "{b}");
    for (body, res, r) in [("crossing", "20", 300f64), ("far", "100", 1800.0)] {
        let out = s.path(&format!("{body}.stl"));
        s.ink(["mesh", &model, "--target", body, "--res", res, "--out", &out]).ok();
        let (triangles, bad_edges, volume) = stl_edges(&out);
        let expected = 4.0 / 3.0 * std::f64::consts::PI * r.powi(3);
        assert!(triangles > 0 && bad_edges == 0 && (volume - expected).abs() < 0.01 * expected, "{body}: {triangles}, {bad_edges}, {volume}");
    }
}

#[test]
fn mesh_refuses_accuracy_that_underflows_the_search_step() {
    let d = ink_err(["mesh", &sphere(), "--accuracy", "5e-324", "--timeout", "1"]);
    assert!(d["error"]["message"].as_str().is_some_and(|m| m.contains("--accuracy") && m.contains("too small")), "{d}");
}

#[test]
fn mesh_warnings_report_each_shared_defect_once() {
    let s = Scratch::new("mesh-shared");
    let m = s.model(
        "shared.ink",
        r#"(import "std")
        (body g (shape (min (box 10 10 10) (move (box 10 10 10) 10.2 0 0))))
        (body face (shape (max (box 4 4 2) (move (box 4 4 2) 0 0 2))))
        (assembly root (instance nw g) (instance a face) (instance ne g (at (move 30 0 0)))
                       (instance b face (at (move 10 0 0))) (instance sw g (at (move 0 30 0))) (instance se g (at (move 30 30 0))))"#,
    );
    let d = ink(["mesh", &m, "--res", "0.5", "-o", &s.path("shared.stl")]);
    assert_eq!(d["instances"], 6);
    assert_eq!(d["distinct_meshes"], 2);
    let w = d["warnings"].as_array().unwrap();
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(w[0].as_str().unwrap().starts_with("'root/nw' (+ 3 more instances)") && w[0].as_str().unwrap().contains("hold a gap"), "{w:?}");
    assert!(w[1].as_str().unwrap().starts_with("'root/a' (+ 1 more instance)") && w[1].as_str().unwrap().contains("no triangles"), "{w:?}");
}

#[test]
fn mesh_warning_does_not_advise_looping_smaller_res_on_seams_or_sharp_corners() {
    let s = Scratch::new("mesh-warning-advice");

    // Genuine thin gap: at coarse res, warns to use a smaller --res; at finer res, resolves cleanly.
    let gap = s.model("gap.ink", "(import \"std\")\n(body g (shape (min (box 10 10 10) (move (box 10 10 10) 10.2 0 0))))\n");
    let coarse = s.ink(["mesh", &gap, "--res", "0.5", "--out", &s.path("gap_coarse.stl")]).ok();
    assert!(
        coarse["warnings"][0].as_str().is_some_and(|w| w.contains("hold a gap thinner than res") && w.contains("use a smaller --res")),
        "genuine thin gap should advise a smaller --res: {}",
        pretty(&coarse)
    );
    let fine = s.ink(["mesh", &gap, "--res", "0.05", "--out", &s.path("gap_fine.stl")]).ok();
    assert!(fine.get("warnings").is_none() && fine["objects"][0]["unresolved"]["cells"] == 0, "thin gap resolves at finer res: {}", pretty(&fine));

    // Select seam: stays flagged across resolutions, must NOT advise looping with smaller --res.
    let seam = s.model("seam.ink", "(import \"std\")\n(body stepf (shape (select (- (len3 x y z) 10) -1 1)))\n");
    for res in ["1.0", "0.5"] {
        let d = s.ink(["mesh", &seam, "--res", res, "--out", &s.path(&format!("seam_{res}.stl"))]).ok();
        let w = d["warnings"][0].as_str().unwrap_or("");
        assert!(
            d["objects"][0]["unresolved"]["seams_at_least"].as_u64().unwrap_or(0) > 0
                && w.contains("a smaller --res will not clear seam cells")
                && !w.contains("use a smaller --res")
                && !w.contains("a smaller --res searches finer"),
            "seam at res {res}: {}",
            pretty(&d)
        );
    }

    // Sharp concave CSG corner: stays flagged on the drawn surface at both resolutions, must NOT emit looping --res advice.
    let corner = s.model("corner.ink", "(import \"std\")\n(body fin (shape (min (box 20 20 4) (move (box 0.3 10 10) 0 0 5))))\n");
    for res in ["1.0", "0.5"] {
        let d = s.ink(["mesh", &corner, "--res", res, "--out", &s.path(&format!("corner_{res}.stl"))]).ok();
        let w = d["warnings"][0].as_str().unwrap_or("");
        assert!(
            d["objects"][0]["unresolved"]["away"] == 0
                && w.contains("sharp corners and apexes stay flagged at any --res")
                && !w.contains("use a smaller --res")
                && !w.contains("a smaller --res searches finer"),
            "sharp corner at res {res}: {}",
            pretty(&d)
        );
    }
}

#[test]
fn dock_tip_stl_counts_the_edges_of_the_written_triangles() {
    let s = Scratch::new("dock-tip");
    let dock = r#"(import "std")
(param tilt 65)
(param throat 14.6)
(param span 44)
(param gap 22)
(param rise 40)
(def a (deg->rad tilt))
(def c (cos a))
(def s (sin a))
(fn pt (u n r) (vec (- (* u c) (* n s)) (+ rise (* u s) (* n c)) 0 r))
(def outline (polygon (vec
 (vec -20 0 0 0) (vec 74 0 0 0) (pt 90 -6 2) (pt 90 0 1.5)
 (pt 0 0 0) (pt 0 throat 0) (pt 5 throat 1.4)
 (pt 5 (+ throat 4.4) 1.6) (pt -5 (+ throat 4.4) 2)
 (vec -20 32 0 2))))
(def window (polygon (vec
 (pt (/ (+ (- 5 rise) (* 5 c)) s) -5 4) (vec 67 5 0 4) (vec 38 109.4 0 0))))
(def profile (subtract outline window))
(def half-span (/ span 2))
(def half-gap (/ gap 2))
(def cradle (min
 (extrude-x profile (neg half-span) (neg half-gap))
 (extrude-x profile half-gap half-span)
 (move (box (+ gap 4) 12 5) 0 59 2.5)))
(body print (shape (move cradle half-span 20 0)))"#;
    for tip in ["109.4", "109.43"] {
        let model = s.model("dock.ink", &dock.replace("109.4 ", &format!("{tip} ")));
        for res in ["0.2", "0.1"] {
            let path = s.path("dock.stl");
            let d = ink(["mesh", &model, "--res", res, "-o", &path]);
            let (count, bad, _) = stl_edges(&path);
            let tris = ink::grid::read_stl(&std::fs::read(&path).unwrap()).unwrap();
            let collapsed = tris.iter().filter(|[a, b, c]| a == b || a == c || b == c).count();
            assert_eq!((collapsed, bad), (0, 0), "tip {tip}, res {res}");
            assert!(count > 0 && d["objects"][0]["triangles"] == count);
            for r in [&d, &d["objects"][0]] {
                assert!(r["watertight"] == true && r["nonmanifold_edges"] == 0 && r["boundary_edges"] == 0);
            }
        }
    }
}

#[test]
fn coincident_instances_share_edges_only_in_the_combined_stl() {
    let s = Scratch::new("shared-edges");
    let model = s.model("pair.ink", r#"(import "std") (body b (shape (box 2 3 4))) (assembly root (instance a b) (instance b b))"#);
    let path = s.path("pair.stl");
    let d = ink(["mesh", &model, "--res", "0.5", "-o", &path]);
    let (_, bad, _) = stl_edges(&path);
    assert!(bad > 0 && d["nonmanifold_edges"] == bad && d["watertight"] == false);
    assert!(d["objects"].as_array().unwrap().iter().all(|o| o["watertight"] == true));
    let written = std::fs::read(&path).unwrap();
    let e = ink_err(["mesh", &model, "--strict", "--res", "0.5", "-o", &path]);
    // The refusal names a placement and an edge the two share, on the box they both fill.
    let message = e["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("No files written") && message.contains("combined STL is not watertight across placements: 'root/a' shares an edge with another placement at ["),
        "{message}"
    );
    let p = located(message, "'root/a' shares");
    assert!(p[0].abs() <= 1.0 && p[1].abs() <= 1.5 && p[2].abs() <= 2.0 && (p[0].abs() == 1.0 || p[1].abs() == 1.5 || p[2].abs() == 2.0), "{p:?} is on the box: {message}");
    assert!(std::fs::read(&path).unwrap() == written && std::fs::read_dir(&s).unwrap().count() == 2, "the earlier STL is left as it was, with nothing beside it");
}

/// The point a refusal gives after `after` in `message`.
fn located(message: &str, after: &str) -> [f64; 3] {
    let rest = &message[message.find(after).unwrap_or_else(|| panic!("no {after} in {message}"))..];
    let open = rest.find("at [").unwrap_or_else(|| panic!("no place after {after} in {message}")) + 4;
    let p: Vec<f64> = rest[open..open + rest[open..].find(']').unwrap()].split(", ").map(|x| x.parse().unwrap()).collect();
    p.try_into().unwrap()
}

/// Every way of asking for `model` strictly is refused with `check`'s message, replaces no file
/// and leaves nothing beside the model and the file that was there.
fn refused_whole(s: &Scratch, model: &str, res: &str, check: impl Fn(&str)) {
    let (stl, tmf) = (s.path("part.stl"), s.path("part.3mf"));
    let previous = b"existing STL";
    std::fs::write(&stl, previous).unwrap();
    let before = std::fs::read_dir(s).unwrap().count();
    for outputs in [vec!["-o", &stl], vec!["-o", &tmf], vec!["-o", &tmf, "-o", &stl], vec!["-o", &stl, "-o", &tmf]] {
        let d = ink_err(["mesh", model, "--res", res, "--strict"].into_iter().chain(outputs.iter().copied()));
        let message = d["error"]["message"].as_str().unwrap();
        assert!(message.contains("--strict refused") && message.contains("No files written"), "{message}");
        check(message);
        assert_eq!(std::fs::read(&stl).unwrap(), previous, "{outputs:?} replaced the STL");
        assert!(!s.join("part.3mf").exists(), "{outputs:?} wrote a 3MF");
        assert_eq!(std::fs::read_dir(s).unwrap().count(), before, "{outputs:?} left a file behind");
    }
    std::fs::remove_file(&stl).unwrap();
}

#[test]
fn a_strict_refusal_locates_the_loss_on_a_mirrored_instance_and_a_clean_mirror_is_wound_outward() {
    let s = Scratch::new("strict-mirror");
    // A fin 0.3 mm thick from x = 0.2 to 0.5, up to z = 10: left out at res 1.
    let fins = s.model(
        "fins.ink",
        r#"(import "std")
        (body fin (shape (min (box 20 20 4) (move (box 0.3 10 10) 0.35 0 5))))
        (assembly root (instance left fin (at (move 30 0 0))) (instance right fin (at (mirror-x) (move -30 0 0))))"#,
    );
    refused_whole(&s, &fins, "1", |message| {
        for (who, sign) in [("'root/left'", 1.0), ("'root/right'", -1.0)] {
            let p = located(message, who);
            // Where the placement puts the fin: mirrored, it is on the other side of its plate.
            assert!((30.2..=30.5).contains(&(sign * p[0])) && p[1].abs() <= 5.0 && (2.0..=10.0).contains(&p[2]), "{who} at {p:?}: {message}");
        }
        assert!(message.contains("mesh omits material in") && message.contains("across at the thinnest") && message.contains("a smaller --res draws it: --res 0.15"), "{message}");
    });

    let block = s.model("block.ink", "(import \"std\")\n(body b (shape (move (box 4 6 8) 10 0 0)))\n(assembly root (instance a b) (instance m b (at (mirror-x))))\n");
    let (tmf, stl) = (s.path("block.3mf"), s.path("block.stl"));
    let d = ink(["mesh", &block, "--res", "1", "--strict", "-o", &tmf, "-o", &stl]);
    for (i, path) in [&tmf, &stl].into_iter().enumerate() {
        let tris = file_triangles(path);
        let (shells, euler, volume) = solid(path, &tris);
        // A mirrored copy wound inward would take its volume away: the two would sum to nothing.
        assert!(shells == 2 && euler == 4 && (volume - 2.0 * 4.0 * 6.0 * 8.0).abs() < 2.0, "{path}: {shells} shells, volume {volume}");
        for side in [-1.0, 1.0] {
            let half: Vec<_> = tris.iter().filter(|t| t[0][0] * side > 0.0).copied().collect();
            let (_, _, volume) = solid(path, &half);
            assert!((volume - 192.0).abs() < 1.0, "{path}: the copy at x {side} encloses {volume}");
        }
        assert!(d["outputs"][i]["watertight"] == true, "{}", pretty(&d));
    }
}

#[test]
fn a_painted_part_is_closed_at_its_seam_in_a_strict_3mf_and_refused_whole_when_it_loses_material() {
    let s = Scratch::new("strict-paint");
    let paint = "(attr color (select (- z 5.3) (vec 1 0 0) (vec 0 0 1)))";
    let clean = s.model("clean.ink", &format!("(import \"std\")\n(body b (shape (move (box 20 20 10) 0 0 5)) {paint})\n"));
    let (tmf, stl) = (s.path("clean.3mf"), s.path("clean.stl"));
    let d = ink(["mesh", &clean, "--res", "1", "--strict", "-o", &tmf, "-o", &stl]);
    for path in [&tmf, &stl] {
        let (shells, euler, volume) = solid(path, &file_triangles(path));
        assert!(shells == 1 && euler == 2 && (volume - 4000.0).abs() < 1.0, "{path}: {shells} shells, Euler {euler}, volume {volume}");
    }
    // The seam cuts the 3MF's triangles only: it holds both colours and more triangles than the STL.
    let files = super::zip::entries(&std::fs::read(&tmf).unwrap());
    let model = std::str::from_utf8(&files.iter().find(|(n, _)| n == "3D/3dmodel.model").unwrap().1).unwrap();
    let colours: std::collections::HashSet<&str> = tags(model, "m:color").iter().map(|c| c["color"]).collect();
    assert!(colours.contains("#FF0000") && colours.contains("#0000FF"), "{colours:?}");
    assert!(num(&d["outputs"][0]["objects"][0]["triangles"]) > num(&d["outputs"][1]["objects"][0]["triangles"]), "{}", pretty(&d));

    let fin = s.model("fin.ink", &format!("(import \"std\")\n(body fin (shape (min (box 20 20 4) (move (box 0.3 10 10) 0.35 0 5))) {paint})\n"));
    refused_whole(&s, &fin, "1", |message| {
        let p = located(message, "'fin'");
        assert!((0.2..=0.5).contains(&p[0]) && p[1].abs() <= 5.0 && (2.0..=10.0).contains(&p[2]), "{p:?}: {message}");
        assert!(message.contains("'fin': mesh omits material in") && message.contains("0.3"), "{message}");
    });
}

#[test]
fn a_strict_refusal_of_a_tip_that_tapers_to_nothing_says_where_and_does_not_send_one_after_a_finer_mesh() {
    let s = Scratch::new("strict-tip");
    // A cone from 0.3 mm across down to a point at z = 12, on a plate.
    let model = s.model("tip.ink", "(import \"std\")\n(body b (shape (min (box 20 20 4) (cone-z 0.3 0 2 12))))\n");
    refused_whole(&s, &model, "1", |message| {
        let p = located(message, "'b': mesh omits material in");
        assert!(p[0].abs() < 0.5 && p[1].abs() < 0.5 && (10.0..=12.0).contains(&p[2]), "the tip is near [0, 0, 12], not {p:?}: {message}");
        assert!(
            message.contains("across at the thinnest")
                && message.contains("it tapers away there")
                && message.contains("left out at any --res")
                && message.contains("Truncate or thicken it"),
            "{message}"
        );
        assert!(!message.contains("smaller --res"), "a finer mesh finds a taper thinner still: {message}");
    });
    // Without --strict the file is written and the loss is still said.
    let d = ink(["mesh", &model, "--res", "1", "-o", &s.path("tip.3mf")]);
    assert!(d["watertight"] == true && num(&d["objects"][0]["unresolved"]["material"]) > 0.0 && d["warnings"].is_array(), "{}", pretty(&d));
}

/// The placed triangles a reader of a 3MF or binary STL gets, from the file's own text or bytes.
fn file_triangles(path: &str) -> Vec<[[f64; 3]; 3]> {
    let bytes = std::fs::read(path).unwrap();
    if path.ends_with(".stl") {
        return ink::grid::read_stl(&bytes).unwrap();
    }
    let files = super::zip::entries(&bytes);
    let model = std::str::from_utf8(&files.iter().find(|(n, _)| n == "3D/3dmodel.model").unwrap().1).unwrap();
    let objects: HashMap<&str, Vec<[[f64; 3]; 3]>> = bodies(model, "object")
        .into_iter()
        .map(|(tag, body)| {
            let verts: Vec<[f64; 3]> = tags(body, "vertex").iter().map(|v| ["x", "y", "z"].map(|k| v[k].parse().unwrap())).collect();
            (tags(tag, "object")[0]["id"], tags(body, "triangle").iter().map(|t| ["v1", "v2", "v3"].map(|k| verts[t[k].parse::<usize>().unwrap()])).collect())
        })
        .collect();
    let mut out = Vec::new();
    for item in tags(model, "item") {
        // Twelve numbers, row vectors: [x y z 1] M.
        let m: Vec<f64> = item.get("transform").map_or(vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0], |t| t.split(' ').map(|x| x.parse().unwrap()).collect());
        let place = |p: [f64; 3]| std::array::from_fn(|k| p[0] * m[k] + p[1] * m[3 + k] + p[2] * m[6 + k] + m[9 + k]);
        let turned = m[0] * (m[4] * m[8] - m[5] * m[7]) - m[1] * (m[3] * m[8] - m[5] * m[6]) + m[2] * (m[3] * m[7] - m[4] * m[6]) < 0.0;
        out.extend(objects[item["objectid"]].iter().map(|t| {
            let [a, b, c] = t.map(place);
            // A reader turns the triangles of a mirrored item over.
            if turned { [a, c, b] } else { [a, b, c] }
        }));
    }
    out
}

/// Shells, Euler characteristic and enclosed volume of triangles joined where their coordinates
/// are equal. Panics unless every vertex is finite, every triangle has area and every edge is
/// used once in each direction.
fn solid(what: &str, tris: &[[[f64; 3]; 3]]) -> (usize, i64, f64) {
    let mut ids: HashMap<[u64; 3], usize> = HashMap::new();
    let mut edges: HashMap<(usize, usize), usize> = HashMap::new();
    let mut parent: Vec<usize> = Vec::new();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    let mut volume = 0.0;
    for (i, t) in tris.iter().enumerate() {
        assert!(t.iter().flatten().all(|x| x.is_finite()), "{what}: triangle {i} is not finite: {t:?}");
        let (u, v) = (std::array::from_fn::<f64, 3, _>(|k| t[1][k] - t[0][k]), std::array::from_fn::<f64, 3, _>(|k| t[2][k] - t[0][k]));
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        assert!(n.iter().map(|x| x * x).sum::<f64>() > 0.0, "{what}: triangle {i} has no area: {t:?}");
        volume += (t[0][0] * (t[1][1] * t[2][2] - t[1][2] * t[2][1]) - t[0][1] * (t[1][0] * t[2][2] - t[1][2] * t[2][0]) + t[0][2] * (t[1][0] * t[2][1] - t[1][1] * t[2][0])) / 6.0;
        let id = t.map(|p| {
            let next = ids.len();
            let id = *ids.entry(p.map(|x| (x + 0.0).to_bits())).or_insert(next);
            if id == parent.len() {
                parent.push(id);
            }
            id
        });
        for k in 0..3 {
            *edges.entry((id[k], id[(k + 1) % 3])).or_default() += 1;
            let (a, b) = (find(&mut parent, id[0]), find(&mut parent, id[k]));
            parent[b] = a;
        }
    }
    for (&(a, b), &n) in &edges {
        assert!(n == 1 && edges.get(&(b, a)) == Some(&1), "{what}: an edge is used {n} times one way and {:?} the other", edges.get(&(b, a)));
    }
    let shells = (0..parent.len()).filter(|&v| find(&mut parent, v) == v).count();
    (shells, ids.len() as i64 - edges.len() as i64 / 2 + tris.len() as i64, volume)
}

/// A plate with one horizontal bore whose axis lies on the 0.125 mm mesh: the mesher gives one
/// position two vertices there. The strict 3MF once held the two triangles of no area between
/// them (562 triangles on 281 vertices at 280 positions) while the STL of the same call was clean.
#[test]
fn a_strict_3mf_and_stl_of_one_call_hold_the_same_closed_bored_plate() {
    let s = Scratch::new("coupon");
    let exact = 16.0 * 2.4 * 16.0 - PI * 9.0 * 2.4;
    for (name, centre, removed) in [("coupon", "8 8", 2), ("shift", "8.03 8.03", 0)] {
        let model = s.model(&format!("{name}.ink"), &format!("(import \"std\")\n(body root (shape (subtract (box-bounds 0 16 0 2.4 0 16) (rod-y 3 -1 4 {centre}))))\n"));
        let (tmf, stl) = (s.path(&format!("{name}.3mf")), s.path(&format!("{name}.stl")));
        let d = ink(["mesh", &model, "--res", "0.125", "--strict", "--out", &tmf, "--out", &stl]);
        let mut counts = Vec::new();
        for (i, path) in [&tmf, &stl].into_iter().enumerate() {
            let report = &d["outputs"][i];
            let tris = file_triangles(path);
            let (shells, euler, volume) = solid(&format!("{name} {path}"), &tris);
            assert_eq!((shells, euler), (1, 0), "{path}: one closed shell with its bore");
            assert!((volume - exact).abs() < 0.01 * exact, "{path}: volume {volume}, the plate less its bore is {exact}");
            let o = &report["objects"][0];
            assert!(report["watertight"] == true && o["watertight"] == true && o["shells"] == 1 && o["triangles"] == tris.len(), "{path}: {}", pretty(report));
            assert!((num(&o["mesh_volume"]) - volume).abs() < 1e-3, "{path}: the answer's volume is the file's");
            counts.push(tris.len());
        }
        let o = &d["outputs"][0]["objects"][0];
        assert_eq!(counts[0], counts[1], "{name}: the two files hold the same triangles");
        assert_eq!(o.get("collapsed_triangles_removed").map_or(0, |n| n.as_u64().unwrap()), removed, "{name}: {}", pretty(o));
        if removed == 0 {
            assert_eq!(counts, [528, 528], "the control, which needs no repair, is written as it was");
        } else {
            assert_eq!(counts, [560, 560], "the two triangles of no area are gone from the 3MF, as from the STL");
            let files = super::zip::entries(&std::fs::read(&tmf).unwrap());
            let model = std::str::from_utf8(&files.iter().find(|(n, _)| n == "3D/3dmodel.model").unwrap().1).unwrap();
            let vertices = tags(model, "vertex");
            let positions: std::collections::HashSet<[&str; 3]> = vertices.iter().map(|v| ["x", "y", "z"].map(|k| v[k])).collect();
            assert!(vertices.len() == 280 && positions.len() == 280 && o["vertices"] == 280, "a vertex for each position: {} for {}", vertices.len(), positions.len());
        }
    }
}

fn mesh_from_triangles(tris: &[[[f64; 3]; 3]]) -> ink::mesh::Mesh {
    let mut ids: HashMap<[u64; 3], u32> = HashMap::new();
    let mut verts = Vec::new();
    let mut out_tris = Vec::with_capacity(tris.len());
    for t in tris {
        out_tris.push(t.map(|p| {
            *ids.entry(p.map(|x| (x + 0.0).to_bits())).or_insert_with(|| {
                let id = verts.len() as u32;
                verts.push(p);
                id
            })
        }));
    }
    ink::mesh::Mesh { verts, tris: out_tris }
}

#[test]
fn roof_exports_without_folded_faces_and_keeps_sharp_creases() {
    let s = Scratch::new("folded-faces");
    let model = s.model(
        "roof.ink",
        r#"(import "std")
(body roof (shape (max (box 4.02 2.44 2.02) (min (+ y 0.8) (- (max (- z) (- z (* 1.7320508075688772 x))))))))
(body block (shape (move (box 2 2 2) 6 0 0)))"#,
    );
    // Exact volume: box (4.02*2.44*2.02) minus 60-degree wedge notch over y in (-0.8, 1.22], plus 2^3 block.
    let roof_vol = 4.02 * 2.44 * 2.02 - 2.02 * 1.01 * (2.01 - 0.505 / 3.0_f64.sqrt());
    let total_vol = roof_vol + 8.0;
    let slanted_n = [3.0_f64.sqrt() / 2.0, 0.0, -0.5];
    for file in ["roof.stl", "roof.3mf"] {
        let path = s.path(file);
        let r = ink(["mesh", &model, "--res", "0.1", "--out", &path]);
        let objects = r["objects"].as_array().unwrap();
        let object = |name: &str| objects.iter().find(|o| o["target"] == name).unwrap();
        for name in ["roof", "block"] {
            let o = object(name);
            assert_eq!(o["watertight"], true, "{file} {name}: {r}");
            assert!(o.get("folded_faces").is_none(), "{file} {name} reported folded_faces: {r}");
        }
        if let Some(warnings) = r.get("warnings").and_then(|w| w.as_array()) {
            assert!(!warnings.iter().any(|w| w.as_str().is_some_and(|s| s.contains("Folded mesh"))), "{file}: {r}");
        }
        let tris = file_triangles(&path);
        let (shells, euler, volume) = solid(file, &tris);
        assert_eq!((shells, euler), (2, 4), "{file}: two closed shells (roof + block)");
        assert!((volume - total_vol).abs() < 1e-3 * total_vol, "{file}: decoded volume {volume} vs exact {total_vol}");
        let decoded = mesh_from_triangles(&tris);
        assert_eq!(ink::mesh::folded_faces(&decoded, ink::mesh::Coordinates::Binary, || false), Ok(None), "{file}: decoded faces must not fold");
        // Verify both faces of the 60-degree sharp wedge crease survive intact on the roof (x < 3).
        let (mut floor_area, mut slant_area) = (0.0, 0.0);
        for t in &tris {
            if t[0][0] > 3.0 {
                continue;
            }
            let n = ink::v3::normal(*t);
            let l = ink::v3::norm(n);
            let un = n.map(|c| c / l);
            if un[2] > 0.999 && t.iter().all(|p| p[2].abs() < 1e-3) {
                floor_area += 0.5 * l;
            }
            if ink::v3::dot(un, slanted_n) > 0.999 && t.iter().all(|p| (p[2] - 3.0_f64.sqrt() * p[0]).abs() < 1e-3) {
                slant_area += 0.5 * l;
            }
        }
        // Exact areas of the two wedge faces: floor z=0 is 2.01*2.02 = 4.0602, slant is (1.01/sin 60)*2.02 = 2.3558.
        assert!((floor_area - 4.0602).abs() < 0.05, "{file}: z=0 crease face area {floor_area}");
        assert!((slant_area - 2.3558).abs() < 0.05, "{file}: 60-deg slanted crease face area {slant_area}");
    }
}

#[test]
fn far_stl_placement_has_no_folded_faces() {
    let s = Scratch::new("far-stl-folds");
    let cases = [
        (
            "wedge_y4096",
            "0.15",
            4, // two genus-0 shells
            ["root/here", "root/far"],
            r#"(import "std")
(body b (shape (subtract (box 3.2 2.1 1.9)
  (move (max (- z) (- z (* 0.55 x))) 0 0 0.7))))
(assembly root
  (instance here b)
  (instance far b (at (move 0 4096 0))))"#,
        ),
        (
            "cyl_box_z8192",
            "0.1",
            0, // two genus-1 ring shells
            ["root/near", "root/far"],
            r#"(import "std")
(body part (shape
  (min (subtract (cylinder-z 1.5 1) (cylinder-z 0.95 3))
       (move (box 1.5 1.4 1) 1.1 0 0.7))))
(assembly root
  (instance near part)
  (instance far part (at (move 0 0 8192))))"#,
        ),
    ];
    for (label, res, expected_euler, names, src) in cases {
        let model = s.model(&format!("{label}.ink"), src);
        let path = s.path(&format!("{label}.stl"));
        let r = ink(["mesh", &model, "--res", res, "--out", &path]);
        let objects = r["objects"].as_array().unwrap();
        for name in names {
            let o = objects.iter().find(|o| o["target"] == name).unwrap();
            assert_eq!(o["watertight"], true, "{label} {name}: {r}");
            assert!(o.get("folded_faces").is_none(), "{label} {name} reported folded_faces: {r}");
        }
        if let Some(warnings) = r.get("warnings").and_then(|w| w.as_array()) {
            assert!(!warnings.iter().any(|w| w.as_str().is_some_and(|s| s.contains("Folded mesh"))), "{label}: {r}");
        }
        let tris = file_triangles(&path);
        let (shells, euler, _) = solid(label, &tris);
        assert_eq!((shells, euler), (2, expected_euler), "{label}: two closed shells");
        let decoded = mesh_from_triangles(&tris);
        assert_eq!(ink::mesh::folded_faces(&decoded, ink::mesh::Coordinates::Binary, || false), Ok(None), "{label}: decoded STL faces must not fold");
    }
}

#[test]
fn tiny_and_scaled_rotated_boxes_export_3mf_without_folded_faces_or_triangle_explosion() {
    let s = Scratch::new("tiny-3mf-folds");
    for (name, shape) in [("tiny", "(rotate-z (box 0.064 0.042 0.038) 30)"), ("scaled", "(scale (rotate-z (box 3.2 2.1 1.9) 30) 0.02)")] {
        let model = s.model(&format!("{name}.ink"), &format!("(import \"std\")\n(body b (shape {shape}))\n"));
        let path = s.path(&format!("{name}.3mf"));
        let r = ink(["mesh", &model, "--res", "0.002", "--out", &path]);
        let o = &r["objects"][0];
        assert_eq!(o["watertight"], true, "{name}: {r}");
        assert!(o.get("folded_faces").is_none(), "{name} reported folded_faces: {r}");
        if let Some(warnings) = r.get("warnings").and_then(|w| w.as_array()) {
            assert!(!warnings.iter().any(|w| w.as_str().is_some_and(|s| s.contains("Folded mesh"))), "{name}: {r}");
        }
        let n = o["triangles"].as_u64().unwrap();
        assert!(n < 120, "{name}: 3MF rounding must not explode triangle count (got {n})");
        let tris = file_triangles(&path);
        let (shells, euler, volume) = solid(name, &tris);
        assert_eq!((shells, euler), (1, 2), "{name}: one closed box shell");
        let exact = 0.064 * 0.042 * 0.038;
        assert!((volume - exact).abs() < 1e-3 * exact, "{name}: volume {volume} vs exact {exact}");
        let decoded = mesh_from_triangles(&tris);
        assert_eq!(ink::mesh::folded_faces(&decoded, ink::mesh::Coordinates::Binary, || false), Ok(None), "{name}: decoded 3MF faces must not fold");
    }
}
