//! Network helpers that keep the app working with a corporate VPN connected.
//!
//! - `http_client()`: a reqwest client for the Tuya cloud, built fresh for every request (the
//!   system proxy is read only when a client is built, and pooled connections go stale across
//!   sleep and VPN toggles; a few Tuya calls per minute make the rebuild cost moot). reqwest 0.13's `rustls` feature
//!   verifies with `rustls-platform-verifier` (macOS Security.framework, so a company root CA in
//!   the Keychain is trusted) and `system-proxy` reads the static HTTP/HTTPS proxy from macOS
//!   System Configuration (plus `HTTPS_PROXY`-style env vars). PAC/WPAD and the proxy exceptions
//!   list are NOT evaluated (hyper-util `proxy/mac.rs`); `ac-bar diagnose` says so.
//! - `interface_for()`: the physical interface whose subnet holds a LAN host, so the Midea socket
//!   can be bound to it (`IP_BOUND_IF`) and bypass a VPN route that also covers the home subnet.
//! - Failure classification into stable machine tokens carried in `ErrorInfo.detail`; the UI shows
//!   `error.hint.<token>`.
use std::error::Error;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::num::NonZeroU32;
use std::time::Duration;

pub type Token = &'static str;
pub const NO_ROUTE: Token = "no_route";
pub const CONNECT_TIMEOUT: Token = "connect_timeout";
pub const CONNECTION_REFUSED: Token = "connection_refused";
pub const TLS_UNTRUSTED: Token = "tls_untrusted";
pub const PROXY_BLOCKED: Token = "proxy_blocked";
pub const DNS_FAILED: Token = "dns_failed";
/// Not a network failure: Tuya rejected the request time (error 1013), so the Mac's clock is off.
pub const CLOCK_SKEW: Token = "clock_skew";
/// Every token that has an `error.hint.<token>` locale key.
pub const HINT_TOKENS: &[Token] = &[
    NO_ROUTE,
    CONNECT_TIMEOUT,
    CONNECTION_REFUSED,
    TLS_UNTRUSTED,
    PROXY_BLOCKED,
    DNS_FAILED,
    CLOCK_SKEW,
];

/// Tokens both drivers can emit: their hint has a LAN (Midea) and a cloud (Tuya) variant,
/// `error.hint.lan.<token>` / `error.hint.cloud.<token>`, besides the neutral `error.hint.<token>`.
/// The others (tls_untrusted, proxy_blocked, dns_failed) only come from the cloud path.
pub const PER_KIND_HINT_TOKENS: &[Token] = &[NO_ROUTE, CONNECT_TIMEOUT, CONNECTION_REFUSED];

/// Same overall timeout the Tuya driver always used.
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// Connect (TCP + TLS + proxy tunnel) budget inside the overall one. Without it a hung connect
/// would surface as the overall timeout, which reqwest does not mark `is_connect()`, so a VPN
/// dropping packets could not be told apart from a slow cloud.
pub const CONNECT_TIMEOUT_HTTP: Duration = Duration::from_secs(5);

/// Builder with the app's defaults (also used by `diagnose`).
pub fn client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT_HTTP)
}

/// For clouds that receive login hashes and session ids (Midea): never follows a redirect (a
/// 307/308 would resend the body, and headers like `accessToken` would go to another host) and
/// refuses plain http. Same trust store, proxy and timeouts as [`client_builder`].
pub fn cloud_client_builder() -> reqwest::ClientBuilder {
    client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .https_only(true)
}

pub fn cloud_http_client() -> reqwest::Result<reqwest::Client> {
    cloud_client_builder().build()
}

pub fn http_client() -> reqwest::Result<reqwest::Client> {
    client_builder().build()
}

/// One address of one interface (an interface with several addresses appears several times).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iface {
    pub name: String,
    pub index: u32,
    pub addr: IpAddr,
    pub prefix_len: u8,
    pub point_to_point: bool,
    /// IFF_RUNNING.
    pub up: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceInfo {
    pub name: String,
    pub index: u32,
}

// ponytail: name heuristic; BSD names are not API (TN3179), so the point-to-point flag is the real
// guard and this list only catches virtual interfaces that look like Ethernet. utun/ipsec/ppp/tun/
// tap/gif = VPN and tunnels; awdl/llw = AirDrop peer-to-peer Wi-Fi; lo = loopback.
const TUNNEL_PREFIXES: &[&str] = &[
    "utun", "ipsec", "ppp", "tun", "tap", "gif", "awdl", "llw", "lo",
];

pub fn is_tunnel_or_virtual(i: &Iface) -> bool {
    i.point_to_point
        || i.addr.is_loopback()
        || TUNNEL_PREFIXES.iter().any(|p| {
            i.name
                .strip_prefix(p)
                .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))
        })
}

fn contains(i: &Iface, host: IpAddr) -> bool {
    match (i.addr, host) {
        (IpAddr::V4(a), IpAddr::V4(h)) if i.prefix_len <= 32 => {
            let mask = u32::MAX
                .checked_shl(32 - u32::from(i.prefix_len))
                .unwrap_or(0);
            u32::from(a) & mask == u32::from(h) & mask
        }
        _ => false,
    }
}

/// The up, non-tunnel interface whose IPv4 subnet contains `host`: longest prefix wins, then the
/// lowest index (deterministic when Wi-Fi and Ethernet share a LAN). IPv6 hosts are not bound.
pub fn interface_for(host: IpAddr, ifaces: &[Iface]) -> Option<InterfaceInfo> {
    if host.is_loopback() {
        return None;
    }
    ifaces
        .iter()
        .filter(|i| i.up && i.index != 0 && !is_tunnel_or_virtual(i) && contains(i, host))
        .min_by_key(|i| (std::cmp::Reverse(i.prefix_len), i.index))
        .map(|i| InterfaceInfo {
            name: i.name.clone(),
            index: i.index,
        })
}

/// The real interface list (getifaddrs via `if-addrs`). Empty on error: callers fall back to the
/// default route.
pub fn list_interfaces() -> Vec<Iface> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|i| {
            let (addr, prefix_len) = match &i.addr {
                if_addrs::IfAddr::V4(a) => (IpAddr::V4(a.ip), a.prefixlen),
                if_addrs::IfAddr::V6(a) => (IpAddr::V6(a.ip), a.prefixlen),
            };
            Iface {
                up: i.is_oper_up(),
                point_to_point: i.is_p2p(),
                index: i.index.unwrap_or(0),
                name: i.name,
                addr,
                prefix_len,
            }
        })
        .collect()
}

fn tcp_socket(addr: SocketAddr) -> io::Result<socket2::Socket> {
    socket2::Socket::new(
        socket2::Domain::for_address(addr),
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )
}

fn bind(sock: &socket2::Socket, addr: SocketAddr, iface: u32) -> io::Result<()> {
    let i = NonZeroU32::new(iface).ok_or(io::ErrorKind::InvalidInput)?;
    match addr {
        SocketAddr::V4(_) => sock.bind_device_by_index_v4(Some(i)),
        SocketAddr::V6(_) => Err(io::ErrorKind::Unsupported.into()),
    }
}

/// Binds a throwaway socket to `iface` and reads the option back (no traffic). Lets diagnose
/// tell "bound and connected" apart from "binding silently failed".
pub fn check_bind(addr: SocketAddr, iface: u32) -> io::Result<()> {
    let sock = tcp_socket(addr)?;
    bind(&sock, addr, iface)?;
    match sock.device_index_v4()? {
        Some(i) if i.get() == iface => Ok(()),
        _ => Err(io::ErrorKind::Other.into()),
    }
}

/// TCP connect, bound to `iface` (IP_BOUND_IF) when given. If binding fails (the interface just
/// went away), connect unbound: the default route is still worth a try.
pub async fn connect_tcp(
    addr: SocketAddr,
    iface: Option<u32>,
) -> io::Result<tokio::net::TcpStream> {
    let sock = tcp_socket(addr)?;
    if let Some(i) = iface {
        let _ = bind(&sock, addr, i);
    }
    sock.set_nonblocking(true)?;
    tokio::net::TcpSocket::from_std_stream(sock.into())
        .connect(addr)
        .await
}

// macOS errno values (sys/errno.h).
const ENETUNREACH: i32 = 51;
/// Interface down (Wi-Fi off, VPN reconfiguring the interface).
const ENETDOWN: i32 = 50;
/// The bound/source address is gone (interface lost its address).
const EADDRNOTAVAIL: i32 = 49;
const EHOSTUNREACH: i32 = 65;

/// EHOSTUNREACH ("No route to host") is also what a denied macOS Local Network permission may
/// look like, so it folds into `no_route` and the hint mentions both causes.
pub fn classify_io_error(e: &io::Error) -> Option<Token> {
    if matches!(
        e.raw_os_error(),
        Some(ENETUNREACH | EHOSTUNREACH | ENETDOWN | EADDRNOTAVAIL)
    ) {
        return Some(NO_ROUTE);
    }
    match e.kind() {
        io::ErrorKind::NetworkUnreachable | io::ErrorKind::HostUnreachable => Some(NO_ROUTE),
        io::ErrorKind::TimedOut => Some(CONNECT_TIMEOUT),
        io::ErrorKind::ConnectionRefused => Some(CONNECTION_REFUSED),
        _ => None,
    }
}

/// Walks an error chain. `io::Error::source()` skips a wrapped custom error, so each io::Error is
/// also opened with `get_ref()` (that is where tokio-rustls puts the `rustls::Error`).
/// `connect_phase`: the failure happened while connecting (TCP + TLS + proxy tunnel). Only then do
/// a timeout or a reset say something about the network path; later (a slow response, a stale
/// pooled connection after sleep or a VPN toggle) they stay unclassified, so no misleading hint.
pub fn classify_error_chain(e: &(dyn Error + 'static), connect_phase: bool) -> Option<Token> {
    let mut cur = Some(e);
    while let Some(err) = cur {
        if let Some(r) = err.downcast_ref::<rustls::Error>() {
            if matches!(r, rustls::Error::InvalidCertificate(_)) {
                return Some(TLS_UNTRUSTED);
            }
        }
        // ponytail: hyper-util's TunnelError is not exported; its Display prefix is the only handle.
        if err.to_string().starts_with("tunnel error") {
            return Some(PROXY_BLOCKED);
        }
        if let Some(io) = err.downcast_ref::<io::Error>() {
            match classify_io_error(io) {
                Some(CONNECT_TIMEOUT) if !connect_phase => {}
                Some(t) => return Some(t),
                // Not in classify_io_error: a mid-exchange reset from the Midea unit is not a
                // network-path problem. A reset while connecting to the cloud is a middlebox
                // (proxy, firewall, category filter) dropping the connection.
                None if connect_phase && io.kind() == io::ErrorKind::ConnectionReset => {
                    return Some(PROXY_BLOCKED)
                }
                None => {}
            }
            if let Some(inner) = io.get_ref() {
                if let Some(t) = classify_error_chain(inner, connect_phase) {
                    return Some(t);
                }
            }
        }
        cur = err.source();
    }
    None
}

/// `tls_untrusted`, `proxy_blocked` (tunnel), `dns_failed`, `no_route` and `connection_refused`
/// can only arise while connecting. A timeout or reset counts only when `is_connect()`.
pub fn classify_http_error(e: &reqwest::Error) -> Option<Token> {
    let connect = e.is_connect();
    if e.is_dns() {
        return Some(DNS_FAILED);
    }
    if e.is_timeout() {
        // A connect-phase timeout comes from `connect_timeout` (CONNECT_TIMEOUT_HTTP below).
        return connect.then_some(CONNECT_TIMEOUT);
    }
    classify_error_chain(e, connect)
}

/// Issuer common name of a DER certificate (diagnostics only), printable: control characters
/// (terminal escape sequences from a hostile middlebox) are dropped and it is capped at 80 chars.
/// Minimal DER walk:
/// Certificate > tbsCertificate > [version] serial signature issuer.
pub fn issuer_common_name(der: &[u8]) -> Option<String> {
    // Returns (tag, content, rest).
    fn tlv(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
        let (&tag, b) = b.split_first()?;
        let (&l, mut b) = b.split_first()?;
        let len = if l < 0x80 {
            l as usize
        } else {
            let n = (l & 0x7f) as usize;
            if n == 0 || n > 4 || b.len() < n {
                return None;
            }
            let v = b[..n].iter().fold(0usize, |a, &x| (a << 8) | x as usize);
            b = &b[n..];
            v
        };
        (b.len() >= len).then(|| (tag, &b[..len], &b[len..]))
    }
    let (_, cert, _) = tlv(der)?;
    let (_, mut tbs, _) = tlv(cert)?;
    if tbs.first() == Some(&0xA0) {
        tbs = tlv(tbs)?.2; // explicit version
    }
    let tbs = tlv(tbs)?.2; // serial
    let tbs = tlv(tbs)?.2; // signature algorithm
    let (_, mut rdns, _) = tlv(tbs)?; // issuer Name
    while let Some((_, set, rest)) = tlv(rdns) {
        let (_, atv, _) = tlv(set)?;
        let (_, oid, value) = tlv(atv)?;
        if oid == [0x55, 0x04, 0x03] {
            let (_, v, _) = tlv(value)?;
            let cn = String::from_utf8(v.to_vec()).ok()?;
            return Some(cn.chars().filter(|c| !c.is_control()).take(80).collect());
        }
        rdns = rest;
    }
    None
}

// ---------- Local network probe (onboarding) ----------
//
// macOS 15+ shows the Local Network alert the first time the app does a local network operation
// (Apple TN3179). There is no API to ask for it or to read the grant, so the probe performs one
// harmless operation: it sends one small mDNS question to the multicast group 224.0.0.251:5353
// out of a physical IPv4 interface (IP_MULTICAST_IF, so a VPN cannot take it; the first send that
// goes out ends it). TN3179 lists "Sending a UDP multicast" as a local network
// operation and all multicast addresses as local network addresses. Nothing is sent to any device
// (the Midea unit accepts one connection at a time and must stay free), no reply is read, and the
// result never says whether an AC is reachable: the normal refresh judges that.

/// The mDNS multicast group and port (RFC 6762).
pub const MDNS_GROUP: std::net::SocketAddrV4 =
    std::net::SocketAddrV4::new(std::net::Ipv4Addr::new(224, 0, 0, 251), 5353);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeOutcome {
    /// The operation that shows the alert ran; whether the user allowed it is unknowable.
    Asked,
}

/// One PTR question for a service type nobody advertises (`_ac-bar-probe._udp.local`), so no
/// device has anything to answer.
pub fn mdns_probe_query() -> Vec<u8> {
    let mut q = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in ["_ac-bar-probe", "_udp", "local"] {
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 12, 0, 1]);
    q
}

/// IPv4 addresses of the up, physical interfaces (no loopback, VPN or virtual), in order: the
/// probe sends out of these, so a VPN route cannot swallow it.
pub fn probe_sources(ifaces: &[Iface]) -> Vec<std::net::Ipv4Addr> {
    ifaces
        .iter()
        .filter(|i| i.up && !is_tunnel_or_virtual(i))
        .filter_map(|i| match i.addr {
            IpAddr::V4(a) => Some(a),
            IpAddr::V6(_) => None,
        })
        .collect()
}

/// Typed error for a failed probe send; the UI shows the LAN hint for the token. EPERM is what a
/// socket gets when Local Network access is denied.
pub fn probe_error(e: &io::Error) -> crate::model::ErrorInfo {
    let detail = if e.raw_os_error() == Some(1) {
        Some(NO_ROUTE)
    } else {
        classify_io_error(e)
    };
    crate::model::ErrorInfo {
        code: crate::model::ErrorCode::Unreachable,
        detail: detail.map(Into::into),
    }
}

fn send_mdns(src: std::net::Ipv4Addr, query: &[u8]) -> io::Result<()> {
    let sock = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None)?;
    sock.set_multicast_if_v4(&src)?;
    sock.set_multicast_ttl_v4(1)?;
    sock.send_to(query, &SocketAddr::V4(MDNS_GROUP).into())?;
    Ok(())
}

/// Sends the mDNS question out of the sources in order and stops at the first that goes out.
/// Bounded: at most one datagram per interface, no retry, no reply awaited. `Asked` if a send went
/// out, else the last error, typed.
pub fn local_network_probe(
    sources: &[std::net::Ipv4Addr],
) -> Result<ProbeOutcome, crate::model::ErrorInfo> {
    let query = mdns_probe_query();
    let mut last = None;
    for &src in sources {
        match send_mdns(src, &query) {
            Ok(()) => return Ok(ProbeOutcome::Asked),
            Err(e) => last = Some(e),
        }
    }
    Err(match last {
        Some(e) => probe_error(&e),
        None => crate::model::ErrorInfo {
            code: crate::model::ErrorCode::Unreachable,
            detail: Some("no_local_network".into()),
        },
    })
}
