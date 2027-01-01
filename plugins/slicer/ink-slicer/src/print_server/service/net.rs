//! Connections to printers, which are only ever on this machine or a private network.

use super::{Error, Result, problem};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::time::Duration;

/// Whether an address is on this machine, a LAN or a private overlay such as Tailscale.
pub fn is_private(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            // Exclude the link-local cloud metadata endpoint.
            ip.is_private() || ip.is_loopback() || (ip.is_link_local() && ip != Ipv4Addr::new(169, 254, 169, 254)) || (a == 100 && b & 0xc0 == 64)
        }
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

/// Refuses what cannot be a printer's host: anything but a plain name or a private address.
pub fn check_host(host: &str) -> Result<()> {
    if let Ok(address) = host.parse::<IpAddr>() {
        return if is_private(address) { Ok(()) } else { problem(PUBLIC) };
    }
    let plain = host.len() <= 253 && host.starts_with(|c: char| c.is_ascii_alphanumeric()) && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    // Other spellings of an address, such as 0x7f.1 or 134744072, end in a number. No name does.
    let numeric = host.trim_end_matches('.').rsplit('.').next().is_some_and(|last| last.starts_with("0x") || last.bytes().all(|b| b.is_ascii_digit()));
    if plain && !numeric { Ok(()) } else { problem("invalid printer host") }
}

const PUBLIC: &str = "printer address is not on this machine or a private network";

/// Connects to `host`, or fails with `offline`. The addresses a name has now are the ones checked
/// and used, so a name cannot pass the check and then lead elsewhere.
pub fn connect(host: &str, port: u16, timeout: Duration, offline: &str) -> Result<TcpStream> {
    let gone = || Error::Problem(offline.to_owned());
    let addresses: Vec<SocketAddr> = (host, port).to_socket_addrs().map_err(|_| gone())?.collect();
    let private = addresses.iter().filter(|address| is_private(address.ip()));
    if private.clone().next().is_none() && !addresses.is_empty() {
        return problem(PUBLIC);
    }
    private.take(4).find_map(|address| dial(*address, timeout).ok()).ok_or_else(gone)
}

/// Connects to one address, which must have been checked.
pub fn dial(address: SocketAddr, timeout: Duration) -> std::io::Result<TcpStream> {
    let stream = TcpStream::connect_timeout(&address, timeout)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    Ok(stream)
}

/// Every private address that `host` and `port` lead to now.
pub fn resolve(host: &str, port: u16, offline: &str) -> Result<Vec<SocketAddr>> {
    let found = (host, port).to_socket_addrs().map_err(|_| Error::Problem(offline.to_owned()))?;
    let private: Vec<_> = found.filter(|address| is_private(address.ip())).collect();
    if private.is_empty() { problem(PUBLIC) } else { Ok(private) }
}

/// One name for an address however it may be written: `localhost`, `::1` and this machine's own
/// address on the LAN are all 127.0.0.1. Two printers may share it, so it only keeps things apart
/// in time and never says which printer is which.
pub fn place(address: SocketAddr) -> String {
    let ip = address.ip().to_canonical();
    let is_here = ip == IpAddr::from(Ipv6Addr::LOCALHOST) || !ip.is_loopback() && UdpSocket::bind((ip, 0)).is_ok();
    SocketAddr::new(if is_here { Ipv4Addr::LOCALHOST.into() } else { ip }, address.port()).to_string()
}
