//! The HTTP service, bound only inside the operator's private spool directory.

use super::super::client::spool_directory;
use super::super::http::Head;
use super::jobs::Spool;
use super::registry::Registry;
use super::{Error, Result, discover, problem};
use serde_json::{Map, Value, json};
use std::io::{self, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

const PARAMETERS: [&str; 5] = ["printer", "job", "file", "supports", "confirm"];

/// How often an event stream asks the printer.
const EVENT_EVERY: Duration = Duration::from_secs(2);

/// Refuses a directory that anyone else could read, write or have put there.
pub fn check_private(directory: &Path) -> Result<()> {
    let Some(found) = std::fs::symlink_metadata(directory).ok().filter(|found| found.is_dir()) else {
        return problem("print directory must be a private directory owned by this user");
    };
    // SAFETY: getuid takes nothing, cannot fail and touches no memory.
    if found.uid() != unsafe { libc::getuid() } || found.mode() & 0o077 != 0 {
        return problem("print directory must be private and owned by this user");
    }
    Ok(())
}

/// The service on its socket. Dropping it stops it.
pub struct Server {
    shared: Arc<Shared>,
    socket: PathBuf,
}

struct Shared {
    listener: UnixListener,
    spool: Spool,
    stopping: AtomicBool,
    stopped: (Mutex<()>, Condvar),
}

impl Server {
    /// Binds `api.sock` in `directory`, which must be private.
    pub fn bind(directory: &Path, spool: Spool) -> Result<Self> {
        check_private(directory)?;
        let socket = directory.join("api.sock");
        match std::fs::symlink_metadata(&socket) {
            Ok(found) if found.is_symlink() => return problem("api.sock must not be a symlink"),
            Ok(_) => std::fs::remove_file(&socket)?,
            Err(_) => {}
        }
        let listener = UnixListener::bind(&socket)?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
        Ok(Self { shared: Arc::new(Shared { listener, spool, stopping: AtomicBool::new(false), stopped: Default::default() }), socket })
    }

    /// Answers requests, each on a thread of its own, until this is dropped.
    pub fn serve(&self) -> impl FnOnce() + Send + 'static {
        let shared = self.shared.clone();
        move || {
            for client in shared.listener.incoming() {
                if shared.stopping.load(Ordering::SeqCst) {
                    return;
                }
                match client {
                    Ok(client) => {
                        let shared = shared.clone();
                        // A client that leaves early is no news.
                        std::thread::spawn(move || shared.answer(client));
                    }
                    // Out of file descriptors, most likely: let some requests end.
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        let _held = self.shared.stopped.0.lock();
        self.shared.stopped.1.notify_all();
        let _ = UnixStream::connect(&self.socket); // Wakes the listener.
    }
}

impl Shared {
    fn answer(&self, client: UnixStream) -> io::Result<()> {
        client.set_read_timeout(Some(Duration::from_secs(15)))?;
        client.set_write_timeout(Some(Duration::from_secs(15)))?;
        let mut to = client.try_clone()?;
        let mut from = BufReader::new(client);
        let head = Head::read(&mut from)?;
        // Read even what will be refused: closing with bytes unread can cost the client its answer.
        let size = head.get("content-length").and_then(|size| size.parse::<usize>().ok()).unwrap_or_default();
        let mut body = vec![0; size.min(64 * 1024)];
        from.read_exact(&mut body)?;
        let mut words = head.line.split(' ');
        let (method, path) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
        let (status, answer) = match (method, path.strip_prefix("/v1/")) {
            ("GET", Some(path)) => match path.strip_prefix("events/").filter(|printer| self.spool.registry.get(printer).is_some()) {
                Some(printer) => return self.stream(&mut to, printer),
                None => (404, json!({"error": "unknown printer"})),
            },
            ("GET", None) => (404, json!({"error": "unknown printer"})),
            ("POST", Some(action)) => match self.request(action, &head, &body) {
                Ok(Some(answer)) => (200, answer),
                Ok(None) => (404, json!({"error": "unknown endpoint"})),
                Err(Error::Internal) => (502, json!({"error": Error::Internal.to_string()})),
                Err(error) => (409, json!({"error": error.to_string()})),
            },
            ("POST", None) => (404, json!({"error": "unknown endpoint"})),
            _ => (501, json!({"error": "unsupported method"})),
        };
        let reason = match status {
            200 => "OK",
            404 => "Not Found",
            409 => "Conflict",
            501 => "Not Implemented",
            _ => "Bad Gateway",
        };
        let body = answer.to_string();
        write!(to, "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    /// Does what a request asks, or returns None for an endpoint there is none of.
    fn request(&self, action: &str, head: &Head, body: &[u8]) -> Result<Option<Value>> {
        if !(1..=8192).contains(&body.len()) || !head.is_json() {
            return problem("expected a small JSON object");
        }
        if action != "discover" && !Spool::knows(action) {
            return Ok(None);
        }
        let Ok(request) = serde_json::from_slice::<Value>(body) else { return problem("invalid JSON body") };
        let Some(fields) = request.as_object() else { return problem("expected an object") };
        if !fields.keys().all(|key| PARAMETERS.contains(&key.as_str()) || (action == "slice" && matches!(key.as_str(), "sources" | "imports"))) {
            return problem("unknown request parameter");
        }
        if action == "discover" { Ok(Some(discover::discover())) } else { self.spool.call(action, &request).map(Some) }
    }

    /// Sends the printer's status every two seconds until the client leaves.
    fn stream(&self, to: &mut UnixStream, printer: &str) -> io::Result<()> {
        write!(to, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n")?;
        let request = Value::Object(Map::from_iter([("printer".into(), json!(printer))]));
        while !self.stopping.load(Ordering::SeqCst) {
            let status = self.spool.call("status", &request).unwrap_or_else(|_| json!({"state": "unavailable"}));
            write!(to, "data: {status}\n\n")?;
            let held = self.stopped.0.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = self.stopped.1.wait_timeout_while(held, EVENT_EVERY, |()| !self.stopping.load(Ordering::SeqCst));
        }
        Ok(())
    }
}

const USAGE: &str = "usage: ink-slicer print-server --root DIR [--config FILE] [--binary FILE]

Runs the local print server in the foreground. See ink spec --section Slicer.

  --root DIR     models are read only from under this directory
  --config FILE  the printers (default: ~/.ink/print/printers.json)
  --binary FILE  the ink-slicer to slice with (default: this one)";

/// `ink-slicer print-server`. Returns the exit code.
pub fn main(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{USAGE}");
        return 0;
    }
    let (mut root, mut config, mut binary) = (None, None, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let (flag, value) = arg.split_once('=').map_or((arg.as_str(), None), |(flag, value)| (flag, Some(value.to_owned())));
        let slot = match flag {
            "--root" => &mut root,
            "--config" => &mut config,
            "--binary" => &mut binary,
            _ => return usage(&format!("unknown option {arg}")),
        };
        match value.or_else(|| args.next().cloned()) {
            Some(value) if !value.is_empty() => *slot = Some(PathBuf::from(value)),
            _ => return usage(&format!("{flag} needs a value")),
        }
    }
    let Some(root) = root else { return usage("--root is required") };
    let Err(error) = run(&root, config, binary);
    eprintln!("{error}");
    1
}

fn usage(error: &str) -> i32 {
    eprintln!("{USAGE}\n\nerror: {error}");
    2
}

fn run(root: &Path, config: Option<PathBuf>, binary: Option<PathBuf>) -> std::result::Result<std::convert::Infallible, String> {
    const CHECK: &str = "check printer registry, project root and slicer binary";
    let explain = |error: Error| if error == Error::Internal { CHECK.to_owned() } else { error.to_string() };
    // SAFETY: umask only swaps a number, and no other thread has started yet.
    unsafe { libc::umask(0o077) };
    let home = spool_directory();
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&home).map_err(|_| CHECK)?;
    check_private(&home).map_err(explain)?;
    // The Python server took the same lock, so the two never share a queue.
    let lock = std::fs::OpenOptions::new().append(true).create(true).open(home.join("lock")).map_err(|_| CHECK)?;
    lock.try_lock().map_err(|_| "print server already running")?;
    let registry = Registry::load(&config.unwrap_or_else(|| home.join("printers.json")), |name| std::env::var(name).ok()).map_err(explain)?;
    let binary = binary.map_or_else(std::env::current_exe, std::fs::canonicalize).map_err(|_| CHECK)?;
    let spool = Spool::open(&home, root, &binary, Arc::new(registry)).map_err(explain)?;
    let server = Server::bind(&home, spool).map_err(explain)?;
    eprintln!("print server ready at {}", server.socket.display());
    server.serve()();
    unreachable!("a server that is not dropped serves on")
}
