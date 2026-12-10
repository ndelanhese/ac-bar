//! `ac-bar diagnose` with injected probes: no real network.
use ac_bar::config::{AcConfig, Config, Kind, TuyaSettings};
use ac_bar::diagnose::{self, Env, HttpsProbe, Probes, ProxySummary, Tls};
use ac_bar::net::{Iface, Token};
use std::net::SocketAddr;
use std::sync::Mutex;

fn iface(name: &str, index: u32, addr: &str, prefix_len: u8, p2p: bool) -> Iface {
    Iface {
        name: name.into(),
        index,
        addr: addr.parse().unwrap(),
        prefix_len,
        point_to_point: p2p,
        up: true,
    }
}

fn env() -> Env {
    Env {
        ifaces: vec![
            iface("en0", 7, "192.168.1.10", 24, false),
            iface("utun4", 30, "10.200.0.2", 32, true),
        ],
        default_iface: Some("utun4".into()),
        proxy: ProxySummary {
            https: Some("proxy.example:8080".into()),
            ..Default::default()
        },
    }
}

fn cfg() -> Config {
    Config {
        tuya: TuyaSettings {
            base_url: "https://openapi.tuyaus.com".into(),
        },
        acs: vec![
            AcConfig {
                id: "living".into(),
                name: "Living room".into(),
                kind: Kind::Midea {
                    host: "192.168.1.50".into(),
                    device_id: 1,
                },
            },
            AcConfig {
                id: "bed".into(),
                name: "Bedroom".into(),
                kind: Kind::TuyaIr {
                    hub_id: "hub-secret-ish".into(),
                    remote_id: "rem1".into(),
                },
            },
        ],
    }
}

struct Fake {
    tcp_ok: bool,
    tls: Tls,
    calls: Mutex<Vec<(SocketAddr, Option<u32>)>>,
}

impl Probes for Fake {
    async fn tcp(&self, addr: SocketAddr, iface: Option<u32>) -> Result<(), Token> {
        self.calls.lock().unwrap().push((addr, iface));
        if self.tcp_ok {
            Ok(())
        } else {
            Err("no_route")
        }
    }
    async fn https(&self, _url: &str) -> HttpsProbe {
        match &self.tls {
            Tls::Untrusted { .. } => HttpsProbe {
                result: Err("tls_untrusted"),
                tls: self.tls.clone(),
            },
            _ => HttpsProbe {
                result: Ok(404),
                tls: self.tls.clone(),
            },
        }
    }
}

fn fake(tcp_ok: bool, tls: Tls) -> Fake {
    Fake {
        tcp_ok,
        tls,
        calls: Mutex::new(vec![]),
    }
}

#[tokio::test]
async fn diagnose_report_is_plain_and_has_verdict_per_ac() {
    let p = fake(
        true,
        Tls::Trusted {
            issuer: Some("Some CA".into()),
        },
    );
    let r = diagnose::run_with(&cfg(), &env(), &p).await;
    let text = &r.text;
    assert!(text.is_ascii() && !text.contains('\x1b'), "{text}");
    // Interfaces, default route through a tunnel, proxy host:port only.
    assert!(
        text.contains("en0") && text.contains("192.168.1.10/24"),
        "{text}"
    );
    assert!(text.contains("utun4") && text.contains("tunnel"), "{text}");
    assert!(text.contains("proxy.example:8080"), "{text}");
    assert!(text.contains("Some CA"), "{text}");
    // One verdict line per AC.
    assert_eq!(
        text.lines().filter(|l| l.starts_with("VERDICT ")).count(),
        2,
        "{text}"
    );
    assert!(text.contains("VERDICT Living room: ok"), "{text}");
    assert!(text.contains("VERDICT Bedroom: ok"), "{text}");
    assert_eq!(r.exit_code(), 0);
    // Midea: bound probe on en0 (index 7), then the default route for comparison; sequential.
    let calls = p.calls.lock().unwrap().clone();
    let addr: SocketAddr = "192.168.1.50:6444".parse().unwrap();
    assert_eq!(calls, vec![(addr, Some(7)), (addr, None)]);
    // Nothing secret is printed (diagnose never reads the Keychain; hub ids are not shown).
    assert!(!text.contains("hub-secret-ish"), "{text}");
}

#[tokio::test]
async fn diagnose_failures_use_app_tokens_and_exit_1() {
    let p = fake(
        false,
        Tls::Untrusted {
            issuer: Some("Corp Inspection CA".into()),
        },
    );
    let r = diagnose::run_with(&cfg(), &env(), &p).await;
    assert!(
        r.text.contains("VERDICT Living room: no_route"),
        "{}",
        r.text
    );
    assert!(
        r.text.contains("VERDICT Bedroom: tls_untrusted"),
        "{}",
        r.text
    );
    assert!(r.text.contains("Corp Inspection CA"), "{}", r.text);
    assert_eq!(r.exit_code(), 1);
}

#[tokio::test]
async fn diagnose_without_acs_says_so() {
    let p = fake(true, Tls::NotReached);
    let r = diagnose::run_with(&Config::default(), &env(), &p).await;
    assert!(
        r.text.contains("No air conditioners are configured"),
        "{}",
        r.text
    );
    assert_eq!(r.exit_code(), 0);
    assert!(p.calls.lock().unwrap().is_empty());
}

#[test]
fn parses_scutil_proxy_without_credentials() {
    let out = "<dictionary> {\n  ExceptionsList : <array> {\n    0 : *.local\n  }\n  HTTPEnable : 1\n  HTTPPort : 3128\n  HTTPProxy : web.corp\n  HTTPSEnable : 1\n  HTTPSPort : 8443\n  HTTPSProxy : secure.corp\n  HTTPSUser : alice\n  ProxyAutoConfigEnable : 1\n  ProxyAutoConfigURLString : http://wpad.corp/p.pac\n}\n";
    let p = ProxySummary::from_scutil(out);
    assert_eq!(p.https.as_deref(), Some("secure.corp:8443"));
    assert_eq!(p.http.as_deref(), Some("web.corp:3128"));
    assert!(p.pac);
    let shown = format!("{p:?}");
    assert!(
        !shown.contains("alice") && !shown.contains("wpad"),
        "{shown}"
    );

    let none = ProxySummary::from_scutil("<dictionary> {\n  HTTPEnable : 0\n}\n");
    assert_eq!(none, ProxySummary::default());
}
