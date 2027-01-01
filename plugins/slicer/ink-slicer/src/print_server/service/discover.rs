//! Printers that announce themselves on the LAN: DNS-SD over multicast DNS (RFC 6762 and 6763) for
//! Moonraker, OctoPrint and PrusaLink, and SSDP for Bambu. Candidates only: nothing is paired, and
//! no credential is sent, until the operator lists a printer.

use super::net::is_private;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4, UdpSocket};
use std::os::fd::FromRawFd;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const DRIVERS: [&str; 3] = ["moonraker", "octoprint", "prusalink"];
const WINDOW: Duration = Duration::from_secs(3);
/// Wi-Fi drops multicast, so ask more than once.
const ASK_AT: [Duration; 4] = [Duration::ZERO, Duration::from_millis(700), Duration::from_millis(1800), Duration::from_millis(3500)];
const MOST: usize = 32;

const MDNS: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
const SSDP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1990);
/// Where Bambu printers broadcast themselves every few seconds, asked or not.
const BAMBU_PORT: u16 = 2021;

const A: u16 = 1;
const PTR: u16 = 12;
const TXT: u16 = 16;
const SRV: u16 = 33;

/// What answers within a few seconds, as `ink print discover` lists it.
pub fn discover() -> Value {
    listen(WINDOW, Found::default()).candidates()
}

/// Asks every private network this machine is on, and adds what answers within `window` to `found`.
/// A network without multicast finds none.
pub fn listen(window: Duration, mut found: Found) -> Found {
    let (heard, packets) = mpsc::channel();
    let begun = Instant::now();
    let end = begun + window;
    let mut askers = Vec::new();
    for address in lan_addresses() {
        // Both ways of asking. From port 5353 the answer is multicast, which host firewalls let in.
        // From any other port it comes straight back, which works where 5353 cannot be shared.
        for port in [MDNS.port(), 0] {
            askers.extend(socket(address, port, *MDNS.ip()).map(|socket| (socket, MDNS)));
        }
        askers.extend(socket(address, SSDP.port(), *SSDP.ip()).map(|socket| (socket, SSDP)));
    }
    let bambu = socket(Ipv4Addr::UNSPECIFIED, BAMBU_PORT, *SSDP.ip());
    std::thread::scope(|scope| {
        for socket in askers.iter().map(|(socket, _)| socket).chain(&bambu) {
            let heard = heard.clone();
            scope.spawn(move || {
                let mut packet = [0; 9000];
                while Instant::now() < end {
                    if let Ok((size, from)) = socket.recv_from(&mut packet)
                        && is_private(from.ip())
                        && heard.send((packet[..size].to_vec(), from.ip())).is_err()
                    {
                        return;
                    }
                }
            });
        }
        drop(heard);
        let mut asks = ASK_AT.iter().map(|after| begun + *after).peekable();
        loop {
            if asks.next_if(|at| *at <= Instant::now()).is_some() {
                for (socket, group) in &askers {
                    for question in if *group == MDNS { found.questions() } else { vec![SEARCH.into()] } {
                        let _ = socket.send_to(&question, group);
                    }
                }
            }
            let until = asks.peek().map_or(end, |at| end.min(*at));
            match packets.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok((packet, from)) => found.hear(&packet, from),
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < end => {}
                Err(_) => return found,
            }
        }
    })
}

const SEARCH: &[u8] = b"M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1990\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: urn:bambulab-com:device:3dprinter:1\r\n\r\n";

/// Everything heard so far. Records may arrive in packets of their own, in any order.
#[derive(Default)]
pub struct Found {
    /// Service instances, by driver and name, and where each was heard from.
    instances: BTreeMap<(&'static str, Name), IpAddr>,
    /// Where each instance is.
    services: BTreeMap<Name, (Name, u16)>,
    /// Bambu printers, by serial number.
    bambu: BTreeMap<String, Notice>,
    /// Whether to ask for names, models and addresses too.
    detailed: bool,
    texts: BTreeMap<Name, Vec<String>>,
    addresses: BTreeMap<Name, Vec<Ipv4Addr>>,
}

/// How a Bambu printer announces itself.
struct Notice {
    serial: String,
    host: IpAddr,
    name: String,
    model: String,
}

/// A name's labels. One may itself hold dots.
type Name = Vec<String>;

impl Found {
    /// Finds enough for [`printers`](Self::printers).
    pub fn detailed() -> Self {
        Self { detailed: true, ..Self::default() }
    }

    /// Takes in one packet. Anything malformed is dropped.
    pub fn hear(&mut self, packet: &[u8], from: IpAddr) {
        if let Some(notice) = bambu_notice(packet, from) {
            if self.bambu.len() < MOST {
                self.bambu.insert(notice.serial.clone(), notice);
            }
            return;
        }
        for record in records(packet).unwrap_or_default() {
            match record {
                Record::Pointer(service, instance) => {
                    let driver = DRIVERS.into_iter().find(|driver| same(&service, &self::service(driver)));
                    let inside = instance.len() > service.len() && same(&instance[instance.len() - service.len()..], &service);
                    if let Some(driver) = driver.filter(|_| inside && self.instances.len() < 4 * MOST) {
                        self.instances.insert((driver, instance), from);
                    }
                }
                Record::Service(name, target, port) if self.services.len() < 8 * MOST => {
                    self.services.insert(lower(&name), (target, port));
                }
                Record::Text(name, text) if self.detailed && self.texts.len() < 8 * MOST => _ = self.texts.insert(lower(&name), text),
                Record::Address(name, address) if self.detailed && self.addresses.len() < 8 * MOST => {
                    let known = self.addresses.entry(lower(&name)).or_default();
                    if known.len() < 8 && !known.contains(&address) {
                        known.push(address);
                    }
                }
                Record::Service(..) | Record::Text(..) | Record::Address(..) => {}
            }
        }
    }

    /// Questions for every service, and for where the instances known so far are.
    fn questions(&self) -> Vec<Vec<u8>> {
        let services = DRIVERS.iter().map(|driver| question(&service(driver), PTR));
        let mut questions: Vec<_> = services.collect();
        for (_, name) in self.instances.keys().take(MOST) {
            match self.services.get(&lower(name)) {
                None => questions.push(question(name, SRV)),
                Some((target, _)) if self.detailed && !self.addresses.contains_key(&lower(target)) => questions.push(question(target, A)),
                Some(_) => {}
            }
            if self.detailed && !self.texts.contains_key(&lower(name)) {
                questions.push(question(name, TXT));
            }
        }
        questions
    }

    /// What a client is told: a driver, and the host and port to list it under.
    pub fn candidates(&self) -> Value {
        let named = self.instances.keys().filter_map(|(driver, name)| {
            let (target, port) = self.services.get(&lower(name))?;
            Some(json!({"driver": driver, "host": format!("{}.", target.join(".")), "port": port}))
        });
        let bambu = self.bambu.values().map(|Notice { serial, host, .. }| json!({"driver": "bambu", "host": host.to_string(), "port": 8883, "serial": serial}));
        named.take(MOST).chain(bambu).collect()
    }

    /// Every printer with an address to reach it at, and the name and model it goes by.
    pub fn printers(&self) -> Value {
        let mut found = BTreeMap::new();
        for ((driver, name), from) in &self.instances {
            let at = self.services.get(&lower(name));
            // PrusaLink has a port of its own. Any other could belong to another printer there.
            let Some(port) = at.map(|(_, port)| *port).or((*driver == "prusalink").then_some(80)).filter(|port| *port > 0) else { continue };
            // A host may also list a container's or an overlay's address. The one it answered from works.
            let host = match at.and_then(|(target, _)| self.addresses.get(&lower(target))) {
                Some(listed) if !listed.iter().any(|address| IpAddr::from(*address) == *from) => listed.iter().copied().find(Ipv4Addr::is_private).map(IpAddr::from),
                _ => Some(*from),
            };
            let Some(host) = host else { continue };
            let label = name[..name.len() - service(driver).len()].join(".");
            let label = if *driver == "moonraker" { without_moonraker(&label) } else { label };
            let stated: Vec<&str> = self.texts.get(&lower(name)).into_iter().flatten().filter_map(|text| stated_model(text)).collect();
            let named = [label.as_str(), at.and_then(|(target, _)| target.first()).map_or("", String::as_str)];
            let model = match *driver {
                "prusalink" => prusa(&stated).or_else(|| prusa(&named)).unwrap_or_default(),
                "moonraker" => voron(if stated.is_empty() { &named } else { &stated }),
                _ => "",
            };
            let name: String = label.trim().chars().take(80).collect();
            found.entry((host, port)).or_insert_with(|| json!({"kind": driver, "host": host.to_string(), "port": port, "name": name, "model": model, "serial": null}));
        }
        let bambu = self
            .bambu
            .values()
            .map(|Notice { serial, host, name, model }| json!({"kind": "bambu", "host": host.to_string(), "port": 8883, "name": name, "model": model, "serial": serial}));
        found.into_values().take(MOST).chain(bambu).collect()
    }
}

fn service(driver: &str) -> Name {
    vec![format!("_{driver}"), "_tcp".into(), "local".into()]
}

fn lower(name: &[String]) -> Name {
    name.iter().map(|label| label.to_ascii_lowercase()).collect()
}

fn same(a: &[String], b: &[String]) -> bool {
    lower(a) == lower(b)
}

fn question(name: &[String], kind: u16) -> Vec<u8> {
    let mut packet = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name {
        packet.push(label.len() as u8); // Labels come from us or from a packet, where 63 is the most.
        packet.extend_from_slice(label.as_bytes());
    }
    packet.push(0);
    packet.extend(kind.to_be_bytes());
    packet.extend([0, 1]);
    packet
}

/// The model a TXT entry states, which outweighs names, since people change those.
fn stated_model(text: &str) -> Option<&str> {
    let (key, value) = text.split_once('=')?;
    ["model", "printer", "printer_model", "product", "ty"].iter().any(|known| key.eq_ignore_ascii_case(known)).then_some(value)
}

/// The instance name Moonraker makes up around its host's: `Moonraker-0123abcd @ voron`.
fn without_moonraker(label: &str) -> String {
    let made_up = label.split_once(" @ ").filter(|(front, _)| {
        let front = front.to_ascii_lowercase();
        let rest = front.strip_prefix("moonraker");
        rest.is_some_and(|rest| rest.is_empty() || rest.len() == 9 && rest.starts_with('-') && rest[1..].bytes().all(|b| b.is_ascii_hexdigit()))
    });
    made_up.map_or(label, |(_, host)| host).to_owned()
}

/// Where `words` stand in lowercase `text`, one after another with nothing but separators between:
/// what comes before them and what comes after.
fn spelled<'a>(text: &'a str, words: &'a [&'a str]) -> impl Iterator<Item = (&'a str, &'a str)> {
    text.char_indices().filter_map(move |(at, _)| {
        let mut rest = &text[at..];
        for (index, word) in words.iter().enumerate() {
            rest = if index == 0 { rest } else { rest.trim_start_matches([' ', '_', '-', '.']) }.strip_prefix(word)?;
        }
        Some((&text[..at], rest))
    })
}

fn is_letter(c: char) -> bool {
    c.is_ascii_lowercase()
}

fn is_digit(c: char) -> bool {
    c.is_ascii_digit()
}

/// The one Prusa some names agree on: empty where they could mean several, None for none.
fn prusa(names: &[&str]) -> Option<&'static str> {
    let mut models = BTreeSet::new();
    for name in names {
        let name = name.to_ascii_lowercase();
        // Whether a suffix follows, as a word's end.
        let ends = |rest: &str, suffix: char| rest.trim_start_matches([' ', '_', '-', '+']).strip_prefix(suffix).is_some_and(|rest| !rest.starts_with(is_letter));
        models.extend(spelled(&name, &["core", "one"]).map(|(_, rest)| if ends(rest, 'l') { "Prusa CORE One L" } else { "Prusa CORE One" }));
        // `prusa-mk4` is what both the MK4 and the MK4S are called to begin with.
        models.extend(spelled(&name, &["mk", "4"]).map(|(_, rest)| if ends(rest, 's') { "Prusa MK4S" } else { "" }));
        models.extend(spelled(&name, &["mk", "3"]).map(|_| "Prusa MK3"));
        for (word, model) in [("mini", "Prusa MINI"), ("xl", "Prusa XL"), ("ix", "Prusa iX")] {
            let alone =
                |(before, rest): &(&str, &str)| (!before.ends_with(is_letter) || before.ends_with("prusa")) && !rest.strip_prefix("is").unwrap_or(rest).starts_with(is_letter);
            models.extend(spelled(&name, &[word]).filter(alone).map(|_| model));
        }
    }
    match models.len() {
        0 => None,
        1 => models.pop_first(),
        _ => Some(""),
    }
}

/// The Voron some names state outright, with its size. Empty for anything less.
fn voron(names: &[&str]) -> &'static str {
    // Without the random hex of Moonraker's own names, which can read as a size.
    let text = names.iter().map(|name| without_moonraker(name)).collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    let sizes: BTreeSet<&str> = text.split(|c| !is_digit(c)).filter(|number| ["250", "300", "350"].contains(number)).collect();
    let trident = text.contains("trident");
    let v2 = |before: &str| before.ends_with("voron") || before.strip_suffix('v').is_some_and(|before| !before.ends_with(is_letter));
    let flying = spelled(&text, &["2", "4"]).any(|(before, rest)| v2(before.trim_end_matches([' ', '_', '-', '.'])) && !rest.starts_with(is_digit));
    match (trident, flying, sizes.len(), sizes.first()) {
        (true, false, 1, Some(&"300")) => "Voron Trident 300",
        (false, true, 1, Some(&"350")) => "Voron 2.4 350",
        _ => "",
    }
}

enum Record {
    /// A service, and one instance of it.
    Pointer(Name, Name),
    /// An instance, and the host and port it is at.
    Service(Name, Name, u16),
    Text(Name, Vec<String>),
    Address(Name, Ipv4Addr),
}

/// The records of a response, goodbyes left out. None for a query or a malformed packet.
fn records(packet: &[u8]) -> Option<Vec<Record>> {
    let number = |at: usize| Some(u16::from_be_bytes(*packet.get(at..)?.first_chunk()?));
    // A response, to a standard query, without an error.
    if number(2)? & 0xf80f != 0x8000 {
        return None;
    }
    let mut at = 12;
    for _ in 0..number(4)? {
        at = name(packet, at)?.1 + 4;
    }
    let mut records = Vec::new();
    for _ in 0..u32::from(number(6)?) + u32::from(number(8)?) + u32::from(number(10)?) {
        let (owner, fixed) = name(packet, at)?;
        let (kind, lives) = (number(fixed)?, number(fixed + 4)? | number(fixed + 6)?);
        let data = fixed + 10;
        at = data + usize::from(number(fixed + 8)?);
        if at > packet.len() {
            return None;
        }
        match kind {
            PTR if lives > 0 => records.push(Record::Pointer(owner, name(packet, data)?.0)),
            SRV if lives > 0 => records.push(Record::Service(owner, name(packet, data + 6)?.0, number(data + 4)?)),
            TXT if lives > 0 => records.extend(strings(&packet[data..at]).map(|text| Record::Text(owner, text))),
            A if lives > 0 => records.extend(packet[data..at].first_chunk::<4>().map(|address| Record::Address(owner, Ipv4Addr::from(*address)))),
            _ => {}
        }
    }
    Some(records)
}

/// A TXT record's strings. None when one runs past its end.
fn strings(mut data: &[u8]) -> Option<Vec<String>> {
    let mut strings = Vec::new();
    while let Some((size, rest)) = data.split_first() {
        let (text, rest) = rest.split_at_checked(usize::from(*size))?;
        strings.push(String::from_utf8_lossy(text).into_owned());
        data = rest;
    }
    Some(strings)
}

/// A possibly compressed name, and where the bytes after it start.
fn name(packet: &[u8], start: usize) -> Option<(Name, usize)> {
    let (mut labels, mut length) = (Vec::new(), 0);
    let (mut at, mut floor, mut end) = (start, start, None);
    loop {
        match *packet.get(at)? {
            0 => return Some((labels, end.unwrap_or(at + 1))),
            size @ 1..=63 => {
                length += usize::from(size) + 1;
                let label = packet.get(at + 1..at + 1 + usize::from(size))?;
                // Control characters would reach the operator's terminal.
                let label = std::str::from_utf8(label).ok().filter(|label| !label.contains(char::is_control))?;
                if length > 254 {
                    return None;
                }
                labels.push(label.to_owned());
                at += 1 + usize::from(size);
            }
            high @ 0xc0.. => {
                let target = usize::from(high & 0x3f) << 8 | usize::from(*packet.get(at + 1)?);
                // Each jump must land before the last one did, so no chain of them can loop.
                if target >= floor {
                    return None;
                }
                end = end.or(Some(at + 2));
                (at, floor) = (target, target);
            }
            _ => return None,
        }
    }
}

/// What a Bambu printer announces itself with. None for any other packet.
fn bambu_notice(packet: &[u8], host: IpAddr) -> Option<Notice> {
    let text = String::from_utf8_lossy(packet);
    let header = |name: &str| text.lines().filter_map(|line| line.split_once(':')).find(|(key, _)| key.trim().eq_ignore_ascii_case(name)).map(|(_, value)| value.trim());
    let model = header("devmodel.bambu.com")?;
    let serial = header("usn").filter(|serial| (6..=32).contains(&serial.len()) && serial.bytes().all(|b| b.is_ascii_alphanumeric()))?;
    let model = match model {
        "BL-P001" | "BL_P001" => "X1C",
        "BL-P002" => "X1",
        "C13" => "X1E",
        "C11" => "P1P",
        "C12" => "P1S",
        "N1" => "A1 Mini",
        "N2S" => "A1",
        "N6" => "X2D",
        "O1D" => "H2D",
        other => other, // A maker's code we do not know is better than nothing.
    };
    let plain = |text: &str, most| text.chars().filter(|c| !c.is_control()).take(most).collect();
    Some(Notice { serial: serial.to_owned(), host, name: plain(header("devname.bambu.com").unwrap_or_default(), 80), model: plain(model, 32) })
}

/// A UDP socket on `port` that listens to `group` on the network `address` is on, sharing the port
/// with whoever else listens there, such as a system responder.
fn socket(address: Ipv4Addr, port: u16, group: Ipv4Addr) -> Option<UdpSocket> {
    let socket = if port == 0 { UdpSocket::bind((address, 0)).ok()? } else { shared_socket(port)? };
    let option = |level, name, value: &[u8]| {
        use std::os::fd::AsRawFd;
        // SAFETY: the socket is open, and `value` is valid for the length given.
        unsafe { libc::setsockopt(socket.as_raw_fd(), level, name, value.as_ptr().cast(), value.len() as libc::socklen_t) == 0 }
    };
    if port != 0 {
        socket.join_multicast_v4(&group, &address).ok().or_else(|| (port == BAMBU_PORT).then_some(()))?;
    }
    // Both take the address in network byte order.
    let asks = address == Ipv4Addr::UNSPECIFIED || option(libc::IPPROTO_IP, libc::IP_MULTICAST_IF, &address.octets());
    socket.set_multicast_ttl_v4(if group == *MDNS.ip() { 255 } else { 2 }).ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(100))).ok()?;
    asks.then_some(socket)
}

/// Binds a port that other programs may listen on too, which the standard library cannot.
fn shared_socket(port: u16) -> Option<UdpSocket> {
    // SAFETY: each call gets a descriptor that is open and pointers to values that outlive it. The
    // descriptor is owned by `socket` as soon as it exists, so every way out closes it.
    unsafe {
        let descriptor = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
        if descriptor < 0 {
            return None;
        }
        let socket = UdpSocket::from_raw_fd(descriptor);
        libc::fcntl(descriptor, libc::F_SETFD, libc::FD_CLOEXEC);
        let on: libc::c_int = 1;
        for option in [libc::SO_REUSEADDR, libc::SO_REUSEPORT] {
            libc::setsockopt(descriptor, libc::SOL_SOCKET, option, (&raw const on).cast(), size_of_val(&on) as libc::socklen_t);
        }
        let mut address: libc::sockaddr_in = std::mem::zeroed();
        address.sin_family = libc::AF_INET as libc::sa_family_t;
        address.sin_port = port.to_be();
        let bound = libc::bind(descriptor, (&raw const address).cast(), size_of_val(&address) as libc::socklen_t);
        (bound == 0).then_some(socket)
    }
}

/// This machine's own private IPv4 addresses, one for each network to ask on.
fn lan_addresses() -> Vec<Ipv4Addr> {
    let mut found = BTreeSet::new();
    let mut list = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list`, whose entries stay valid until freeifaddrs. An address is
    // read as IPv4 only when its family says it is, and may be unaligned.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return Vec::new();
        }
        let mut entry = list;
        while let Some(interface) = entry.as_ref() {
            let up = interface.ifa_flags & (libc::IFF_UP | libc::IFF_LOOPBACK) as libc::c_uint == libc::IFF_UP as libc::c_uint;
            if up && !interface.ifa_addr.is_null() && i32::from((*interface.ifa_addr).sa_family) == libc::AF_INET {
                let address = interface.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned();
                found.insert(Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr)));
            }
            entry = interface.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    found.into_iter().filter(|address| is_private((*address).into())).take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(name: &str) -> Name {
        name.split('.').map(str::to_owned).collect()
    }

    /// A response holding one record, whose data may point back into the packet.
    fn response(owner: &str, kind: u16, lives: u8, data: &[u8]) -> Vec<u8> {
        let mut packet = question(&labels(owner), kind);
        (packet[2], packet[5], packet[7]) = (0x84, 0, 1); // An answer in place of the question.
        packet.extend([0, 0, 0, lives]);
        packet.extend((data.len() as u16).to_be_bytes());
        packet.extend_from_slice(data);
        packet
    }

    #[test]
    fn records_join_in_any_order() {
        let from = Ipv4Addr::new(10, 0, 0, 5).into();
        // The instance is `Printer @ a` in front of the service's own name, at byte 12.
        let pointer = response("_moonraker._tcp.local", PTR, 120, b"\x0bPrinter @ a\xc0\x0c");
        let service = response("PRINTER @ a._moonraker._tcp.local", SRV, 120, b"\0\0\0\0\x1b\xd5\x05voron\x05local\0");
        let expected = json!([{"driver": "moonraker", "host": "voron.local.", "port": 7125}]);
        for order in [[&pointer, &service], [&service, &pointer]] {
            let mut found = Found::default();
            found.hear(order[0], from);
            assert_eq!(found.candidates(), json!([]));
            found.hear(order[1], from);
            assert_eq!(found.candidates(), expected);
            assert_eq!(found.questions().len(), 3);
        }
        let mut found = Found::default();
        found.hear(&pointer, from);
        assert_eq!(found.questions()[3], question(&labels("Printer @ a._moonraker._tcp.local"), SRV));
        // A goodbye, a query and another service's instance are not printers.
        let mut found = Found::default();
        found.hear(&service, from);
        found.hear(&response("_moonraker._tcp.local", PTR, 0, b"\x0bPrinter @ a\xc0\x0c"), from);
        found.hear(&question(&labels("_moonraker._tcp.local"), PTR), from);
        found.hear(&response("_moonraker._tcp.local", PTR, 120, b"\x01a\x05_http\x04_tcp\x05local\0"), from);
        assert_eq!(found.candidates(), json!([]));
    }

    #[test]
    fn a_model_is_what_the_names_can_only_mean() {
        for (name, model) in [
            ("Original Prusa MINI & MINI+", Some("Prusa MINI")),
            ("prusaminiis", Some("Prusa MINI")),
            ("administrator", None),
            ("minimal", None),
            ("prusa-mk4s", Some("Prusa MK4S")),
            ("prusa-mk4", Some("")),
            ("MK4 shop", Some("")),
            ("COREONE", Some("Prusa CORE One")),
            ("core-one lab", Some("Prusa CORE One")),
            ("CORE One L", Some("Prusa CORE One L")),
            ("PrusaXL", Some("Prusa XL")),
            ("mini next to the xl", Some("")),
            ("MK3S", Some("Prusa MK3")),
        ] {
            assert_eq!(prusa(&[name]), model, "{name}");
        }
        for (name, model) in [
            ("Trident 300", "Voron Trident 300"),
            ("trident 250", ""),
            ("Voron 2.4 350", "Voron 2.4 350"),
            ("v2_4-350", "Voron 2.4 350"),
            ("voron24r2 350", "Voron 2.4 350"),
            ("voron 2.4 300", ""),
            ("rev 2.4 350", ""),
            ("voron 2.40 350", ""),
            ("voron", ""),
            ("trident 300 voron 2.4", ""),
            ("Moonraker-00350350 @ voron2.4", ""),
        ] {
            assert_eq!(voron(&[name]), model, "{name}");
        }
    }

    #[test]
    fn malformed_packets_are_dropped() {
        let whole = response("_moonraker._tcp.local", PTR, 120, b"\x01a\xc0\x0c");
        assert_eq!(records(&whole).map(|records| records.len()), Some(1));
        for end in 0..whole.len() {
            assert!(records(&whole[..end]).is_none(), "{end}");
        }
        for loops in [b"\xc0\x2d".as_slice(), b"\xc0\x2e", b"\xff\xff", b"\x40a\0", b"\x01\x1b\0"] {
            assert!(records(&response("_moonraker._tcp.local", PTR, 120, loops)).is_none(), "{loops:?}");
        }
    }
}
