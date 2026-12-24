//! `ink mcp`: ink's commands served over MCP (stdio, one JSON-RPC message a line).
//!
//! Tools: `ink` runs a call that only reads and `ink_write` one that writes a file, each a
//! command and a free options object; and each command of ink's and its packages' has a declared
//! tool of its own (`ink_require`), its options typed as arguments. Every tool's call runs one
//! way (`call::call`), on ink's own command line.

use serde_json::{Value as J, json};
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod apps;
mod call;
mod clash_summary;
mod finished;
mod ops;
mod parts;
mod process;
mod protocol;
pub(crate) mod registry;
mod shorten;
mod tasks;
pub(crate) mod tools;
pub mod worker;

pub use worker::WORKER;

use crate::Args;
use apps::AppStore;
use process::{Running, end, end_on_signal, kill};
use protocol::{LIST_TTL_MS, SERVER_INFO_META_KEY, VERSION_2026, answer, error};
use tasks::TaskStore;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolMode {
    Default,
    Full,
    Minimal,
}

impl ToolMode {
    fn from_args(a: &Args) -> Result<Self, String> {
        match a.get("tools") {
            None | Some("default") => Ok(Self::Default),
            Some("full") => Ok(Self::Full),
            Some("minimal") => Ok(Self::Minimal),
            Some(other) => Err(format!("--tools must be 'full' or 'minimal' or 'default', got '{other}'")),
        }
    }
}

const READ: &str = "ink";
const WRITE: &str = "ink_write";
pub const REFUSED: &str = "tool with these arguments";
pub const STOPPED: &str = "stopped after";

const TIMEOUT_S: f64 = 300.0;
const PROGRESS_EVERY: Duration = Duration::from_secs(2);

/// Clients cap a tool result (Claude Code at 25k tokens) and drop an answer over it whole.
pub const MAX_TEXT: usize = 24_000;

/// What a tool's call runs: the `ink` tool's arguments, and which generic tool it came on
/// (None: a declared tool, which runs a call that writes or not).
fn route(mode: ToolMode, name: &J, args: &J) -> Option<Result<(J, Option<bool>), String>> {
    let name = name.as_str()?;
    if (mode == ToolMode::Default || name == "ink_run" || name == "ink_help" || name == "ink_parts_info" || args.get("operation").is_some())
        && !(name == WRITE && args.get("command").is_some())
        && let Some(result) = registry::route(name, args)
    {
        return Some(result);
    }
    match name {
        READ | WRITE => Some(Ok((args.clone(), Some(name == WRITE)))),
        _ => crate::cli::shop::route(name, args).or_else(|| ops::command(name).map(|cmd| ops::as_ink(cmd, args))).map(|r| r.map(|a| (a, None))),
    }
}

fn listed(mode: ToolMode) -> Vec<J> {
    let base = [false, true].into_iter().map(|write| tools::tool(write, mode == ToolMode::Full));
    match mode {
        ToolMode::Default => registry::defaults(),
        ToolMode::Minimal => base.collect(),
        ToolMode::Full => base.chain(ops::commands().into_iter().filter(|c| tools::offered(c)).map(ops::full_tool)).chain(crate::cli::shop::tools()).collect(),
    }
}

enum Action {
    Reply(J),
    Notify,
    Call { id: J, args: J, write: Option<bool>, structured: bool, token: J },
    Task { id: J, args: J, write: Option<bool>, structured: bool, task_id: String, run_key: String, created: J },
}

fn valid_id(id: &J) -> bool {
    matches!(id, J::String(_) | J::Number(_))
}

fn dispatch(m: &J, mode: ToolMode, negotiated: &mut Option<&'static str>, running: &Running, tasks: &TaskStore, apps: &AppStore) -> Action {
    let reply_id = m.get("id").filter(|id| valid_id(id)).cloned().unwrap_or(J::Null);
    let (Some(method), true) = (m.get("method").and_then(J::as_str), m.get("jsonrpc") == Some(&json!("2.0"))) else {
        return Action::Reply(error(reply_id, -32600, "not a JSON-RPC 2.0 request".into()));
    };
    let p = m.get("params").cloned().unwrap_or(json!({}));
    let Some(id) = m.get("id").cloned() else {
        if method == "notifications/cancelled"
            && let Some(Some(mut c)) = running.lock().unwrap().remove(&p["requestId"].to_string())
        {
            kill(&mut c);
        }
        return Action::Notify;
    };
    if !valid_id(&id) {
        return Action::Reply(error(J::Null, -32600, format!("JSON-RPC request id must be a string or number, got {id}")));
    }
    let effective_ver = if method == "initialize" {
        *negotiated
    } else {
        match protocol::request_version(&p, *negotiated) {
            Ok(v) => v,
            Err(msg) => return Action::Reply(error(id, -32602, msg)),
        }
    };
    if method != "tools/call" {
        return Action::Reply(match method {
            "initialize" => {
                *negotiated = Some(protocol::version(&p["protocolVersion"]));
                answer(id, protocol::initialized(&p, tools::instructions(mode)))
            }
            "server/discover" => answer(id, protocol::discovered(tools::instructions(mode))),
            "ping" => answer(id, json!({})),
            "tools/list" => {
                let mut res = json!({"tools": listed(mode), "ttlMs": LIST_TTL_MS, "cacheScope": "public"});
                if effective_ver == Some(VERSION_2026) {
                    res["_meta"] = json!({SERVER_INFO_META_KEY: protocol::server_info()});
                }
                answer(id, res)
            }
            "resources/list" if effective_ver == Some(VERSION_2026) => answer(
                id,
                json!({
                    "resources": apps.list(),
                    "ttlMs": LIST_TTL_MS,
                    "cacheScope": "public",
                    "_meta": {SERVER_INFO_META_KEY: protocol::server_info()},
                }),
            ),
            "resources/read" => match p.get("uri").and_then(J::as_str) {
                Some(uri) => match apps.read(uri) {
                    Ok(res) => answer(id, res),
                    Err(e) => error(id, -32602, e),
                },
                None => error(id, -32602, "resources/read requires string uri".into()),
            },
            "tasks/get" => match p.get("taskId").and_then(J::as_str) {
                Some(tid) => match tasks.get(tid) {
                    Ok(snap) => answer(id, snap),
                    Err(e) => error(id, -32602, e),
                },
                None => error(id, -32602, "tasks/get requires string taskId".into()),
            },
            "tasks/update" => match p.get("taskId").and_then(J::as_str) {
                Some(tid) => match tasks.update(tid) {
                    Ok(snap) => answer(id, snap),
                    Err(e) => error(id, -32602, e),
                },
                None => error(id, -32602, "tasks/update requires string taskId".into()),
            },
            "tasks/cancel" => match p.get("taskId").and_then(J::as_str) {
                Some(tid) => match tasks.cancel(tid, running) {
                    Ok(snap) => answer(id, snap),
                    Err(e) => error(id, -32602, e),
                },
                None => error(id, -32602, "tasks/cancel requires string taskId".into()),
            },
            other => error(id, -32601, format!("unknown method {other}")),
        });
    }
    let Some(po) = p.as_object() else {
        return Action::Reply(error(id, -32602, format!("tools/call params must be an object, got {p}")));
    };
    let Some(tool_name) = po.get("name").filter(|n| n.is_string()) else {
        return Action::Reply(error(id, -32602, format!("tools/call params.name must be a string, got {}", po.get("name").unwrap_or(&J::Null))));
    };
    let tool_args = match po.get("arguments") {
        None => json!({}),
        Some(a @ J::Object(_)) => a.clone(),
        Some(v) => return Action::Reply(error(id, -32602, format!("tools/call arguments must be an object, got {v}"))),
    };
    match route(mode, tool_name, &tool_args) {
        Some(Ok((args, write))) => {
            let structured = protocol::supports_modern_content(effective_ver);
            let cmd = args["command"].as_str().unwrap_or("");
            if tasks::should_run_as_task(&p, cmd) {
                let (task_id, run_key, created) = tasks.create(cmd);
                running.lock().unwrap().insert(run_key.clone(), None);
                Action::Task { id, args, write, structured, task_id, run_key, created }
            } else {
                running.lock().unwrap().insert(id.to_string(), None);
                Action::Call { id, args, write, structured, token: p["_meta"]["progressToken"].clone() }
            }
        }
        Some(Err(e)) => Action::Reply(answer(id, protocol::refused(e, protocol::supports_modern_content(effective_ver)))),
        None => Action::Reply(error(id, -32602, format!("unknown tool {tool_name}"))),
    }
}

fn run_call(id: J, args: &J, write: Option<bool>, structured: bool, token: &J, running: &Running, apps: &AppStore, send: &impl Fn(J), dir: &std::path::Path) -> Option<J> {
    let progress = |secs: u64, what: &str| {
        if !token.is_null() {
            send(json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {
                "progressToken": token, "progress": secs, "message": format!("{what}: running for {secs} s"),
            }}));
        }
    };
    match call::call(args, write, structured, &id.to_string(), running, apps, &progress, dir) {
        Some(Ok(r)) => Some(answer(id, r)),
        Some(Err(e)) => Some(error(id, -32603, e)),
        None => None,
    }
}

fn run_task(args: &J, write: Option<bool>, structured: bool, task_id: &str, run_key: &str, running: &Running, tasks: &TaskStore, apps: &AppStore, dir: &std::path::Path) {
    let progress = |secs: u64, what: &str| {
        tasks.update_progress(task_id, format!("{what}: running for {secs} s"));
    };
    match call::call(args, write, structured, run_key, running, apps, &progress, dir) {
        Some(Ok(r)) => tasks.complete(task_id, r),
        Some(Err(e)) => tasks.fail(task_id, e),
        None => {}
    }
}

pub fn serve(a: &Args) -> i32 {
    let mode = match ToolMode::from_args(a) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("ink mcp: {e}");
            return 1;
        }
    };
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let running: Running = Arc::default();
    let tasks = TaskStore::default();
    let apps = AppStore::default();
    let dir = std::env::temp_dir().join(format!("ink-mcp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("ink mcp: cannot make {}: {e}", dir.display());
        return 1;
    }
    end_on_signal(running.clone(), dir.clone());
    let send = move |m: J| {
        let mut o = out.lock().unwrap();
        let _ = writeln!(o, "{m}").and_then(|_| o.flush());
    };
    let mut negotiated: Option<&'static str> = None;
    let mut calls = Vec::new();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let m = match serde_json::from_str::<J>(&line) {
            Ok(m) => m,
            Err(e) => {
                send(error(J::Null, -32700, format!("parse error: {e}")));
                continue;
            }
        };
        if let J::Array(items) = m {
            if !matches!(negotiated, Some("2025-03-26" | "2024-11-05")) || items.is_empty() {
                send(error(J::Null, -32600, "not a JSON-RPC 2.0 request".into()));
                continue;
            }
            let actions: Vec<Action> = items.iter().map(|item| dispatch(item, mode, &mut negotiated, &running, &tasks, &apps)).collect();
            let has_call = actions.iter().any(|a| matches!(a, Action::Call { .. } | Action::Task { .. }));
            if !has_call {
                let replies: Vec<J> = actions
                    .into_iter()
                    .filter_map(|a| match a {
                        Action::Reply(r) => Some(r),
                        _ => None,
                    })
                    .collect();
                if !replies.is_empty() {
                    send(J::Array(replies));
                }
                continue;
            }
            let (send, running, tasks, apps, dir) = (send.clone(), running.clone(), tasks.clone(), apps.clone(), dir.clone());
            calls.retain(|c: &std::thread::JoinHandle<()>| !c.is_finished());
            calls.push(std::thread::spawn(move || {
                let mut replies = Vec::new();
                for a in actions {
                    match a {
                        Action::Reply(r) => replies.push(r),
                        Action::Notify => {}
                        Action::Call { id, args, write, structured, token } => {
                            if let Some(r) = run_call(id, &args, write, structured, &token, &running, &apps, &send, &dir) {
                                replies.push(r);
                            }
                        }
                        Action::Task { id, args, write, structured, task_id, run_key, created } => {
                            replies.push(answer(id, created));
                            let (running, tasks, apps, dir) = (running.clone(), tasks.clone(), apps.clone(), dir.clone());
                            std::thread::spawn(move || run_task(&args, write, structured, &task_id, &run_key, &running, &tasks, &apps, &dir));
                        }
                    }
                }
                if !replies.is_empty() {
                    send(J::Array(replies));
                }
            }));
            continue;
        }
        match dispatch(&m, mode, &mut negotiated, &running, &tasks, &apps) {
            Action::Reply(r) => send(r),
            Action::Notify => {}
            Action::Call { id, args, write, structured, token } => {
                let (send, running, apps, dir) = (send.clone(), running.clone(), apps.clone(), dir.clone());
                calls.retain(|c: &std::thread::JoinHandle<()>| !c.is_finished());
                calls.push(std::thread::spawn(move || {
                    if let Some(r) = run_call(id, &args, write, structured, &token, &running, &apps, &send, &dir) {
                        send(r);
                    }
                }));
            }
            Action::Task { id, args, write, structured, task_id, run_key, created } => {
                send(answer(id, created));
                let (running, tasks, apps, dir) = (running.clone(), tasks.clone(), apps.clone(), dir.clone());
                calls.retain(|c: &std::thread::JoinHandle<()>| !c.is_finished());
                calls.push(std::thread::spawn(move || {
                    run_task(&args, write, structured, &task_id, &run_key, &running, &tasks, &apps, &dir);
                }));
            }
        }
    }
    tasks.cancel_all(&running);
    for c in calls {
        let _ = c.join();
    }
    end(&running, &dir, 0)
}
