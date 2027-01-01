//! `ink print` for the actions a print server answers, also what the `ink_write` tools run.

use serde_json::{Value, json};

const ACTIONS: [&str; 13] = ["discover", "printers", "status", "events", "submit", "slice", "queue", "upload", "start", "pause", "resume", "cancel", "remove"];

const USAGE: &str = "usage: ink print ACTION [FILE] [--printer ID] [--job JOB] [--supports] [--confirm] [--json]";

/// Whether the local print server answers `action`.
pub fn answers(action: &str) -> bool {
    ACTIONS.contains(&action)
}

/// What a command line asks for: its action, and the request's JSON object.
fn parse(args: &[String]) -> Result<(String, Value), String> {
    let (mut words, mut printer, mut job) = (Vec::new(), Value::Null, Value::Null);
    let (mut supports, mut confirm) = (false, false);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if arg.starts_with("--") => (flag, Some(value.to_owned())),
            _ => (arg.as_str(), None),
        };
        match flag {
            "--printer" | "--job" => {
                let value = inline.or_else(|| args.next().filter(|next| !next.starts_with('-')).cloned());
                let value = json!(value.ok_or_else(|| format!("{flag} needs a value"))?);
                *(if flag == "--job" { &mut job } else { &mut printer }) = value;
            }
            "--supports" | "--confirm" | "--json" if inline.is_some() => return Err(format!("{flag} takes no value")),
            "--supports" => supports = true,
            "--confirm" => confirm = true,
            "--json" => {} // The answer is always JSON.
            _ if arg.starts_with('-') => return Err(format!("unknown option {arg}")),
            _ => words.push(arg.clone()),
        }
    }
    let mut words = words.into_iter();
    let action = words.next().filter(|action| answers(action)).ok_or_else(|| format!("choose an action: {}", ACTIONS.join(", ")))?;
    let file = words.next();
    if let Some(extra) = words.next() {
        return Err(format!("unexpected argument {extra}"));
    }
    if action == "events" && printer.is_null() {
        return Err("events requires --printer".into());
    }
    // The server has a working directory of its own.
    let file = file.map(|file| std::fs::canonicalize(&file).or_else(|_| std::path::absolute(&file)).map_or(file, |path| path.to_string_lossy().into_owned()));
    Ok((action, json!({"file": file, "printer": printer, "job": job, "supports": supports, "confirm": confirm})))
}

/// Runs one command against the local print server and returns the exit code.
pub fn main(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{USAGE}\n\nactions: {}", ACTIONS.join(", "));
        return 0;
    }
    let (action, request) = match parse(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("{USAGE}\nink print: error: {error}");
            return 2;
        }
    };
    #[cfg(unix)]
    if let Ok(code) = ask(&action, &request) {
        return code;
    }
    let _ = (action, request);
    println!("{}", json!({"error": "local print server unavailable"}));
    1
}

#[cfg(unix)]
fn ask(action: &str, request: &Value) -> std::io::Result<i32> {
    use super::http;
    use std::io::{BufRead, BufReader, Write};
    use std::time::Duration;

    let mut socket = std::os::unix::net::UnixStream::connect(spool_directory().join("api.sock"))?;
    socket.set_read_timeout(Some(Duration::from_secs(1800)))?; // A slice may wait for others.
    let mut from = BufReader::new(socket.try_clone()?);
    if action == "events" {
        let printer = request["printer"].as_str().unwrap_or_default();
        if !printer.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
            println!("{}", json!({"error": "unknown printer"}));
            return Ok(1);
        }
        write!(socket, "GET /v1/events/{printer} HTTP/1.1\r\nHost: localhost\r\n\r\n")?;
        let (status, head) = http::response(&mut from)?;
        if status != 200 {
            return print_answer(&mut from, status, &head);
        }
        let mut out = std::io::stdout().lock();
        let mut line = Vec::new();
        while from.read_until(b'\n', &mut line)? > 0 {
            if out.write_all(&line).and_then(|()| out.flush()).is_err() {
                break; // Whoever was reading has left.
            }
            line.clear();
        }
        return Ok(0);
    }
    let action = if action == "submit" { "slice" } else { action };
    let body = request.to_string();
    write!(socket, "POST /v1/{action} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())?;
    let (status, head) = http::response(&mut from)?;
    print_answer(&mut from, status, &head)
}

/// Prints the server's JSON answer and returns the exit code it means.
#[cfg(unix)]
fn print_answer(from: &mut impl std::io::BufRead, status: u16, head: &super::http::Head) -> std::io::Result<i32> {
    let body = super::http::body(from, status, head, 64 << 20)?.ok_or(std::io::ErrorKind::InvalidData)?;
    println!("{}", serde_json::from_slice::<Value>(&body)?);
    Ok(i32::from(status != 200))
}

/// Where the print server of this user keeps its socket, queue and printer list.
#[cfg(unix)]
pub(super) fn spool_directory() -> std::path::PathBuf {
    std::env::home_dir().unwrap_or_default().join(".ink/print")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(args: &str) -> Result<(String, Value), String> {
        parse(&args.split(' ').map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn a_command_line_becomes_one_request() {
        let (action, request) = line("start --printer bench --job=0123 --confirm --json").unwrap();
        assert_eq!(action, "start");
        assert_eq!(request, json!({"file": null, "printer": "bench", "job": "0123", "supports": false, "confirm": true}));
        assert!(line("submit part.ink --printer=bench").unwrap().1["file"].as_str().unwrap().starts_with('/'));
        for (bad, why) in [
            ("events", "requires --printer"),
            ("start --confirm=false", "takes no value"),
            ("start --conf", "unknown option"),
            ("start --job", "needs a value"),
            ("start --printer --confirm", "needs a value"),
            ("erase", "choose an action"),
            ("submit a.ink b.ink", "unexpected argument"),
        ] {
            assert!(line(bad).unwrap_err().contains(why), "{bad}");
        }
    }
}
