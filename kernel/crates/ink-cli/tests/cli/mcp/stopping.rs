use super::*;

#[test]
#[cfg(target_os = "linux")]
fn mcp_a_call_never_ending_is_cancelled_and_one_crashing_is_an_error() {
    let s = Scratch::new("mcp-cancel");
    let never = never_ending(&s);
    // Each call in a process of its own, found by its command line (the worker's: worker.rs).
    let mut srv = Server::start(ROOT, &s, &[("INK_MCP_COLD", "1")]);
    let check = json!({"name": "ink", "arguments": {"command": "check", "file": never}});
    srv.send(json!({"id": 8, "method": "tools/call", "params": check}));
    assert!(srv.rpc(9, "ping", json!({}))["id"] == 9, "answers while a call runs");
    let kid = until(|| srv.calls_with(&never).first().copied()).expect("no process for the call");
    // Read until clear: glibc blocks every signal for a moment while a thread starts.
    let blocked = || std::fs::read_to_string(format!("/proc/{kid}/status")).ok()?.lines().find_map(|l| l.strip_prefix("SigBlk:").map(|v| v.trim().to_string()));
    let clear = until(|| (blocked().as_deref() == Some("0000000000000000")).then_some(()));
    assert!(clear.is_some(), "a call's process runs with no signal blocked: {:?}", blocked());
    srv.send(json!({"method": "notifications/cancelled", "params": {"requestId": 8}}));
    let gone = until(|| srv.calls_with(&never).is_empty().then_some(()));
    assert!(gone.is_some() && srv.rpc(10, "ping", json!({}))["id"] == 10, "a cancelled call's process is killed, and the call not answered");
    srv.send(json!({"id": 16, "method": "tools/call", "params": check}));
    let kid = until(|| srv.calls_with(&never).first().copied()).expect("no process for the call");
    signal("ABRT", kid);
    let crash = srv.next();
    assert!(
        crash["id"] == 16 && crash["error"]["code"] == -32603 && crash["error"]["message"].as_str().is_some_and(|m| m.contains("crashed (killed by signal 6)")),
        "a crashed command is a JSON-RPC error saying so: {}",
        pretty(&crash)
    );
}

#[cfg(target_os = "linux")]
fn first_done(srv: &Server, file: &str) -> Option<(u32, String)> {
    let pid = *srv.calls_with(file).first()?;
    let env = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    let log = String::from_utf8_lossy(env.split(|&b| b == 0).find_map(|v| v.strip_prefix(b"INK_PROGRESS="))?).into_owned();
    let lines = progress(&log);
    let done = lines.iter().position(|l| l.get("done").is_some())?;
    lines[done..].iter().any(|l| l.get("running").is_some()).then_some((pid, log))
}

#[cfg(target_os = "linux")]
fn progress(log: &str) -> Vec<Value> {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let whole = text.rsplit_once('\n').map_or("", |(w, _)| w);
    whole.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

#[cfg(target_os = "linux")]
fn stop_after_first(srv: &Server, file: &str, by: Instant) -> bool {
    until_by(by, || first_done(srv, file)).is_some_and(|(pid, log)| stop_call(pid, by) && progress(&log).iter().filter(|l| l.get("done").is_some()).count() == 1)
}

#[cfg(target_os = "linux")]
const SLOW_CLAIM: &str = "(def cloud (fold min inf (map (lambda (k) (sphere (+ 4 (* 0.00001 k)))) (range 1500))))\n\
     (require NAME (subset cloud (- (place cloud (at (rot-z 30))) 0.01)) (accuracy 0.00001))\n";

#[cfg(target_os = "linux")]
const FIRST_LIMIT: u64 = 4;

#[test]
#[cfg(target_os = "linux")]
fn mcp_a_call_stopped_at_its_limit_gives_what_finished() {
    let s = Scratch::new("mcp-limit");
    let never = never_ending(&s);
    let claims =
        s.model("slow-claims.ink", &format!("(import \"std\")\n(require small (within (sphere 4) (-5 -5 -5) (5 5 5)) (accuracy 0.1))\n{}", SLOW_CLAIM.replace("NAME", "inside")));
    let call = |args: Value| json!({"name": "ink", "arguments": args});
    let mut limit: u64 = FIRST_LIMIT;
    let (mut srv, replies, notes) = loop {
        let mut srv = Server::start(ROOT, &s, &[("INK_NO_CACHE", "1"), ("INK_MCP_COLD", "1")]);
        let sent = Instant::now();
        srv.send(
            json!({"id": 1, "method": "tools/call", "params": call(json!({"command": "require", "file": claims, "options": {"t-span": "0:1", "res": 0.05}, "timeout_s": limit}))}),
        );
        let mut p3 = call(json!({"command": "check", "file": never, "timeout_s": limit}));
        p3["_meta"] = json!({"progressToken": "long"});
        srv.send(json!({"id": 3, "method": "tools/call", "params": p3}));
        let by = sent + Duration::from_secs(limit - 3);
        let stopped = stop_after_first(&srv, &claims, by);
        let (mut replies, mut notes) = (std::collections::BTreeMap::new(), vec![]);
        while replies.len() < 2 {
            let m = srv.next();
            match m["id"].as_u64() {
                Some(id) => _ = replies.insert(id, m["result"].clone()),
                None => notes.push(m),
            }
        }
        if stopped || limit >= 256 {
            break (srv, replies, notes);
        }
        limit *= 2;
    };
    let secs: Vec<u64> =
        notes.iter().map(|n| n["params"]["message"].as_str().and_then(|m| m.split("running for ").nth(1)).and_then(|r| r.split(' ').next()?.parse().ok()).unwrap_or(0)).collect();
    let mut sorted = secs.clone();
    sorted.sort();
    assert!(
        !notes.is_empty()
            && notes.iter().all(|n| n["method"] == "notifications/progress" && n["params"]["progressToken"] == "long")
            && secs[0] > 0
            && secs == sorted
            && secs[secs.len() - 1] <= limit,
        "a long call reports progress, its seconds as they pass: {notes:?}"
    );
    let t3 = replies[&3]["content"][0]["text"].as_str().unwrap_or("");
    let stopped = t3.split("stopped after ").nth(1).and_then(|r| r.split(' ').next()?.parse::<u64>().ok());
    assert!(
        replies[&3]["isError"] == true && stopped.is_some_and(|s| s >= limit) && srv.calls_with(&never).is_empty(),
        "a call past its timeout_s is stopped, its process killed: {}",
        pretty(&replies[&3])
    );
    let answer = |t: &str| t.find("\n{").map_or(Value::Null, |i| serde_json::from_str(&t[i..]).unwrap_or(Value::Null));
    let t1 = replies[&1]["content"][0]["text"].as_str().unwrap_or("");
    let a = answer(t1);
    let (fin, row) = (&a["finished"], &a["requirements"][0]);
    assert!(
        replies[&1]["isError"] == true
            && a["ok"] == true
            && a["stopped"] == true
            && t1.contains("1 of 2 requirements done")
            && fin["counts"] == json!({"yes": 1})
            && fin["running_when_stopped"] == "inside"
            && fin["slowest"][0]["name"] == "small"
            && row["from"].as_str().is_some_and(|s| s.ends_with(":2"))
            && row.get("res").is_some()
            && row["accuracy"] == 0.1
            && t1.contains("Most of the time went to inside")
            && t1.contains("(name inside)")
            && t1.contains("Nothing is cached here"),
        "a call stopped at its limit gives what finished as the answer gives it, and what took the time: {}",
        &t1[..t1.floor_char_boundary(1200)]
    );
    let mine = srv.dir(&s);
    let there = mine.is_dir();
    signal("TERM", srv.pid());
    let st = srv.wait();
    assert!(there && st.code() == Some(143) && !mine.exists(), "SIGTERM ends it, its files removed: {st:?}, its directory there before: {there}");
}

#[test]
#[cfg(target_os = "linux")]
fn mcp_a_call_stopped_keeps_what_was_asked_at_one_moment() {
    let s = Scratch::new("mcp-limit-moment");
    let claims = s.model("moment-claims.ink", &format!("(import \"std\")\n(require instant (value t >= 0s))\n{}", SLOW_CLAIM.replace("NAME", "heavy")));
    let mut limit: u64 = FIRST_LIMIT;
    let reply = loop {
        let mut srv = Server::start(ROOT, &s, &[("INK_NO_CACHE", "1"), ("INK_MCP_COLD", "1")]);
        let sent = Instant::now();
        srv.send(json!({"id": 1, "method": "tools/call", "params": {"name": "ink", "arguments": {"command": "require", "file": claims, "timeout_s": limit}}}));
        let by = sent + Duration::from_secs(limit - 3);
        let stopped = stop_after_first(&srv, &claims, by);
        let reply = srv.next();
        if stopped || limit >= 256 {
            break reply;
        }
        limit *= 2;
    };
    let t = reply["result"]["content"][0]["text"].as_str().unwrap_or("");
    let a: Value = t.find("\n{").map_or(Value::Null, |i| serde_json::from_str(&t[i..]).unwrap_or(Value::Null));
    let instant = a["requirements"].as_array().and_then(|r| r.iter().find(|r| r["name"] == "instant")).cloned().unwrap_or_default();
    assert!(
        a["stopped"] == true
            && instant["status"] == "holds"
            && instant["one_moment"] == 0.0
            && a["note"].as_str().is_some_and(|n| n.contains("claim instant at t = 0"))
            && a["finished"]["left_estimated"][0]["name"] == "heavy"
            && a["finished"]["left_estimated"][0]["cost_estimate"]["basis"].as_str().is_some_and(|b| b.contains("a proof")),
        "{}",
        &t[..t.floor_char_boundary(1500)]
    );
}

#[test]
#[cfg(target_os = "linux")]
fn mcp_ended_while_calls_start_leaves_none_of_their_processes() {
    let s = Scratch::new("mcp-term");
    let never = never_ending(&s);
    let mut srv = Server::unread(ROOT, &s);
    let lines: String = (0..30)
        .map(|i| format!("{}\n", json!({"jsonrpc": "2.0", "id": i, "method": "tools/call", "params": {"name": "ink", "arguments": {"command": "check", "file": never}}})))
        .collect();
    srv.write(&lines);
    let t = Instant::now();
    while srv.calls_with("mcp-worker").is_empty() {
        assert!(t.elapsed() < Duration::from_secs(60), "no call started in 60 s");
    }
    let workers = srv.calls_with("mcp-worker");
    signal("TERM", srv.pid());
    srv.wait();
    let alive = |p: &u32| std::fs::read_to_string(format!("/proc/{p}/stat")).is_ok_and(|st| !st.contains(") Z "));
    let running = || running_with(&never).into_iter().chain(workers.iter().copied().filter(alive)).collect::<Vec<u32>>();
    // A process killed as the server ends may still be exiting a moment after it (a loaded
    // machine's teardown); one left running loads its model for ever, so it is still here.
    let gone = until_by(Instant::now() + Duration::from_secs(20), || running().is_empty().then_some(()));
    let left = if gone.is_some() { Vec::new() } else { running() };
    for &p in &left {
        signal("KILL", p);
    }
    assert!(left.is_empty(), "processes left running: {left:?}");
}
