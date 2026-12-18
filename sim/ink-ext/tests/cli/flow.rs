//! ink-flow's command end to end: `ink flow`'s diagnostics as an agent
//! reads them, and a flow stopped at its time limit (tests/flow.rs
//! checks the solver's numbers).

use crate::common::*;
use crate::num as f;
use serde_json::Value;

fn sc(tag: &str) -> Scratch {
    Scratch::new(&format!("flow-{tag}"))
}

fn run(s: &Scratch, args: &[&str]) -> Value {
    s.ink(args).ok()
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array().map_or(vec![], |a| a.iter().map(|x| x.as_str().unwrap_or("?").to_string()).collect())
}

const PIPE: &str = "(import \"std\")\n(def pipe (max (- (len2 y z) 2) (- (abs x) 4)))\n(flow p (shape pipe) (fluid oil) \
    (inlet in (region (+ x 3.5)) (pressure 20Pa)) (outlet out (region (- 3.5 x))))\n";

fn past() -> String {
    format!("{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64() - 1.0)
}

#[test]
fn flow_labels_its_sampled_diagnostics_and_reports_its_walls_y_plus() {
    if !has_vulkan_driver() {
        eprintln!("skipped: no Vulkan ICD on this host");
        return;
    }
    let s = sc("pipe");
    let pipe = s.model("pipe.ink", PIPE);
    let d = run(&s, &["flow", &pipe, "--res", "0.5"]);
    assert!(d.get("accuracy") == Some(&Value::Null), "a flow is an estimate: accuracy null");
    let r = &d["results"];
    let basis = r["max_speed_basis"].as_str().unwrap_or("");
    assert!(basis.contains("sample-time mean velocity") && basis.contains("alias") && r["cell_reynolds_basis"].as_str().unwrap_or("").contains("max_speed_mm_s"), "{}", pretty(r));
    let w = r["walls"].as_array().cloned().unwrap_or_default();
    let y = &w.first().unwrap_or(&Value::Null)["first_node_y_plus"];
    assert!(
        w.len() == 1 && strs(&w[0]["ports"]) == ["in", "out"] && 0.0 < f(&y["min"]) && f(&y["min"]) <= f(&y["mean"]) && f(&y["mean"]) <= f(&y["max"]) && f(&y["max"]) < 1.0,
        "{}",
        pretty(&r["walls"])
    );
}

#[test]
fn a_flow_past_its_time_limit_answers_at_once_with_the_state_reached_saying_why() {
    if !has_vulkan_driver() {
        eprintln!("skipped: no Vulkan ICD on this host");
        return;
    }
    // A time limit (INK_DEADLINE: ink mcp's) it cannot step within:
    // killed at the limit, it answered nothing. It says where it is as
    // it runs; and its heat is then not solved for the stop, not for an
    // unsteady flow's eddies (which an agent read as a limit of ink's).
    let s = sc("deadline");
    let pipe = s.model("pipe.ink", PIPE);
    let log = s.path("flow.progress");
    let d = s.ink(["flow", pipe.as_str(), "--res", "0.5"]).env("INK_DEADLINE", past()).env("INK_PROGRESS", &log).ok();
    let st: Vec<String> = std::fs::read_to_string(&log).unwrap().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()?["status"].as_str().map(String::from)).collect();
    let sv = &d["solver"];
    assert!(
        sv["stopped"].as_str().unwrap_or("").starts_with("at step 0") && sv["steps"] == 0 && sv["converged"] == false && st.iter().any(|s| s.starts_with("classifying")),
        "{}\n{st:?}",
        pretty(sv)
    );
    // and runs no other placement past it: its band says so
    let band = d["band"]["incomplete"].as_str().unwrap_or("");
    assert!(band.contains("time limit") && d["band"]["placements"].as_array().map(Vec::len) == Some(1), "{}", pretty(&d["band"]));
    let heated = s.model(
        "pipe-heat.ink",
        "(import \"std\")\n(def pipe (max (- (len2 y z) 2) (- (abs x) 4)))\n(flow p (shape pipe) (fluid oil) \
        (inlet in (region (+ x 3.5)) (pressure 20Pa)) (outlet out (region (- 3.5 x)))\n  (heat (solid (max (- (len2 y z) 3) (- (abs x) 4))) \
        (k 167W/m/K) (inlet-temperature 25degC) (source s (power 1W) (region (move (box 2 2 2) 0 2.5 0)))))\n",
    );
    let d = s.ink(["flow", heated.as_str(), "--res", "0.5"]).env("INK_DEADLINE", past()).ok();
    let why = d["solver"]["failure"].as_str().unwrap_or("");
    assert!(why.contains("stopped for its time limit") && !why.contains("eddies"), "{why}");
}

/// `ink flow --setup` builds the lattice and steps nothing: the cells, time
/// step, ports and warnings a run stopped at its first step gives, and no
/// results, band or probes.
#[test]
fn a_flow_set_up_alone_builds_the_runs_lattice_and_steps_nothing() {
    if !has_vulkan_driver() {
        eprintln!("skipped: no Vulkan ICD on this host");
        return;
    }
    let s = sc("setup");
    let pipe = s.model("pipe.ink", PIPE);
    let set = run(&s, &["flow", &pipe, "--res", "0.5", "--setup"]);
    let ran = s.ink(["flow", pipe.as_str(), "--res", "0.5", "--placements", "1"]).env("INK_DEADLINE", past()).ok();
    assert_eq!((&set["setup_only"], &set["flow"], &set["res"]), (&Value::Bool(true), &ran["flow"], &ran["res"]), "{}", pretty(&set));
    assert!(set["grid"] == ran["grid"] && f(&set["grid"]["fluid_cells"]) > 0.0, "{}\n{}", pretty(&set["grid"]), pretty(&ran["grid"]));
    let (sv, rv) = (&set["solver"], &ran["solver"]);
    assert!(sv["lattice"].as_object().unwrap().iter().all(|(k, v)| rv["lattice"][k] == *v) && sv["adapter"] == rv["adapter"], "{}\n{}", pretty(sv), pretty(rv));
    let ran_warns = strs(&rv["warnings"]);
    assert!(strs(&sv["warnings"]).iter().all(|w| ran_warns.contains(w)), "{}\n{}", pretty(sv), pretty(rv));
    // (each port's section: the bore's, 2 mm in radius, as the cells hold it; a run states it with a
    // flow through it, so one stopped before a step does not)
    let names = |d: &Value| d.as_array().unwrap().iter().map(|p| p["name"].clone()).collect::<Vec<_>>();
    assert_eq!(names(&set["ports"]), names(&ran["results"]["ports"]));
    assert!(
        set["ports"].as_array().unwrap().iter().all(|p| (f(&p["section"]["area_mm2"]) - 4.0 * std::f64::consts::PI).abs() < 0.1 * 4.0 * std::f64::consts::PI),
        "{}",
        pretty(&set["ports"])
    );
    assert!(set.get("results").is_none() && set.get("band").is_none() && sv.get("steps").is_none(), "{}", pretty(&set));
}

#[test]
fn setup_rejects_bad_arguments_and_missing_flows() {
    let s = sc("setup-errors");
    let pipe = s.model("pipe.ink", PIPE);
    for (key, value) in [("--points", "[1,2]"), ("--res", "0"), ("--placements", "1.5")] {
        let d = s.ink(["flow", &pipe, "--setup", key, value]).err();
        assert!(d["error"]["message"].as_str().unwrap().contains(key), "{}", pretty(&d));
    }
    s.ink(["flow", &pipe, "--setup", "maybe"]).err();
    let empty = s.model("empty.ink", "");
    s.ink(["flow", &empty, "--setup"]).err();
}

#[test]
fn setup_reports_inputs_outside_their_tolerance_band() {
    if !has_vulkan_driver() {
        eprintln!("skipped: no Vulkan ICD on this host");
        return;
    }
    let s = sc("setup-band");
    let src = PIPE.replace("(def pipe", "(param radius 2 (tol -0.1 -0.05))\n(def pipe").replace("(len2 y z) 2", "(len2 y z) radius");
    let pipe = s.model("band.ink", &src);
    let set = run(&s, &["flow", &pipe, "--res", "0.5", "--setup"]);
    assert_eq!(set["outside_band"]["radius"]["value"], 2.0, "{}", pretty(&set));
}

/// At step zero, flow still needs the shape's enclosure: inside the
/// document window, beyond it, or clipped to it for an unbounded shape.
#[test]
fn a_flow_past_its_time_limit_uses_the_shapes_enclosure() {
    if !has_vulkan_driver() {
        eprintln!("skipped: no Vulkan ICD on this host");
        return;
    }
    let s = sc("deadline-enclosure");
    let bore = s.model(
        "long-bore.ink",
        "(import \"std\")\n(flow p (shape (max (- (len2 y z) 25) (- (abs x) 800))) (fluid water)\n  \
         (inlet in (region (+ x 795)) (pressure 0.01Pa)) (outlet out (region (- 795 x))) (res 5))\n",
    );
    let slab = s.model(
        "unbounded-slab.ink",
        "(flow p (shape (- (abs z) 50)) (fluid water)\n  \
         (inlet in (region (+ x 400)) (pressure 0.01Pa)) (outlet out (region (- 400 x))) (res 25))\n",
    );
    for (name, model, dims) in [("pipe", root("examples/pipe.ink"), Some([81, 17, 17])), ("long-bore", bore, Some([323, 12, 12])), ("unbounded-slab", slab, None)] {
        // Expire the limit before the extent search on any machine.
        let d = s.ink(["flow", &model, "--timeout", "0.001", "--placements", "1"]).env("INK_DEADLINE", past()).env("XDG_CACHE_HOME", s.path(name)).ok();
        assert_eq!(d["solver"]["steps"], 0, "{name}: {}", pretty(&d));
        if name == "unbounded-slab" {
            let set = s.ink(["flow", &model, "--setup"]).ok();
            assert_eq!(set["grid"], d["grid"]);
        }
        if let Some(dims) = dims {
            assert_eq!(d["grid"]["dims"], serde_json::json!(dims), "{name}");
        }
    }
}

/// A flow with a time limit does not wait out another process's turn on
/// the GPU: here every GPU's turn is held, as another process's flow holds
/// one (ink-lbm's gpu.rs `lock_file`: the lock on a GPU's directory in
/// sysfs), and a flow past its limit answers as it does on a free one,
/// warning that it ran beside that process's work. (Waiting, it answered
/// when the other let go: 7 to 17 s on beside a refined flow, never
/// beside a stopped one. Here the turns are let go after 60 s.)
#[test]
fn a_flow_past_its_time_limit_does_not_wait_for_another_processes_turn() {
    if !has_vulkan_driver() {
        eprintln!("skipped: no Vulkan ICD on this host");
        return;
    }
    let s = sc("deadline-turn");
    let pipe = s.model("pipe.ink", PIPE);
    let mut gpus: Vec<std::fs::File> = std::fs::read_dir("/sys/bus/pci/devices")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|d| std::fs::read_to_string(d.path().join("class")).is_ok_and(|c| c.starts_with("0x03")))
        .filter_map(|d| std::fs::File::open(d.path()).ok())
        .collect();
    if gpus.is_empty() {
        // Sandboxes without sysfs PCI entries (e.g. gVisor) and Metal lock
        // `/tmp/ink-flow-gpu-<key>.lock` instead (`gpu::lock_file`). One
        // expired call ensures that fallback lock exists before we hold it.
        let _ = s.ink(["flow", pipe.as_str(), "--res", "1", "--placements", "1"]).env("INK_DEADLINE", past()).ok();
        gpus = std::fs::read_dir("/tmp")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|d| d.file_name().to_str().is_some_and(|n| n.starts_with("ink-flow-gpu-") && n.ends_with(".lock")) && d.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|d| std::fs::File::open(d.path()).ok())
            .collect();
    }
    let (d, late) = std::thread::scope(|t| {
        for g in &gpus {
            g.lock().unwrap();
        }
        let (ended, end) = std::sync::mpsc::channel::<()>();
        let gpus = &gpus;
        let held = t.spawn(move || {
            let late = end.recv_timeout(std::time::Duration::from_secs(60)).is_err();
            for g in gpus {
                g.unlock().unwrap();
            }
            late
        });
        let d = s.ink(["flow", pipe.as_str(), "--res", "0.5", "--placements", "1"]).env("INK_DEADLINE", past()).ok();
        let _ = ended.send(());
        (d, held.join().unwrap())
    });
    let sv = &d["solver"];
    assert!(!late && sv["stopped"].as_str().unwrap_or("").starts_with("at step 0"), "waited out the turn: {late}\n{}", pretty(sv));
    // (lavapipe's processes take no turns: nothing to warn of)
    let on_a_gpu = !gpus.is_empty() && !sv["adapter"].as_str().unwrap_or("").contains(", Cpu)");
    assert_eq!(strs(&sv["warnings"]).iter().any(|w| w.contains("beside that process's work")), on_a_gpu, "{}", pretty(sv));
}

/// A port's box set flush on a passage's end meets its fluid: a fan's
/// shaft ends at z = 30 where the inlet's box begins, its channel at
/// y = 30 where the outlet's. The field reads 0 across both seams, inside
/// the fluid; read as a wall, every link into the port whose wall search
/// sampled the seam was closed there (at 0.6 mm cells the shaft's last
/// link, 29.7 to 30.3, halved at 30), and the flow was refused, "port
/// 'fan' meets no fluid". With and without a pin-fin heatsink among the
/// channel's walls (40 x 40 x 10 mm, a 1.5 mm base, 3 x 3 pins 1.3 mm
/// square: the 11 x 11 of the heatsink it came from only multiplied the
/// pieces each sample reads, five times the setup), at its cells and
/// others; each passes setup and stops at its time limit.
#[test]
fn a_port_set_flush_on_a_passages_end_meets_its_fluid() {
    if !has_vulkan_driver() {
        eprintln!("skipped: no Vulkan ICD on this host");
        return;
    }
    let s = sc("flush-port");
    let duct = |sink: bool, exit: bool| {
        let import = if sink {
            "(fn pin (i j) (move (extrude-z (rect-2d 1.3 1.3) 0 9.25) (+ -19.35 (* i 19.35)) (+ -19.35 (* j 19.35)) 0.75))\n\
             (def sink (min (extrude-z (rect-2d 40 40) 0 1.5)\n  \
             (reduce min (map (lambda (i) (reduce min (map (lambda (j) (pin i j)) (range 3)))) (range 3)))))\n"
        } else {
            ""
        };
        let outlet = if exit { "(move (box 41 3 ch-top) 0 48.5 (/ ch-top 2))" } else { "(move (box 41 2 ch-top) 0 31 (/ ch-top 2))" };
        let fluid = if exit { "(min air exit inlet-r)" } else { "(min air inlet-r outlet-r)" };
        let shape = if sink { format!("(subtract {fluid} sink)") } else { fluid.to_string() };
        format!(
            "(import \"std\")\n{import}(param tip-gap 1)\n(def ch-top (+ 10 tip-gap))\n\
             (def air (min (move (box 36 36 30) 0 -40 15) (move (box 41 60 ch-top) 0 0 (/ ch-top 2))))\n\
             (def exit (move (box 41 20 ch-top) 0 40 (/ ch-top 2)))\n\
             (def inlet-r (move (box 36 36 2) 0 -40 31))\n(def outlet-r {outlet})\n\
             (flow duct (shape {shape}) (fluid air)\n  (inlet fan (region inlet-r) (flow-rate 1500mm3/s)) (outlet out (region outlet-r)) (res 0.6))\n"
        )
    };
    let mut cases = vec![("duct.ink", duct(false, false), vec![])];
    let tip = || vec!["--param", "tip-gap=2"];
    cases.push(("sink.ink", duct(true, false), vec![]));
    cases.push(("sink-exit.ink", duct(true, true), [vec!["--res", "0.8"], tip()].concat()));
    cases.push(("sink-coarse.ink", duct(true, false), [vec!["--res", "1.2"], tip()].concat()));
    for (name, text, args) in cases {
        let m = s.model(name, &text);
        let d = s.ink([vec!["flow", m.as_str()], args.clone()].concat()).env("INK_DEADLINE", past()).ok();
        let st = d["solver"]["stopped"].as_str().unwrap_or("");
        assert!(st.starts_with("at step 0"), "{name} {args:?}: {}", pretty(&d));
    }
}

/// A port's region that ends where the first layer of nodes lies holds
/// none of them (a node on a region's surface is not in it): a fan
/// shroud's vents, a slab 2 mm into the fluid at 4 mm cells, whose nodes
/// lie 2 mm in. The region's fluid lies on those nodes' links to the box's
/// face, so they are the port's, and it runs, as it does reaching past
/// them. (It was refused, and its band's placements lost it by turns.) A
/// region that reaches no fluid is refused, saying where the nodes lie.
#[test]
fn a_port_short_of_the_first_nodes_takes_them() {
    if !has_vulkan_driver() {
        eprintln!("skipped: no Vulkan ICD on this host");
        return;
    }
    let s = sc("shroud");
    let shroud = |vents: &str| {
        format!(
            "(import \"std\")\n(def air (min (move (box 119.2 119.2 26) 0 0 13) (move (cylinder-z 57 20) 0 0 32)))\n\
             (flow route (shape air) (fluid air)\n  (inlet fan (region (move (box 130 130 12) 0 0 40)) (speed 0.02m/s))\n  \
             (outlet vents (region {vents})) (res 4))\n"
        )
    };
    for (name, vents) in [("shroud.ink", "(move (box 130 130 4) 0 0 0)"), ("shroud-deeper.ink", "(move (box 130 130 8) 0 0 0)")] {
        let m = s.model(name, &shroud(vents));
        let d = s.ink(["flow", m.as_str(), "--placements", "1"]).env("INK_DEADLINE", past()).ok();
        assert!(d["solver"]["stopped"].as_str().unwrap_or("").starts_with("at step 0"), "{name}: {}", pretty(&d));
    }
    let m = s.model("shroud-off.ink", &shroud("(move (box 130 130 4) 0 0 -10)"));
    let d = s.ink(["flow", m.as_str()]).env("INK_DEADLINE", past()).err();
    let setup = s.ink(["flow", m.as_str(), "--setup"]).err();
    assert_eq!(setup["error"]["message"], d["error"]["message"]);
    let why = d["error"]["message"].as_str().unwrap_or("");
    assert!(why.contains("port 'vents' touches no fluid") && why.contains("the nodes lie 4 mm apart, the first half a cell in"), "{}", pretty(&d));
}

/// A profiled inlet reads its field at the model's own coordinates: a pipe
/// 4 mm across fed its parabola, 20 mm/s on the axis, takes in the
/// parabola's flow, pi R^2 u / 2 (125.7 mm^3/s), to 1% (the parabola held
/// as its links bring it, measured 125.79: +0.10%, RTX 3080).
#[test]
fn a_profiled_inlet_takes_in_its_fields_flow() {
    if !has_vulkan_driver() {
        eprintln!("skipped: no Vulkan ICD on this host");
        return;
    }
    let s = sc("profile");
    let m = s.model(
        "p.ink",
        "(import \"std\")\n(flow p (shape (max (- (len2 y z) 2) (- (abs x) 4))) (fluid oil)\n  \
         (inlet in (region (+ x 3.5)) (speed (* 20mm/s (- 1 (/ (square (len2 y z)) 4))))) (outlet out (region (- 3.5 x))) (res 0.25) (band off))\n",
    );
    let r = run(&s, &["flow", &m]);
    let q = f(&r["results"]["ports"][0]["flow_in_mm3_s"]);
    let want = std::f64::consts::PI * 4.0 * 10.0;
    eprintln!("profiled inlet: flow {q:.2} mm^3/s against {want:.2} ({:+.4})", q / want - 1.0);
    assert!((q / want - 1.0).abs() < 0.01, "flow {q} against {want}: {}", pretty(&r));
}
