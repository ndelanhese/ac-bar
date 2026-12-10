//! Pure network helpers: interface choice for the Midea LAN socket and error classification.
//! No real network beyond loopback.
use ac_bar::net::{self, Iface};
use std::io;
use std::net::IpAddr;

fn iface(name: &str, index: u32, addr: &str, prefix: u8) -> Iface {
    Iface {
        name: name.into(),
        index,
        addr: addr.parse().unwrap(),
        prefix_len: prefix,
        point_to_point: name.starts_with("utun"),
        up: true,
    }
}

fn host(s: &str) -> IpAddr {
    s.parse().unwrap()
}

#[test]
fn rf6_interface_for_picks_physical_subnet_not_tunnel() {
    // [RF 6] A full-tunnel VPN: utun3 holds the default route and a broad private route.
    let list = vec![
        iface("lo0", 1, "127.0.0.1", 8),
        iface("utun3", 30, "10.0.0.2", 32),
        // VPN pushes 192.168/16: a tunnel must never be chosen, even when it "contains" the host.
        iface("utun4", 31, "192.168.200.1", 16),
        iface("en0", 7, "192.168.1.10", 24),
    ];
    let got = net::interface_for(host("192.168.1.50"), &list).unwrap();
    assert_eq!((got.name.as_str(), got.index), ("en0", 7));

    // Outside every physical subnet: default route.
    assert_eq!(net::interface_for(host("192.168.2.50"), &list), None);
    assert_eq!(net::interface_for(host("8.8.8.8"), &list), None);
    // Loopback is never a candidate (tests talk to 127.0.0.1 unbound).
    assert_eq!(net::interface_for(host("127.0.0.1"), &list), None);

    // /16 mask.
    let wide = vec![iface("en1", 9, "10.20.0.5", 16)];
    assert_eq!(
        net::interface_for(host("10.20.99.1"), &wide).unwrap().name,
        "en1"
    );
    assert_eq!(net::interface_for(host("10.21.0.1"), &wide), None);

    // IPv6 host: no panic, no binding (the Midea host is IPv4).
    let v6 = vec![
        iface("en0", 7, "fe80::1", 64),
        iface("en0", 7, "192.168.1.10", 24),
    ];
    assert_eq!(net::interface_for(host("fe80::2"), &v6), None);

    // Two physical candidates: the most specific mask wins, whatever the order.
    let two = vec![
        iface("en5", 12, "10.0.0.9", 8),
        iface("en6", 13, "10.1.2.9", 24),
    ];
    assert_eq!(
        net::interface_for(host("10.1.2.50"), &two).unwrap().name,
        "en6"
    );
    let rev: Vec<_> = two.into_iter().rev().collect();
    assert_eq!(
        net::interface_for(host("10.1.2.50"), &rev).unwrap().name,
        "en6"
    );

    // Wi-Fi and Ethernet on the same /24 (common at a desk): deterministic, lowest index first.
    let same = vec![
        iface("en8", 25, "10.0.5.20", 24),
        iface("en0", 15, "10.0.5.21", 24),
    ];
    assert_eq!(
        net::interface_for(host("10.0.5.50"), &same).unwrap().name,
        "en0"
    );

    // Down interfaces and tunnels by flag (unknown name) are skipped.
    let mut down = iface("en0", 7, "192.168.1.10", 24);
    down.up = false;
    let mut p2p = iface("vpn0", 40, "192.168.1.1", 24);
    p2p.point_to_point = true;
    assert_eq!(net::interface_for(host("192.168.1.50"), &[down, p2p]), None);
}

#[test]
fn tunnel_heuristic_by_name_and_flag() {
    for n in [
        "utun0", "ipsec1", "ppp0", "tun2", "tap0", "gif0", "awdl0", "llw0", "lo0",
    ] {
        assert!(
            net::is_tunnel_or_virtual(&iface(n, 1, "10.0.0.1", 24)),
            "{n}"
        );
    }
    for n in ["en0", "en8", "bridge0"] {
        assert!(
            !net::is_tunnel_or_virtual(&iface(n, 1, "10.0.0.1", 24)),
            "{n}"
        );
    }
}

#[test]
fn rf6_error_classification_maps_io_errors() {
    let os = io::Error::from_raw_os_error;
    assert_eq!(
        net::classify_io_error(&os(libc_enetunreach())),
        Some(net::NO_ROUTE)
    );
    assert_eq!(
        net::classify_io_error(&os(libc_ehostunreach())),
        Some(net::NO_ROUTE)
    );
    assert_eq!(
        net::classify_io_error(&io::Error::from(io::ErrorKind::TimedOut)),
        Some(net::CONNECT_TIMEOUT)
    );
    assert_eq!(
        net::classify_io_error(&io::Error::from(io::ErrorKind::ConnectionRefused)),
        Some(net::CONNECTION_REFUSED)
    );
    // ENETDOWN 50 (interface down, e.g. Wi-Fi off) and EADDRNOTAVAIL 49 (bound address gone).
    assert_eq!(net::classify_io_error(&os(50)), Some(net::NO_ROUTE));
    assert_eq!(net::classify_io_error(&os(49)), Some(net::NO_ROUTE));
    // Unknown kinds stay unclassified (no hint shown).
    assert_eq!(net::classify_io_error(&io::Error::other("x")), None);
}

// macOS errno values (sys/errno.h): ENETUNREACH 51, EHOSTUNREACH 65.
fn libc_enetunreach() -> i32 {
    51
}
fn libc_ehostunreach() -> i32 {
    65
}

/// A wrapper error with a source, like hyper's layers.
#[derive(Debug)]
struct Wrap(&'static str, Box<dyn std::error::Error + Send + Sync>);
impl std::fmt::Display for Wrap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Wrap {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.1.as_ref())
    }
}

#[derive(Debug)]
struct Leaf(&'static str);
impl std::fmt::Display for Leaf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Leaf {}

#[test]
fn rf6_error_chain_classification() {
    // Certificate error: tokio-rustls wraps it as io::Error(InvalidData, rustls::Error).
    let tls = io::Error::new(
        io::ErrorKind::InvalidData,
        rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
    );
    let e = Wrap("client error (Connect)", Box::new(tls));
    assert_eq!(
        net::classify_error_chain(&e, true),
        Some(net::TLS_UNTRUSTED)
    );

    // Proxy CONNECT refused (hyper-util TunnelError is private: matched by its Display prefix).
    let e = Wrap(
        "client error (Connect)",
        Box::new(Leaf("tunnel error: unsuccessful")),
    );
    assert_eq!(
        net::classify_error_chain(&e, true),
        Some(net::PROXY_BLOCKED)
    );

    // io errors deeper in the chain.
    let e = Wrap(
        "client error (Connect)",
        Box::new(Wrap(
            "tcp connect error",
            Box::new(io::Error::from_raw_os_error(65)),
        )),
    );
    assert_eq!(net::classify_error_chain(&e, true), Some(net::NO_ROUTE));

    // A reset during connect/TLS on the cloud path: a middlebox dropped it (filtering).
    let e = Wrap(
        "client error (Connect)",
        Box::new(io::Error::from(io::ErrorKind::ConnectionReset)),
    );
    assert_eq!(
        net::classify_error_chain(&e, true),
        Some(net::PROXY_BLOCKED)
    );
    // Outside the connect phase a reset or io timeout means nothing about the network path.
    assert_eq!(net::classify_error_chain(&e, false), None);
    let t = Wrap("x", Box::new(io::Error::from(io::ErrorKind::TimedOut)));
    assert_eq!(net::classify_error_chain(&t, false), None);
    assert_eq!(
        net::classify_error_chain(&t, true),
        Some(net::CONNECT_TIMEOUT)
    );
    // ...but a bare reset is not a path problem for the Midea socket.
    assert_eq!(
        net::classify_io_error(&io::Error::from(io::ErrorKind::ConnectionReset)),
        None
    );

    assert_eq!(net::classify_error_chain(&Leaf("other"), true), None);
}

// Real reqwest errors from loopback peers. Every client is built with `.no_proxy()` so a system
// or env proxy on the test machine cannot change the outcome.
fn test_client(timeout_ms: u64, connect_timeout_ms: u64) -> reqwest::Client {
    net::client_builder()
        .no_proxy()
        .timeout(std::time::Duration::from_millis(timeout_ms))
        .connect_timeout(std::time::Duration::from_millis(connect_timeout_ms))
        .build()
        .unwrap()
}

/// A loopback listener running `on_accept` for each connection.
async fn peer<F, Fut>(on_accept: F) -> std::net::SocketAddr
where
    F: Fn(tokio::net::TcpStream) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            tokio::spawn(on_accept(s));
        }
    });
    addr
}

/// Close with RST (SO_LINGER 0) instead of FIN.
fn reset(s: tokio::net::TcpStream) {
    let s = s.into_std().unwrap();
    socket2::SockRef::from(&s)
        .set_linger(Some(std::time::Duration::ZERO))
        .unwrap();
    drop(s);
}

#[tokio::test]
async fn connect_phase_refused_is_connection_refused() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let e = test_client(2000, 1000)
        .get(format!("https://127.0.0.1:{port}/"))
        .send()
        .await
        .unwrap_err();
    assert!(e.is_connect());
    assert_eq!(net::classify_http_error(&e), Some(net::CONNECTION_REFUSED));
}

#[tokio::test]
async fn connect_phase_timeout_is_connect_timeout() {
    // HTTPS to a peer that accepts TCP but never answers the TLS ClientHello: the connector
    // (TCP + TLS) does not finish before connect_timeout.
    let addr = peer(|s| async move {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        drop(s);
    })
    .await;
    let e = test_client(3000, 200)
        .get(format!("https://{addr}/"))
        .send()
        .await
        .unwrap_err();
    assert!(e.is_connect() && e.is_timeout(), "{e:?}");
    assert_eq!(net::classify_http_error(&e), Some(net::CONNECT_TIMEOUT));
}

#[tokio::test]
async fn timeout_outside_connect_phase_is_unclassified() {
    // Plain HTTP: connected at once, then the response never comes (a slow cloud, not the path).
    let addr = peer(|s| async move {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        drop(s);
    })
    .await;
    let e = test_client(200, 2000)
        .get(format!("http://{addr}/"))
        .send()
        .await
        .unwrap_err();
    assert!(e.is_timeout() && !e.is_connect(), "{e:?}");
    assert_eq!(net::classify_http_error(&e), None);
}

#[tokio::test]
async fn connect_phase_reset_is_proxy_blocked() {
    // HTTPS: the peer resets during the TLS handshake (what a filtering middlebox does).
    let addr = peer(|mut s| async move {
        use tokio::io::AsyncReadExt;
        let _ = s.read(&mut [0u8; 512]).await; // the ClientHello
        reset(s);
    })
    .await;
    let e = test_client(3000, 2000)
        .get(format!("https://{addr}/"))
        .send()
        .await
        .unwrap_err();
    assert!(e.is_connect(), "{e:?}");
    assert_eq!(net::classify_http_error(&e), Some(net::PROXY_BLOCKED));
}

#[tokio::test]
async fn reset_outside_connect_phase_is_unclassified() {
    // Plain HTTP: connected, request sent, then a reset (stale pooled connection, flaky Wi-Fi).
    let addr = peer(|mut s| async move {
        use tokio::io::AsyncReadExt;
        let _ = s.read(&mut [0u8; 1024]).await; // the request
        reset(s);
    })
    .await;
    let e = test_client(3000, 2000)
        .get(format!("http://{addr}/"))
        .send()
        .await
        .unwrap_err();
    assert!(!e.is_connect(), "{e:?}");
    assert_eq!(net::classify_http_error(&e), None);
}

#[test]
fn issuer_common_name_from_der() {
    let der = include_bytes!("fixtures/test_cert.der");
    assert_eq!(
        net::issuer_common_name(der).as_deref(),
        Some("ac-bar Test Root CA")
    );
    assert_eq!(net::issuer_common_name(&[0x30, 0x03, 0x02, 0x01]), None);
}

#[test]
fn bind_to_a_real_physical_interface_reads_back() {
    // Zero traffic: create a socket, set IP_BOUND_IF, read it back. Skipped without a physical IPv4.
    let list = net::list_interfaces();
    let Some(i) = list
        .iter()
        .find(|i| i.addr.is_ipv4() && i.up && !net::is_tunnel_or_virtual(i))
    else {
        return;
    };
    let addr = "192.0.2.1:6444".parse().unwrap();
    assert!(net::check_bind(addr, i.index).is_ok(), "{}", i.name);
    assert!(net::check_bind(addr, u32::MAX).is_err());
}

#[test]
fn issuer_common_name_strips_control_chars_and_caps_length() {
    // A hostile middlebox certificate must not drive the terminal (ESC sequences) in diagnose.
    fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
        assert!(body.len() < 128);
        [&[tag, body.len() as u8][..], body].concat()
    }
    let cert = |cn: &[u8]| {
        let atv = tlv(
            0x30,
            &[tlv(0x06, &[0x55, 0x04, 0x03]), tlv(0x0C, cn)].concat(),
        );
        let issuer = tlv(0x30, &tlv(0x31, &atv));
        let tbs = tlv(0x30, &[tlv(0x02, &[1]), tlv(0x30, &[]), issuer].concat());
        tlv(0x30, &tbs)
    };
    assert_eq!(
        net::issuer_common_name(&cert(b"Corp CA")).as_deref(),
        Some("Corp CA")
    );
    let evil = net::issuer_common_name(&cert(b"Evil\x1b[2J\x1b]0;x\x07CA\r\n")).unwrap();
    assert!(!evil.chars().any(char::is_control), "{evil:?}");
    assert_eq!(evil, "Evil[2J]0;xCA");
    let long = net::issuer_common_name(&cert(&[b'A'; 100])).unwrap();
    assert_eq!(long.chars().count(), 80);
}

// ---------- Local network probe (onboarding) ----------

use net::{ProbeOutcome, ProbePlan};
use std::net::SocketAddr;

#[test]
fn probe_plan_uses_the_configured_midea_unit_first() {
    let list = vec![
        iface("utun3", 30, "10.0.0.2", 32),
        iface("en0", 7, "192.168.1.10", 24),
    ];
    assert_eq!(
        net::probe_plan(Some(host("192.168.1.50")), &list, 0),
        Some(ProbePlan::Tcp {
            addr: "192.168.1.50:6444".parse().unwrap(),
            iface: Some(7),
        })
    );
}

#[test]
fn probe_plan_without_midea_connects_udp_inside_each_local_subnet() {
    let list = vec![
        iface("lo0", 1, "127.0.0.1", 8),
        iface("utun3", 30, "10.8.0.2", 24),
        iface("en0", 7, "192.168.1.10", 24),
        iface("en7", 9, "10.20.0.5", 16),
        // Self-assigned (no DHCP) and host routes are skipped.
        iface("en8", 11, "169.254.3.4", 16),
        iface("en9", 12, "192.168.9.9", 32),
    ];
    let Some(ProbePlan::Udp(addrs)) = net::probe_plan(None, &list, 41) else {
        panic!("expected a UDP plan");
    };
    let want: Vec<SocketAddr> = vec![
        "192.168.1.42:9".parse().unwrap(),
        "10.20.0.42:9".parse().unwrap(),
    ];
    assert_eq!(addrs, want);
    // Never our own address; always a host address (not network, not broadcast).
    let Some(ProbePlan::Udp(a)) = net::probe_plan(None, &list, 9) else {
        panic!()
    };
    assert_eq!(a[0], "192.168.1.11:9".parse::<SocketAddr>().unwrap());
    for salt in [0, 253, 254, 255, u32::MAX] {
        let Some(ProbePlan::Udp(a)) = net::probe_plan(None, &list, salt) else {
            panic!()
        };
        let last = match a[0].ip() {
            IpAddr::V4(v) => v.octets()[3],
            _ => unreachable!(),
        };
        assert!(
            (1..=254).contains(&last) && last != 10,
            "salt {salt}: {last}"
        );
    }
    // No local network at all (VPN only): nothing to probe.
    assert_eq!(net::probe_plan(None, &list[..2], 0), None);
}

#[tokio::test]
async fn probe_reports_reachable_on_connect_or_refusal_and_asked_for_udp() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let open = listener.local_addr().unwrap();
    let plan = ProbePlan::Tcp {
        addr: open,
        iface: None,
    };
    assert_eq!(
        net::local_network_probe(plan).await,
        Ok(ProbeOutcome::Reachable)
    );
    drop(listener);
    // Refused: the packets got there, so local network access works.
    let plan = ProbePlan::Tcp {
        addr: open,
        iface: None,
    };
    assert_eq!(
        net::local_network_probe(plan).await,
        Ok(ProbeOutcome::Reachable)
    );
    let plan = ProbePlan::Udp(vec!["127.0.0.1:9".parse().unwrap()]);
    assert_eq!(
        net::local_network_probe(plan).await,
        Ok(ProbeOutcome::Asked)
    );
    assert_eq!(serde_json::to_value(ProbeOutcome::Asked).unwrap(), "asked");
}

#[test]
fn probe_failure_is_a_typed_unreachable_error() {
    let e = net::probe_error(&io::Error::from_raw_os_error(65));
    assert_eq!(e.code, ac_bar::model::ErrorCode::Unreachable);
    assert_eq!(e.detail.as_deref(), Some("no_route"));
    let e = net::probe_error(&io::Error::from(io::ErrorKind::TimedOut));
    assert_eq!(e.detail.as_deref(), Some("connect_timeout"));
    let e = net::probe_error(&io::Error::other("x"));
    assert_eq!(e.detail, None);
}
