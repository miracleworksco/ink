use crate::common::*;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

mod answers;
mod session;
#[cfg(target_os = "linux")]
mod stopping;
mod tools;
mod verdict;
mod worker;

pub fn par<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(4, |c| c.get()).min(n);
    let mut done: Vec<(usize, T)> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= n {
                            break out;
                        }
                        out.push((i, f(i)));
                    }
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    });
    done.sort_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

#[cfg(unix)]
pub fn until<T>(cond: impl FnMut() -> Option<T>) -> Option<T> {
    until_by(Instant::now() + Duration::from_secs(60), cond)
}

#[cfg(unix)]
pub fn until_by<T>(by: Instant, mut cond: impl FnMut() -> Option<T>) -> Option<T> {
    loop {
        if let Some(v) = cond() {
            return Some(v);
        }
        if Instant::now() > by {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(target_os = "linux")]
pub fn signal(sig: &str, pid: u32) {
    let ok = Command::new("kill").arg(format!("-{sig}")).arg(pid.to_string()).status().is_ok_and(|s| s.success());
    assert!(ok, "kill -{sig} {pid} failed");
}

#[cfg(target_os = "linux")]
fn stop_call(pid: u32, by: Instant) -> bool {
    let sent = Instant::now();
    let out = Command::new("kill").arg("-STOP").arg(pid.to_string()).output().unwrap_or_else(|e| panic!("cannot run kill: {e}"));
    let state = || std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| s.rsplit_once(')').and_then(|(_, r)| r.trim_start().chars().next()));
    assert!(out.status.success() || matches!(state(), None | Some('Z' | 'X')), "kill -STOP {pid} failed with the process there: {}", String::from_utf8_lossy(&out.stderr));
    if !out.status.success() || sent >= by {
        return false;
    }
    until(|| match state() {
        Some('R' | 'S' | 'D') => None,
        other => Some(other),
    })
    .flatten()
        == Some('T')
}

#[cfg(target_os = "linux")]
pub fn cmdline(pid: u32) -> Vec<String> {
    std::fs::read(format!("/proc/{pid}/cmdline")).map_or(vec![], |b| b.split(|&c| c == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
}

#[cfg(target_os = "linux")]
pub fn running_with(arg: &str) -> Vec<u32> {
    std::fs::read_dir("/proc").unwrap().filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok()).filter(|&p| cmdline(p).iter().any(|a| a == arg)).collect()
}

pub struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
}

impl Server {
    pub fn start(cwd: &str, tmp: &Path, env: &[(&str, &str)]) -> Server {
        // This suite exercises the complete legacy surface. Default discovery has separate coverage.
        Server::spawn(cwd, tmp, &["--tools=full"], env, true)
    }
    pub fn start_with_args(cwd: &str, tmp: &Path, args: &[&str], env: &[(&str, &str)]) -> Server {
        Server::spawn(cwd, tmp, args, env, true)
    }
    #[cfg(target_os = "linux")]
    pub fn unread(cwd: &str, tmp: &Path) -> Server {
        Server::spawn(cwd, tmp, &[], &[], false)
    }
    fn spawn(cwd: &str, tmp: &Path, args: &[&str], env: &[(&str, &str)], read: bool) -> Server {
        Self::with_binary(INK, cwd, tmp, args, env, read)
    }
    fn with_binary(binary: &str, cwd: &str, tmp: &Path, args: &[&str], env: &[(&str, &str)], read: bool) -> Server {
        let mut cmd = Command::new(binary);
        cmd.arg("mcp").args(args).current_dir(cwd).env("RAYON_NUM_THREADS", THREADS).env("INK_NO_PLUGINS", "1").env(if cfg!(windows) { "TMP" } else { "TMPDIR" }, tmp);
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.stdin(Stdio::piped()).stdout(if read { Stdio::piped() } else { Stdio::null() }).stderr(Stdio::null());
        let mut child = cmd.spawn().unwrap_or_else(|e| panic!("cannot run {INK} mcp: {e}"));
        let stdin = child.stdin.take();
        let (tx, lines) = std::sync::mpsc::channel();
        if let Some(out) = child.stdout.take() {
            std::thread::spawn(move || {
                for l in std::io::BufReader::new(out).lines() {
                    let Ok(l) = l else { break };
                    if tx.send(l).is_err() {
                        break;
                    }
                }
            });
        }
        Server { child, stdin, lines }
    }
    pub fn pid(&self) -> u32 {
        self.child.id()
    }
    pub fn dir(&self, tmp: &Path) -> std::path::PathBuf {
        tmp.join(format!("ink-mcp-{}", self.pid()))
    }
    pub fn write(&mut self, text: &str) {
        let i = self.stdin.as_mut().expect("its input is closed");
        i.write_all(text.as_bytes()).unwrap();
        i.flush().unwrap();
    }
    pub fn send(&mut self, mut m: Value) {
        m["jsonrpc"] = json!("2.0");
        self.write(&format!("{m}\n"));
    }
    pub fn next(&self) -> Value {
        let l = self.lines.recv_timeout(Duration::from_secs(300)).unwrap_or_else(|e| panic!("ink mcp wrote nothing in 5 min ({e})"));
        serde_json::from_str(&l).unwrap_or_else(|e| panic!("ink mcp wrote non-JSON ({e}): {l}"))
    }
    pub fn rpc(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(json!({"id": id, "method": method, "params": params}));
        self.next()
    }
    pub fn call(&mut self, id: u64, args: Value) -> (bool, Vec<Value>) {
        self.call_on(id, "ink", args)
    }
    pub fn call_on(&mut self, id: u64, tool: &str, args: Value) -> (bool, Vec<Value>) {
        let r = self.rpc(id, "tools/call", json!({"name": tool, "arguments": args}));
        let res = &r["result"];
        assert!(res.is_object(), "call {id}: no result: {}", pretty(&r));
        (res["isError"] == true, res["content"].as_array().unwrap().clone())
    }
    pub fn answer(&mut self, id: u64, args: Value) -> (bool, Value) {
        let (err, c) = self.call(id, args);
        let t = c[0]["text"].as_str().unwrap();
        (err, serde_json::from_str(t).unwrap_or_else(|e| panic!("call {id}: non-JSON ({e}): {t}")))
    }
    pub fn close(&mut self) -> ExitStatus {
        self.stdin = None;
        self.wait()
    }
    pub fn wait(&mut self) -> ExitStatus {
        let t = Instant::now();
        loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                return s;
            }
            assert!(t.elapsed() < Duration::from_secs(120), "ink mcp still running 2 min after it was ended");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    #[cfg(target_os = "linux")]
    pub fn calls_with(&self, arg: &str) -> Vec<u32> {
        let tasks = format!("/proc/{}/task", self.pid());
        let Ok(ts) = std::fs::read_dir(&tasks) else { return vec![] };
        ts.filter_map(|t| std::fs::read_to_string(t.ok()?.path().join("children")).ok())
            .flat_map(|c| c.split_whitespace().filter_map(|p| p.parse().ok()).collect::<Vec<u32>>())
            .filter(|&p| cmdline(p).iter().any(|a| a == arg))
            .collect()
    }
    #[cfg(target_os = "linux")]
    pub fn has_children(&self) -> bool {
        let tasks = format!("/proc/{}/task", self.pid());
        std::fs::read_dir(&tasks).is_ok_and(|ts| ts.filter_map(|t| std::fs::read_to_string(t.ok()?.path().join("children")).ok()).any(|c| !c.trim().is_empty()))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            #[cfg(unix)]
            let _ = Command::new("kill").arg("-TERM").arg(self.pid().to_string()).status();
            #[cfg(windows)]
            drop(self.stdin.take());
            let t = Instant::now();
            while self.child.try_wait().ok().flatten().is_none() && t.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ = self.child.kill();
            _ = self.child.wait();
        }
    }
}

/// A model whose load never ends: it doubles its work at each of 200 levels.
#[cfg(target_os = "linux")]
pub fn never_ending(s: &Scratch) -> String {
    s.model("never.ink", "(fn twice (n) (if (< n 1) 1 (+ (twice (- n 1)) (twice (- n 1))))) (def a (twice 200))\n")
}

fn text(c: &[Value]) -> &str {
    c[0]["text"].as_str().unwrap_or("")
}

fn cut(s: &str) -> &str {
    &s[..s.floor_char_boundary(400)]
}
