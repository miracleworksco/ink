//! The built `ink` end to end, as someone who built it from source runs it: its own command
//! line, and `ink engine` serving a model the repository ships, live through an edit.

use serde_json::{Value as J, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const INK: &str = env!("CARGO_BIN_EXE_ink");
/// A model the kernel ships, opened as a user would open their own.
const SHIPPED: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../kernel/examples/phone-stand.ink");

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ink-runtime-engine-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `ink ARGS`, with a home of its own (no installed plugins, no user cache) and no plugins
/// from PATH: only what this binary carries.
fn ink(s: &Scratch, args: &[&str]) -> Output {
    Command::new(INK)
        .args(args)
        .current_dir(&s.0)
        .env("HOME", s.0.join("home"))
        .env("INK_NO_PLUGINS", "1")
        .env("INK_OFFLINE", "1")
        .env_remove("INK_PATH")
        .env_remove("INK_BIN")
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

#[test]
fn the_command_line_is_ink_with_the_engine_built_in() {
    let s = Scratch::new("cli");
    let version = ink(&s, &["--version"]);
    assert!(version.status.success() && text(&version).starts_with("ink-runtime "), "{}", text(&version));
    let help = ink(&s, &["--help"]);
    let tools = text(&help);
    let tools = tools.split("\nbuilt-in tools").nth(1).unwrap_or_else(|| panic!("no built-in tools in:\n{}", text(&help)));
    assert!(tools.contains("\n  engine "), "engine not listed:\n{tools}");

    for args in [&["engine", "--version"][..], &["engine", "-V"]] {
        let o = ink(&s, args);
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).starts_with("ink-engine "), "{args:?}: {}", text(&o));
    }
    let o = ink(&s, &["engine", "--help"]);
    assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).starts_with("usage: ink engine"), "{}", text(&o));
    let o = ink(&s, &["engine", "--no-such-flag"]);
    assert_eq!(o.status.code(), Some(2), "a mistyped engine starts no daemon: {}", text(&o));

    // The public commands answer as ink-ext's do.
    let model = s.0.join("stand.ink");
    std::fs::copy(SHIPPED, &model).unwrap();
    let o = ink(&s, &["check", "stand.ink"]);
    assert!(o.status.success(), "ink check: {}", text(&o));
    let o = ink(&s, &["mass", "stand.ink"]);
    assert!(o.status.success() && !o.stdout.is_empty(), "ink mass: {}", text(&o));

    // `ink doctor` finds the engine in this binary.
    let o = ink(&s, &["doctor", "--json"]);
    let j: J = serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("doctor is not JSON ({e}): {}", text(&o)));
    let engine = j["checks"].as_array().unwrap().iter().find(|c| c["id"] == "ink_engine").unwrap_or_else(|| panic!("no ink_engine check: {j}"));
    assert_eq!((&engine["status"], &engine["details"]["builtin"]), (&json!("pass"), &json!(true)), "{engine}");

    // A clean install exposes the same built-ins with no plugins on the search path.
    for name in ["parts", "verify", "bom", "buy", "drawing", "print"] {
        let o = ink(&s, &["help", name]);
        assert!(o.status.success() && !o.stdout.is_empty() && !text(&o).contains("panicked"), "ink help {name}: {}", text(&o));
    }
    let bad = ink(&s, &["no-such-command"]);
    assert_eq!(bad.status.code(), Some(1), "{}", text(&bad));
    let failure: J = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(failure["ok"], false);
    assert_eq!(failure["error"]["message"], "unknown command 'no-such-command'");
    assert!(failure["error"]["hint"].as_str().unwrap().starts_with("commands:"));
    assert!(!text(&bad).contains("panicked"));
}

/// The engine as a child process; stdin is its leash (`--exit-on-stdin-eof`).
struct Engine {
    child: Child,
    stdin: Option<ChildStdin>,
    api: String,
    token: String,
    ready: J,
}

impl Engine {
    fn start(s: &Scratch, model: &str) -> Engine {
        let mut child = Command::new(INK)
            .args(["engine", "--project"])
            .arg(&s.0)
            .args(["--model", model, "--port", "0", "--exit-on-stdin-eof"])
            .env("HOME", s.0.join("home"))
            .env("INK_NO_PLUGINS", "1")
            .env("INK_OFFLINE", "1")
            .env_remove("INK_PATH")
            .env_remove("INK_BIN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(s.0.join("engine.log")).unwrap())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(out).read_line(&mut line);
            let _ = tx.send(line);
        });
        let line = rx.recv_timeout(Duration::from_secs(120)).expect("ink engine printed no ready line in 120 s");
        let ready: J = serde_json::from_str(&line).unwrap_or_else(|e| panic!("the ready line is not JSON ({e}): {line}"));
        assert_eq!(ready["ready"], json!(true), "{ready}");
        let api = ready["apiUrl"].as_str().and_then(|u| u.strip_prefix("http://")).unwrap_or_else(|| panic!("no apiUrl: {ready}")).to_string();
        let token = ready["apiToken"].as_str().unwrap_or_else(|| panic!("no apiToken: {ready}")).to_string();
        let stdin = child.stdin.take();
        Engine { child, stdin, api, token, ready }
    }

    /// One request; (status, headers, body). HTTP/1.0, so a body ends where the connection does.
    fn request(&self, method: &str, path: &str, body: Option<&J>, auth: bool) -> (u16, String, Vec<u8>) {
        let mut stream = TcpStream::connect(&self.api).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let auth = if auth { format!("Authorization: Bearer {}\r\n", self.token) } else { String::new() };
        write!(stream, "{method} {path} HTTP/1.0\r\nHost: {}\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", self.api, body.len()).unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("an HTTP response");
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or_else(|| panic!("no status: {head}"));
        (status, head, raw[split + 4..].to_vec())
    }

    fn json(&self, method: &str, path: &str, body: Option<&J>) -> J {
        let (status, head, body) = self.request(method, path, body, true);
        assert_eq!(status, 200, "{method} {path}: {head}\n{}", String::from_utf8_lossy(&body));
        serde_json::from_slice(&body).unwrap()
    }

    /// The `ink` events the engine streams, each its JSON, as they come.
    fn events(&self) -> Receiver<J> {
        let mut stream = TcpStream::connect(&self.api).unwrap();
        write!(stream, "GET /events HTTP/1.0\r\nHost: {}\r\nAuthorization: Bearer {}\r\nAccept: text/event-stream\r\n\r\n", self.api, self.token).unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { return };
                if let Some(data) = line.strip_prefix("data:")
                    && let Ok(event) = serde_json::from_str::<J>(data.trim())
                    && tx.send(event).is_err()
                {
                    return;
                }
            }
        });
        rx
    }

    /// The renderable bundle shown now: its revision and bytes.
    fn bundle(&self) -> (u64, Vec<u8>) {
        let (status, head, body) = self.request("GET", "/bundle", None, true);
        assert_eq!(status, 200, "{head}\n{}", String::from_utf8_lossy(&body));
        let revision = head
            .lines()
            .find_map(|l| l.to_ascii_lowercase().strip_prefix("x-ink-bundle-revision:").map(|v| v.trim().parse::<u64>().unwrap()))
            .unwrap_or_else(|| panic!("no revision header: {head}"));
        assert_eq!(&body[..4], b"INKB", "a scene bundle, as the viewer reads one");
        (revision, body)
    }

    /// Closes the engine's stdin, and its exit status once it has stopped.
    fn stop(mut self) -> std::process::ExitStatus {
        drop(self.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            if Instant::now() > deadline {
                let _ = self.child.kill();
                panic!("the engine did not stop within 30 s of its stdin closing");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The next state event, within the time left, that `want` accepts.
fn state_where(events: &Receiver<J>, until: Instant, what: &str, want: impl Fn(&J) -> bool) -> J {
    let mut last = J::Null;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        match events.recv_timeout(left) {
            Ok(event) if event["type"] == "state" => {
                if want(&event["state"]) {
                    return event["state"].clone();
                }
                last = event["state"].clone();
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    panic!("no state event {what} in time; the last: {last}")
}

fn built(state: &J) -> bool {
    state["build"]["state"] == "ok" && state["bundleRevision"].as_u64().is_some_and(|r| r > 0) && !state["refining"].as_bool().unwrap_or(false)
}

#[test]
fn the_engine_serves_a_shipped_model_live_through_an_edit_and_stops_cleanly() {
    let s = Scratch::new("engine");
    let model = s.0.join("stand.ink");
    let source = std::fs::read_to_string(Path::new(SHIPPED)).unwrap();
    std::fs::write(&model, &source).unwrap();
    let engine = Engine::start(&s, "stand.ink");
    assert!(engine.ready["mcpUrl"].as_str().is_some_and(|u| u.starts_with("http://127.0.0.1:")), "{}", engine.ready);
    // It runs this `ink` for checks and mass: it found itself.
    let cli = engine.ready["inkCli"].as_str().unwrap_or_else(|| panic!("the engine found no ink: {}", engine.ready));
    assert_eq!(std::fs::canonicalize(cli).unwrap(), std::fs::canonicalize(INK).unwrap());

    // Health needs no token; everything else does.
    let (status, _, body) = engine.request("GET", "/health", None, false);
    let health: J = serde_json::from_slice(&body).unwrap();
    assert_eq!((status, &health["ok"], &health["version"]), (200, &json!(true), &engine.ready["version"]), "{health}");
    assert_eq!(engine.request("GET", "/state", None, false).0, 401);

    let events = engine.events();
    let first = state_where(&events, Instant::now() + Duration::from_secs(180), "with the model built", built);
    assert_eq!(first["file"].as_str().map(|f| f.ends_with("stand.ink")), Some(true), "{first}");
    assert!(first["parts"].as_array().is_some_and(|p| !p.is_empty()), "{first}");
    // Opening a model without local catalog assets must work.
    assert!(first["catalog"].is_array(), "{first}");
    let (before, bytes) = engine.bundle();
    assert!(before >= first["bundleRevision"].as_u64().unwrap() && bytes.len() > 64);

    // An edit on disk reaches the viewer as an event and a new bundle.
    let edited = source.replace("(def phone-height 149.61)", "(def phone-height 120)");
    assert_ne!(edited, source, "the edit names a line of the example");
    std::fs::write(&model, edited).unwrap();
    let after = state_where(&events, Instant::now() + Duration::from_secs(180), "after the edit", |st| {
        built(st) && st["sourceFingerprint"] != first["sourceFingerprint"] && st["bundleRevision"].as_u64() > Some(before)
    });
    let (revision, changed) = engine.bundle();
    assert!(revision >= after["bundleRevision"].as_u64().unwrap() && revision > before, "{revision} after {before}");
    assert_ne!(changed, bytes, "the edited model's bundle");

    // Opening another shipped model by path works as well.
    let state = engine.json("POST", "/open", Some(&json!({"file": SHIPPED})));
    assert!(state["instanceId"].is_string(), "{state}");

    let status = engine.stop();
    assert!(status.success(), "the engine exits cleanly when its stdin closes: {status}");
    let log = std::fs::read_to_string(s.0.join("engine.log")).unwrap();
    assert!(!log.contains("stopped with requests still open"), "the event stream should drain on shutdown: {log}");
}
