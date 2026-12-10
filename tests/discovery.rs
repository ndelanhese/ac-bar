//! Midea UDP discovery: reply parsing (vectors checked by msmart-ng), target selection, the scan
//! loop over a fake transport. No real network.
use ac_bar::discovery::{self, discover_midea, parse_reply, targets, Target, Transport, PORTS};
use ac_bar::net::Iface;
use serde_json::Value;
use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

const FIXTURE: &str = include_str!("fixtures/midea_discovery.json");

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}

fn reply(name: &str) -> (Vec<u8>, SocketAddr, Value) {
    let f = fixture();
    let r = f["replies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == name)
        .unwrap()
        .clone();
    let from = SocketAddr::new(r["from"].as_str().unwrap().parse().unwrap(), 6445);
    (
        hex::decode(r["packet"].as_str().unwrap()).unwrap(),
        from,
        r["expected"].clone(),
    )
}

#[test]
fn discovery_message_matches_msmart() {
    let f = fixture();
    assert_eq!(hex::encode(discovery::DISCOVERY_MSG), f["discovery_msg"]);
    assert_eq!(PORTS.to_vec(), vec![6445, 20086]);
}

#[test]
fn parses_v2_and_v3_replies_like_msmart() {
    for name in ["v3_ac", "v2_ac", "v3_ip_mismatch", "v3_dehumidifier"] {
        let (pkt, from, exp) = reply(name);
        let d = parse_reply(&pkt, from).unwrap_or_else(|| panic!("{name}: not parsed"));
        assert_eq!(d.host.to_string(), exp["host"], "{name}");
        assert_eq!(u64::from(d.port), exp["port"].as_u64().unwrap(), "{name}");
        assert_eq!(d.device_id.to_string(), exp["device_id"], "{name}");
        assert_eq!(d.sn.as_deref(), exp["sn"].as_str(), "{name}");
        assert_eq!(d.name.as_deref(), exp["name"].as_str(), "{name}");
        assert_eq!(
            d.device_type.map(u64::from),
            exp["device_type"].as_u64(),
            "{name}"
        );
        assert_eq!(
            u64::from(d.version),
            exp["version"].as_u64().unwrap(),
            "{name}"
        );
    }
}

#[test]
fn sender_address_wins_over_the_payload_ip() {
    let (pkt, from, _) = reply("v3_ip_mismatch");
    assert_eq!(parse_reply(&pkt, from).unwrap().host, from.ip());
}

#[test]
fn hostile_or_malformed_replies_are_ignored_without_panic() {
    let (v3, from, _) = reply("v3_ac");
    let (v2, _, _) = reply("v2_ac");
    // Our own broadcast echoed back, XML (V1, would need TCP), junk, every truncation.
    assert!(parse_reply(&discovery::DISCOVERY_MSG, from).is_none());
    assert!(parse_reply(b"<?xml version=\"1.0\"?><root/>", from).is_none());
    assert!(parse_reply(&[], from).is_none());
    assert!(parse_reply(&[0x83, 0x70], from).is_none());
    for pkt in [&v3, &v2] {
        for n in 0..pkt.len() {
            let _ = parse_reply(&pkt[..n], from);
        }
        // Flip every byte once: never a panic.
        for i in 0..pkt.len() {
            let mut p = pkt.clone();
            p[i] ^= 0xFF;
            let _ = parse_reply(&p, from);
        }
    }
    // Oversized datagram.
    let mut big = v3.clone();
    big.resize(4096, 0);
    assert!(parse_reply(&big, from).is_none());
    // Body with a wrong key (bad padding) is dropped.
    let mut bad = v2.clone();
    let n = bad.len();
    bad[n - 17] ^= 0x01;
    assert!(parse_reply(&bad, from).is_none());
}

#[test]
fn debug_never_prints_identifiers() {
    let (pkt, from, exp) = reply("v3_ac");
    let s = format!("{:?}", parse_reply(&pkt, from).unwrap());
    assert!(!s.contains(exp["host"].as_str().unwrap()), "{s}");
    assert!(!s.contains(exp["device_id"].as_str().unwrap()), "{s}");
    assert!(!s.contains("DUMMYSERIAL"), "{s}");
}

#[test]
fn ipc_view_has_no_serial_or_ap_name() {
    let (pkt, from, exp) = reply("v3_ac");
    let v = serde_json::to_value(parse_reply(&pkt, from).unwrap()).unwrap();
    assert_eq!(v["device_id"], exp["device_id"]); // a string: ids exceed JS safe integers
    assert_eq!(v["host"], exp["host"]);
    assert!(v.get("sn").is_none() && v.get("name").is_none(), "{v}");
}

// ---------- targets ----------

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

#[test]
fn targets_are_physical_ipv4_interfaces_with_directed_broadcast() {
    let mut down = iface("en1", 8, "10.1.2.3", 16);
    down.up = false;
    let list = vec![
        iface("lo0", 1, "127.0.0.1", 8),
        iface("utun3", 30, "10.0.0.2", 32),
        iface("utun4", 31, "192.168.200.1", 16),
        iface("awdl0", 12, "169.254.1.1", 16),
        iface("en0", 7, "fe80::1", 64),
        iface("en0", 7, "192.168.1.10", 24),
        iface("en0", 7, "192.168.1.10", 24), // listed twice: one target
        iface("en5", 0, "172.16.0.2", 24),   // no index: cannot bind
        iface("en7", 9, "10.9.8.7", 32),     // a /32 has no broadcast
        down,
    ];
    assert_eq!(
        targets(&list),
        vec![
            Target {
                index: 7,
                src: Ipv4Addr::new(192, 168, 1, 10),
                broadcast: Some(Ipv4Addr::new(192, 168, 1, 255)),
            },
            Target {
                index: 9,
                src: Ipv4Addr::new(10, 9, 8, 7),
                broadcast: None,
            },
        ]
    );
    assert!(targets(&[iface("utun3", 30, "10.0.0.2", 32)]).is_empty());
}

// ---------- scan loop ----------

#[derive(Default)]
struct Fake {
    sent: Vec<(Vec<u8>, u16)>,
    inbox: VecDeque<(Vec<u8>, SocketAddr)>,
    fail_send: bool,
    /// Simulated clock: every recv advances it by `tick`.
    tick: Duration,
    elapsed: Duration,
    recvs: usize,
    /// The deadline the scan asked for.
    deadline: Option<Instant>,
}

impl Transport for Fake {
    fn broadcast(&mut self, msg: &[u8], port: u16) -> std::io::Result<()> {
        if self.fail_send {
            return Err(std::io::Error::from_raw_os_error(65)); // EHOSTUNREACH
        }
        self.sent.push((msg.to_vec(), port));
        Ok(())
    }
    fn recv(&mut self, deadline: Instant) -> Option<(Vec<u8>, SocketAddr)> {
        self.recvs += 1;
        self.deadline = Some(deadline);
        self.elapsed += self.tick;
        if Instant::now() + self.elapsed >= deadline {
            return None;
        }
        self.inbox.pop_front()
    }
}

#[test]
fn scan_sends_only_the_discovery_packet_to_both_ports() {
    let mut t = Fake {
        tick: Duration::from_millis(10),
        ..Default::default()
    };
    discover_midea(&mut t, Duration::from_millis(200)).unwrap();
    assert!(!t.sent.is_empty());
    for (msg, port) in &t.sent {
        assert_eq!(msg.as_slice(), discovery::DISCOVERY_MSG.as_slice());
        assert!(PORTS.contains(port), "{port}");
    }
    let ports: std::collections::BTreeSet<_> = t.sent.iter().map(|(_, p)| *p).collect();
    assert_eq!(ports.into_iter().collect::<Vec<_>>(), PORTS.to_vec());
}

#[test]
fn scan_dedupes_by_device_id_and_drops_junk_and_non_acs() {
    let (v3, from, _) = reply("v3_ac");
    let (v2, from2, _) = reply("v2_ac");
    let (dh, from3, _) = reply("v3_dehumidifier");
    let mut t = Fake {
        tick: Duration::from_millis(1),
        ..Default::default()
    };
    // Same unit answers on both ports and several times; plus junk and a dehumidifier.
    for _ in 0..3 {
        t.inbox.push_back((v3.clone(), from));
    }
    t.inbox.push_back((b"junk".to_vec(), from));
    t.inbox.push_back((v2.clone(), from2));
    t.inbox.push_back((dh, from3));
    let found = discover_midea(&mut t, Duration::from_millis(500)).unwrap();
    let hosts: Vec<_> = found.iter().map(|d| d.host).collect();
    assert_eq!(hosts, vec![from.ip(), from2.ip()]);
}

#[test]
fn scan_is_bounded_by_the_window_even_under_a_flood() {
    let (v3, from, _) = reply("v3_ac");
    let mut t = Fake {
        tick: Duration::from_millis(1),
        ..Default::default()
    };
    for _ in 0..100_000 {
        t.inbox.push_back((v3.clone(), from));
    }
    let start = Instant::now();
    discover_midea(&mut t, Duration::from_secs(60)).unwrap();
    assert!(start.elapsed() < Duration::from_secs(5));
    // The datagram cap stops reading long before the inbox (or the 60 s request) runs out.
    assert!(t.recvs <= discovery::MAX_DATAGRAMS + 1, "{}", t.recvs);
}

#[test]
fn window_is_capped() {
    let mut t = Fake::default();
    let start = Instant::now();
    discover_midea(&mut t, Duration::from_secs(600)).unwrap();
    let asked = t.deadline.unwrap().duration_since(start);
    assert!(
        asked <= discovery::WINDOW + Duration::from_millis(100),
        "{asked:?}"
    );
}

#[test]
fn failed_send_is_a_typed_unreachable_error() {
    let mut t = Fake {
        fail_send: true,
        ..Default::default()
    };
    let e = discover_midea(&mut t, Duration::from_millis(50)).unwrap_err();
    assert_eq!(e.code, ac_bar::model::ErrorCode::Unreachable);
    assert_eq!(e.detail.as_deref(), Some("no_route"));
}
