//! A tool call run: checked, turned into ink's command line, and answered in this process or by
//! a child (a plugin's executable, or ink again), with progress, its time limit and cancelling.

use serde_json::{Value as J, json};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::apps::AppStore;
use super::clash_summary::{self, format_clash_answer};
use super::finished::{Finished, limited};
use super::process::{Running, file, kill, unblocked};
use super::protocol::{refused, resource_link, tool_result};
use super::shorten::shorten;
use super::tools::{OWN_PICTURE, commands, reads_words, writes_file};
use super::worker;
use super::{MAX_TEXT, PROGRESS_EVERY, READ, REFUSED, STOPPED, TIMEOUT_S, WRITE};
use crate::NO_FILE;
use crate::plugin;
use ink::lang::command::Args;

/// Runs the `ink` tool's arguments. `write` says which generic tool was called, which refuses a
/// call that is the other's; a declared tool (None) runs either. None back: the call was
/// cancelled, and is not answered.
pub fn call(args: &J, write: Option<bool>, structured: bool, id: &str, running: &Running, apps: &AppStore, progress: &dyn Fn(u64, &str), dir: &Path) -> Option<Result<J, String>> {
    let fail = |text: String| running.lock().unwrap().remove(id).map(|_| Ok(refused(text, structured)));
    let cmd = args["command"].as_str().unwrap_or("");
    if !commands().contains(&cmd) {
        return fail(format!("unknown command '{cmd}'; one of: {}", commands().join(", ")));
    }
    const ARGS: [&str; 5] = ["command", "file", "query", "options", "timeout_s"];
    if let Some(k) = args.as_object().and_then(|a| a.keys().find(|k| !ARGS.contains(&k.as_str()))) {
        let args: Vec<&str> = ARGS.into_iter().filter(|&a| a != "query" || reads_words()).collect();
        return fail(format!("unknown argument '{k}': the arguments are {}; a command's options go in options ({{\"options\": {{\"{k}\": ...}}}})", args.join(", ")));
    }
    if cmd == "shop" {
        let answer = crate::cli::shop::mcp(args, write);
        running.lock().unwrap().remove(id)?;
        return Some(Ok(match answer {
            Ok(text) => tool_result(vec![json!({"type": "text", "text": text})], serde_json::from_str(&text).unwrap_or(J::Null), true, structured),
            Err(e) => refused(e, structured),
        }));
    }
    let mut pos = Vec::new();
    let plugged = plugin::command(cmd);
    let reads_words = crate::words(crate::registry(), cmd).is_some() || cmd == "help";
    if let Some((_, c)) = plugged {
        // A plugin's own command line: its words, then the file they act on. Its first word
        // picks the tool, so no word may be a flag the plugin could read as something else.
        let query = &args["query"];
        if !query.is_null() && !c.reads_words {
            return fail(format!("'{cmd}' takes no query: it reads a file, and its options go in options (help: {{\"command\": \"help\"}})"));
        }
        let mut words: Vec<String> = match query {
            J::Array(paths) if cmd == "step" && paths.iter().all(J::is_string) => paths.iter().map(|p| p.as_str().unwrap().to_owned()).collect(),
            _ => query.as_str().into_iter().flat_map(str::split_whitespace).map(str::to_owned).collect(),
        };
        words.extend(args["file"].as_str().map(str::to_owned));
        if let Some(w) = words.iter().find(|w| w.starts_with('-')) {
            return fail(format!("'{w}' in query or file starts with '-': a plugin's flags go in options ({{\"options\": {{\"name\": value}}}}), never among its words"));
        }
        pos = words;
    }
    match args["file"].as_str() {
        _ if plugged.is_some() => {}
        Some(f) => pos.push(f.to_string()),
        None if !crate::no_file(crate::registry(), cmd) => return fail(format!("'{cmd}' needs a file")),
        None => {}
    }
    match args["query"].as_str() {
        _ if plugged.is_some() => {}
        Some(q) if reads_words => pos.extend(q.split_whitespace().map(str::to_string)),
        Some(_) => {
            let what = match (crate::no_file(crate::registry(), cmd), write) {
                (true, Some(_)) => "what it is asked goes in options (help: {\"command\": \"help\"})",
                (false, Some(_)) => "it reads a file, and its options go in options (help: {\"command\": \"help\"})",
                (true, None) => "what it is asked are its options, each an argument",
                (false, None) => "it reads a file, and its options are arguments beside file",
            };
            return fail(format!("'{cmd}' takes no query: {what}"));
        }
        None => {}
    }
    let limit = match &args["timeout_s"] {
        J::Null => TIMEOUT_S,
        v => match v.as_f64().filter(|t| *t > 0.0) {
            Some(t) => t,
            None => return fail(format!("timeout_s is a number of seconds above 0, got {v}")),
        },
    };
    // An option is named as `ink help` names it; a JSON-minded `all_params` is `all-params`.
    let mut opts: serde_json::Map<String, J> = match &args["options"] {
        J::Object(o) => o.iter().map(|(k, v)| (k.replace('_', "-"), v.clone())).collect(),
        J::Null => Default::default(),
        v => return fail(format!("options must be an object of option names, got {v}")),
    };
    if let Some(k) = opts.keys().find(|k| !k.starts_with(|c: char| c.is_ascii_lowercase()) || !k.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')) {
        return fail(format!("'{k}' is no option name: options are named as `ink help {cmd}` names them"));
    }
    if cmd == "verify" && pos.first().is_some_and(|v| v == "dfm") {
        opts.insert("json".into(), json!(true));
    }
    let legacy_info = cmd == "parts" && pos.first().is_some_and(|w| w == "info") && !super::registry::supports(cmd, "fields");
    let fields = if legacy_info { opts.remove("fields") } else { None };
    let clash_opts = match clash_summary::extract_opts(cmd, &mut opts) {
        Ok(o) => o,
        Err(msg) => return fail(msg),
    };
    if !NO_FILE.contains(&cmd) && plugged.is_none() {
        opts.entry("compact").or_insert(json!(true));
    }
    let mut argv = vec![cmd.to_string()];
    for (k, v) in &opts {
        let json_list = plugged.is_none() && matches!(k.as_str(), "points" | "rays" | "from" | "dir" | "view");
        let repeated = (!json_list).then(|| v.as_array().filter(|l| l.iter().all(J::is_string))).flatten();
        if cmd == "mesh" && k == "out" && repeated.is_some_and(Vec::is_empty) {
            return fail("mesh out expects a path or a pair of STL and 3MF paths".into());
        }
        for v in repeated.cloned().unwrap_or_else(|| vec![v.clone()]) {
            match v {
                J::Bool(true) => argv.push(format!("--{k}")),
                J::Bool(false) | J::Null => {}
                J::String(s) => argv.push(format!("--{k}={s}")),
                v => argv.push(format!("--{k}={v}")),
            }
        }
    }
    let a = Args::parse(&[argv.clone(), vec!["--".into()], pos.clone()].concat());
    let request = crate::cli::stage::Request::new(&a);
    let writes = match plugged {
        None => writes_file(&a),
        Some((_, c)) => match c.writes(&pos) {
            Some(w) => w,
            None => {
                let actions = c.actions().unwrap_or_default().join(", ");
                let first = pos.first().map_or_else(|| "no action".to_string(), |w| format!("'{w}'"));
                return fail(format!("ink {cmd} runs only one of its actions, first in query: {actions}; neither tool runs {first}"));
            }
        },
    };
    let live = goes_live(cmd, &a);
    let action = a.file.as_deref().unwrap_or_default();
    if live && cmd == "pcb" && write != Some(true) {
        let instead = match action {
            "search" => "For a public search, set sources to tscircuit, kicad or datasheets. The default includes JLCPCB.",
            "import" => "Use registry:PACKAGE for a public tscircuit import.",
            _ => "Omit parts-engine to keep the board's parts local.",
        };
        return fail(format!("Supplier lookups need an Ink account and explicit approval to send the query or part details. Use {WRITE} after approval. {instead}"));
    }
    if live && write == Some(false) {
        return fail(format!("Live vendor calls require explicit approval and {WRITE}."));
    }
    match (writes || live, write) {
        (true, Some(false)) => return fail(format!("ink {cmd} writes a file here: call the `{WRITE}` {REFUSED}")),
        (false, Some(true)) if cmd == "pcb" && matches!(action, "check" | "search") => {
            return fail(format!("Use ink_run for pcb.{action} without supplier lookups, or `{READ}` with command and query."));
        }
        (false, Some(true)) => return fail(format!("ink {cmd} writes no file here: call the `{READ}` {REFUSED}")),
        _ => {}
    }
    let temp = ((cmd, "out") == OWN_PICTURE && !a.opts.contains_key("out")).then(|| file(dir, "png"));
    if let Some(p) = &temp {
        argv.push(format!("--out={}", p.to_string_lossy()));
    }
    // A plugin's executable takes its words, then its options; ink itself `cmd [options] -- words`.
    let (exe, argv) = match plugged {
        Some((p, c)) => {
            let argv = [pos, argv.split_off(1)].concat();
            let mut process = match plugin::process(p, c, &argv) {
                Ok(process) => process,
                Err(e) => return fail(e.into()),
            };
            if cmd == "pcb" && !live {
                process.env_remove("INK_CLOUD_API_KEY");
            }
            (process, argv)
        }
        None => {
            argv.push("--".into());
            argv.extend(pos);
            (Command::new(std::env::current_exe().unwrap_or_else(|_| "ink".into())), argv)
        }
    };
    if plugged.is_none() && crate::answered_here(&argv) {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let (flag, line) = (stop.clone(), argv.clone());
        std::thread::spawn(move || {
            tx.send(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Some(fields) = fields {
                    super::parts::info(&line, fields == "compact", &|| flag.load(Ordering::Relaxed))
                } else {
                    crate::printed(&line, &|| flag.load(Ordering::Relaxed))
                }
            })))
        });
        let (start, mut reported) = (Instant::now(), Instant::now());
        let printed = loop {
            if let Ok(p) = rx.recv_timeout(Duration::from_millis(20)) {
                break p;
            }
            if !running.lock().unwrap().contains_key(id) {
                stop.store(true, Ordering::Relaxed);
                return None;
            }
            if start.elapsed().as_secs_f64() > limit {
                stop.store(true, Ordering::Relaxed);
                running.lock().unwrap().remove(id)?;
                let text = format!("ink {cmd}: {STOPPED} {} s, its time limit. {}", start.elapsed().as_secs(), limited(None, start.elapsed().as_secs_f64()));
                return Some(Ok(refused(text, structured)));
            }
            if reported.elapsed() >= PROGRESS_EVERY {
                reported = Instant::now();
                progress(start.elapsed().as_secs(), &format!("ink {cmd}"));
            }
        };
        running.lock().unwrap().remove(id)?;
        return Some(match printed {
            Ok((mut text, ok)) => {
                let mut answer = serde_json::from_str(&text).unwrap_or(J::Null);
                if legacy_info && answer.is_object() {
                    request.reconcile(&a, &mut answer);
                    text = answer.to_string();
                }
                if let Some(summarized) = format_clash_answer(cmd, &answer, &clash_opts) {
                    text = summarized.to_string();
                    answer = summarized;
                }
                Ok(tool_result(vec![json!({"type": "text", "text": shorten(&text, &answer, structured, MAX_TEXT, dir)})], answer, ok, structured))
            }
            Err(e) => Err(format!("ink {cmd} crashed (panicked): {}", e.downcast_ref::<String>().map_or_else(|| e.downcast_ref::<&str>().copied().unwrap_or(""), String::as_str))),
        });
    }
    let log = file(dir, "progress");
    let cleanup = || {
        let _ = std::fs::remove_file(&log);
        if let Some(p) = &temp {
            let _ = std::fs::remove_file(p);
        }
    };
    let deadline = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()) + limit;
    // A file command of ink's own goes to the worker, unless it is answering another (`worker`).
    let (lease, nonce) = (if plugged.is_none() { worker::lease(cmd) } else { None }, worker::nonce());
    // Spawned (or handed to the worker) under the lock cancellation and `end` take, so neither can miss a child.
    let mut r = running.lock().unwrap();
    let Some(slot) = r.get_mut(id) else {
        drop(r);
        if let Some(l) = lease {
            l.release();
        }
        return None;
    };
    let lease = lease.and_then(|mut l| {
        *slot = Some(l.send(&argv, &file(dir, "call"), &log, deadline, &nonce)?);
        Some(l)
    });
    let outputs = match lease {
        Some(_) => None,
        None => {
            let mut exe = exe;
            #[cfg(unix)]
            if plugged.is_some() {
                std::os::unix::process::CommandExt::process_group(&mut exe, 0);
            }
            let mut child = match unblocked(&mut exe)
                .args(&argv)
                .env("INK_PROGRESS", &log)
                .env("INK_DEADLINE", format!("{deadline:.3}"))
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
            {
                Ok(c) => c,
                Err(e) => {
                    drop(r);
                    return fail(format!("cannot run {}: {e}", exe.get_program().to_string_lossy()));
                }
            };
            let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
            *slot = Some(child);
            let drain = |mut r: Box<dyn Read + Send>| {
                std::thread::spawn(move || {
                    let mut b = Vec::new();
                    let _ = r.read_to_end(&mut b);
                    String::from_utf8_lossy(&b).into_owned()
                })
            };
            Some((drain(Box::new(out)), drain(Box::new(err))))
        }
    };
    drop(r);
    let (start, mut reported) = (Instant::now(), Instant::now());
    let status = loop {
        let heard = lease.as_ref().map(worker::Lease::heard);
        let mut r = running.lock().unwrap();
        let Some(Some(c)) = r.get_mut(id) else { break None };
        if let Some((code, end)) = lease.as_ref().and_then(|l| l.answered(&nonce)) {
            break Some((worker::Ended::Answered(code, end), r.remove(id).flatten()));
        }
        if let Ok(Some(s)) = c.try_wait() {
            r.remove(id);
            drop(r);
            // A worker ending after its answer may be seen gone before its marks are read.
            let answered = lease.as_ref().and_then(|l| {
                l.settle();
                l.answered(&nonce)
            });
            break Some((answered.map_or(worker::Ended::Died(s), |(code, end)| worker::Ended::Answered(code, end)), None));
        }
        if start.elapsed().as_secs_f64() > limit {
            kill(c);
            r.remove(id);
            let so_far = Finished::read(&log);
            cleanup();
            let mut text = format!("ink {cmd}: {STOPPED} {} s, its time limit", start.elapsed().as_secs());
            match &so_far {
                Some(f) if f.total.is_none() && f.done.is_empty() => text += &format!(", while {}", f.count()),
                Some(f) => text += &format!(", with {} (the answer so far is below)", f.count()),
                None => {}
            }
            text += &format!(". {}", limited(so_far.as_ref(), start.elapsed().as_secs_f64()));
            if request.supported() || so_far.is_some() {
                let partial = so_far.map_or_else(|| json!({"stopped":true}), |f| f.json());
                let j = crate::publish(partial, &a, start.elapsed().as_secs_f64() * 1e3, &request);
                text += &format!("\n{}", shorten(&j.to_string(), &j, false, MAX_TEXT.saturating_sub(text.len()), dir));
                // Killing a child is a transport error. Preserve its last evidence too.
                if structured && request.supported() {
                    let mut result = refused(text, true);
                    result["structuredContent"]["partial"] = j;
                    return Some(Ok(result));
                }
            }
            return Some(Ok(refused(text, structured)));
        }
        drop(r);
        if reported.elapsed() >= PROGRESS_EVERY {
            reported = Instant::now();
            let what = match Finished::read(&log) {
                Some(f) => format!("ink {cmd} ({})", f.count()),
                None => format!("ink {cmd}"),
            };
            progress(start.elapsed().as_secs(), &what);
        }
        // A worker's answer is read as it comes; a process's, at its exit, on the next look.
        match (&lease, heard) {
            (Some(l), Some(since)) => l.wait(since, Duration::from_millis(20)),
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let (mut text, err) = match (outputs, &lease, &status) {
        (Some((stdout, stderr)), ..) => (stdout.join().unwrap_or_default(), stderr.join().unwrap_or_default()),
        (None, Some(l), Some(_)) => l.written(&nonce),
        _ => Default::default(),
    };
    let Some((ended, child)) = status else {
        cleanup();
        return None;
    };
    // An answer the worker gave is the exit its own process would have made; the worker is kept.
    let status = match ended {
        worker::Ended::Died(s) => s,
        worker::Ended::Answered(code, end) => {
            if let (Some(l), Some(c)) = (lease, child) {
                l.keep(c, end);
            }
            worker::exited(code)
        }
    };
    let ok = status.success() || (status.code() == Some(crate::NOT_PASSED) && plugged.is_none());
    if let Some(how) = crash_reason(status, &err).filter(|_| plugged.is_none() || status.code().is_none()) {
        cleanup();
        let e = err.trim();
        let tail = &e[e.char_indices().rev().nth(1999).map_or(0, |(i, _)| i)..];
        return Some(Err(format!("ink {cmd} crashed ({how}): {tail}")));
    }
    if !ok && text.trim().is_empty() {
        let line = argv.join(" ");
        text = if plugged.is_some() { format!("ink {cmd} {line} failed: {err}") } else { format!("ink {line} failed: {err}") };
    }
    let mut answer: J = serde_json::from_str(&text).unwrap_or(J::Null);
    // The verify plugin exits 3 for a check that failed or that it could not settle (1 for a failed one, before 0.3.11).
    // Only a delivered report has a boolean passed field.
    let ok = ok || (cmd == "verify" && matches!(status.code(), Some(1 | 3)) && answer["passed"] == false && answer["error"].is_null());
    if !ok && !answer.is_object() {
        answer = json!({"ok":false,"error":{"code":"execution_error","message":text.trim()}});
        text = answer.to_string();
    }
    if !ok && enrich_error_hint(cmd, &mut answer) {
        text = answer.to_string();
    }
    if let Some(summarized) = format_clash_answer(cmd, &answer, &clash_opts) {
        text = summarized.to_string();
        answer = summarized;
    }
    if cmd == "require"
        && let Some(plain) = answer["plain"].as_str()
    {
        text = format!("verdict {}  blockers {}\n{plain}", answer["verdict"], answer["blockers"]);
    }
    let mut content = vec![json!({"type": "text", "text": shorten(&text, &answer, structured, MAX_TEXT, dir)})];
    let shown: Vec<&J> = match plugged {
        Some((_, c)) => c.image_fields.iter().filter_map(|f| plugin::at(&answer, f)).filter(|_| ok).collect(),
        None => vec![&answer["out"], &answer["render"]["out"]],
    };
    // A plugin names its own pictures: within INK_PLUGIN_ROOT, when given, and files only.
    let root = std::env::var_os("INK_PLUGIN_ROOT").filter(|r| !r.is_empty() && plugged.is_some()).map(|r| Path::new(&r).canonicalize());
    let inside = |p: &str| match &root {
        None => true,
        Some(Ok(root)) => Path::new(p).canonicalize().is_ok_and(|p| p.starts_with(root)),
        Some(Err(_)) => false,
    };
    let mut has_image = false;
    for p in shown.into_iter().filter_map(J::as_str) {
        if p.to_lowercase().ends_with(".png")
            && std::fs::metadata(p).is_ok_and(|m| m.is_file())
            && inside(p)
            && let Ok(png) = std::fs::read(p)
        {
            has_image = true;
            content.push(json!({"type": "image", "data": base64(&png), "mimeType": "image/png"}));
        }
    }
    let mut written_paths: Vec<PathBuf> = Vec::new();
    if ok && writes && structured {
        let mut seen = std::collections::BTreeSet::new();
        let mut candidates: Vec<&str> = Vec::new();
        for key in ["out", "file", "path"] {
            if let Some(p) = answer.get(key).and_then(J::as_str) {
                candidates.push(p);
            }
        }
        if cmd == "share" {
            candidates.extend(answer["meta"].as_str());
        }
        if cmd == "mesh"
            && let Some(outputs) = answer["outputs"].as_array()
        {
            candidates.extend(outputs.iter().filter_map(|o| o["out"].as_str()));
        }
        if let Some(files) = answer.get("files") {
            match files {
                J::Object(m) => candidates.extend(m.values().filter_map(J::as_str)),
                J::Array(l) => candidates.extend(l.iter().filter_map(J::as_str)),
                _ => {}
            }
        }
        let desc = format!("Written by ink {cmd}");
        for p in candidates {
            let path = Path::new(p);
            if temp.as_deref() == Some(path) || !std::fs::metadata(path).is_ok_and(|m| m.is_file()) || !inside(p) {
                continue;
            }
            if let Some(link) = resource_link(path, &desc)
                && link["uri"].as_str().is_some_and(|u| seen.insert(u.to_string()))
            {
                written_paths.push(path.to_path_buf());
                content.push(link);
            }
        }
    }
    if let Some(line) = plugged.and_then(|(p, c)| plugin::update_notice(p, c)) {
        content.push(json!({"type": "text", "text": line}));
    }
    let mut res = tool_result(content, answer, ok, structured);
    if ok
        && structured
        && let Some(uri) = apps.attach_ui(cmd, &written_paths, has_image)
    {
        res["_meta"] = json!({"ui": {"resourceUri": uri}});
    }
    cleanup();
    Some(Ok(res))
}

fn enrich_error_hint(cmd: &str, answer: &mut J) -> bool {
    if cmd != "step" {
        return false;
    }
    let msg = answer["error"]["message"].as_str().or_else(|| answer["error"].as_str()).unwrap_or("");
    let lower = msg.to_ascii_lowercase();
    let needs_freeform = ["twist", "ribbon", "non-elementary", "freeform", "spline", "analytic"].iter().any(|k| lower.contains(k));
    if !needs_freeform {
        return false;
    }
    let existing = answer["error"]["hint"].as_str().or_else(|| answer["hint"].as_str()).unwrap_or("");
    if existing.contains("--freeform") {
        return false;
    }
    let hint = "Retry step.export with freeform: true (--freeform) for twisted ribbons or non-elementary surfaces, and threads: \"nominal\" or \"tap-drill\" for catalog threads.";
    if let Some(err) = answer.get_mut("error").and_then(J::as_object_mut) {
        err.insert("hint".into(), json!(hint));
    } else if let Some(obj) = answer.as_object_mut() {
        obj.insert("hint".into(), json!(hint));
    } else {
        return false;
    }
    true
}

fn crash_reason(status: std::process::ExitStatus, _err: &str) -> Option<String> {
    match status.code() {
        Some(101) => Some("panicked".into()),
        #[cfg(windows)]
        // Windows exit codes are 32-bit, including NT exception statuses.
        Some(code) if code < 0 => Some(format!("exit code 0x{:08X}", code as u32)),
        #[cfg(unix)]
        None => {
            use std::os::unix::process::ExitStatusExt;
            // SIGKILL and an aborted allocation are a memory limit, not a crash.
            status.signal().filter(|&s| s != 9 && !(s == 6 && _err.contains("memory allocation of"))).map(|s| format!("killed by signal {s}"))
        }
        _ => None,
    }
}

fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

/// Check the flags that will reach the plugin, including repeated options and underscore aliases.
/// A supplier lookup can send data even when the plugin writes no files.
fn goes_live(cmd: &str, a: &Args) -> bool {
    // Electronics' cli.ts takes the last switch value and combines all comma-separated sources.
    let enabled = |key| a.get(key).is_some_and(|v| !matches!(v, "" | "false" | "0"));
    match (cmd, a.file.as_deref()) {
        ("buy", _) => a.opts.keys().any(|k| k == "live" || k.starts_with("live-")),
        ("pcb", _) if a.get("help").is_some_and(|v| !v.is_empty()) => false,
        ("pcb", Some("check" | "build" | "export")) => enabled("parts-engine") && !enabled("no-parts-engine"),
        ("pcb", Some("search")) => {
            let mut sources = a.opts.get("sources").into_iter().flatten().flat_map(|s| s.split(',')).map(str::trim).filter(|s| !s.is_empty()).peekable();
            // An empty list also selects the default, JLCPCB and tscircuit.
            sources.peek().is_none() || sources.any(|s| !matches!(s, "tscircuit" | "kicad" | "datasheets"))
        }
        ("pcb", Some("import")) => {
            // An explicit source wins over --tscircuit (parts.ts parsePartQuery).
            let part = a.extra.join(" ");
            let part = part.trim();
            if let Some((prefix, query)) = part.split_once(':') {
                !query.trim().is_empty() && (prefix.eq_ignore_ascii_case("lcsc") || prefix.eq_ignore_ascii_case("jlcpcb"))
            } else {
                !enabled("tscircuit") && part.strip_prefix(['C', 'c']).is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
            }
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_live_buy_flag_needs_write_approval() {
        let live = |cmd: &str, flag: &str| goes_live(cmd, &Args::parse(&[cmd.to_string(), flag.to_string(), "--".into(), "plan".into(), "model.ink".into()]));
        for flag in ["--live", "--live-catalog", "--live-vendor=oshcut"] {
            assert!(live("buy", flag), "{flag} reaches a vendor, so the read-only tool must refuse it");
        }
        assert!(!live("buy", "--json") && !live("bom", "--live"));
    }

    #[test]
    fn step_freeform_error_hint_enrichment() {
        let mut ans = json!({"ok": false, "error": {"message": "twisted ribbon surface cannot export analytically"}});
        assert!(enrich_error_hint("step", &mut ans));
        let hint = ans["error"]["hint"].as_str().unwrap();
        assert!(hint.contains("--freeform") && hint.contains("threads"), "{hint}");

        // Does not overwrite an existing hint that already mentions --freeform.
        assert!(!enrich_error_hint("step", &mut ans));

        // Ignores non-step commands and unrelated errors.
        let mut other = json!({"ok": false, "error": {"message": "twisted ribbon"}});
        assert!(!enrich_error_hint("check", &mut other));
        let mut io_err = json!({"ok": false, "error": {"message": "file not found"}});
        assert!(!enrich_error_hint("step", &mut io_err));
    }

    #[cfg(windows)]
    #[test]
    fn windows_child_status_preserves_the_exception_code() {
        use std::os::windows::process::ExitStatusExt;
        let reason = |raw| crash_reason(std::process::ExitStatus::from_raw(raw), "");
        assert_eq!(reason(0xC0000005).as_deref(), Some("exit code 0xC0000005"));
        assert_eq!(reason(101).as_deref(), Some("panicked"));
        for code in [0, 1, crate::NOT_PASSED as u32] {
            assert_eq!(reason(code), None);
        }
    }
}
