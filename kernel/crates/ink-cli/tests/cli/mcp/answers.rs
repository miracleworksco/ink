use super::*;

#[test]
fn describe_is_read_only_over_default_mcp_and_never_invents_a_pass() {
    let s = Scratch::new("mcp-describe");
    let file = s.model(
        "part.ink",
        r#"(import "std")
        (body rod (shape (min (max (thread-iso 6 1) (slab-z -4 4)) (cylinder-z 4 10))))
        (body flat (shape (min (max (thread-iso 12 1.75) (box 2 2 8)) (move (box 14 16 12) -5 0 0))))"#,
    );
    let mut srv = Server::start_with_args(ROOT, &s, &[], &[]);
    let (err, c) = srv.call_on(1, "ink_run", json!({"operation":"describe","input":{"file":file,"contacts":true}}));
    assert!(!err && c.len() == 1, "{}", text(&c));
    let row: Value = serde_json::from_str(text(&c)).unwrap();
    assert_eq!(row["require"]["verdict"], "nothing_to_check");
    let bodies = row["bodies"].as_array().unwrap();
    assert_eq!(bodies.len(), 2);
    assert!(bodies.iter().all(|b| b["features"] == json!([])), "buried helix: {row}");
    assert_eq!(row["contacts"][0]["overlapping"], true, "{row}");
    assert!(row["contacts"][0]["overlap"]["depth"].as_f64().is_some_and(|d| d > 0.), "{row}");
    assert!(srv.close().success());
}

#[test]
fn mcp_a_call_is_the_command_lines_answer() {
    let s = Scratch::new("mcp-calls");
    let shelf = fixture("shelf.ink");
    let mut srv = Server::start(ROOT, &s, &[]);
    let (err, c) = srv.answer(3, json!({"command": "eval", "file": shelf, "options": {"points": [[0, 0, 0], [1, 2, 3]], "keys": "point"}}));
    assert!(!err && c["targets"][0]["results"]["rows"].as_array().map(Vec::len) == Some(2), "a list of points is one --points: {}", pretty(&c));
    let (err, c) = srv.answer(19, json!({"command": "ray", "file": shelf, "options": {"rays": [[[0, 75, 100], [0, 0, -1]]], "keys": "nearest.point"}}));
    let hit = &c["rays"]["rows"][0][0];
    assert!(!err && [0.0, 75.0, 63.0].iter().enumerate().all(|(k, &x)| (hit[k].as_f64().unwrap_or(f64::NAN) - x).abs() < 1e-9), "ray's keys pick the hit point: {}", pretty(&c));
    let (err, c) = srv.call(4, json!({"command": "render", "file": shelf, "options": {"size": 64}}));
    assert!(
        !err && c.iter().map(|x| x["type"].as_str().unwrap_or("")).collect::<Vec<_>>() == ["text", "image"] && c[1]["mimeType"] == "image/png",
        "render comes back as an image: {:?}",
        c.iter().map(|x| &x["type"]).collect::<Vec<_>>()
    );
    let (err, c) = srv.answer(21, json!({"command": "check", "file": shelf, "options": {"param": []}}));
    assert!(!err && c["ok"] == true, "an empty list sets nothing: {}", pretty(&c));
    let (err, c) = srv.call(22, json!({"command": "help", "query": "require"}));
    assert!(!err && text(&c).starts_with("usage: ink require <file.ink> [options]") && text(&c).contains("  --imports "), "{}", cut(text(&c)));
    let (err, c) = srv.call(5, json!({"command": "check", "file": shelf, "options": {"bogus": 1}}));
    assert!(err && text(&c).contains("unknown option --bogus"), "an error is the command line's, flagged as one: {}", cut(text(&c)));
    let (err, c) = srv.call(6, json!({"command": "check", "file": shelf, "param": ["w=8"]}));
    let moving = s.model("mcp-bodies.ink", "(import \"std\")\n(body a (shape (move (sphere 1) (* 10 (/ t 1s)) 0 0)))\n(body b (shape (move (sphere 1) 1 0 0)))\n");
    let apart = s.model(
        "mcp-unused-zone.ink",
        "(import \"std\")\n(body ball (shape (sphere 1)))\n(assembly root (instance a ball) (instance b ball (at (move 10 0 0)))\n(contact a b (move (sphere 10) (* 100 (/ t 1s)) 0 0)))\n",
    );
    let warns = |srv: &mut Server, id, f: &str| srv.answer(id, json!({"command": "check", "file": f})).1["warnings"].to_string().contains("states no t-span");
    assert!(warns(&mut srv, 8, &moving) && !warns(&mut srv, 9, &apart), "check's one-moment warning is interfere's question");
    let (qerr, q) = srv.call(7, json!({"command": "spec", "query": "Motion"}));
    assert!(qerr && text(&q).contains("'spec' takes no query: what it is asked goes in options"), "{}", cut(text(&q)));
    assert!(
        err && text(&c).contains("unknown argument 'param'") && text(&c).contains(r#"{"options": {"param""#),
        "an argument beside options is an error saying where it goes: {}",
        cut(text(&c))
    );
}

#[test]
fn mcp_eval_of_every_target_is_the_command_lines() {
    let s = Scratch::new("mcp-eval-targets");
    let m = s.model(
        "parts.ink",
        "(import \"std\")\n(param r 10)\n(body ball (shape (sphere r)) (attr spec (data name \"M3\")) (attr reach (- x r)))\n\
         (body cut (shape (subtract (box 20 20 20) (cylinder-z 4 30))))\n(body moving (shape (move (sphere 2) (* 10 (/ t 1s)) 0 0)))\n\
         (body odd (shape (max (box 12 12 12) (+ (box 10 10 10) (tag ratio (/ y (max x 0)))))))\n",
    );
    let pts = json!([[0, 0, 0], [3, 4, 0], [0, 1, 0], [5, 0.5, 0.25]]);
    let mut srv = Server::start(ROOT, &s, &[]);
    let unclocked = |mut v: Value| {
        v.as_object_mut().map(|o| o.remove("ms"));
        v
    };
    for (id, keys, all) in [(1, None, false), (2, Some("value,grad,attrs,d_dparams"), false), (3, None, true)] {
        let mut options = json!({"points": pts, "t": 0.3});
        let mut line = vec!["eval".to_string(), m.clone(), "--points".into(), pts.to_string(), "--t".into(), "0.3".into(), "--compact".into()];
        if let Some(k) = keys {
            options["keys"] = json!(k);
            line.extend(["--keys".into(), k.into()]);
        }
        if all {
            options["all_params"] = json!(true);
            line.push("--all-params".into());
        }
        let (err, c) = srv.answer(id, json!({"command": "eval", "file": m, "options": options}));
        let cli: Value = serde_json::from_str(&Ink::new(&line).text()).unwrap();
        assert!(
            !err && c["targets"].as_array().map(Vec::len) == Some(4) && unclocked(c.clone()) == unclocked(cli.clone()),
            "keys {keys:?}: mcp\n{}\ncommand line\n{}",
            pretty(&c),
            pretty(&cli)
        );
    }
}

#[test]
fn mcp_a_target_path_is_asked_as_its_definition() {
    let s = Scratch::new("mcp-target-path");
    let mut srv = Server::start(ROOT, &s, &[]);
    for (id, r) in crate::motion::REPROS.iter().enumerate() {
        let sub = Scratch::new(&format!("mcp-target-path-{id}"));
        let file = r.write(&sub);
        let options = r.target.map_or(json!({}), |t| json!({"target": t}));
        let (err, c) = srv.answer(id as u64 + 1, json!({"command": "interfere", "file": file, "options": options}));
        assert!(!err, "{}: {}", r.name, pretty(&c));
        r.check(&c).unwrap_or_else(|e| panic!("over MCP, {e}"));
    }
    let contact = s.model("ancestor-contact.ink", crate::assemblies::ANCESTOR_CONTACT);
    for (id, target) in ["root/carried", "root/m/q"].into_iter().enumerate() {
        let (err, c) = srv.answer(100 + id as u64, json!({"command": "interfere", "file": contact, "options": {"target": target}}));
        assert!(!err && c["overlapping_pairs"] == 0 && c["pairs"].as_array().unwrap().iter().all(|p| p["accuracy"] == 0.001), "{target}: {}", pretty(&c));
    }
}

#[test]
fn mcp_spec_and_std_answer_by_section() {
    let s = Scratch::new("mcp-docs");
    let mut srv = Server::start(ROOT, &s, &[]);
    let mut ask = |id, cmd: &str, opts: Value| {
        let (err, c) = srv.call(id, json!({"command": cmd, "options": opts}));
        assert!(!err, "{cmd} {opts}: {}", cut(text(&c)));
        text(&c).to_string()
    };
    let t = ask(6, "spec", json!({"section": "motion"}));
    assert!(t.starts_with("## Motion") && !t.contains("\n## "), "spec by section: {}", cut(&t));
    let t = ask(12, "std", json!({"contents": true}));
    let own = &t[..t.find("## built in").expect("std's contents end with the built-in forms")];
    let sigs: Vec<&str> = own.lines().filter(|l| l.starts_with('(')).collect();
    let mut files: Vec<_> = std::fs::read_dir(root("std")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "ink")).collect();
    files.sort();
    let std_src: String = files.iter().map(|f| std::fs::read_to_string(f).unwrap()).collect();
    let defs = std_src.matches("\n(fn ").count() + std_src.matches("\n(def ").count();
    assert!(
        sigs.len() == defs && sigs.contains(&"(def petg)") && t.len() * 10 < std_src.len(),
        "std's contents list every definition ({} of {defs}), materials too, in a tenth of its size ({} of {})",
        sigs.len(),
        t.len(),
        std_src.len()
    );
    let t = ask(13, "spec", json!({"section": "polygon"}));
    assert!(t.contains("(vec u v b r)") && !t.contains("htd"), "a built-in form by name: {}", cut(&t));
    assert!(ask(15, "std", json!({"contents": true})).contains("\n(polygon pts [drafts z0 z1])\n"), "std's contents list the built-in forms");
    let t = ask(14, "std", json!({"section": "lattices"}));
    assert!(t.contains("(fn gyroid"), "std by part of a section's banner gives the section: {}", cut(&t));
    let t = ask(18, "std", json!({"section": "belt"}));
    assert!(t.contains("(fn path-loop") && t.contains("below (belts and chains)"), "belts finds path tools and where the belts are: {}", cut(&t));
    let t = ask(32, "std", json!({"section": "Manufacturing checks"}));
    assert!(t.starts_with("From the reference"), "std's section named by a spec title: {}", cut(&t));
    let top = ask(11, "spec", json!({"section": "top-level"}));
    assert!(top.starts_with("## Top-level forms"), "{}", cut(&top));
}

#[test]
fn every_spec_section_fits_an_mcp_answer() {
    let heads: Vec<String> = Ink::new(["spec", "--contents"]).text().lines().map(|l| l.trim_start_matches('#').trim().to_string()).filter(|h| !h.is_empty()).collect();
    let sizes = par(heads.len(), |i| Ink::new(["spec", "--section", &heads[i]]).text().len());
    let over: Vec<_> = heads.iter().zip(&sizes).filter(|(_, n)| **n > 24000).collect();
    assert!(heads.len() > 30 && over.is_empty(), "split a section that doesn't fit into subsections: {over:?} ({} sections)", heads.len());
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to how the kernel rewrites a field (probes, frames, fixed params, constant folding)")]
fn a_rewrite_keeps_spatial_arithmetic_real() {
    const BOX: &str = "(box 10 10 10)";
    let probe = |field: &str, at: &str, head: &str| {
        format!("(import \"std\")\n{head}\n(def f (max {field} {BOX}))\n(require inside (subset {at} f))\n(require outside (disjoint {at} f))\n")
    };
    let cancel = "(- (- (+ 1e16 (+ (- x y) 0.5)) 1e16) 0.25)";
    let span = "(t-span 0 1s)";
    let frame = |radius: &str, head: &str, bodies: bool| {
        let disc = format!("(max (- (sqrt (+ (square x) (square y))) {radius}) (slab-z -1 1))");
        let ball = "(move (sphere 0.1) 1.25 0 0)";
        let parts = if bodies {
            format!(
                "(body disc (shape {disc}))\n(body ball (shape {ball}))\n(assembly root (instance a ball (at (rot-z (* 90 (/ t 1s))))) (instance b disc (at (rot-z (* 180 (/ t 1s))))))\n(def a (shape-of root/a))\n(def b (shape-of root/b))"
            )
        } else {
            format!("(def a (place {ball} (at (rot-z (* 90 (/ t 1s))))))\n(def b (place {disc} (at (rot-z (* 180 (/ t 1s))))))")
        };
        format!("(import \"std\")\n{head}\n(t-span 0 1s)\n{parts}\n(require apart (disjoint a b))\n(require gap (clearance a b 0.01))\n")
    };
    let real_radius = "(+ 1 (- (+ 1e16 (+ (- x (+ x p)) 0.5)) 1e16))";
    let (out, inn, overlap) = (&[("inside", "fails"), ("outside", "holds")][..], &[("inside", "holds"), ("outside", "fails")][..], &[("apart", "fails"), ("gap", "fails")][..]);
    let cases: Vec<(&str, String, Vec<&str>, &[(&str, &str)], bool)> = vec![
        ("equal-moving", probe(cancel, "(probe t t 0)", span), vec![], out, false),
        ("one-moving", probe("(- (- (+ 1e16 (+ (- x (/ t 1s)) 0.5)) 1e16) 0.25)", "(probe t 0 0)", span), vec![], out, false),
        ("moving-product", probe(cancel, "(probe (* 2 (/ t 1s)) (* 2 (/ t 1s)) 0)", span), vec![], out, false),
        ("ranged", probe(cancel, "(probe p p 0)", "(def p (ranged 0 1))"), vec![], out, false),
        ("tolerance", probe(cancel, "(probe p p 0)", "(param p 0.5 (tol -0.1 0.1))"), vec![], out, false),
        ("placed", probe(cancel, "(place (probe 0 0 0) (at (move (* 1mm/s t) (* 1mm/s t) 0)))", span), vec![], out, false),
        ("computed-big", probe("(- (- (+ big (+ (- x y) 0.5)) big) 0.25)", "(probe t t 0)", "(t-span 0 1s)\n(def big (* 1e100 1e100))"), vec![], out, false),
        ("at-moment", probe(cancel, "(probe t t 0)", span), vec!["--t", "0.5"], out, false),
        ("one-at-moment", probe("(- (- (+ 1e16 (+ (- x (/ t 1s)) 0.5)) 1e16) 0.25)", "(probe t 0 0)", span), vec!["--t", "0"], out, false),
        ("fixed-coordinate", probe("(- (- (+ 1e16 (+ y 0.5)) 1e16) 0.25)", "(probe t q 0)", "(t-span 0 1s)\n(param q 0)"), vec![], out, false),
        ("fixed-coordinate-twin", probe("(- (+ y 0.5) 0.25)", "(probe t q 0)", "(t-span 0 1s)\n(param q 0)"), vec![], out, true),
        ("tiny", probe("(- (/ (sqrt (square (* s (+ (- x y) 2)))) s) 1)", "(probe t t 0)", "(t-span 0 1s)\n(def s (* 1e-100 1e-100))"), vec![], out, false),
        ("huge", probe("(- (/ (sqrt (square (* s (+ (- x y) 0.5)))) s) 1)", "(probe t t 0)", "(t-span 0 1s)\n(def s (* 1e100 1e100))"), vec![], inn, false),
        ("frame-fields", frame(real_radius, "(param p 0)", false), vec![], overlap, false),
        ("frame-bodies", frame(real_radius, "(param p 0)", true), vec![], overlap, false),
        ("equal-twin", probe("(- (+ (- x y) 0.5) 0.25)", "(probe t t 0)", span), vec![], out, true),
        ("one-twin", probe("(- (+ (- x (/ t 1s)) 0.5) 0.25)", "(probe t 0 0)", span), vec![], out, true),
        ("ranged-twin", probe("(- (+ (- x y) 0.5) 0.25)", "(probe p p 0)", "(def p (ranged 0 1))"), vec![], out, true),
        ("moment-twin", probe("(- (+ (- x y) 0.5) 0.25)", "(probe t t 0)", span), vec!["--t", "0.5"], out, true),
        ("tiny-twin", probe("(- (sqrt (square (+ (- x y) 2))) 1)", "(probe t t 0)", span), vec![], out, true),
        ("huge-twin", probe("(- (sqrt (square (+ (- x y) 0.5))) 1)", "(probe t t 0)", span), vec![], inn, true),
        ("frame-twin", frame("1.5", "(param p 0)", false), vec![], overlap, true),
        ("frame-bodies-twin", frame("1.5", "(param p 0)", true), vec![], overlap, true),
        ("fixed-written", probe("fixed", "(probe t t 0)", "(t-span 0 1s)\n(def fixed (- (- (+ 1e16 0.5) 1e16) 0.25))"), vec![], inn, true),
        ("param-written", probe("fixed", "(probe t t 0)", "(t-span 0 1s)\n(param big 1e16)\n(def fixed (- (- (+ big 0.5) big) 0.25))"), vec![], inn, true),
    ];
    let s = Scratch::new("mcp-subst-real");
    let wrong: Vec<String> = par(cases.len(), |i| {
        let (name, text, opts, right, exact) = &cases[i];
        let s = &s;
        let tmp = s.join(format!("srv-{name}"));
        std::fs::create_dir_all(&tmp).unwrap();
        let mut srv = Server::start(ROOT, &tmp, &[("INK_NO_CACHE", "1")]);
        let (mut id, mut wrong) = (100, Vec::new());
        let file = s.model(&format!("{name}.ink"), text);
        let check = s.ink(["check", file.as_str()]).env("INK_NO_CACHE", "1").ok();
        let loose = |w: &Value| name.contains("bodies") && w.as_str().is_some_and(|w| w.contains("interval bounds of its field are"));
        assert!(check["warnings"].as_array().is_none_or(|ws| ws.iter().all(loose)), "{name}: {}", pretty(&check));
        for (claim, answer) in right.iter() {
            let mut args: Vec<&str> = vec!["require", file.as_str(), "--name", claim];
            args.extend(opts.iter());
            let cli = verdict(&s.ink(args).env("INK_NO_CACHE", "1").any()["requirements"][0]);
            let mut o = serde_json::Map::new();
            o.insert("name".into(), json!(claim));
            for kv in opts.chunks(2) {
                o.insert(kv[0].trim_start_matches("--").into(), kv[1].parse::<f64>().map_or(json!(kv[1]), |v| json!(v)));
            }
            id += 1;
            let (err, mcp) = srv.answer(id, json!({"command": "require", "file": file, "options": o}));
            let mcp = verdict(&mcp["requirements"][0]);
            assert!(!err && cli == mcp, "{name} {claim}: the command line says {cli}, MCP {mcp}");
            let ok = if *exact { cli == *answer } else { cli == *answer || cli == "unknown" || cli == format!("{answer} estimate") };
            if !ok {
                wrong.push(format!("{name} {claim}: {cli}, where it is {answer}{}", if *exact { "" } else { " or unknown" }));
            }
        }
        wrong
    })
    .concat();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn mcp_interfere_summarizes_many_overlaps_while_cli_keeps_full_pairs() {
    let s = Scratch::new("mcp-interfere-summary");
    // Build 2 subsystems with 20 overlapping pairs plus 1 floating part.
    let mut src = String::from("(import \"std\")\n(body bar (shape (box 200 10 10)))\n(body peg (shape (box 10 10 10)))\n");
    src.push_str("(assembly sub_a (instance rail bar)");
    for i in 0..10 {
        // Overlap rail along x, with slightly deeper overlap in y as i grows.
        src.push_str(&format!(" (instance p{i} peg (at (move {} {} 0)))", -90.0 + i as f64 * 18.0, 9.0 - i as f64 * 0.4));
    }
    src.push_str(")\n(assembly sub_b (instance rail bar)");
    for i in 0..10 {
        src.push_str(&format!(" (instance p{i} peg (at (move {} {} 0)))", -90.0 + i as f64 * 18.0, 8.5 - i as f64 * 0.3));
    }
    src.push_str(")\n(assembly root (instance a sub_a) (instance b sub_b (at (move 0 40 0))) (contact a b (box 1 1 1)) (instance floater peg (at (move 0 0 80))))\n");
    let file = s.model("many_clashes.ink", &src);

    // 1) CLI preserves full raw JSON pairs array unchanged.
    let cli = s.ink(["interfere", file.as_str()]).ok();
    assert!(cli.get("summary_mode").is_none(), "CLI must keep raw JSON: {}", pretty(&cli));
    let cli_pairs = cli["pairs"].as_array().expect("CLI pairs array");
    assert!(cli_pairs.len() >= 20, "expected >= 20 pairs, got {}", cli_pairs.len());
    assert_eq!(cli["overlapping_pairs"], 20);
    assert_eq!(cli["loose"], json!([["root/floater"]]));

    // 2) MCP returns compact grouped summary by default.
    let mut srv = Server::start(ROOT, &s, &[]);
    let (err, sum) = srv.answer(1, json!({"command": "interfere", "file": file}));
    assert!(!err, "{}", pretty(&sum));
    assert_eq!(sum["summary_mode"], true);
    assert_eq!(sum["overlapping_pairs"], 20);
    assert_eq!(sum["all_pairs_proven_clear"], false);
    assert_eq!(sum["verification_scope"], cli["verification_scope"]);
    assert!(sum.get("pairs").is_none(), "summary mode omits raw pairs: {}", pretty(&sum));
    assert_eq!(sum["loose"], json!([["root/floater"]]), "summary must preserve loose/floating parts");
    let top = sum["top_overlaps"].as_array().expect("top_overlaps array");
    assert_eq!(top.len(), 15, "top_overlaps capped at 15");
    assert!(top[0]["depth_mm"].as_f64().unwrap() >= top[14]["depth_mm"].as_f64().unwrap(), "top_overlaps sorted deepest first: {}", pretty(&sum["top_overlaps"]));
    let groups = sum["groups"].as_array().expect("groups array");
    assert_eq!(groups.len(), 2, "2 subsystem groups (a and b): {}", pretty(&sum["groups"]));
    assert!(sum["hint"].as_str().is_some_and(|h| h.contains("\"details\": true") && h.contains("filter")));

    // 3) MCP typed tool `ink_interfere` with details: true returns full raw pairs.
    let (err, raw_blocks) = srv.call_on(2, "ink_interfere", json!({"file": file, "details": true}));
    assert!(!err, "{}", cut(text(&raw_blocks)));
    let raw: Value = serde_json::from_str(text(&raw_blocks)).unwrap();
    assert!(raw.get("summary_mode").is_none());
    assert_eq!(raw["pairs"].as_array().unwrap().len(), cli_pairs.len());

    // 4) MCP typed tool `ink_interfere` with filter narrows to one subsystem.
    let (err, filt_blocks) = srv.call_on(3, "ink_interfere", json!({"file": file, "filter": "root/b"}));
    assert!(!err, "{}", cut(text(&filt_blocks)));
    let filt: Value = serde_json::from_str(text(&filt_blocks)).unwrap();
    assert_eq!(filt["filter"], "root/b");
    assert_eq!(filt["matched_overlapping_pairs"], 10);
    let (err, hidden) = srv.answer(4, json!({"command":"interfere", "file":file, "options":{"filter":"floater"}}));
    assert!(!err && hidden["matched_pairs"] == 0 && hidden["all_pairs_proven_clear"] == false, "{hidden}");
    assert!(filt["top_overlaps"].as_array().unwrap().iter().all(|r| r["pair"].to_string().contains("root/b")));

    // 5) `ink check` reports the floating part under `disconnected_parts` without polluting `warnings`.
    let chk = s.ink(["check", file.as_str()]).ok();
    assert_eq!(chk["disconnected_parts"]["groups"], json!([["root/floater"]]));
    // Without `verify` (the kernel's own `ink`), the note names only what runs.
    assert!(chk["disconnected_parts"]["note"].as_str().is_some_and(|n| n.contains("Run `ink interfere` to verify attachment.") && !n.contains("ink verify")), "{}", pretty(&chk));
    assert!(chk["warnings"].as_array().is_some_and(Vec::is_empty), "disconnected_parts must not break warnings: {}", pretty(&chk["warnings"]));

    // Connected assembly omits `disconnected_parts`.
    let connected = s.model("connected.ink", "(import \"std\")\n(body a (shape (box 10 10 10)))\n(assembly root (instance p1 a) (instance p2 a (at (move 10.5 0 0))))\n");
    let chk_ok = s.ink(["check", connected.as_str()]).ok();
    assert!(chk_ok.get("disconnected_parts").is_none(), "connected assembly must omit disconnected_parts: {}", pretty(&chk_ok));
}

#[test]
fn mcp_error_hints_and_compact_schemas_guide_next_fix() {
    let s = Scratch::new("mcp-ergonomics");
    let cat = s.join("cat");
    std::fs::create_dir_all(cat.join("parts/widget")).unwrap();
    let mut srv = Server::start_with_args(ROOT, &s, &[], &[("INK_PATH", cat.to_str().unwrap())]);
    srv.rpc(1, "initialize", json!({"protocolVersion": "2025-11-25"}));

    // Default tools/list strips x-unit/default noise and omits dedicated front tools from ink_run's enum.
    let tools = srv.rpc(2, "tools/list", json!({}))["result"]["tools"].as_array().cloned().unwrap();
    let check_props = tools.iter().find(|t| t["name"] == "ink_check").unwrap()["inputSchema"]["properties"].as_object().unwrap();
    for (k, prop) in check_props {
        assert!(prop.get("x-unit").is_none() && prop.get("default").is_none(), "default ink_check.{k} must omit x-unit/default: {prop}");
    }
    let run_ops: Vec<&str> =
        tools.iter().find(|t| t["name"] == "ink_run").unwrap()["inputSchema"]["properties"]["operation"]["enum"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(!run_ops.contains(&"check") && !run_ops.contains(&"help") && run_ops.contains(&"bounds") && run_ops.contains(&"interfere"), "{run_ops:?}");

    // New help topics for wiring and print are served directly via ink_help.
    for (id, topic, needle) in [(3, "wiring", "wire-bundle"), (4, "print", "print.fit")] {
        let (err, c) = srv.call_on(id, "ink_help", json!({"topic": topic}));
        assert!(!err && text(&c).contains(needle), "{topic}: {}", cut(text(&c)));
    }

    // 1) Unresolved catalog import (with INK_PATH set) directs the agent to search via `ink parts`.
    let bad_cat = s.model("bad_cat.ink", "(import \"std\")\n(import \"parts/widget/MISSING.ink\" as t)\n(body b (shape (box 10 10 10)))\n");
    let (err, c) = srv.call_on(5, "ink_check", json!({"file": bad_cat}));
    let cat_j: Value = serde_json::from_str(text(&c)).unwrap();
    assert!(err && cat_j.get("coverage").is_none() && cat_j["error"]["hint"].as_str().is_some_and(|h| h.contains("ink parts")), "{cat_j}");

    // 2) Bad (move ...) arity in shape and placement contexts explains the required dz coordinate.
    let bad_move = s.model("bad_move.ink", "(import \"std\")\n(body b (shape (move (box 10 10 10) 5 6)))\n");
    let (err, c) = srv.call_on(6, "ink_check", json!({"file": bad_move}));
    let move_j: Value = serde_json::from_str(text(&c)).unwrap();
    assert!(err && move_j["error"]["hint"].as_str().is_some_and(|h| h.contains("dz even in 2D")), "{move_j}");

    let bad_at = s.model("bad_at.ink", "(import \"std\")\n(body b (shape (box 10 10 10)) (frame f (at (move 5 6))))\n");
    let (err, c) = srv.call_on(7, "ink_check", json!({"file": bad_at}));
    let at_j: Value = serde_json::from_str(text(&c)).unwrap();
    assert!(err && at_j["error"]["hint"].as_str().is_some_and(|h| h.contains("dz even in 2D")), "{at_j}");

    // 3) Clearance violation blocker names the worst overlapping pair, depth, witness, and fix options.
    let clash = s.model(
        "clash.ink",
        "(import \"std\")\n(body a (shape (box 20 20 10)))\n(body b (shape (box 20 20 10)))\n(assembly root (instance p1 a) (instance p2 b (at (move 15 0 0))))\n",
    );
    let (err, c) = srv.call_on(8, "ink_check", json!({"file": clash, "stage": "proof"}));
    let clash_j: Value = serde_json::from_str(text(&c)).unwrap();
    let detail = clash_j["blockers"][0]["detail"].as_str().unwrap_or("");
    assert!(
        !err && clash_j["verdict"] == "failed" && detail.contains("root/p1 and root/p2 overlap") && detail.contains("mm at [") && detail.contains("(contact ...)"),
        "{clash_j}"
    );
    // Staged applied_scope omits unused null fields while preserving required keys.
    assert!(clash_j["applied_scope"].get("deadline_ms").is_none() && clash_j["applied_scope"].get("dfm_process").is_none(), "{clash_j}");
    assert_eq!(srv.close().code(), Some(0));
}
