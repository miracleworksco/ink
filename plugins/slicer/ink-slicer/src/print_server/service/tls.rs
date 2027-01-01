//! TLS to printers, which trusts either the system's authorities or one certificate the operator
//! supplied. A printer's own certificate is usually self-signed and rarely names its address.

use super::{Error, Result, problem};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{Resumption, WebPkiServerVerifier, verify_server_cert_signed_by_trust_anchor, verify_server_name};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime, pem::PemObject};
use rustls::server::ParsedCertificate;
use rustls::{CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme, StreamOwned};
use std::io;
use std::net::TcpStream;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

pub type TlsStream = StreamOwned<ClientConnection, TcpStream>;

/// A configuration that trusts only the certificate at `path`, or the system's authorities.
///
/// In place of a path, `path` may be one certificate's own PEM text, as the print bridge gives it.
/// Then only that very certificate counts, and not another it signed.
///
/// `hostname`: whether the certificate must also name the address. A Bambu printer's names its
/// serial instead, so only an operator's own copy of it is trusted there.
pub fn config(path: Option<&str>, hostname: bool) -> Result<Arc<ClientConfig>> {
    // Deprecated for its lack of post-quantum key exchange, which no printer offers.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = RootCertStore::empty();
    let verifier: Arc<dyn ServerCertVerifier> = if let Some(path) = path {
        if path.is_empty() {
            return problem("invalid printer TLS certificate path");
        }
        let is_exact = path.starts_with("-----BEGIN ");
        let trusted: Vec<CertificateDer<'static>> = if is_exact {
            vec![only(path)?]
        } else {
            let path = Path::new(path);
            if !path.is_absolute() || !path.is_file() {
                return problem("printer TLS certificate must be an absolute path to an existing PEM file");
            }
            CertificateDer::pem_file_iter(path).and_then(Iterator::collect).unwrap_or_default()
        };
        if trusted.is_empty() || trusted.iter().any(|certificate| Certificate::parse(certificate).is_none()) {
            return problem("invalid printer TLS certificate");
        }
        if !is_exact {
            roots.add_parsable_certificates(trusted.iter().cloned());
        }
        Arc::new(Pinned { trusted, roots, hostname, algorithms: provider.signature_verification_algorithms })
    } else {
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        if roots.is_empty() {
            return problem("this system lists no trusted TLS authorities; give the printer's certificate");
        }
        WebPkiServerVerifier::builder_with_provider(roots.into(), provider.clone()).build().map_err(|_| Error::Internal)?
    };
    let mut config = builder(provider)?.dangerous().with_custom_certificate_verifier(verifier).with_no_client_auth();
    config.resumption = Resumption::disabled();
    Ok(Arc::new(config))
}

/// The one certificate in some PEM text.
fn only(pem: &str) -> Result<CertificateDer<'static>> {
    let mut found: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(pem.as_bytes()).collect::<std::result::Result<_, _>>().unwrap_or_default();
    found.pop().filter(|_| found.is_empty()).ok_or_else(|| Error::Problem("invalid printer TLS certificate: give one certificate's PEM text".into()))
}

/// Names the machine that holds the one certificate in some PEM text.
pub fn fingerprint(pem: &str) -> Result<String> {
    Ok(super::hex(ring::digest::digest(&ring::digest::SHA256, &only(pem)?).as_ref()))
}

fn builder(provider: Arc<CryptoProvider>) -> Result<rustls::ConfigBuilder<ClientConfig, rustls::WantsVerifier>> {
    ClientConfig::builder_with_provider(provider).with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12]).map_err(|_| Error::Internal)
}

/// The same trust, for one session's connections: a later one may resume an earlier one.
pub fn resumable(config: &ClientConfig) -> Arc<ClientConfig> {
    let mut config = config.clone();
    config.resumption = Resumption::in_memory_sessions(8);
    Arc::new(config)
}

/// Completes a handshake over `tcp`, or fails with `offline` when it is not the certificate's fault.
pub fn handshake(config: &Arc<ClientConfig>, host: &str, mut tcp: TcpStream, offline: &str) -> Result<TlsStream> {
    let name = ServerName::try_from(host.to_owned()).map_err(|_| Error::Problem("invalid printer host".into()))?;
    let mut session = ClientConnection::new(config.clone(), name).map_err(|_| Error::Internal)?;
    while session.is_handshaking() {
        session.complete_io(&mut tcp).map_err(|error| {
            let message = if refused_certificate(&error) { "printer TLS certificate verification failed" } else { offline };
            Error::Problem(message.to_owned())
        })?;
    }
    Ok(StreamOwned::new(session, tcp))
}

fn refused_certificate(error: &io::Error) -> bool {
    error.get_ref().and_then(|cause| cause.downcast_ref()).is_some_and(|cause| matches!(cause, rustls::Error::InvalidCertificate(_)))
}

/// The certificate a Bambu printer shows, as PEM, for the operator to keep and trust from then on.
///
/// The connection ends as soon as the certificate is in hand: nothing is sent to a machine that has
/// proved nothing. A printer's certificate names its serial, so one that does not is another's.
pub fn shown(host: &str, port: u16, serial: &str) -> Result<String> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let look = Arc::new(Look { seen: Mutex::default(), schemes: provider.signature_verification_algorithms.supported_schemes() });
    let config = builder(provider)?.dangerous().with_custom_certificate_verifier(look.clone()).with_no_client_auth();
    let tcp = super::net::connect(host, port, Duration::from_secs(6), super::link::OFFLINE)?;
    let _ = handshake(&Arc::new(config), host, tcp, super::link::OFFLINE);
    let seen = look.seen.lock().unwrap_or_else(PoisonError::into_inner).take();
    let Some(der) = seen else { return problem(super::link::OFFLINE) };
    if serial.is_empty() || Certificate::parse(&der).is_none() || !names(&der).unwrap_or_default().iter().any(|name| name == serial) {
        return problem("the certificate at this address does not name this printer's serial number");
    }
    Ok(pem(&der))
}

fn pem(der: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in der.chunks(48) {
        for block in line.chunks(3) {
            let bits = block.iter().chain(&[0; 2]).take(3).fold(0, |bits, byte| bits << 8 | usize::from(*byte));
            for digit in 0..4 {
                text.push(if digit <= block.len() { char::from(DIGITS[bits >> (18 - 6 * digit) & 63]) } else { '=' });
            }
        }
        text.push('\n');
    }
    text + "-----END CERTIFICATE-----\n"
}

/// Notes the certificate a server shows, and trusts none.
#[derive(Debug)]
struct Look {
    seen: Mutex<Option<Vec<u8>>>,
    schemes: Vec<SignatureScheme>,
}

impl ServerCertVerifier for Look {
    fn verify_server_cert(
        &self,
        end: &CertificateDer<'_>,
        _chain: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner) = Some(end.to_vec());
        Err(CertificateError::ApplicationVerificationFailure.into())
    }

    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(CertificateError::ApplicationVerificationFailure.into())
    }

    fn verify_tls13_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(CertificateError::ApplicationVerificationFailure.into())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes.clone()
    }
}

/// Trusts the operator's certificate itself, or one it signed.
#[derive(Debug)]
struct Pinned {
    trusted: Vec<CertificateDer<'static>>,
    roots: RootCertStore,
    hostname: bool,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        _ocsp: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if self.hostname {
            verify_server_name(&ParsedCertificate::try_from(end)?, name)?;
        }
        if self.trusted.iter().any(|trusted| trusted.as_ref() == end.as_ref()) {
            let (from, to) = Certificate::parse(end).ok_or(CertificateError::BadEncoding)?.valid;
            return match now.as_secs() {
                now if now < from => Err(CertificateError::NotValidYet.into()),
                now if now > to => Err(CertificateError::Expired.into()),
                _ => Ok(ServerCertVerified::assertion()),
            };
        }
        verify_server_cert_signed_by_trust_anchor(&ParsedCertificate::try_from(end)?, &self.roots, chain, now, self.algorithms.all)?;
        Ok(ServerCertVerified::assertion())
    }

    // The certificate is public. These signatures are what prove the printer holds its key.
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, signed: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.verify_signature(message, cert, signed)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, signed: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        use SignatureScheme::*;
        if matches!(signed.scheme, RSA_PKCS1_SHA1 | RSA_PKCS1_SHA256 | RSA_PKCS1_SHA384 | RSA_PKCS1_SHA512 | ECDSA_SHA1_Legacy) {
            return Err(rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme.into());
        }
        self.verify_signature(message, cert, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

impl Pinned {
    /// rustls has this too, but only for X.509 version 3, and older `openssl x509 -req` makes
    /// version 1 certificates unless told otherwise.
    fn verify_signature(&self, message: &[u8], cert: &CertificateDer<'_>, signed: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        let key = Certificate::parse(cert).ok_or(CertificateError::BadEncoding)?;
        let schemes = self.algorithms.mapping.iter().filter(|(scheme, _)| *scheme == signed.scheme);
        schemes
            .flat_map(|(_, algorithms)| algorithms.iter())
            .filter(|algorithm| algorithm.public_key_alg_id().as_ref() == key.algorithm)
            .any(|algorithm| algorithm.verify_signature(key.public_key, message, signed.signature()).is_ok())
            .then(HandshakeSignatureValid::assertion)
            .ok_or_else(|| CertificateError::BadSignature.into())
    }
}

/// The parts of an X.509 certificate that prove who holds it and when it counts.
struct Certificate<'a> {
    /// The first and last second it is valid, since 1970.
    valid: (u64, u64),
    /// The public key's algorithm identifier, without its outer tag.
    algorithm: &'a [u8],
    public_key: &'a [u8],
}

impl<'a> Certificate<'a> {
    fn parse(der: &'a [u8]) -> Option<Self> {
        const SEQUENCE: u8 = 0x30;
        let mut outer = der;
        let mut certificate = element(&mut outer, SEQUENCE)?;
        let mut body = element(&mut certificate, SEQUENCE)?;
        if body.first() == Some(&0xa0) {
            element(&mut body, 0xa0)?; // The version, which version 1 leaves out.
        }
        element(&mut body, 0x02)?; // Serial number
        element(&mut body, SEQUENCE)?; // Signature algorithm
        element(&mut body, SEQUENCE)?; // Issuer
        let mut validity = element(&mut body, SEQUENCE)?;
        let valid = (time(&mut validity)?, time(&mut validity)?);
        element(&mut body, SEQUENCE)?; // Subject
        let mut key = element(&mut body, SEQUENCE)?;
        let algorithm = element(&mut key, SEQUENCE)?;
        let [0, public_key @ ..] = element(&mut key, 0x03)? else { return None };
        Some(Self { valid, algorithm, public_key })
    }
}

/// Who a certificate is for: its subject's common names, and the DNS names among its alternative
/// ones. None when it is malformed.
fn names(mut der: &[u8]) -> Option<Vec<String>> {
    const SEQUENCE: u8 = 0x30;
    const OID: u8 = 0x06;
    const COMMON_NAME: &[u8] = b"\x55\x04\x03";
    const ALTERNATIVE_NAMES: &[u8] = b"\x55\x1d\x11";
    // UTF8String, NumericString, PrintableString, TeletexString and IA5String.
    let text = |tag: u8, bytes: &[u8]| matches!(tag, 0x0c | 0x12 | 0x13 | 0x14 | 0x16).then(|| std::str::from_utf8(bytes).ok().map(str::to_owned)).flatten();
    let mut names = Vec::new();
    let mut certificate = element(&mut der, SEQUENCE)?;
    let mut body = element(&mut certificate, SEQUENCE)?;
    if body.first() == Some(&0xa0) {
        element(&mut body, 0xa0)?;
    }
    element(&mut body, 0x02)?;
    for _ in 0..3 {
        element(&mut body, SEQUENCE)?; // Signature algorithm, issuer and validity.
    }
    let mut subject = element(&mut body, SEQUENCE)?;
    while !subject.is_empty() {
        let mut set = element(&mut subject, 0x31)?;
        while !set.is_empty() {
            let mut attribute = element(&mut set, SEQUENCE)?;
            if element(&mut attribute, OID)? == COMMON_NAME {
                let (tag, value) = next(&mut attribute)?;
                names.extend(text(tag, value));
            }
        }
    }
    element(&mut body, SEQUENCE)?; // Public key
    while !body.is_empty() {
        let (0xa3, mut extensions) = next(&mut body)? else { continue };
        let mut extensions = element(&mut extensions, SEQUENCE)?;
        while !extensions.is_empty() {
            let mut extension = element(&mut extensions, SEQUENCE)?;
            if element(&mut extension, OID)? != ALTERNATIVE_NAMES {
                continue;
            }
            let (mut tag, mut value) = next(&mut extension)?;
            if tag == 0x01 {
                (tag, value) = next(&mut extension)?; // Whether it is critical came first.
            }
            let mut alternatives = element(&mut value, SEQUENCE).filter(|_| tag == 0x04)?;
            while !alternatives.is_empty() {
                let (kind, name) = next(&mut alternatives)?;
                names.extend(text(0x16, name).filter(|_| kind == 0x82));
            }
        }
    }
    Some(names)
}

/// The contents of the DER element that starts `from`, which must have `tag`. Moves past it.
fn element<'a>(from: &mut &'a [u8], tag: u8) -> Option<&'a [u8]> {
    next(from).filter(|(found, _)| *found == tag).map(|(_, contents)| contents)
}

/// The tag and the contents of the DER element that starts `from`. Moves past it.
fn next<'a>(from: &mut &'a [u8]) -> Option<(u8, &'a [u8])> {
    let [found, short, rest @ ..] = *from else { return None };
    let (length, rest) = match *short {
        short @ 0..=0x7f => (usize::from(short), rest),
        long @ 0x81..=0x83 => {
            let (digits, rest) = rest.split_at_checked(usize::from(long & 0x7f))?;
            (digits.iter().fold(0, |length, digit| length << 8 | usize::from(*digit)), rest)
        }
        _ => return None,
    };
    let (contents, rest) = rest.split_at_checked(length)?;
    *from = rest;
    Some((*found, contents))
}

/// A UTCTime or GeneralizedTime, in seconds since 1970.
fn time(from: &mut &[u8]) -> Option<u64> {
    let tag = *from.first()?;
    let text = std::str::from_utf8(element(from, tag)?).ok()?.strip_suffix('Z')?;
    let digits = match (tag, text.len()) {
        (0x17, 12) => format!("{}{text}", if text < "50" { "20" } else { "19" }),
        (0x18, 14) => text.to_owned(),
        _ => return None,
    };
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let field = |at: std::ops::Range<usize>| digits[at].parse::<i64>().ok();
    let (year, month, day) = (field(0..4)?, field(4..6)?, field(6..8)?);
    if !(1..=12).contains(&month) {
        return None;
    }
    // Days since 1970 in the proleptic Gregorian calendar, with years that start in March.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 1 - 719_468;
    Some((days * 86_400 + field(8..10)? * 3_600 + field(10..12)? * 60 + field(12..14)?).max(0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_elements() {
        let utc = |text: &str| time(&mut [&[0x17, text.len() as u8], text.as_bytes()].concat().as_slice());
        let general = |text: &str| time(&mut [&[0x18, text.len() as u8], text.as_bytes()].concat().as_slice());
        assert_eq!(utc("700101000000Z"), Some(0));
        assert_eq!(utc("000229120001Z"), Some(951_825_601));
        assert_eq!(utc("490101000000Z"), Some(2_493_072_000));
        assert_eq!(general("99991231235959Z"), Some(253_402_300_799));
        for bad in ["701301000000Z", "7001010000Z", "700101000000", "+00101000000Z"] {
            assert_eq!(utc(bad), None, "{bad}");
        }
        for bad in [&[0x30][..], &[0x30, 2, 0], &[0x30, 0x80, 0, 0], &[0x30, 0x84, 0, 0, 0, 0], &[0x31, 0]] {
            assert!(element(&mut &*bad, 0x30).is_none(), "{bad:?}");
        }
    }
}
