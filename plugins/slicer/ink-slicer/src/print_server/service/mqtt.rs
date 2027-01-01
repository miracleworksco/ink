//! One MQTT 3.1.1 session over TLS: sign in, perhaps listen, publish one message, leave.

use super::tls::TlsStream;
use super::{Error, Result, problem};
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

/// A longer message is dropped unread.
const MAX_MESSAGE: usize = 1 << 20;
/// How long after the last message no more is taken to be on its way, and the longest to listen on
/// to a printer that never pauses.
const QUIET: Duration = Duration::from_millis(100);
const SETTLE: Duration = Duration::from_secs(1);
pub(super) const OFFLINE: &str = "printer MQTT connection failed";
pub(super) const TIMEOUT: &str = "printer MQTT timeout";
pub(super) const DISCONNECTED: &str = "printer MQTT disconnected";
const REFUSED: &str = "printer refused status subscription";

const CONNECT: u8 = 0x10;
const CONNACK: u8 = 0x20;
const PUBLISH: u8 = 0x30;
const PUBACK: u8 = 0x40;
const SUBSCRIBE: u8 = 0x82;
const SUBACK: u8 = 0x90;
const DISCONNECT: u8 = 0xe0;

/// What [`Session::publish`] waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    /// The broker's acknowledgement.
    Acknowledged,
    /// Also the latest report sent since then.
    Reported,
    /// Also the printer's answer to this very message.
    Answered,
}

pub struct Session {
    stream: TlsStream,
    received: Vec<u8>,
    /// How much of a message that is too long is still to come.
    skip: usize,
    deadline: Instant,
}

impl Session {
    /// Signs in. Everything after must be done within `limit`.
    pub fn open(stream: TlsStream, username: &str, password: &str, limit: Duration) -> Result<Self> {
        // Short waits, so that the deadline is noticed.
        stream.get_ref().set_read_timeout(Some(Duration::from_millis(50)))?;
        let mut session = Self { stream, received: Vec::new(), skip: 0, deadline: Instant::now() + limit };
        let client = format!("ink-{}", super::hex(&super::random::<8>()));
        // MQTT 3.1.1, a clean session with a username and password, and 10 s between messages.
        let mut hello = [b"\0\x04MQTT\x04\xc2\0\x0a".as_slice(), &string(&client)].concat();
        hello.extend([string(username), string(password)].concat());
        session.send(CONNECT, &hello)?;
        match session.wait(CONNACK)?[..] {
            [_, 0] => Ok(session),
            _ => problem("printer authentication failed"),
        }
    }

    pub fn subscribe(&mut self, topic: &str) -> Result<()> {
        self.send(SUBSCRIBE, &[b"\0\x01".as_slice(), &string(topic), b"\0"].concat())?;
        match self.wait(SUBACK)?[..] {
            [0, 1, 0..=2] => Ok(()),
            _ => problem(REFUSED),
        }
    }

    /// Publishes, and returns once the printer has acknowledged it.
    ///
    /// Beyond that, waits until `message`, given the topic and payload of each message that
    /// arrives, returns true. For a report it then takes in those already on their way: what it has
    /// heard last is then the printer's latest word, not the oldest in the line. Reports from before
    /// the acknowledgement are dropped: the broker sent them before it had our request, so none can
    /// be the answer. An answer names its request, so it counts whenever it comes.
    pub fn publish(&mut self, topic: &str, payload: &[u8], mut message: impl FnMut(&[u8], &[u8]) -> bool, until: Until) -> Result<()> {
        self.send(PUBLISH | 0x02, &[&string(topic), b"\0\x02".as_slice(), payload].concat())?;
        let (mut acknowledged, mut told) = (false, until == Until::Acknowledged);
        let mut settled = None;
        loop {
            let done = acknowledged && told;
            if done && (until != Until::Reported || Instant::now() >= *settled.get_or_insert_with(|| Instant::now() + SETTLE)) {
                return Ok(());
            }
            let Some((kind, body)) = self.receive(done.then_some(QUIET))? else { return Ok(()) };
            match kind & 0xf0 {
                PUBACK if body == b"\0\x02" => acknowledged = true,
                PUBLISH if until == Until::Answered || until == Until::Reported && acknowledged => {
                    if let Some((topic, payload)) = received(kind, &body) {
                        told = message(topic, payload);
                    }
                }
                _ => {}
            }
        }
    }

    pub fn close(mut self) {
        let _ = self.send(DISCONNECT, &[]);
        self.stream.conn.send_close_notify();
        let _ = self.stream.flush();
    }

    fn send(&mut self, kind: u8, body: &[u8]) -> Result<()> {
        let mut packet = vec![kind];
        let mut length = body.len();
        loop {
            let digit = (length % 128) as u8;
            length /= 128;
            packet.push(if length > 0 { digit | 0x80 } else { digit });
            if length == 0 {
                break;
            }
        }
        packet.extend_from_slice(body);
        self.stream.write_all(&packet).and_then(|()| self.stream.flush()).map_err(|_| disconnected())
    }

    /// The body of the next packet, which must be of `kind`.
    fn wait(&mut self, kind: u8) -> Result<Vec<u8>> {
        loop {
            match self.receive(None)? {
                Some((found, body)) if found == kind => return Ok(body),
                Some((found, _)) if found & 0xf0 == PUBLISH => {} // Some brokers send before they confirm.
                _ => return Err(disconnected()),
            }
        }
    }

    /// The next packet's first byte and body, or None when none has begun to arrive for `quiet`.
    fn receive(&mut self, quiet: Option<Duration>) -> Result<Option<(u8, Vec<u8>)>> {
        let asked = Instant::now();
        let mut block = [0; 16 * 1024];
        loop {
            let skipped = self.skip.min(self.received.len());
            self.received.drain(..skipped);
            self.skip -= skipped;
            if self.skip == 0
                && let Some((start, length)) = size(&self.received)?
            {
                let end = start + length;
                if length > MAX_MESSAGE {
                    self.skip = end;
                    continue;
                }
                if self.received.len() >= end {
                    let packet = (self.received[0], self.received[start..end].to_vec());
                    self.received.drain(..end);
                    return Ok(Some(packet));
                }
            }
            if self.received.is_empty() && self.skip == 0 && quiet.is_some_and(|quiet| asked.elapsed() >= quiet) {
                return Ok(None);
            }
            if Instant::now() >= self.deadline {
                return problem(TIMEOUT);
            }
            match self.stream.read(&mut block) {
                Ok(0) => return Err(disconnected()),
                Ok(count) => self.received.extend_from_slice(&block[..count]),
                Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
                Err(_) => return Err(disconnected()),
            }
        }
    }
}

fn disconnected() -> Error {
    Error::Problem(DISCONNECTED.into())
}

fn string(text: &str) -> Vec<u8> {
    [&(text.len() as u16).to_be_bytes(), text.as_bytes()].concat()
}

/// Where the body of the packet in `bytes` starts and how long it is, once that much has arrived.
fn size(bytes: &[u8]) -> Result<Option<(usize, usize)>> {
    let mut length = 0;
    for (index, digit) in bytes.iter().skip(1).take(4).enumerate() {
        length |= usize::from(digit & 0x7f) << (7 * index);
        if digit & 0x80 == 0 {
            return Ok(Some((index + 2, length)));
        }
    }
    if bytes.len() > 4 { Err(disconnected()) } else { Ok(None) }
}

/// The topic and payload of a message, unless it is one the broker kept from before we came.
fn received(kind: u8, body: &[u8]) -> Option<(&[u8], &[u8])> {
    let (length, rest) = body.split_first_chunk::<2>()?;
    let (topic, payload) = rest.split_at_checked(usize::from(u16::from_be_bytes(*length)))?;
    let numbered = kind & 0x06 != 0;
    let payload = if numbered { payload.get(2..)? } else { payload };
    (kind & 0x01 == 0).then_some((topic, payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets() {
        assert_eq!(size(b"\x30"), Ok(None));
        assert_eq!(size(b"\x30\x80"), Ok(None));
        assert_eq!(size(b"\x30\x05"), Ok(Some((2, 5))));
        assert_eq!(size(b"\x30\x80\x01"), Ok(Some((3, 128))));
        assert_eq!(size(b"\x30\xff\xff\xff\x7f"), Ok(Some((5, 268_435_455))));
        assert!(size(b"\x30\xff\xff\xff\xff").is_err());
        assert_eq!(received(0x30, b"\0\x01a{}"), Some((b"a".as_slice(), b"{}".as_slice())));
        assert_eq!(received(0x32, b"\0\x01a\0\x07{}"), Some((b"a".as_slice(), b"{}".as_slice())));
        assert_eq!(received(0x31, b"\0\x01a{}"), None, "kept from before");
        assert_eq!(received(0x30, b"\0\x09a"), None);
    }
}
