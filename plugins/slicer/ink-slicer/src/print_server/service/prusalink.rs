//! PrusaLink v1, on the printer (MINI, MK4, CORE One) or beside it (MK3 on a Raspberry Pi).
//!
//! With a `username`, signs in by HTTP Digest: the password never crosses the network, and a
//! printer that asks for anything weaker is refused. Without one, sends the secret as X-Api-Key.

use super::link::{Link, Request};
use super::printers::{Control, HttpSetup, Printer, RunId, State, Status, Telemetry, celsius, check_name, leveling_sections, within};
use super::{Error, Result, problem};
use crate::bambu_3mf::md5::md5_hex_upper;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Where the printer has its USB drive.
const DRIVE: &str = "/usb";

pub struct PrusaLink {
    pub link: Link,
    login: Option<Login>,
    /// How long a sign-in is used. The firmware honours a nonce for 300 s. Renewing it early means
    /// an upload never starts on a stale one.
    pub sign_in: Duration,
}

struct Login {
    username: String,
    password: String,
    session: Mutex<Session>,
}

/// What the printer last asked for, and when.
#[derive(Default)]
struct Session {
    challenge: Option<Challenge>,
    since: Option<Instant>,
    uses: u32,
}

impl PrusaLink {
    pub fn new(setup: &HttpSetup) -> Result<Self> {
        let login = match setup.username {
            None => None,
            Some(username) => {
                if !(1..=64).contains(&username.len()) || !username.bytes().all(|b| b.is_ascii_alphanumeric() || b"._@-".contains(&b)) {
                    return problem("invalid printer username");
                }
                let Some(password) = setup.secret else { return problem("missing printer credential") };
                Some(Login { username: username.into(), password: password.into(), session: Mutex::default() })
            }
        };
        let mut link = Link::new(setup.url, setup.certificate, setup.secret.filter(|_| login.is_none()))?;
        link.refusal = |status| match status {
            404 => Some("printer has no such file or job"),
            409 => Some("printer refused: busy, or its state changed"),
            415 => Some("printer does not accept this file type"),
            503 => Some("printer stopped the transfer"),
            507 => Some("printer USB drive is missing, full or unwritable"),
            _ => None,
        };
        Ok(Self { link, login, sign_in: Duration::from_secs(60) })
    }

    fn send(&self, method: &'static str, path: &str, body: &[u8], headers: &[(&'static str, &str)]) -> Result<Value> {
        let request = || headers.iter().fold(Request { body, ..Request::new(method, path) }, |request, (name, value)| request.header(name, *value));
        let Some(login) = &self.login else { return self.link.send(&request()) };
        let lock = || login.session.lock().unwrap_or_else(PoisonError::into_inner);
        let mut session = lock();
        let fresh = session.since.is_some_and(|since| since.elapsed() < self.sign_in);
        if !fresh {
            // Ask with a small read first: a refused upload would send the whole file for nothing.
            *session = Session::default();
            match self.link.get("/api/v1/status") {
                Ok(_) => session.since = Some(Instant::now()), // This printer asks for no sign-in.
                Err(Error::Unauthorized(challenges)) => session.learn(&challenges)?,
                Err(error) => return Err(error),
            }
        }
        let signed = |session: &mut Session| match session.authorize(login, method, path) {
            Some(answer) => request().header("Authorization", answer),
            None => request(),
        };
        // Not held while the printer answers: its status can be read during a long upload.
        let first = signed(&mut session);
        drop(session);
        match self.link.send(&first) {
            // The printer restarted and forgot the nonce. It refused before acting, so ask again.
            Err(Error::Unauthorized(challenges)) if fresh => {
                let again = {
                    let mut session = lock();
                    session.learn(&challenges)?;
                    signed(&mut session)
                };
                self.link.send(&again)
            }
            answer => answer,
        }
    }

    fn get(&self, path: &str) -> Result<Value> {
        self.send("GET", path, &[], &[])
    }
}

impl Session {
    fn learn(&mut self, challenges: &[String]) -> Result<()> {
        let Some(challenge) = Challenge::find(challenges.iter().map(String::as_str)) else {
            *self = Self::default();
            return problem("printer authentication failed: it offers no Digest sign-in");
        };
        *self = Self { challenge: Some(challenge), since: Some(Instant::now()), uses: 0 };
        Ok(())
    }

    fn authorize(&mut self, login: &Login, method: &str, path: &str) -> Option<String> {
        let challenge = self.challenge.as_ref()?;
        self.uses += 1;
        Some(challenge.answer(&login.username, &login.password, method, path, self.uses, &super::hex(&super::random::<8>())))
    }
}

/// An MD5 Digest challenge (RFC 2617).
#[derive(Debug)]
pub struct Challenge {
    realm: String,
    nonce: String,
    opaque: Option<String>,
    /// Whether the printer counts the uses of a nonce (`qop=auth`).
    counted: bool,
}

impl Challenge {
    /// The one Digest challenge we can answer among `WWW-Authenticate` headers.
    pub fn find<'a>(headers: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        headers.into_iter().find_map(|header| {
            let (scheme, rest) = header.split_once(' ')?;
            if !scheme.eq_ignore_ascii_case("digest") {
                return None;
            }
            let mut fields = fields(rest)?;
            let qop = fields.remove("qop").unwrap_or_default().to_ascii_lowercase();
            let mut qop = qop.split(',').map(str::trim).filter(|qop| !qop.is_empty()).peekable();
            let counted = qop.peek().is_some();
            let supported = fields.get("algorithm").is_none_or(|algorithm| algorithm.eq_ignore_ascii_case("md5")) && (!counted || qop.any(|qop| qop == "auth"));
            let challenge = Self {
                realm: fields.remove("realm").unwrap_or_default(),
                nonce: fields.remove("nonce").filter(|nonce| !nonce.is_empty())?,
                opaque: fields.remove("opaque"),
                counted,
            };
            // These come back inside quotes, so none may end them or start a header.
            let safe = |text: &str| !text.contains(['"', '\\', '\r', '\n']);
            (supported && safe(&challenge.realm) && safe(&challenge.nonce) && challenge.opaque.as_deref().is_none_or(safe)).then_some(challenge)
        })
    }

    /// The `Authorization` header that proves we know the password, for one request.
    pub fn answer(&self, username: &str, password: &str, method: &str, path: &str, uses: u32, cnonce: &str) -> String {
        let md5 = |text: String| md5_hex_upper(text.as_bytes()).to_ascii_lowercase();
        let Self { realm, nonce, .. } = self;
        let (user, request) = (md5(format!("{username}:{realm}:{password}")), md5(format!("{method}:{path}")));
        let mut answer = format!("Digest username=\"{username}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{path}\"");
        if self.counted {
            answer += &format!(", cnonce=\"{cnonce}\", response=\"{}\"", md5(format!("{user}:{nonce}:{uses:08x}:{cnonce}:auth:{request}")));
        } else {
            answer += &format!(", response=\"{}\"", md5(format!("{user}:{nonce}:{request}")));
        }
        if let Some(opaque) = &self.opaque {
            answer += &format!(", opaque=\"{opaque}\"");
        }
        if self.counted {
            answer += &format!(", qop=auth, nc={uses:08x}");
        }
        answer
    }
}

/// A challenge's `key=value` list, whose values may be quoted. None when it is malformed.
fn fields(text: &str) -> Option<HashMap<String, String>> {
    let (mut items, mut item, mut quoted, mut escaped) = (Vec::new(), String::new(), false, false);
    for c in text.chars() {
        match c {
            _ if escaped => (escaped, item) = (false, item + &c.to_string()),
            '\\' if quoted => {
                escaped = true;
                item.push(c); // Kept, so that a value holding one is refused.
            }
            ',' if !quoted => items.push(std::mem::take(&mut item)),
            _ => {
                quoted ^= c == '"';
                item.push(c);
            }
        }
    }
    items.push(item);
    items
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .map(|item| {
            let (key, value) = item.split_once('=')?;
            let value = value.trim();
            let value = value.strip_prefix('"').and_then(|value| value.strip_suffix('"')).unwrap_or(value);
            Some((key.trim().to_ascii_lowercase(), value.to_owned()))
        })
        .collect()
}

impl Printer for PrusaLink {
    fn status(&self) -> Result<Status> {
        let reply = self.get("/api/v1/status")?;
        let (printer, job) = (&reply["printer"], &reply["job"]);
        if !printer["state"].is_string() {
            return problem("unexpected PrusaLink status response");
        }
        let state = State::read(&printer["state"]);
        let run = job["id"].as_i64();
        let mut filename = None;
        if run.is_some() {
            let detail = self.get("/api/v1/job").map_err(|error| if state.is_under_way() { error } else { super::over() })?;
            if detail["id"].as_i64() != run {
                return super::changed();
            }
            // The long name identifies the job. `name` may be the 8.3 one the USB drive stores.
            let text = |key: &str| detail["file"][key].as_str().filter(|text| !text.is_empty());
            // Ours are at the top of the USB drive. A file of the same name anywhere else is another
            // one, and so is one whose folder the printer leaves out.
            filename = text("display_name").or_else(|| text("name")).zip(text("path")).map(|(name, folder)| {
                let folder = folder.strip_suffix('/').unwrap_or(folder);
                if folder == DRIVE { name.to_owned() } else { format!("{folder}/{name}") }
            });
        }
        Ok(Status {
            progress_pct: job["progress"].as_f64(),
            nozzle_c: printer["temp_nozzle"].as_f64(),
            bed_c: printer["temp_bed"].as_f64(),
            filename,
            run: run.map(RunId::Number),
            printing_s: job["time_printing"].as_f64(),
            telemetry: Telemetry {
                nozzle_target_c: celsius(&printer["target_nozzle"]),
                bed_target_c: celsius(&printer["target_bed"]),
                remaining_s: within(&job["time_remaining"], 0.0, 1e8),
                ..Telemetry::default()
            },
            ..Status::new(state)
        })
    }

    fn is_watched(&self) -> bool {
        true
    }

    fn ready(&self, data: &[u8]) -> Result<()> {
        if leveling_sections(data).is_empty() { Ok(()) } else { problem("this file levels a Klipper printer, which this one is not") }
    }

    fn upload(&self, name: &str, data: &[u8]) -> Result<()> {
        let path = format!("/api/v1/files/usb/{}", check_name(name)?);
        // The name belongs to one job, so overwriting only replaces an upload whose reply was lost.
        self.send("PUT", &path, data, &[("Content-Type", "application/octet-stream"), ("Print-After-Upload", "?0"), ("Overwrite", "?1")]).map(drop)
    }

    fn start(&self, name: &str, _run: Option<i64>) -> Result<()> {
        self.send("POST", &format!("/api/v1/files/usb/{}", check_name(name)?), &[], &[]).map(drop)
    }

    fn control(&self, action: Control, current: &Status) -> Result<()> {
        let Some(RunId::Number(run)) = current.run else { return problem("missing PrusaLink remote job id") };
        let job = format!("/api/v1/job/{run}");
        match action {
            Control::Cancel => self.send("DELETE", &job, &[], &[]),
            _ => self.send("PUT", &format!("{job}/{}", action.name()), &[], &[]),
        }
        .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_challenge_we_cannot_answer_safely_is_none() {
        assert!(Challenge::find(["digest nonce=1, Realm=\"a, b\", stale=false"]).is_some_and(|c| c.realm == "a, b" && !c.counted));
        for bad in [
            "Digest",
            "Digest ",
            "Digest realm=\"x\"",
            "Digest nonce=\"\"",
            "Digest realm",
            "Basic nonce=\"1\"",
            "Digest nonce=\"1\", algorithm=SHA-512",
            "Digest nonce=\"1\", algorithm=MD5-sess",
            "Digest nonce=\"1\", qop=\"auth-int\"",
            "Digest nonce=\"1\", realm=\"a\\\"b\"",
            "Digest nonce=\"1\\\\\"",
        ] {
            assert!(Challenge::find([bad]).is_none(), "{bad}");
        }
    }
}
