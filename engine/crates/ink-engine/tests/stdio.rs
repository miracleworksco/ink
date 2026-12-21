use std::io::Write;
use std::process::{Command, Stdio};

const ENGINE: &str = env!("CARGO_BIN_EXE_ink-engine");

#[test]
fn closed_ready_pipe_does_not_panic() {
    for mode in ["--spacemouse-bridge", "--exit-on-stdin-eof"] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let out = Command::new(ENGINE).arg(mode).stdout(writer).output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("panicked"), "{mode}: {stderr}");
        assert_eq!(out.status.code(), Some(i32::from(mode == "--exit-on-stdin-eof")), "{stderr}");
    }
}

#[test]
fn bridge_exits_cleanly_on_invalid_utf8_and_eof() {
    let mut child = Command::new(ENGINE).arg("--spacemouse-bridge").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"focus off\n\xff\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let ready: serde_json::Value = serde_json::from_slice(out.stdout.split(|b| *b == b'\n').next().unwrap()).unwrap();
    assert_eq!(ready["t"], "ready");
}

#[cfg(unix)]
#[test]
fn stdin_eof_reaps_background_check() {
    use std::fs;
    use std::time::{Duration, Instant};

    let dir = std::env::temp_dir().join(format!("ink-engine-check-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("part.ink"), r#"(import "std") (body bar (shape (box 10 4 5)))"#).unwrap();
    let ink = dir.join("ink");
    let mut sh = Command::new("/bin/sh").args(["-c", "cat > ink && chmod 700 ink"]).current_dir(&dir).stdin(Stdio::piped()).spawn().unwrap();
    sh.stdin.take().unwrap().write_all(b"#!/bin/sh\n[ \"$1\" = check ] || exit 1\necho $$ > pid\nexec sleep 15\n").unwrap();
    assert!(sh.wait().unwrap().success());
    let mut child = Command::new(ENGINE)
        .current_dir(&dir)
        .env("INK_BIN", ink)
        .args(["--model", "part.ink", "--exit-on-stdin-eof"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let pid = loop {
        if let Some(pid) = fs::read_to_string(dir.join("pid")).ok().and_then(|s| s.trim().parse::<u32>().ok()) {
            break pid;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "check never started");
        std::thread::sleep(Duration::from_millis(10));
    };
    let pid = pid.to_string();
    assert!(process_state(&pid).is_some());
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(process_state(&pid), None, "check {pid} still present after engine exited");
}

/// The state letter `ps` gives `pid` (`Z` a zombie), or None once it is reaped: alike on Linux and macOS.
#[cfg(unix)]
fn process_state(pid: &str) -> Option<char> {
    let out = std::process::Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().chars().next()
}

#[test]
fn bridge_rejects_unterminated_input_without_waiting_for_eof() {
    use std::time::{Duration, Instant};
    let mut child = Command::new(ENGINE).arg("--spacemouse-bridge").stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    child.stdin.as_mut().unwrap().write_all(&[b'x'; 256]).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            drop(child.stdin.take());
            child.wait().unwrap();
            panic!("still reading an oversized focus command");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(child.wait().unwrap().success());
}

#[cfg(unix)]
#[test]
fn invalid_path_bytes_report_a_usage_error() {
    use std::os::unix::ffi::OsStrExt;
    let out = Command::new(ENGINE).arg("--model").arg(std::ffi::OsStr::from_bytes(b"part-\xff.ink")).arg("--exit-on-stdin-eof").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stderr.starts_with(b"ink-engine: arguments and paths must be valid UTF-8"));
}
