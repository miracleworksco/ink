//! One upload over implicit FTPS, where both channels must prove the same certificate.

use super::tls::{TlsStream, handshake, resumable};
use super::{Error, Result, net, problem};
use rustls::ClientConfig;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::Arc;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const OFFLINE: &str = "printer FTPS connection failed";

pub struct Server<'a> {
    pub host: &'a str,
    pub port: u16,
    pub tls: &'a Arc<ClientConfig>,
    pub username: &'a str,
    pub password: &'a str,
}

impl Server<'_> {
    /// Stores `data` at `path`, and returns once the printer says it has all of it.
    pub fn store(&self, path: &str, data: &[u8]) -> Result<()> {
        // A server may insist that the data channel resumes the control channel's session.
        let tls = resumable(self.tls);
        let tcp = net::connect(self.host, self.port, TIMEOUT, OFFLINE)?;
        let peer = tcp.peer_addr()?.ip().to_string();
        let mut control = Control(BufReader::new(handshake(&tls, self.host, tcp, OFFLINE)?));
        control.expect(b'2')?;
        if control.ask(&format!("USER {}", self.username))? == 331 {
            control.command(&format!("PASS {}", self.password), b'2')?;
        }
        control.command("PBSZ 0", b'2')?;
        control.command("PROT P", b'2')?;
        control.command("TYPE I", b'2')?;
        // The address in a PASV answer is not followed: it could name another machine.
        let port = if peer.contains(':') { extended(&control.command("EPSV", b'2')?) } else { passive(&control.command("PASV", b'2')?) };
        let Some(port) = port else { return problem(OFFLINE) };
        let tcp = net::connect(&peer, port, TIMEOUT, OFFLINE)?;
        control.command(&format!("STOR {path}"), b'1')?;
        let mut channel = handshake(&tls, self.host, tcp, OFFLINE)?;
        let sent = channel.write_all(data).and_then(|()| {
            channel.conn.send_close_notify();
            channel.flush()?;
            channel.get_ref().shutdown(std::net::Shutdown::Write)
        });
        // The printer may still have to write much of it to its card. The channel stays open
        // until it answers, since closing one with unread bytes can discard what was sent.
        control.0.get_ref().get_ref().set_read_timeout(Some(TIMEOUT + Duration::from_secs_f64(data.len() as f64 / 50_000.0)))?;
        control.expect(b'2')?;
        sent.map_err(|_| offline())
    }
}

fn offline() -> Error {
    Error::Problem(OFFLINE.into())
}

struct Control(BufReader<TlsStream>);

impl Control {
    fn send(&mut self, line: &str) -> Result<()> {
        let stream = self.0.get_mut();
        stream.write_all(format!("{line}\r\n").as_bytes()).and_then(|()| stream.flush()).map_err(|_| offline())
    }

    /// Sends a command and returns its answer, which must start with `digit`.
    fn command(&mut self, line: &str, digit: u8) -> Result<String> {
        self.send(line)?;
        self.expect(digit)
    }

    /// Sends a command that may be answered with success or a further question, and returns the code.
    fn ask(&mut self, line: &str) -> Result<u16> {
        self.send(line)?;
        let answer = self.answer()?;
        if matches!(answer.as_bytes()[0], b'2' | b'3') { Ok(answer[..3].parse().unwrap_or_default()) } else { Err(refusal(&answer)) }
    }

    fn expect(&mut self, digit: u8) -> Result<String> {
        let answer = self.answer()?;
        if answer.as_bytes()[0] == digit { Ok(answer) } else { Err(refusal(&answer)) }
    }

    /// The last line of the next answer, which starts with its three-digit code.
    fn answer(&mut self) -> Result<String> {
        let mut first: Option<String> = None;
        for _ in 0..64 {
            let mut line = Vec::new();
            (&mut self.0).take(4096).read_until(b'\n', &mut line).map_err(|_| offline())?;
            if line.pop() != Some(b'\n') {
                return Err(offline());
            }
            let line = String::from_utf8_lossy(&line).trim_end().to_owned();
            let code = line.get(..3).filter(|code| code.bytes().all(|b| b.is_ascii_digit()));
            match (&first, code) {
                // `220-Hello` opens an answer that only `220 ` ends.
                (None, Some(code)) if line.as_bytes().get(3) == Some(&b'-') => first = Some(code.to_owned()),
                (None, Some(_)) => return Ok(line),
                (Some(open), Some(code)) if open == code && line.as_bytes().get(3) != Some(&b'-') => return Ok(line),
                (None, None) => return Err(offline()),
                _ => {}
            }
        }
        Err(offline())
    }
}

fn refusal(answer: &str) -> Error {
    Error::Problem(
        match answer.as_bytes()[0] {
            b'5' if answer.starts_with("530") => "printer authentication failed",
            b'5' => "printer refused upload",
            _ => OFFLINE,
        }
        .into(),
    )
}

/// The port in `227 Entering Passive Mode (h1,h2,h3,h4,p1,p2)`.
fn passive(answer: &str) -> Option<u16> {
    let start = answer.char_indices().skip(3).find(|(_, c)| c.is_ascii_digit())?.0;
    let numbers = answer[start..].split(|c: char| !c.is_ascii_digit() && c != ',').next()?;
    let numbers: Vec<u8> = numbers.split(',').map(|number| number.parse().ok()).collect::<Option<_>>()?;
    if let [_, _, _, _, high, low] = numbers[..] { Some(u16::from_be_bytes([high, low])) } else { None }
}

/// The port in `229 Entering Extended Passive Mode (|||port|)`.
fn extended(answer: &str) -> Option<u16> {
    answer.split_once("(|||")?.1.split_once('|')?.0.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_ports() {
        assert_eq!(passive("227 Entering Passive Mode (192,168,1,9,200,10)."), Some(51_210));
        assert_eq!(passive("227 (127,0,0,1,0,21)"), Some(21));
        assert_eq!(passive("227 =192,168,1,9,200,10"), Some(51_210));
        for bad in ["227 ok", "227 (1,2,3,4,5)", "227 (1,2,3,4,5,256)", "227 (1,2,3,4,5,6,7)"] {
            assert_eq!(passive(bad), None, "{bad}");
        }
        assert_eq!(extended("229 Entering Extended Passive Mode (|||6446|)"), Some(6446));
        assert_eq!(extended("229 ok"), None);
    }
}
