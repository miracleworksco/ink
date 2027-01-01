//! A single destination for a live request. The account credential travels through stdin,
//! never argv. Ignore curl startup files, redirects and inherited supplier credentials.
use ink_buy::adapter::AdapterContext;
use ink_buy::suppliers::{Availability, MAX_REQUEST_BYTES, Request, Suppliers};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::Fail;

const SIGN_IN: &str = "Sign in to Ink for live supplier requests. For the CLI or MCP, set INK_CLOUD_API_KEY to an Ink API key.";
const MAX_REPLY: usize = 8 << 20;
// Allow for curl's final line with the HTTP status and optional Retry-After.
const MAX_OUTPUT: usize = MAX_REPLY + 64;

pub(crate) struct Client {
    url: String,
    socket: Option<PathBuf>,
    token: String,
    available: Availability,
    // Only lost authorization invalidates the whole packet. Keep other shops' work
    // on errors, but report an incomplete run and stop dispatching when throttled.
    signed_out: AtomicBool,
    throttled: OnceLock<String>,
    incomplete: AtomicBool,
    // The service accepts at most four simultaneous uploads on one instance.
    slots: ink_buy::par::Semaphore,
}

impl Client {
    pub(crate) fn connect() -> Result<Self, Fail> {
        let raw = std::env::var("INK_CLOUD_API_URL").unwrap_or_else(|_| "https://inkbuild.com/api/v1".into());
        let base = raw.trim().trim_end_matches('/');
        if matches!(base.to_ascii_lowercase().as_str(), "" | "0" | "off" | "false" | "disabled" | "none")
            || std::env::var("INK_PRIVATE_WORKSPACE").is_ok_and(|v| matches!(v.trim(), "1" | "true"))
            || std::env::var_os("INK_PROJECT_SYNC_GRANT_FILE").is_some()
            || std::env::var_os("INK_PROJECT_SYNC_API_URL").is_some()
        {
            return Err(Fail::Run("This workspace is offline or has Ink supplier access disabled. Prepare a local plan without live options.".into()));
        }
        let url = endpoint(base).ok_or_else(|| Fail::Run("Use an HTTPS Ink Cloud API URL, or HTTP on loopback for local testing.".into()))?;
        let socket = std::env::var_os("INK_CLOUD_API_SOCKET").map(PathBuf::from);
        if socket.as_ref().is_some_and(|s| !s.is_absolute() || base != "http://127.0.0.1/api/v1") {
            return Err(Fail::Run("Invalid local Ink supplier connection.".into()));
        }
        let token = std::env::var("INK_CLOUD_API_KEY").unwrap_or_default().trim().to_owned();
        if token.is_empty() || token.len() > 16 * 1024 || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Fail::Run(SIGN_IN.into()));
        }
        let mut client = Self {
            url,
            socket,
            token,
            available: Availability::default(),
            signed_out: AtomicBool::new(false),
            throttled: OnceLock::new(),
            incomplete: AtomicBool::new(false),
            slots: ink_buy::par::Semaphore::new(4),
        };
        client.available = Availability::discover(&client).map_err(Fail::Run)?;
        Ok(client)
    }

    pub(crate) fn supports(&self, id: &str) -> bool {
        self.available.supports(id)
    }

    pub(crate) fn context(&self) -> AdapterContext<'_> {
        AdapterContext::live(self, self.available.clone())
    }

    pub(crate) fn plan_complete(&self) -> Result<bool, Fail> {
        if self.signed_out.load(Relaxed) {
            return Err(Fail::Run(SIGN_IN.into()));
        }
        Ok(!self.incomplete.load(Relaxed))
    }

    fn post(&self, request: &Request) -> Result<serde_json::Value, String> {
        let body = serde_json::to_vec(request).map_err(|_| "Cannot prepare the Ink quote.")?;
        if body.len() > MAX_REQUEST_BYTES {
            return Err("The quote exceeds 24 MiB. Select fewer files.".into());
        }
        // A private, short-lived JSON file avoids putting the authorization header on disk.
        let mut payload = tempfile::NamedTempFile::new().map_err(|_| "Could not stage this quote.")?;
        payload.write_all(&body).map_err(|_| "Could not stage this quote.")?;
        let mut data = std::ffi::OsString::from("@");
        data.push(payload.path());
        let mut command = Command::new("curl");
        command
            .env_remove("INK_CLOUD_API_KEY")
            .env_remove("INK_CLOUD_API_SOCKET")
            .args(["--disable", "--silent", "--globoff", "--proto", "=https,http", "--connect-timeout", "12", "--max-time", "90", "--max-filesize"])
            .arg(MAX_REPLY.to_string())
            .args(["--header", "@-", "--header", "Content-Type: application/json", "--data-binary"])
            .arg(data)
            .args(["--write-out", "\n%{http_code}%header{retry-after}"]);
        if self.url.starts_with("http://") {
            command.args(["--noproxy", "*"]);
        }
        if let Some(socket) = &self.socket {
            command.arg("--unix-socket").arg(socket);
        }
        let mut child = command
            .arg("--url")
            .arg(&self.url)
            .stdout(Stdio::piped())
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Ink needs curl for online supplier requests.")?;
        let sent = writeln!(child.stdin.take().unwrap(), "Authorization: Bearer {}", self.token);
        let mut reply = Vec::new();
        let read = child.stdout.take().unwrap().take((MAX_OUTPUT + 1) as u64).read_to_end(&mut reply);
        if sent.is_err() || read.is_err() || reply.len() > MAX_OUTPUT {
            let _ = child.kill();
        }
        let status = child.wait().map_err(|_| "Ink could not complete the supplier request.")?;
        if !status.success() || reply.len() > MAX_OUTPUT || sent.is_err() || read.is_err() {
            return Err("Ink could not reach the supplier service. Check your connection or prepare a local plan.".into());
        }
        let end = reply.iter().rposition(|&b| b == b'\n').filter(|&pos| pos <= MAX_REPLY).ok_or("Invalid reply from the Ink supplier service.")?;
        let body = &reply[..end];
        let (status, retry_after) = reply[end + 1..].split_at_checked(3).ok_or("Missing HTTP status from the Ink supplier service.")?;
        match status {
            b"200" => serde_json::from_slice(body).map_err(|_| "Invalid reply from the Ink supplier service.".into()),
            b"401" | b"403" => {
                self.signed_out.store(true, Relaxed);
                Err(SIGN_IN.into())
            }
            b"413" => Err("This quote is too large. Select fewer files.".into()),
            b"429" => {
                // The service returns seconds. Older curl versions omit this header.
                let seconds = std::str::from_utf8(retry_after).ok().and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(60);
                Err(self.throttled.get_or_init(|| format!("Too many supplier requests. Wait {seconds} seconds before retrying.")).clone())
            }
            b"504" => Err("The supplier request timed out. Check for an existing draft before trying again.".into()),
            b"400" | b"422" => Err("Ink declined this quote. Check the selected supplier, part numbers and file formats.".into()),
            _ => Err("The Ink supplier service is unavailable. You can still prepare a local plan.".into()),
        }
    }
}

impl Suppliers for Client {
    fn send(&self, request: &Request) -> Result<serde_json::Value, String> {
        let _permit = self.slots.acquire();
        if self.signed_out.load(Relaxed) {
            return Err(SIGN_IN.into());
        }
        if let Some(error) = self.throttled.get() {
            return Err(error.clone());
        }
        let result = self.post(request);
        let incomplete = match &result {
            Err(_) => true,
            Ok(v) => v["unavailable"] == true || v["quotes"].as_array().is_some_and(|quotes| quotes.iter().any(|q| q["unavailable"] == true)),
        };
        if incomplete {
            self.incomplete.store(true, Relaxed);
        }
        result
    }
}

pub(crate) fn error_code(message: &str) -> Option<&'static str> {
    (message == SIGN_IN).then_some("unauthorized")
}

fn endpoint(base: &str) -> Option<String> {
    let uri = base.parse::<http::Uri>().ok()?;
    let host = uri.host()?;
    if host.is_empty() || uri.authority()?.as_str().contains('@') || uri.query().is_some() || base.contains(['#', '\\']) {
        return None;
    }
    match uri.scheme_str()? {
        "https" => (),
        "http" if matches!(host, "localhost" | "127.0.0.1" | "[::1]") => (),
        _ => return None,
    }
    let api = if uri.path() == "/" { "/api/v1" } else { "" };
    Some(format!("{base}{api}/vendors/quote"))
}
