//! One HTTP exchange with a printer. Only its JSON object or a fixed error comes back.

use super::super::http;
use super::tls::{self, TlsStream};
use super::{Error, Result, net, problem};
use rustls::ClientConfig;
use serde_json::Value;
use std::io::{self, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

const MAX_RESPONSE: u64 = 1 << 20;
pub(super) const OFFLINE: &str = "printer offline or connection failed";

/// Where a printer's HTTP service is, and how it knows us.
pub struct Link {
    host: String,
    port: u16,
    tls: Option<Arc<ClientConfig>>,
    api_key: Option<String>,
    /// The only address to go to, where the host's name may lead to several machines.
    pub peer: Option<SocketAddr>,
    /// The longest a printer may stay silent, or take no more of an upload.
    pub timeout: Duration,
    /// What an HTTP status means on this kind of printer.
    pub refusal: fn(u16) -> Option<&'static str>,
}

/// A request's method, path, body and further headers.
pub struct Request<'a> {
    pub method: &'static str,
    pub path: &'a str,
    pub body: &'a [u8],
    pub headers: Vec<(&'static str, String)>,
}

impl<'a> Request<'a> {
    pub fn new(method: &'static str, path: &'a str) -> Self {
        Self { method, path, body: &[], headers: Vec::new() }
    }

    pub fn body(mut self, content_type: &str, body: &'a [u8]) -> Self {
        self.body = body;
        self.header("Content-Type", content_type)
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

impl Link {
    /// `url` is an origin, without a path or credentials. `api_key` goes out as `X-Api-Key`.
    pub fn new(url: Option<&str>, certificate: Option<&str>, api_key: Option<&str>) -> Result<Self> {
        let (https, host, port) = url.and_then(origin).ok_or_else(|| Error::Problem("expected an HTTP(S) printer origin".into()))?;
        net::check_host(&host)?;
        if certificate.is_some() && !https {
            return problem("certificate requires an https:// printer URL");
        }
        let tls = if https { Some(tls::config(certificate, true)?) } else { None };
        Ok(Self { host, port, tls, api_key: api_key.map(str::to_owned), peer: None, timeout: Duration::from_secs(10), refusal: |_| None })
    }

    pub fn get(&self, path: &str) -> Result<Value> {
        self.send(&Request::new("GET", path))
    }

    /// A reading that only identifies the run: without it, status still answers.
    pub fn ask(&self, path: &str) -> Value {
        self.get(path).unwrap_or_default()
    }

    pub fn post(&self, path: &str) -> Result<Value> {
        self.send(&Request::new("POST", path))
    }

    pub fn post_json(&self, path: &str, body: &Value) -> Result<Value> {
        self.send(&Request::new("POST", path).body("application/json", body.to_string().as_bytes()))
    }

    /// Uploads `data` as the `file` field of a form, next to `fields`.
    pub fn post_form(&self, path: &str, name: &str, data: &[u8], fields: &[(&str, &str)]) -> Result<Value> {
        let boundary = super::hex(&super::random::<16>());
        let mut body = Vec::with_capacity(data.len() + 1024);
        for (key, value) in fields {
            write!(body, "--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}\r\n")?;
        }
        write!(body, "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n")?;
        body.extend_from_slice(data);
        write!(body, "\r\n--{boundary}--\r\n")?;
        self.send(&Request::new("POST", path).body(&format!("multipart/form-data; boundary={boundary}"), &body))
    }

    /// Sends one request on a connection of its own. Redirects are refused, like any other status
    /// that is not a success: following one could carry the credential elsewhere.
    pub fn send(&self, request: &Request) -> Result<Value> {
        let tcp = match self.peer {
            Some(peer) => net::dial(peer, self.timeout).map_err(|_| Error::Problem(OFFLINE.into()))?,
            None => net::connect(&self.host, self.port, self.timeout, OFFLINE)?,
        };
        let mut stream = match &self.tls {
            Some(config) => Stream::Tls(Box::new(tls::handshake(config, &self.host, tcp, OFFLINE)?)),
            None => Stream::Plain(tcp),
        };
        let offline = |_| Error::Problem(OFFLINE.into());
        match self.write(&mut stream, request) {
            // The printer may refuse a body before reading all of it. Prefer its answer.
            Err(error) if matches!(error.kind(), io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted) => {}
            written => written.map_err(offline)?,
        }
        // The network may still hold much of the body, and the printer then syncs its USB drive.
        let wait = self.timeout + Duration::from_secs_f64(request.body.len() as f64 / 50_000.0);
        stream.tcp().set_read_timeout(Some(wait))?;
        let mut from = BufReader::new(stream);
        let (status, head) = http::response(&mut from).map_err(offline)?;
        match status {
            200..300 => {}
            401 => return Err(Error::Unauthorized(head.all("www-authenticate").map(str::to_owned).collect())),
            403 => return Err(Error::Refused("printer authentication failed".into())),
            _ => {
                let why = (self.refusal)(status).map_or_else(|| format!("printer HTTP {status}"), str::to_owned);
                return Err(if (400..500).contains(&status) { Error::Refused(why) } else { Error::Problem(why) });
            }
        }
        if request.method != "GET" && !head.is_json() {
            return Ok(Value::Object(Default::default()));
        }
        // A reading only failed. Anything else may have been done.
        let unclear = |why: &str| Err(if request.method == "GET" { Error::Problem(why.into()) } else { Error::Ambiguous(why.into()) });
        let Some(body) = http::body(&mut from, status, &head, MAX_RESPONSE).map_err(offline)? else {
            return unclear("printer response too large");
        };
        if body.is_empty() {
            return Ok(Value::Object(Default::default()));
        }
        match serde_json::from_slice(&body) {
            Ok(Value::Object(fields)) if !fields.contains_key("error") => Ok(Value::Object(fields)),
            Ok(_) => unclear("printer rejected request"),
            Err(_) => unclear("invalid printer JSON response"),
        }
    }

    fn write(&self, stream: &mut Stream, request: &Request) -> io::Result<()> {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let mut head = format!("{} {} HTTP/1.1\r\nHost: {host}", request.method, request.path);
        if self.port != self.default_port() {
            head += &format!(":{}", self.port);
        }
        head += "\r\nAccept-Encoding: identity\r\n";
        if let Some(key) = &self.api_key {
            head += &format!("X-Api-Key: {key}\r\n");
        }
        for (name, value) in &request.headers {
            head += &format!("{name}: {value}\r\n");
        }
        if !request.body.is_empty() || matches!(request.method, "POST" | "PUT") {
            head += &format!("Content-Length: {}\r\n", request.body.len());
        }
        head += "\r\n";
        stream.write_all(head.as_bytes())?;
        // In blocks, the timeout bounds a stall, however slow the printer's Wi-Fi is.
        for block in request.body.chunks(16 * 1024) {
            stream.write_all(block)?;
        }
        stream.flush()
    }

    fn default_port(&self) -> u16 {
        if self.tls.is_some() { 443 } else { 80 }
    }
}

/// Whether an origin is HTTPS, its host and its port.
fn origin(url: &str) -> Option<(bool, String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let https = match scheme.to_ascii_lowercase().as_str() {
        "http" => false,
        "https" => true,
        _ => return None,
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.contains(['/', '?', '#', '@', '\\']) {
        return None;
    }
    let (host, port) = match rest.strip_prefix('[') {
        Some(rest) => {
            let (host, port) = rest.split_once(']')?;
            host.parse::<std::net::Ipv6Addr>().ok()?;
            (host, port)
        }
        None => rest.split_at(rest.find(':').unwrap_or(rest.len())),
    };
    let port = match port.strip_prefix(':') {
        Some(port) if port.bytes().all(|b| b.is_ascii_digit()) => port.parse().ok().filter(|port| *port > 0)?,
        None if port.is_empty() => {
            if https {
                443
            } else {
                80
            }
        }
        _ => return None,
    };
    (!host.is_empty()).then(|| (https, host.to_ascii_lowercase(), port))
}

enum Stream {
    Plain(TcpStream),
    Tls(Box<TlsStream>),
}

impl Stream {
    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(tcp) => tcp,
            Self::Tls(tls) => tls.get_ref(),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.read(into),
            Self::Tls(stream) => stream.read(into),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, from: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.write(from),
            Self::Tls(stream) => stream.write(from),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.flush(),
            Self::Tls(stream) => stream.flush(),
        }
    }
}
