//! The print server. It listens only on a Unix socket in the operator's private spool directory,
//! and every rule about what may reach a hot printer lives here.

pub mod bambu;
pub mod bridge;
pub mod discover;
mod ftps;
pub mod jobs;
mod link;
pub mod moonraker;
mod mqtt;
pub mod net;
pub mod octoprint;
pub mod printers;
pub mod prusalink;
pub mod registry;
mod runs;
pub mod server;
mod slice;
pub mod spools;
pub mod tls;

use ring::rand::{SecureRandom, SystemRandom};
use std::fmt;

/// Why something was not done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// In words that are safe to return to a client.
    Problem(String),
    /// The printer turned a request down, in words that are safe to return. It did not do it.
    Refused(String),
    /// The printer took a request, and its answer does not say what came of it.
    Ambiguous(String),
    /// The printer refused the credential, with these `WWW-Authenticate` challenges. Nothing was
    /// executed, so asking again is safe.
    Unauthorized(Vec<String>),
    /// Anything else. Its cause may hold protocol diagnostics or credentials, so it is dropped.
    Internal,
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn problem<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::Problem(message.into()))
}

/// Another run took over between two answers that make up one reading.
fn changed<T>() -> Result<T> {
    problem("printer job changed during status check")
}

/// What failed after the printer had said that its print is over. Whoever keeps track of that print
/// must hear of its end all the same.
fn over() -> Error {
    Error::Problem("the printer stopped answering after its print had ended".into())
}

impl Error {
    /// Whether the printer said no, rather than that something went wrong on the way.
    fn is_refusal(&self) -> bool {
        matches!(self, Self::Refused(_) | Self::Unauthorized(_))
    }

    /// What a program may tell apart: the credential, the certificate, no answer, or anything else.
    fn code(&self) -> &'static str {
        match self {
            Self::Unauthorized(_) => "access",
            Self::Internal => "internal",
            Self::Problem(message) | Self::Refused(message) | Self::Ambiguous(message) => match message.as_str() {
                message if message.starts_with("printer authentication failed") => "access",
                message if message.contains("certificate") => "certificate",
                link::OFFLINE | ftps::OFFLINE | mqtt::OFFLINE | mqtt::TIMEOUT | mqtt::DISCONNECTED => "unreachable",
                _ => "refused",
            },
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Problem(message) | Self::Refused(message) | Self::Ambiguous(message) => message,
            Self::Unauthorized(_) => "printer authentication failed",
            Self::Internal => "invalid request or printer response",
        })
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Internal
    }
}

impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::Internal
    }
}

/// `N` bytes from the system's secure random generator.
fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).expect("the system's random generator");
    bytes
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
