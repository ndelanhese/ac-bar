//! Midea LAN discovery (UDP broadcast), ported from msmart-ng 2026.11.1 `msmart/discover.py`.
//!
//! Informational only: it finds the IP address and device id of Midea units so setup can fill
//! them in. It sends one fixed discovery datagram (msmart `DISCOVERY_MSG`) to UDP 6445 and 20086
//! and reads the replies for a bounded window. It never opens a TCP connection (the unit accepts
//! one at a time), never sends anything else, and needs no secret.
use crate::model::ErrorInfo;
use crate::net::Iface;
use serde::Serialize;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

/// msmart `const.DISCOVERY_MSG`.
pub const DISCOVERY_MSG: [u8; 72] = [
    0x5a, 0x5a, 0x01, 0x11, 0x48, 0x00, 0x92, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7f, 0x75, 0xbd, 0x6b, 0x3e, 0x4f, 0x8b, 0x76,
    0x2e, 0x84, 0x9c, 0x6e, 0x57, 0x8d, 0x65, 0x90, 0x03, 0x6e, 0x9d, 0x43, 0x42, 0xa5, 0x0f, 0x1f,
    0x56, 0x9e, 0xb8, 0xec, 0x91, 0x8e, 0x92, 0xe5,
];
pub const PORTS: [u16; 2] = [6445, 20086];
/// Scan window, and the hard cap: `discover_midea` never waits longer whatever it is asked.
pub const WINDOW: Duration = Duration::from_secs(3);
/// Valid replies read per scan at most (junk only costs time, bounded by the window).
pub const MAX_DATAGRAMS: usize = 256;
/// Detail tokens discovery emits besides the `net` hint tokens; each has an
/// `error.detail.<token>` locale key.
pub const DETAIL_TOKENS: &[&str] = &["no_local_network"];
/// Units kept per scan at most.
pub const MAX_DEVICES: usize = 32;
/// Larger datagrams are dropped unread (a real reply is about 200 bytes).
pub const MAX_REPLY_LEN: usize = 1024;
/// Device type of an air conditioner (msmart `DeviceType.AIR_CONDITIONER`), the only one the
/// driver speaks.
const AC_TYPE: u8 = 0xAC;

/// One Midea unit that answered. `Debug` prints no identifiers.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct MideaFound {
    pub host: IpAddr,
    pub port: u16,
    #[serde(serialize_with = "as_string")]
    pub device_id: u64,
    /// Contains the unit's MAC address: kept out of IPC and logs.
    #[serde(skip)]
    pub sn: Option<String>,
    /// The unit's access-point name, e.g. `net_ac_ABCD`; also MAC-derived, kept out of IPC.
    #[serde(skip)]
    pub name: Option<String>,
    pub device_type: Option<u8>,
    pub version: u8,
}

fn as_string<S: serde::Serializer>(v: &u64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&v.to_string())
}

impl std::fmt::Debug for MideaFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MideaFound")
            .field("host", &"<redacted>")
            .field("device_id", &"<redacted>")
            .field("device_type", &self.device_type)
            .field("version", &self.version)
            .finish()
    }
}

/// Printable ASCII up to the first NUL, at most `max` chars; `None` when empty.
fn text(b: &[u8], max: usize) -> Option<String> {
    let s: String = b
        .iter()
        .take_while(|&&c| c != 0)
        .filter(|c| c.is_ascii_graphic())
        .take(max)
        .map(|&c| c as char)
        .collect();
    (!s.is_empty()).then_some(s)
}

/// One discovery reply (msmart `Discover._get_device_version` + `_get_device_info`). V3 wraps a
/// V2 packet in an 8-byte header and a 16-byte trailer; the V2 packet carries the device id
/// (6 bytes little-endian at 20..26) and, from byte 40 to 16 before its end, the AES-128-ECB body.
/// The host is the sender's address, as in msmart (the body's own IP may be stale). XML (V1)
/// replies are ignored: reading them needs a TCP connection. `None` for anything malformed.
pub fn parse_reply(data: &[u8], from: SocketAddr) -> Option<MideaFound> {
    if data.len() > MAX_REPLY_LEN {
        return None;
    }
    let (version, v2) = match data.get(..2)? {
        [0x5A, 0x5A] => (2, data),
        [0x83, 0x70] => (3, data.get(8..data.len().checked_sub(16)?)?),
        _ => return None,
    };
    let id = v2.get(20..26)?;
    let device_id = id.iter().rev().fold(0u64, |a, &b| (a << 8) | u64::from(b));
    let body = crate::drivers::midea::ecb_decrypt_unpad(v2.get(40..v2.len().checked_sub(16)?)?)?;
    let port = u16::from_le_bytes([*body.get(4)?, *body.get(5)?]);
    let sn = text(body.get(8..40)?, 32);
    let name_len = usize::from(*body.get(40)?);
    let name = body.get(41..41 + name_len).and_then(|n| text(n, 64));
    // `net_ac_ABCD` -> 0xAC (msmart: int(name.split("_")[1], 16)).
    let device_type = name
        .as_deref()
        .and_then(|n| n.split('_').nth(1))
        .and_then(|t| u8::from_str_radix(t, 16).ok());
    Some(MideaFound {
        host: from.ip(),
        port,
        device_id,
        sn,
        name,
        device_type,
        version,
    })
}

/// Where discovery sends: one physical interface and its directed broadcast address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub index: u32,
    pub src: Ipv4Addr,
    pub prefix_len: u8,
    pub broadcast: Option<Ipv4Addr>,
}

/// Up, physical (no VPN, tunnel, AirDrop or loopback) IPv4 interfaces with an index (needed for
/// `IP_BOUND_IF`), each once. A /31 or /32 has no directed broadcast; 255.255.255.255 still goes.
pub fn targets(ifaces: &[Iface]) -> Vec<Target> {
    let mut out: Vec<Target> = vec![];
    for i in ifaces {
        let IpAddr::V4(src) = i.addr else { continue };
        if !i.up || i.index == 0 || crate::net::is_tunnel_or_virtual(i) || i.prefix_len > 32 {
            continue;
        }
        let broadcast = (i.prefix_len < 31).then(|| {
            let host_bits = u32::MAX >> i.prefix_len;
            Ipv4Addr::from(u32::from(src) | host_bits)
        });
        let t = Target {
            index: i.index,
            src,
            prefix_len: i.prefix_len,
            broadcast,
        };
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// The network side of discovery (a fake in tests).
pub trait Transport {
    /// Sends `msg` to `port` on every target. Ok if at least one send went out.
    fn broadcast(&mut self, msg: &[u8], port: u16) -> std::io::Result<()>;
    /// The next datagram, or `None` once `deadline` has passed.
    fn recv(&mut self, deadline: Instant) -> Option<(Vec<u8>, SocketAddr)>;
}

/// msmart sends each discovery datagram three times (UDP broadcast is lossy on Wi-Fi).
const COPIES: usize = 3;

/// Broadcasts the discovery datagram, then collects replies until `window` (capped at
/// [`WINDOW`]) ends or [`MAX_DATAGRAMS`] valid replies arrived. Units are deduped by device id
/// and host (first reply wins) and kept only when they are air conditioners (or of unknown type). Err only when no
/// datagram could be sent at all (no interface, Local Network access denied, VPN block).
pub fn discover_midea(
    t: &mut dyn Transport,
    window: Duration,
) -> Result<Vec<MideaFound>, ErrorInfo> {
    let deadline = Instant::now() + window.min(WINDOW);
    let mut sent = false;
    let mut last_err = None;
    for port in PORTS {
        for _ in 0..COPIES {
            match t.broadcast(&DISCOVERY_MSG, port) {
                Ok(()) => sent = true,
                Err(e) => last_err = Some(e),
            }
        }
    }
    if !sent {
        return Err(match last_err {
            Some(e) => crate::net::probe_error(&e),
            None => no_local_network(),
        });
    }
    let mut found: Vec<MideaFound> = vec![];
    // Junk and our own echoed broadcast do not count: the window bounds them.
    let mut replies = 0;
    while replies < MAX_DATAGRAMS {
        let Some((data, from)) = t.recv(deadline) else {
            break;
        };
        let Some(d) = parse_reply(&data, from) else {
            continue;
        };
        replies += 1;
        let is_ac = d.device_type.is_none_or(|ty| ty == AC_TYPE);
        // Keyed by id and host: a spoofed reply reusing a real id cannot hide the real unit.
        let seen = found
            .iter()
            .any(|f| f.device_id == d.device_id && f.host == d.host);
        if is_ac && !seen {
            found.push(d);
            if found.len() == MAX_DEVICES {
                break;
            }
        }
    }
    Ok(found)
}

fn no_local_network() -> ErrorInfo {
    ErrorInfo {
        code: crate::model::ErrorCode::Unreachable,
        detail: Some("no_local_network".into()),
    }
}

// ---------- real transport ----------

/// One receive with a bounded wait (a UDP socket in the app, a fake in tests).
pub trait Sock {
    fn recv_within(&self, buf: &mut [u8], wait: Duration) -> std::io::Result<(usize, SocketAddr)>;
}

impl Sock for std::net::UdpSocket {
    fn recv_within(&self, buf: &mut [u8], wait: Duration) -> std::io::Result<(usize, SocketAddr)> {
        self.set_read_timeout(Some(wait))?;
        self.recv_from(buf)
    }
}

/// Whether `from` is in the target's IPv4 subnet. A /31 or /32 interface says nothing about
/// its neighbours, so it accepts any IPv4 sender.
pub fn in_subnet(t: &Target, from: IpAddr) -> bool {
    let IpAddr::V4(f) = from else { return false };
    if t.prefix_len >= 31 {
        return true;
    }
    let mask = u32::MAX << (32 - u32::from(t.prefix_len));
    u32::from(f) & mask == u32::from(t.src) & mask
}

/// Read slice per socket and turn.
const SLICE: Duration = Duration::from_millis(50);

// ponytail: polls the sockets in turn with a short read timeout; fine for the few physical
// interfaces a Mac has. Switch to a poller if that ever grows.
/// The next datagram from any socket, or `None` at `deadline`.
pub fn poll_socks<S: Sock>(
    socks: &[(S, Target)],
    deadline: Instant,
) -> Option<(Vec<u8>, SocketAddr)> {
    let mut buf = vec![0u8; MAX_REPLY_LEN + 1];
    loop {
        for (s, t) in socks {
            let left = deadline.checked_duration_since(Instant::now())?;
            if left.is_zero() {
                return None;
            }
            let wait = left.min(SLICE);
            match s.recv_within(&mut buf, wait) {
                // A unit on the LAN answers from the receiving interface's subnet; anything else
                // is not a reply to us (or a spoof from further away).
                Ok((n, from)) if in_subnet(t, from.ip()) => return Some((buf[..n].to_vec(), from)),
                Ok(_) => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                // An immediate error (e.g. ECONNREFUSED from an ICMP reply): wait out the slice
                // instead of spinning on it.
                Err(_) => std::thread::sleep(wait),
            }
        }
        if socks.is_empty() {
            return None;
        }
    }
}

/// One UDP socket per target, bound to the interface address and pinned to the interface with
/// `IP_BOUND_IF`, so a VPN route that also covers the home subnet cannot take the broadcast.
pub struct UdpTransport {
    socks: Vec<(std::net::UdpSocket, Target)>,
    /// Why no socket could be opened (reported by `broadcast`).
    open_err: Option<std::io::Error>,
}

fn udp_socket(t: &Target) -> std::io::Result<std::net::UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_broadcast(true)?;
    if let Some(i) = std::num::NonZeroU32::new(t.index) {
        sock.bind_device_by_index_v4(Some(i))?;
    }
    sock.bind(&SocketAddr::new(IpAddr::V4(t.src), 0).into())?;
    Ok(sock.into())
}

impl UdpTransport {
    pub fn open(targets: &[Target]) -> Self {
        let mut socks = vec![];
        let mut open_err = None;
        for t in targets {
            match udp_socket(t) {
                Ok(s) => socks.push((s, t.clone())),
                Err(e) => open_err = Some(e),
            }
        }
        UdpTransport { socks, open_err }
    }
}

impl Transport for UdpTransport {
    fn broadcast(&mut self, msg: &[u8], port: u16) -> std::io::Result<()> {
        let mut last = self.open_err.take();
        let mut ok = false;
        for (s, t) in &self.socks {
            for dst in t.broadcast.iter().chain([&Ipv4Addr::BROADCAST]) {
                match s.send_to(msg, (*dst, port)) {
                    Ok(_) => ok = true,
                    Err(e) => last = Some(e),
                }
            }
        }
        match (ok, last) {
            (true, _) => Ok(()),
            (false, Some(e)) => Err(e),
            (false, None) => Err(std::io::ErrorKind::NotConnected.into()),
        }
    }

    fn recv(&mut self, deadline: Instant) -> Option<(Vec<u8>, SocketAddr)> {
        poll_socks(&self.socks, deadline)
    }
}

/// The whole scan on the real network. Blocking for up to [`WINDOW`]: run it off the main thread.
pub fn scan_lan(window: Duration) -> Result<Vec<MideaFound>, ErrorInfo> {
    let t = targets(&crate::net::list_interfaces());
    if t.is_empty() {
        return Err(no_local_network());
    }
    discover_midea(&mut UdpTransport::open(&t), window)
}
