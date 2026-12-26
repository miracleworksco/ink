//! The worker that answers `ink mcp`'s file commands one after another (src/mcp/worker.rs):
//! what it answers is what a call's own process answers, and a call on it is cancelled, stopped,
//! crashes and ends with the server as one in a process of its own.

use super::*;

/// A tool call's result with its timings dropped, and whether a proof was read back: what two runs of the same call share.
fn timeless(mut r: Value) -> Value {
    fn strip(v: &mut Value) {
        match v {
            Value::Object(m) => {
                m.retain(|k, _| k != "ms" && k != "cached" && !k.ends_with("_ms"));
                m.values_mut().for_each(strip);
            }
            Value::Array(l) => l.iter_mut().for_each(strip),
            _ => {}
        }
    }
    for c in r["result"]["content"].as_array_mut().into_iter().flatten() {
        if let Some(t) = c["text"].as_str()
            && let Ok(mut j) = serde_json::from_str::<Value>(t)
        {
            strip(&mut j);
            c["text"] = json!(j.to_string());
        }
    }
    strip(&mut r["result"]["structuredContent"]);
    r
}

#[cfg(target_os = "linux")]
fn worker_of(srv: &Server) -> Option<u32> {
    srv.calls_with("mcp-worker").first().copied()
}

#[test]
#[cfg(target_os = "linux")]
fn mcp_file_commands_are_answered_by_one_worker_as_by_their_own_processes() {
    let s = Scratch::new("mcp-worker-same");
    let shelf = fixture("shelf.ink");
    let moving = s.model("moving.ink", "(import \"std\")\n(body a (shape (move (sphere 1) (* 10 (/ t 1s)) 0 0)))\n(body b (shape (move (sphere 1) 1 0 0)))\n");
    let broken = s.model("broken.ink", "(import \"std\")\n(body a (shape (sphere 1))\n");
    let claims = s.model("claims.ink", "(import \"std\")\n(body b (shape (sphere 4)))\n(require small (within (sphere 4) (-5 -5 -5) (5 5 5)) (accuracy 0.1))\n");
    let calls = [
        json!({"command": "check", "file": shelf}),
        json!({"command": "check", "file": shelf}),
        json!({"command": "check", "file": moving}),
        json!({"command": "eval", "file": shelf, "options": {"points": [[0, 0, 0], [1, 2, 3]]}}),
        json!({"command": "eval", "file": shelf, "options": {"points": "-"}}),
        json!({"command": "require", "file": claims}),
        json!({"command": "interfere", "file": moving, "options": {"t-span": "0:1"}}),
        json!({"command": "check", "file": shelf, "options": {"bogus": 1}}),
        json!({"command": "check", "file": broken}),
        json!({"command": "check", "file": s.path("absent.ink")}),
        json!({"command": "help", "options": {}}),
    ];
    let answers = |env: &[(&str, &str)]| {
        let mut srv = Server::start(ROOT, &s, env);
        let mut workers = vec![];
        let out: Vec<Value> = calls
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let r = srv.rpc(i as u64 + 1, "tools/call", json!({"name": "ink", "arguments": c}));
                workers.push(worker_of(&srv));
                timeless(r)
            })
            .collect();
        (out, workers)
    };
    // Each its own answer cache, empty: the same calls find the same answers there.
    let (own_cache, worker_cache) = (s.path("cache-own"), s.path("cache-worker"));
    let (own, none) = answers(&[("INK_MCP_COLD", "1"), ("XDG_CACHE_HOME", &own_cache)]);
    let (worker, pids) = answers(&[("XDG_CACHE_HOME", &worker_cache)]);
    assert!(none.iter().all(Option::is_none), "INK_MCP_COLD: every call in a process of its own: {none:?}");
    assert!(pids[0].is_some() && pids.iter().all(|p| *p == pids[0]), "one worker answers every file command, kept between them: {pids:?}");
    for (k, (a, b)) in own.iter().zip(&worker).enumerate() {
        assert_eq!(a, b, "call {}: {} answers as its own process does", k + 1, calls[k]);
    }
    assert!(worker[4]["result"]["isError"] == true, "--points - reads the worker's empty input, not its calls: {}", pretty(&worker[4]));
}

#[test]
#[cfg(target_os = "linux")]
fn mcp_a_call_on_the_worker_is_cancelled_stopped_and_crashes_as_its_own_process_does() {
    let s = Scratch::new("mcp-worker-stop");
    let never = never_ending(&s);
    let shelf = fixture("shelf.ink");
    let mut srv = Server::start(ROOT, &s, &[]);
    let check = json!({"name": "ink", "arguments": {"command": "check", "file": never}});
    srv.send(json!({"id": 1, "method": "tools/call", "params": check}));
    let first = until(|| worker_of(&srv)).expect("no worker for the call");
    let blocked = || std::fs::read_to_string(format!("/proc/{first}/status")).ok()?.lines().find_map(|l| l.strip_prefix("SigBlk:").map(|v| v.trim().to_string()));
    let clear = until(|| (blocked().as_deref() == Some("0000000000000000")).then_some(()));
    assert!(clear.is_some(), "the worker runs with no signal blocked: {:?}", blocked());
    // Another call while it answers runs in a process of its own.
    let (err, c) = srv.answer(2, json!({"command": "check", "file": shelf}));
    assert!(!err && c["ok"] == true && worker_of(&srv) == Some(first), "a call while the worker is busy is answered beside it: {}", pretty(&c));
    srv.send(json!({"method": "notifications/cancelled", "params": {"requestId": 1}}));
    let gone = until(|| (!srv.calls_with("mcp-worker").contains(&first)).then_some(()));
    assert!(gone.is_some() && srv.rpc(3, "ping", json!({}))["id"] == 3, "a cancelled call's worker is killed, and the call not answered");
    // A call that comes before the cancelled one has let go of its worker is answered in a process of its own.
    let second = until(|| {
        let (err, c) = srv.answer(4, json!({"command": "check", "file": shelf}));
        assert!(!err && c["ok"] == true, "a call after a cancelled one is answered: {}", pretty(&c));
        worker_of(&srv)
    });
    assert!(second.is_some_and(|p| p != first), "the calls after it start another worker: {first} then {second:?}");
    let stopped = srv.rpc(5, "tools/call", json!({"name": "ink", "arguments": {"command": "check", "file": never, "timeout_s": 2}}));
    let t = stopped["result"]["content"][0]["text"].as_str().unwrap_or("");
    assert!(
        stopped["result"]["isError"] == true && t.contains("stopped after") && !srv.calls_with("mcp-worker").contains(&second.unwrap()),
        "a call past its timeout_s is stopped, its worker killed: {}",
        pretty(&stopped)
    );
    srv.send(json!({"id": 6, "method": "tools/call", "params": check}));
    let third = until(|| worker_of(&srv)).expect("no worker for the call");
    signal("ABRT", third);
    let crash = srv.next();
    assert!(
        crash["id"] == 6 && crash["error"]["code"] == -32603 && crash["error"]["message"].as_str().is_some_and(|m| m.contains("crashed (killed by signal 6)")),
        "a crashed worker is a JSON-RPC error saying so: {}",
        pretty(&crash)
    );
    let (err, c) = srv.answer(7, json!({"command": "check", "file": shelf}));
    assert!(!err && c["ok"] == true, "and the next call is answered: {}", pretty(&c));
    let idle = worker_of(&srv).expect("an idle worker");
    assert!(srv.close().success(), "ink mcp ends with its input");
    assert!(until(|| (!std::path::Path::new(&format!("/proc/{idle}")).exists() || cmdline(idle).is_empty()).then_some(())).is_some(), "its idle worker ends with it");
}

#[test]
#[cfg(target_os = "linux")]
fn mcp_a_call_stopped_by_its_own_limit_leaves_the_worker_as_a_new_process() {
    let s = Scratch::new("mcp-worker-fresh");
    let shelf = fixture("shelf.ink");
    let claims = s.model("claims.ink", "(import \"std\")\n(body b (shape (sphere 4)))\n(require small (within (sphere 4) (-5 -5 -5) (5 5 5)) (accuracy 0.1))\n");
    let calls = [
        json!({"command": "check", "file": shelf, "options": {"timeout": 0.000001}}),
        json!({"command": "check", "file": shelf}),
        json!({"command": "require", "file": claims, "options": {"timeout": 0.000001}}),
        json!({"command": "require", "file": claims}),
    ];
    let run = |env: &[(&str, &str)]| {
        let mut srv = Server::start(ROOT, &s, env);
        let mut pids = vec![];
        let out: Vec<Value> = calls
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let r = timeless(srv.rpc(i as u64 + 1, "tools/call", json!({"name": "ink", "arguments": c})));
                pids.push(worker_of(&srv));
                r
            })
            .collect();
        (out, pids)
    };
    let (own_cache, worker_cache) = (s.path("cache-own"), s.path("cache-worker"));
    let (own, _) = run(&[("INK_MCP_COLD", "1"), ("XDG_CACHE_HOME", &own_cache)]);
    let (worker, pids) = run(&[("XDG_CACHE_HOME", &worker_cache)]);
    let said = |r: &Value| r["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
    assert!(said(&worker[0]).contains("\"stopped\":true"), "a call past its own --timeout is stopped: {}", pretty(&worker[0]));
    assert!(!said(&worker[1]).contains("stopped") && !said(&worker[3]).contains("stopped"), "the next call starts with no deadline passed: {}", pretty(&worker[1]));
    assert!(pids[0].is_some() && pids[0] == pids[1], "a check stopped while loading leaves the worker for the next call: {pids:?}");
    for (k, (a, b)) in own.iter().zip(&worker).enumerate() {
        assert_eq!(a, b, "call {}: {} answers as its own process does", k + 1, calls[k]);
    }
}

#[test]
fn edit_clearance_tracks_imports_overrides_and_contact_in_one_worker() {
    let s = Scratch::new("mcp-edit-clearance");
    let mut warm = Server::start(ROOT, &s, &[("INK_CACHE_DIR", &s.path("warm"))]);
    let mut cold = Server::start(ROOT, &s, &[("INK_MCP_COLD", "1"), ("INK_NO_CACHE", "1")]);
    let mut check = |stage: &str, width: u32, param: Option<&str>, contact: &str, overlaps: u32| {
        s.model("insert.ink", &format!("(import \"std\") (body insert (shape (box {width} 2 2)))"));
        let file = s.model(
            "fit.ink",
            &format!(
                r#"(import "std") (import "insert.ink")
                (param dx 2.25 (tol -1 0)) (param angle 23)
                (body stop (shape (box 2 2 2)))
                (assembly fit (instance a insert) (instance b stop (at (move dx 0 0))) {contact})
                (assembly root (instance pair fit (at (rot-z angle) (move 10 5 0))))"#
            ),
        );
        let mut args = json!({"file": file, "stage": stage});
        if let Some(p) = param {
            args["param"] = json!(p);
        }
        let ask = |server: &mut Server| {
            let r = timeless(server.rpc(1, "tools/call", json!({"name": "ink_check", "arguments": args})));
            serde_json::from_str::<Value>(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let result = ask(&mut warm);
        assert_eq!(result["checks"]["clearance"]["overlapping_pairs"], overlaps, "{result}");
        assert_eq!(result, ask(&mut cold));
        result["revision"].clone()
    };
    let original = check("edit", 2, None, "", 0);
    assert_eq!(check("proof", 2, None, "", 1), original);
    assert_ne!(check("edit", 4, None, "", 1), original);
    assert_eq!(check("edit", 2, None, "", 0), original);
    assert_eq!(check("edit", 2, Some("dx=1"), "", 1), original);
    check("edit", 2, Some("dx=1"), "(contact a b (box 8 8 8))", 0);
    check("edit", 2, Some("dx=1"), "", 1);
    assert_eq!(check("edit", 2, None, "", 0), original);
}
