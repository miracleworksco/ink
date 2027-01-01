//! The HTTP/1.1 both sides of the print server speak: message heads and body framing.

use std::io::{self, BufRead, Read};

/// The longest head accepted, in bytes.
const MAX_HEAD: u64 = 64 * 1024;

/// A message's first line and headers.
pub struct Head {
    pub line: String,
    headers: Vec<(String, String)>,
}

impl Head {
    /// Reads a head up to and including its blank line.
    pub fn read(from: &mut impl BufRead) -> io::Result<Self> {
        let mut from = from.take(MAX_HEAD);
        let mut next = || {
            let mut line = Vec::new();
            from.read_until(b'\n', &mut line)?;
            if line.pop() != Some(b'\n') {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            Ok(String::from_utf8_lossy(&line).into_owned())
        };
        let line = next()?;
        let mut headers = Vec::new();
        loop {
            let header = next()?;
            if header.is_empty() {
                return Ok(Self { line, headers });
            }
            let (name, value) = header.split_once(':').ok_or(io::ErrorKind::InvalidData)?;
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }

    /// Every value of a header, by its lowercase name.
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.headers.iter().filter(move |(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    pub fn get<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        self.all(name).next()
    }

    #[cfg(feature = "print-server")]
    /// Whether the body is JSON, by its media type.
    pub fn is_json(&self) -> bool {
        self.get("content-type").is_some_and(|value| value.split(';').next().unwrap_or_default().trim().eq_ignore_ascii_case("application/json"))
    }

    /// A response's status code.
    pub fn status(&self) -> io::Result<u16> {
        let mut words = self.line.split(' ');
        match (words.next(), words.next().map(str::parse)) {
            (Some(version), Some(Ok(status))) if version.starts_with("HTTP/1.") => Ok(status),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

/// Reads the final response's head, past any interim 1xx ones.
pub fn response(from: &mut impl BufRead) -> io::Result<(u16, Head)> {
    for _ in 0..8 {
        let head = Head::read(from)?;
        let status = head.status()?;
        if status >= 200 {
            return Ok((status, head));
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

/// A response's body, or None when it is longer than `limit` bytes.
pub fn body(from: &mut impl BufRead, status: u16, head: &Head, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let mut body = Vec::new();
    if matches!(status, 204 | 304) {
        return Ok(Some(body));
    }
    if head.get("transfer-encoding").is_some_and(|value| value.to_ascii_lowercase().contains("chunked")) {
        loop {
            let mut size = String::new();
            from.take(256).read_line(&mut size)?;
            let digits = size.split(';').next().unwrap_or_default().trim();
            let size = u64::from_str_radix(digits, 16).map_err(|_| io::ErrorKind::InvalidData)?;
            if size == 0 {
                return Ok(Some(body)); // Each connection carries one exchange, so trailers may stay unread.
            }
            if body.len() as u64 + size > limit {
                return Ok(None);
            }
            exactly(from, size, &mut body)?;
            let mut end = [0; 2];
            from.read_exact(&mut end)?;
            if end != *b"\r\n" {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
    }
    if let Some(length) = head.get("content-length") {
        let length: u64 = length.parse().map_err(|_| io::ErrorKind::InvalidData)?;
        if length > limit {
            return Ok(None);
        }
        exactly(from, length, &mut body)?;
        return Ok(Some(body));
    }
    match from.take(limit + 1).read_to_end(&mut body) {
        Ok(_) => {}
        // Many devices drop a TLS connection without its closing message. What was cut off here
        // still has to parse as a whole JSON object.
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {}
        Err(error) => return Err(error),
    }
    Ok((body.len() as u64 <= limit).then_some(body))
}

fn exactly(from: &mut impl BufRead, size: u64, body: &mut Vec<u8>) -> io::Result<()> {
    if from.take(size).read_to_end(body)? as u64 == size { Ok(()) } else { Err(io::ErrorKind::UnexpectedEof.into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(message: &str, limit: u64) -> io::Result<Option<String>> {
        let mut from = message.as_bytes();
        let (status, head) = response(&mut from)?;
        Ok(body(&mut from, status, &head, limit)?.map(|body| String::from_utf8(body).unwrap()))
    }

    #[test]
    fn every_way_of_framing_a_body() {
        for (message, expected) in [
            ("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}extra", "{}"),
            ("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\n{\r\n1;x=y\r\n}\r\n0\r\n\r\n", "{}"),
            ("HTTP/1.0 200 OK\n\n{}", "{}"),
            ("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 204 No Content\r\n\r\n", ""),
        ] {
            assert_eq!(read(message, 2).unwrap().as_deref(), Some(expected), "{message}");
        }
    }

    #[test]
    fn a_long_or_cut_off_message_is_never_taken_for_a_whole_one() {
        for long in ["Content-Length: 3\r\n\r\n{ }", "Transfer-Encoding: chunked\r\n\r\n3\r\n{ }\r\n0\r\n\r\n", "\r\n{ }"] {
            assert_eq!(read(&format!("HTTP/1.1 200 OK\r\n{long}"), 2).unwrap(), None, "{long}");
        }
        for short in
            ["HTTP/1.1 200 OK\r\nContent-Le", "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n{}", "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n9\r\n{}", "SSH-2.0-x\r\n\r\n"]
        {
            assert!(read(short, 99).is_err(), "{short}");
        }
        assert!(read(&format!("HTTP/1.1 200 OK\r\nX: {}\r\n\r\n", "x".repeat(70_000)), 99).is_err());
    }
}
