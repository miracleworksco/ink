use super::*;

#[test]
fn mcp_initializes_lists_its_tool_and_ends_with_its_input() {
    let s = Scratch::new("mcp-protocol");
    let mut srv = Server::start(ROOT, &s, &[]);
    let init = srv.rpc(1, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "cli-test", "version": "0"}}));
    let tools = srv.rpc(2, "tools/list", json!({}));
    let (init, tools) = (&init["result"], &tools["result"]["tools"]);
    let instr = init["instructions"].as_str().unwrap_or("");
    let tools_bytes = serde_json::to_string(tools).unwrap().len();
    assert!(
        init["capabilities"] == json!({"tools": {"listChanged": false}})
            && instr.contains("spec")
            && instr.contains("Tour")
            && !instr.contains("## Tour")
            && instr.len() < 1000
            && !instr.contains("verify")
            && !instr.contains("viewer_snapshot")
            && tools_bytes < 20_000
            && tools[0]["name"] == "ink"
            && tools[1]["name"] == "ink_write"
            && tools[0]["inputSchema"]["properties"].get("query").is_none()
            && tools[0]["inputSchema"]["properties"]["file"]["description"].as_str().is_some_and(|d| !d.contains("words"))
            && !instr.contains("query")
            && tools[0]["inputSchema"]["properties"]["command"]["enum"].as_array().is_some_and(|e| e.contains(&json!("require"))),
        "initializes with lean instructions ({} B) and compact tools/list ({tools_bytes} B): {}",
        instr.len(),
        pretty(init)
    );
    let (err, c) = srv.call(20, json!({"command": "help", "file": "eval"}));
    let desc = tools[0]["description"].as_str().unwrap_or("");
    assert!(
        !err && text(&c).contains("--keys")
            && !desc.contains("\"keys\": ")
            && desc.ends_with("\nhelp: file COMMAND gives its options.")
            && !desc.contains("keep only these keys")
            && desc.len() < 120 * desc.matches('\n').count(),
        "the generic ink description ({} characters, {} lines: within 120 a line) omits duplicated option blobs; help explains options: {}",
        desc.len(),
        desc.matches('\n').count(),
        &desc[desc.floor_char_boundary(desc.len().saturating_sub(300))..]
    );
    let init = srv.rpc(7, "initialize", json!({"protocolVersion": "2099-01-01"}));
    assert!(init["result"]["protocolVersion"] == "2025-11-25", "a protocol version it does not serve gets its newest: {}", pretty(&init));
    let src = format!("(import \"std\")\n{}(body b (shape (sphere 1)))\n", (0..3000).map(|k| format!("(fn helper-number-{k} (x) (+ x {k}))\n")).collect::<String>());
    let big = s.model("many-fns.ink", &src);
    let (err, c) = srv.call(16, json!({"command": "check", "file": big}));
    let t = text(&c);
    let d: Value = serde_json::from_str(t).unwrap_or_else(|e| panic!("a shortened answer is whole JSON ({e}): {}", cut(t)));
    let fns = if d["fns"].as_array().map(Vec::len) == Some(1) { d["fns"][0].clone() } else { json!({}) };
    let full = d["shortened"].as_str().unwrap_or("").rsplit(" is in ").next().unwrap().split(": read it with").next().unwrap().to_string();
    let saved: Value = std::fs::read_to_string(&full).ok().and_then(|f| serde_json::from_str(&f).ok()).unwrap_or_default();
    assert!(
        !err && t.len() <= 24000
            && fns["items"] == 3000
            && fns["first"].as_array().map(Vec::len) == Some(3)
            && d["bodies"][0]["name"] == "b"
            && saved["fns"].as_array().map(Vec::len) == Some(3000),
        "a long answer is shortened to whole JSON, the full one saved ({full}): {}",
        cut(t)
    );
    let st = srv.close();
    assert!(st.code() == Some(0), "exits when its input ends: {st:?}");
    let mine = srv.dir(&s);
    assert!(Path::new(&full).parent() == Some(&*mine) && !mine.exists(), "its files ({full}) are in {mine:?}, removed when its input ends");
}

#[test]
fn an_oversized_inventory_keeps_the_proof_verdict_in_text() {
    let s = Scratch::new("mcp-proof-inventory");
    let mut src = String::from("(import \"std\") (param gap 0 (cases -2))\n");
    let mut assembly = String::from("(assembly root");
    for i in 0..125 {
        let name = format!("pin{i}{}", "x".repeat(190));
        src += &format!("(body {name} (shape (box 4 4 4)))\n");
        let shift = if i == 0 { "0" } else { "gap" };
        assembly += &format!(" (instance p{i} {name} (at (move (+ {} {shift}) 0 0)))", i as f64 * 4.5);
    }
    let file = s.model("pins.ink", &(src + &assembly + ")"));
    let mut srv = Server::start(ROOT, &s, &[]);
    let reply = srv.rpc(1, "tools/call", json!({"name":"ink_check","arguments":{"file":file,"stage":"proof"}}));
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    let shown: Value = serde_json::from_str(text).unwrap();
    assert!(text.len() <= 24000 && shown["shortened"].is_string());
    assert_eq!(shown["verdict"], "incomplete", "{text}");
    assert_eq!(shown["blockers"][0]["reason"], "missing_scope", "{text}");
}

#[test]
fn mcp_answers_the_revision_asked_or_its_newest() {
    let s = Scratch::new("mcp-revisions");
    let mut srv = Server::start(ROOT, &s, &[]);
    let asked =
        [("2025-11-25", "2025-11-25"), ("2025-06-18", "2025-06-18"), ("2025-03-26", "2025-03-26"), ("2024-11-05", "2024-11-05"), ("2099-01-01", "2025-11-25"), ("", "2025-11-25")];
    for (id, (asked, got)) in asked.into_iter().enumerate() {
        let params = match asked {
            "" => json!({}),
            v => json!({"protocolVersion": v, "capabilities": {}, "clientInfo": {"name": "cli-test", "version": "0"}}),
        };
        let r = &srv.rpc(id as u64 + 1, "initialize", params)["result"];
        assert!(
            r["protocolVersion"] == got && r["capabilities"] == json!({"tools": {"listChanged": false}}) && r["serverInfo"]["name"] == "ink" && r["instructions"].is_string(),
            "asked {asked:?}, it answers {got}, with tools its one capability: {}",
            pretty(r)
        );
    }
    srv.send(json!({"method": "notifications/initialized"}));
    let unknown = srv.rpc(10, "resources/list", json!({}));
    assert!(unknown["id"] == 10 && unknown["error"]["code"] == -32601, "a notification is not answered, and a method it does not serve is an error: {}", pretty(&unknown));
    let tool = srv.rpc(11, "tools/call", json!({"name": "ink_nothing", "arguments": {}}));
    assert!(tool["error"]["code"] == -32602 && tool["error"]["message"].as_str().is_some_and(|m| m.contains("unknown tool")), "{}", pretty(&tool));
    let bad_args = srv.rpc(12, "tools/call", json!({"name": "ink_check", "arguments": ["shelf.ink"]}));
    assert!(bad_args["error"]["code"] == -32602, "non-object tools/call arguments are -32602: {}", pretty(&bad_args));
    // 2025-11-25 rejects JSON-RPC batches; 2025-03-26 accepts them after handshake.
    let batch = json!([
        {"jsonrpc": "2.0", "id": 20, "method": "ping"},
        {"jsonrpc": "2.0", "id": true, "method": "ping"},
        {"jsonrpc": "2.0", "id": 21, "method": "tools/list"},
    ]);
    srv.write(&format!("{batch}\n"));
    let rejected = srv.next();
    assert!(rejected["error"]["code"] == -32600, "2025-11-25 rejects batches: {}", pretty(&rejected));
    let r = &srv.rpc(30, "initialize", json!({"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "cli-test", "version": "0"}}))["result"];
    assert_eq!(r["protocolVersion"], "2025-03-26");
    srv.send(json!({"method": "notifications/initialized"}));
    srv.write(&format!("{batch}\n"));
    let accepted = srv.next();
    let arr = accepted.as_array().unwrap_or_else(|| panic!("2025-03-26 answers a batch as an array: {}", pretty(&accepted)));
    assert!(
        arr.len() == 3 && arr[0]["id"] == 20 && arr[1]["id"].is_null() && arr[1]["error"]["code"] == -32600 && arr[2]["id"] == 21 && arr[2]["result"]["tools"].is_array(),
        "{}",
        pretty(&accepted)
    );
}

#[test]
fn mcp_answers_every_request_it_read_before_its_input_closed() {
    let s = Scratch::new("mcp-eof");
    let mut srv = Server::start(ROOT, &s, &[]);
    let call = json!({"name": "ink", "arguments": {"command": "require", "file": fixture("sphere.ink")}});
    srv.write(
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": call}),
        ]
        .iter()
        .map(|m| format!("{m}\n"))
        .collect::<String>(),
    );
    let st = srv.close();
    let ids: Vec<Value> = (0..3).map(|_| srv.next()).map(|r| r["id"].clone()).collect();
    assert!(st.code() == Some(0) && ids == [json!(1), json!(2), json!(3)], "{st:?}: {ids:?}");
}

#[test]
fn mcp_an_error_comes_back_compact() {
    let s = Scratch::new("mcp-compact-error");
    let mut srv = Server::start(ROOT, &s, &[]);
    for (id, args) in [(1, json!({"command": "check", "file": "no-such-file.ink"})), (2, json!({"command": "check", "file": fixture("sphere.ink"), "options": {"bogus": 1}}))] {
        let (err, c) = srv.call(id, args);
        let t = text(&c);
        assert!(err && t.trim_end().lines().count() == 1, "an error is one line, as an answer is: {t}");
    }
}

#[test]
fn mcp_attaches_structured_content_for_2025_06_18_and_newer() {
    let s = Scratch::new("mcp-structured");
    let sphere = fixture("sphere.ink");
    let mut srv = Server::start(ROOT, &s, &[]);

    // Before initialize, structuredContent is omitted.
    let raw = srv.rpc(1, "tools/call", json!({"name": "ink_check", "arguments": {"file": sphere}}));
    assert!(raw["result"]["isError"] == false && raw["result"].get("structuredContent").is_none(), "before handshake: {}", pretty(&raw));

    // Older revisions (2025-03-26, 2024-11-05) omit structuredContent.
    for (i, ver) in ["2025-03-26", "2024-11-05"].into_iter().enumerate() {
        let id = 10 + i as u64 * 2;
        assert_eq!(srv.rpc(id, "initialize", json!({"protocolVersion": ver}))["result"]["protocolVersion"], ver);
        let r = srv.rpc(id + 1, "tools/call", json!({"name": "ink_check", "arguments": {"file": sphere}}));
        assert!(r["result"]["isError"] == false && r["result"].get("structuredContent").is_none(), "{ver}: {}", pretty(&r));
    }

    // 2025-06-18 and 2025-11-25 attach structuredContent on non-error JSON object answers.
    for (i, ver) in ["2025-06-18", "2025-11-25"].into_iter().enumerate() {
        let id = 20 + i as u64 * 5;
        assert_eq!(srv.rpc(id, "initialize", json!({"protocolVersion": ver}))["result"]["protocolVersion"], ver);
        let ok = srv.rpc(id + 1, "tools/call", json!({"name": "ink_check", "arguments": {"file": sphere}}));
        let parsed: Value = serde_json::from_str(ok["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(ok["result"]["structuredContent"], parsed, "{ver} JSON object answer");

        // Plain-text answers (spec) omit structuredContent.
        let txt = srv.rpc(id + 2, "tools/call", json!({"name": "ink_spec", "arguments": {"section": "Tour"}}));
        assert!(txt["result"]["isError"] == false && txt["result"].get("structuredContent").is_none(), "{ver} text answer: {}", pretty(&txt));

        // File errors preserve the original diagnostic and its source location.
        let err = srv.rpc(id + 3, "tools/call", json!({"name": "ink_check", "arguments": {"file": "no-such-file.ink"}}));
        assert!(
            err["result"]["isError"] == true && err["result"]["structuredContent"]["ok"] == false && err["result"]["structuredContent"]["error"]["message"].is_string(),
            "{ver} error answer: {}",
            pretty(&err)
        );
    }
    let st = srv.close();
    assert!(st.code() == Some(0), "{st:?}");
}

#[test]
fn mcp_2026_stateless_discover_resource_link_and_minimal_mode() {
    let s = Scratch::new("mcp-2026");
    let sphere = fixture("sphere.ink");
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[]);

    // MCP 2.0 server/discover without prior initialize handshake.
    let disc = srv.rpc(1, "server/discover", json!({"_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"}}));
    let dr = &disc["result"];
    assert!(
        dr["resultType"] == "complete"
            && dr["supportedVersions"].as_array().is_some_and(|v| v.first() == Some(&json!("2026-07-28")) && v.contains(&json!("2025-11-25")))
            && dr["ttlMs"].as_u64().is_some_and(|t| t > 0)
            && dr["cacheScope"] == "public"
            && dr["_meta"]["io.modelcontextprotocol/serverInfo"]["websiteUrl"] == "https://inkbuild.com"
            && dr["instructions"].as_str().is_some_and(|i| i.contains("Tour")),
        "server/discover: {}",
        pretty(&disc)
    );

    // Stateless tools/list with per-request 2026-07-28 _meta carries ttlMs, cacheScope, and serverInfo.
    let list = srv.rpc(2, "tools/list", json!({"_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"}}));
    assert!(
        list["result"]["ttlMs"].as_u64().is_some_and(|t| t > 0)
            && list["result"]["cacheScope"] == "public"
            && list["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"] == "ink",
        "2026 tools/list: {}",
        pretty(&list)
    );

    // Unsupported _meta protocol version returns UnsupportedProtocolVersionError.
    let bad_ver = srv.rpc(3, "tools/list", json!({"_meta": {"io.modelcontextprotocol/protocolVersion": "2099-01-01"}}));
    assert!(
        bad_ver["error"]["code"] == -32602 && bad_ver["error"]["message"].as_str().is_some_and(|m| m.contains("UnsupportedProtocolVersionError")),
        "bad _meta version: {}",
        pretty(&bad_ver)
    );

    // Stateless 2026-07-28 tools/call: mesh emits structuredContent + resource_link for written STL.
    let stl = s.path("ball.stl");
    let mesh = srv.rpc(
        4,
        "tools/call",
        json!({
            "name": "ink_mesh",
            "arguments": {"file": sphere, "out": stl, "res": 4},
            "_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"},
        }),
    );
    let mr = &mesh["result"];
    let links: Vec<&Value> = mr["content"].as_array().unwrap().iter().filter(|c| c["type"] == "resource_link").collect();
    assert!(
        mr["isError"] == false
            && mr["structuredContent"].is_object()
            && links.len() == 1
            && links[0]["mimeType"] == "model/stl"
            && links[0]["name"] == "ball.stl"
            && links[0]["uri"].as_str().is_some_and(|u| u.starts_with("file://") && u.ends_with("/ball.stl")),
        "mesh resource_link: {}",
        pretty(&mesh)
    );

    // Inline render (no out) must NOT emit a dangling resource_link to its temp PNG.
    let inline_render = srv.rpc(
        5,
        "tools/call",
        json!({
            "name": "ink_render",
            "arguments": {"file": sphere, "size": 64},
            "_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"},
        }),
    );
    let kinds: Vec<&str> = inline_render["result"]["content"].as_array().unwrap().iter().filter_map(|c| c["type"].as_str()).collect();
    assert!(inline_render["result"]["isError"] == false && kinds == ["text", "image"], "inline render has no resource_link: {kinds:?}");

    // Render WITH out emits text + image + resource_link.
    let png = s.path("view.png");
    let file_render = srv.rpc(
        6,
        "tools/call",
        json!({
            "name": "ink_render",
            "arguments": {"file": sphere, "size": 64, "out": png},
            "_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"},
        }),
    );
    let kinds: Vec<&str> = file_render["result"]["content"].as_array().unwrap().iter().filter_map(|c| c["type"].as_str()).collect();
    assert!(file_render["result"]["isError"] == false && kinds == ["text", "image", "resource_link"], "render --out emits resource_link: {kinds:?}");
    assert_eq!(srv.close().code(), Some(0));

    // --tools=minimal exposes only ["ink", "ink_write"] (<5 KB total) while still routing ink_* calls.
    let mut min = Server::start_with_args(&s.to_string_lossy(), &s, &["--tools=minimal"], &[]);
    let init = min.rpc(1, "initialize", json!({"protocolVersion": "2025-11-25"}));
    let tools = min.rpc(2, "tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    let total_bytes = serde_json::to_string(&init["result"]).unwrap().len() + serde_json::to_string(&tools["result"]).unwrap().len();
    assert!(names == ["ink", "ink_write"] && total_bytes < 5_000, "minimal mode ({total_bytes} B): {names:?}");
    let routed = min.rpc(3, "tools/call", json!({"name": "ink_check", "arguments": {"file": sphere}}));
    assert!(routed["result"]["isError"] == false && routed["result"]["structuredContent"]["ok"] == true, "minimal mode still routes ink_*: {}", pretty(&routed));
    assert_eq!(min.close().code(), Some(0));

    // Invalid --tools value fails cleanly.
    let bad = s.ink(["mcp", "--tools=bogus"]).run();
    assert!(bad.code == Some(1) && bad.stderr.contains("--tools must be 'full' or 'minimal'"), "{bad:?}");
}

#[test]
fn mcp_tasks_extension_runs_polls_completes_and_cancels() {
    let s = Scratch::new("mcp-tasks");
    let sphere = fixture("sphere.ink");
    // Each call in a process of its own, found by its command line (the worker's: worker.rs).
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[("INK_MCP_COLD", "1")]);

    // server/discover advertises io.modelcontextprotocol/tasks extension.
    let disc = srv.rpc(1, "server/discover", json!({"_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"}}));
    assert!(disc["result"]["capabilities"]["extensions"].get("io.modelcontextprotocol/tasks").is_some(), "{}", pretty(&disc));

    let task_meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {"extensions": {"io.modelcontextprotocol/tasks": {}}},
    });

    // Fast command (check) stays synchronous even when tasks extension is advertised.
    let fast = srv.rpc(2, "tools/call", json!({"name": "ink_check", "arguments": {"file": sphere}, "_meta": task_meta}));
    assert!(fast["result"].get("resultType").is_none() && fast["result"]["structuredContent"]["ok"] == true, "fast stays sync: {}", pretty(&fast));

    // Slow command (mesh) launches asynchronously and returns CreateTaskResult.
    let stl = s.path("async_ball.stl");
    let launched = srv.rpc(3, "tools/call", json!({"name": "ink_mesh", "arguments": {"file": sphere, "out": stl, "res": 4}, "_meta": task_meta}));
    let lr = &launched["result"];
    let task_id = lr["taskId"].as_str().unwrap_or("").to_string();
    assert!(
        lr["resultType"] == "task" && !task_id.is_empty() && lr["status"] == "working" && lr["pollIntervalMs"].as_u64().is_some_and(|p| p > 0),
        "task launch: {}",
        pretty(&launched)
    );

    // Poll tasks/get until completed; verify final CallToolResult has structuredContent + resource_link.
    let mut poll_id = 10;
    let done = loop {
        poll_id += 1;
        let g = srv.rpc(poll_id, "tasks/get", json!({"taskId": task_id, "_meta": task_meta}));
        assert!(g["result"].is_object(), "tasks/get: {}", pretty(&g));
        if g["result"]["status"] != "working" {
            break g["result"].clone();
        }
        assert!(poll_id < 500, "task {task_id} did not complete in time: {}", pretty(&g));
        std::thread::sleep(Duration::from_millis(25));
    };
    let links: Vec<&Value> = done["result"]["content"].as_array().unwrap().iter().filter(|c| c["type"] == "resource_link").collect();
    assert!(
        done["status"] == "completed"
            && done["result"]["isError"] == false
            && done["result"]["structuredContent"].is_object()
            && links.len() == 1
            && links[0]["mimeType"] == "model/stl",
        "completed task result: {}",
        pretty(&done)
    );

    // tasks/update rejects non-input_required tasks cleanly; unknown taskId errors cleanly.
    let upd = srv.rpc(600, "tasks/update", json!({"taskId": task_id, "_meta": task_meta}));
    assert!(upd["error"]["code"] == -32602 && upd["error"]["message"].as_str().is_some_and(|m| m.contains("not 'input_required'")), "{}", pretty(&upd));
    let missing = srv.rpc(601, "tasks/get", json!({"taskId": "task-missing", "_meta": task_meta}));
    assert!(missing["error"]["code"] == -32602 && missing["error"]["message"].as_str().is_some_and(|m| m.contains("unknown task")), "{}", pretty(&missing));

    // tasks/cancel cancels an in-flight blocking task and reaps its child process.
    #[cfg(target_os = "linux")]
    {
        let blocked = never_ending(&s);
        let launched = srv.rpc(700, "tools/call", json!({"name": "ink_require", "arguments": {"file": blocked}, "_meta": task_meta}));
        let tid = launched["result"]["taskId"].as_str().unwrap().to_string();
        assert_eq!(launched["result"]["status"], "working");
        assert!(until(|| (!srv.calls_with(&blocked).is_empty()).then_some(())).is_some(), "child process did not spawn");
        let cancelled = srv.rpc(701, "tasks/cancel", json!({"taskId": tid, "_meta": task_meta}));
        assert_eq!(cancelled["result"]["status"], "cancelled", "{}", pretty(&cancelled));
        assert!(until(|| (!srv.has_children()).then_some(())).is_some(), "cancelled task left child process running");
        let after = srv.rpc(702, "tasks/get", json!({"taskId": tid, "_meta": task_meta}));
        assert_eq!(after["result"]["status"], "cancelled", "{}", pretty(&after));
    }

    assert_eq!(srv.close().code(), Some(0));
}

#[test]
fn mcp_apps_extension_lists_reads_and_attaches_ui_resources() {
    let s = Scratch::new("mcp-apps");
    let sphere = fixture("sphere.ink");
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[]);
    let meta_2026 = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28"});

    // server/discover advertises resources + io.modelcontextprotocol/ui extension.
    let disc = srv.rpc(1, "server/discover", json!({"_meta": meta_2026}));
    let caps = &disc["result"]["capabilities"];
    assert!(
        caps["resources"].is_object() && caps["extensions"]["io.modelcontextprotocol/ui"]["mimeTypes"] == json!(["text/html;profile=mcp-app"]),
        "discover UI capability: {}",
        pretty(&disc)
    );

    // resources/list returns the built-in ui://ink/* apps on 2026-07-28: with no plugin, the viewer
    // alone, and no widget for a command this ink does not have.
    let list = srv.rpc(2, "resources/list", json!({"_meta": meta_2026}));
    let uris: Vec<&str> = list["result"]["resources"].as_array().unwrap().iter().filter_map(|r| r["uri"].as_str()).collect();
    assert!(uris == ["ui://ink/viewer"], "built-in ui:// resources: {uris:?}");
    let absent = srv.rpc(9, "resources/read", json!({"uri": "ui://ink/bom", "_meta": meta_2026}));
    assert_eq!(absent["error"]["code"], -32602, "{}", pretty(&absent));

    // resources/read serves self-contained text/html;profile=mcp-app HTML with SEP-1865 bridge.
    for (i, uri) in ["ui://ink/viewer"].into_iter().enumerate() {
        let read = srv.rpc(10 + i as u64, "resources/read", json!({"uri": uri, "_meta": meta_2026}));
        let c = &read["result"]["contents"][0];
        let html = c["text"].as_str().unwrap_or("");
        assert!(
            c["uri"] == uri && c["mimeType"] == "text/html;profile=mcp-app" && html.contains("ui/initialize") && html.contains("ui/notifications/tool-result"),
            "resources/read {uri}: {}",
            pretty(&read)
        );
    }

    // Visual/mesh calls attach _meta.ui.resourceUri == ui://ink/viewer; plain check omits it.
    let check = srv.rpc(20, "tools/call", json!({"name": "ink_check", "arguments": {"file": sphere}, "_meta": meta_2026}));
    assert!(check["result"].get("_meta").is_none(), "check needs no UI widget: {}", pretty(&check));
    let stl = s.path("ui_ball.stl");
    let mesh = srv.rpc(21, "tools/call", json!({"name": "ink_mesh", "arguments": {"file": sphere, "out": stl, "res": 4}, "_meta": meta_2026}));
    assert_eq!(mesh["result"]["_meta"]["ui"]["resourceUri"], "ui://ink/viewer", "mesh attaches viewer app: {}", pretty(&mesh));
    let pair = json!([s.path("pair.3mf"), s.path("pair.stl")]);
    let options = json!({"out":pair, "res":4, "print-check":true, "bead-width":0.6});
    let mut typed = options.clone();
    typed["file"] = json!(sphere);
    for (id, name, arguments) in [(23, "ink_write", json!({"command":"mesh", "file":sphere, "options":options})), (24, "ink_mesh", typed)] {
        let reply = srv.rpc(id, "tools/call", json!({"name":name, "arguments":arguments, "_meta":meta_2026}));
        let r = &reply["result"];
        assert_eq!(r["_meta"]["ui"]["resourceUri"], "ui://ink/viewer", "{name}: {reply}");
        let links: Vec<_> = r["content"].as_array().unwrap().iter().filter(|c| c["type"] == "resource_link").map(|c| c["name"].as_str().unwrap()).collect();
        assert_eq!(links, ["pair.3mf", "pair.stl"]);
        for i in 0..2 {
            assert_eq!(r["structuredContent"]["outputs"][i]["out"], pair[i]);
            let check = &r["structuredContent"]["outputs"][i]["print_check"];
            assert_eq!(check["bead_width"], 0.6);
            assert_eq!(check["targets"][0]["status"], "issues", "{check}");
            assert!(check["targets"][0]["overhang_area"].as_f64().unwrap() > 0.0);
        }
    }
    let render = srv.rpc(22, "tools/call", json!({"name": "ink_render", "arguments": {"file": sphere, "size": 64}, "_meta": meta_2026}));
    assert_eq!(render["result"]["_meta"]["ui"]["resourceUri"], "ui://ink/viewer", "render attaches viewer app: {}", pretty(&render));

    // Unknown resource URI errors cleanly.
    let bad = srv.rpc(23, "resources/read", json!({"uri": "ui://ink/nope", "_meta": meta_2026}));
    assert_eq!(bad["error"]["code"], -32602, "{}", pretty(&bad));
    assert_eq!(srv.close().code(), Some(0));

    // Written .html artifact from a command (e.g. BOM/Topper/Manual) is exposed as ui://ink/artifact/<id>.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let report = s.model("plugin/order.html", "<!doctype html><html><body><h1>Order Parts</h1></body></html>");
        let script = format!("#!/bin/sh\nprintf '{{\"ok\":true,\"out\":\"{report}\"}}\\n'\n");
        let exe = s.model("plugin/bin/mock", &script);
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let manifest = json!({
            "name": "mock-html",
            "summary": "Mock HTML artifact writer.",
            "executable": "bin/mock",
            "commands": [{"name": "buy", "help": "Write HTML order packet.", "writes": "yes"}],
        });
        s.model("plugin/mock.ink-plugin.json", &manifest.to_string());
        let pdir = s.path("plugin");
        let mut psrv = Server::start(&s.to_string_lossy(), &s, &[("INK_NO_PLUGINS", "0"), ("INK_PLUGINS", &pdir), ("HOME", &s.path("home"))]);
        let res = psrv.rpc(1, "tools/call", json!({"name": "ink_write", "arguments": {"command": "buy"}, "_meta": meta_2026}));
        let uri = res["result"]["_meta"]["ui"]["resourceUri"].as_str().unwrap_or("").to_string();
        assert!(uri.starts_with("ui://ink/artifact/"), "HTML artifact gets dynamic ui:// URI: {}", pretty(&res));
        // A plugin's `buy` brings its widget, and only its.
        let listed = psrv.rpc(2, "resources/list", json!({"_meta": meta_2026}));
        let uris: Vec<&str> = listed["result"]["resources"].as_array().unwrap().iter().filter_map(|r| r["uri"].as_str()).collect();
        assert!(uris == ["ui://ink/viewer", "ui://ink/bom", uri.as_str()], "{}", pretty(&listed));
        let read = psrv.rpc(3, "resources/read", json!({"uri": uri, "_meta": meta_2026}));
        let c = &read["result"]["contents"][0];
        let html = c["text"].as_str().unwrap_or("");
        assert!(
            c["mimeType"] == "text/html;profile=mcp-app" && html.contains("<h1>Order Parts</h1>") && html.contains("ui/initialize"),
            "dynamic HTML artifact served with MCP App bridge: {}",
            pretty(&read)
        );
        assert_eq!(psrv.close().code(), Some(0));
    }
}
