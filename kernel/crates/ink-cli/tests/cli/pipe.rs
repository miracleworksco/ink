use crate::common::*;
use std::io::Read;
use std::process::{Command, Stdio};

/// `ink ARGS | head -c N`: the bytes read, its exit code and stderr, the pipe closed after `n` bytes (0: before any).
fn into_head(args: &[&str], n: usize) -> (Vec<u8>, Option<i32>, String) {
    let mut child = Command::new(INK).args(args).current_dir(ROOT).env("INK_NO_PLUGINS", "1").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut head = vec![0; n];
    stdout.read_exact(&mut head).unwrap();
    drop(stdout);
    let mut stderr = String::new();
    child.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    (head, child.wait().unwrap().code(), stderr)
}

#[test]
fn a_reader_that_stops_early_ends_ink_quietly() {
    // ink spec --all is more than a pipe holds, so ink is still writing when the reader goes.
    let (head, code, stderr) = into_head(&["spec", "--all"], 16);
    assert!(head.starts_with(b"#"), "{}", String::from_utf8_lossy(&head));
    assert!(code == Some(0) && !stderr.contains("panicked") && !stderr.to_lowercase().contains("broken pipe"), "{code:?}: {stderr}");
    let s = Scratch::new("pipe-render");
    let m = s.model("cube.ink", "(import \"std\")\n(body cube (shape (box 10 10 10)))\n");
    let png = s.path("cube.png");
    let (_, code, stderr) = into_head(&["render", &m, "--out", &png, "--size", "64"], 0);
    assert!(code == Some(0) && !stderr.contains("panicked") && !stderr.to_lowercase().contains("broken pipe"), "{code:?}: {stderr}");
    assert!(std::path::Path::new(&png).exists());
}

#[test]
fn a_reader_that_stops_early_preserves_a_failed_check_exit_code() {
    let s = Scratch::new("pipe-failed-check");
    // Make the failed report larger than a typical pipe so the reader closes mid-write.
    let mut reqs = String::from("(import \"std\")\n(body b (shape (box 10 10 10)))\n(assembly root (instance a b))\n");
    for i in 0..300 {
        reqs.push_str(&format!("(require req-long-diagnostic-name-{i:04} (value 1 > 2))\n"));
    }
    let big = s.model("reqs.ink", &reqs);
    let (head, code, stderr) = into_head(&["require", &big, "--require-proven"], 16);
    assert!(head.starts_with(b"{"), "{}", String::from_utf8_lossy(&head));
    assert_eq!(code, Some(3), "expected failed require exit 3, got {code:?}: {stderr}");
    assert!(!stderr.contains("panicked") && !stderr.to_lowercase().contains("broken pipe"), "unexpected stderr: {stderr}");
}
