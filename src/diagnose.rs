//! `ac-bar diagnose`: where does the network path break (VPN on or off)?
//!
//! The report is a developer/diagnostic log printed to stdout in plain English, like log output:
//! it is not UI and is deliberately not localized. It never reads the Keychain and prints no
//! secrets: interface names and addresses, the proxy host:port (never credentials or PAC URLs),
//! the TLS issuer common name, HTTP status and the same failure tokens the app uses.
use crate::config::{Config, Kind};
use crate::net::{self, Iface, Token};
use std::fmt::Write as _;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

/// System proxy settings, host:port only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProxySummary {
    pub http: Option<String>,
    pub https: Option<String>,
    /// PAC file or auto-discovery enabled (not evaluated by reqwest).
    pub pac: bool,
    /// `HTTPS_PROXY`/`https_proxy`/`ALL_PROXY` env var (host:port), which reqwest also honors.
    pub env: Option<String>,
}

impl ProxySummary {
    /// Parses `scutil --proxy` output. Only Enable/Proxy/Port keys are read.
    pub fn from_scutil(out: &str) -> Self {
        let get = |k: &str| {
            out.lines()
                .filter_map(|l| l.trim().split_once(" : "))
                .find(|(key, _)| *key == k)
                .map(|(_, v)| v.trim().to_string())
        };
        let on = |k: &str| get(k).as_deref() == Some("1");
        let hp = |p: &str| {
            on(&format!("{p}Enable")).then(|| {
                let host = get(&format!("{p}Proxy")).unwrap_or_default();
                match get(&format!("{p}Port")) {
                    Some(port) => format!("{host}:{port}"),
                    None => host,
                }
            })
        };
        Self {
            http: hp("HTTP"),
            https: hp("HTTPS"),
            pac: on("ProxyAutoConfigEnable") || on("ProxyAutoDiscoveryEnable"),
            env: None,
        }
    }
}

/// The machine's network shape, gathered once.
#[derive(Debug, Clone)]
pub struct Env {
    pub ifaces: Vec<Iface>,
    /// Interface that owns the default route.
    pub default_iface: Option<String>,
    pub proxy: ProxySummary,
}

impl Env {
    pub fn gather() -> Self {
        let ifaces = net::list_interfaces();
        // Connecting a UDP socket picks the route without sending anything.
        let local = std::net::UdpSocket::bind("0.0.0.0:0")
            .and_then(|s| s.connect("1.1.1.1:53").map(|_| s))
            .and_then(|s| s.local_addr())
            .ok();
        let default_iface = local.and_then(|l| {
            ifaces
                .iter()
                .find(|i| i.addr == l.ip())
                .map(|i| i.name.clone())
        });
        let mut proxy = std::process::Command::new("/usr/sbin/scutil")
            .arg("--proxy")
            .output()
            .map(|o| ProxySummary::from_scutil(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default();
        proxy.env = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
            .iter()
            .find_map(|k| std::env::var(k).ok())
            .and_then(|v| reqwest::Url::parse(&v).ok())
            .and_then(|u| Some(format!("{}:{}", u.host_str()?, u.port_or_known_default()?)));
        Self {
            ifaces,
            default_iface,
            proxy,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tls {
    Trusted { issuer: Option<String> },
    Untrusted { issuer: Option<String> },
    NotReached,
}

#[derive(Debug, Clone)]
pub struct HttpsProbe {
    /// HTTP status, or the failure token.
    pub result: Result<u16, Token>,
    pub tls: Tls,
}

/// Injected for tests; `RealProbes` does the network work.
pub trait Probes {
    /// Connect and close (no handshake), bound to `iface` when given.
    fn tcp(&self, addr: SocketAddr, iface: Option<u32>) -> impl Future<Output = Result<(), Token>>;
    fn https(&self, url: &str) -> impl Future<Output = HttpsProbe>;
}

/// Token for a failure the classifier does not recognize.
const UNKNOWN: Token = "unknown";
/// Diagnose-only: IP_BOUND_IF could not be set (the interface vanished).
const BIND_FAILED: Token = "bind_failed";
const MIDEA_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

pub struct RealProbes;

impl Probes for RealProbes {
    async fn tcp(&self, addr: SocketAddr, iface: Option<u32>) -> Result<(), Token> {
        if let Some(i) = iface {
            // The driver silently falls back to unbound; diagnose must not report a fake "bound".
            net::check_bind(addr, i).map_err(|_| BIND_FAILED)?;
        }
        match tokio::time::timeout(MIDEA_PROBE_TIMEOUT, net::connect_tcp(addr, iface)).await {
            Ok(Ok(_stream)) => Ok(()), // dropped here: the unit's single connection is freed
            Ok(Err(e)) => Err(net::classify_io_error(&e).unwrap_or(UNKNOWN)),
            Err(_) => Err(net::CONNECT_TIMEOUT),
        }
    }

    async fn https(&self, url: &str) -> HttpsProbe {
        let issuer = |r: &reqwest::Response| {
            r.extensions()
                .get::<reqwest::tls::TlsInfo>()
                .and_then(|i| i.peer_certificate())
                .and_then(net::issuer_common_name)
        };
        let client = net::client_builder().tls_info(true).build();
        let Ok(client) = client else {
            return HttpsProbe {
                result: Err(UNKNOWN),
                tls: Tls::NotReached,
            };
        };
        match client.get(url).send().await {
            Ok(r) => HttpsProbe {
                tls: Tls::Trusted { issuer: issuer(&r) },
                result: Ok(r.status().as_u16()),
            },
            Err(e) => {
                let token = net::classify_http_error(&e).unwrap_or(UNKNOWN);
                let tls = if token == net::TLS_UNTRUSTED {
                    // Diagnostics only: fetch the root page again without verification just to
                    // read who issued the certificate. No credentials are ever sent here.
                    let insecure = net::client_builder()
                        .tls_info(true)
                        .tls_danger_accept_invalid_certs(true)
                        .build();
                    let issuer = match insecure {
                        Ok(c) => c.get(url).send().await.ok().and_then(|r| issuer(&r)),
                        Err(_) => None,
                    };
                    Tls::Untrusted { issuer }
                } else {
                    Tls::NotReached
                };
                HttpsProbe {
                    result: Err(token),
                    tls,
                }
            }
        }
    }
}

pub struct Report {
    pub text: String,
    pub ok: bool,
}

impl Report {
    pub fn exit_code(&self) -> i32 {
        if self.ok {
            0
        } else {
            1
        }
    }
}

fn kind_label(i: &Iface) -> &'static str {
    if net::is_tunnel_or_virtual(i) {
        "tunnel/virtual"
    } else {
        "physical"
    }
}

fn outcome(r: &Result<(), Token>) -> String {
    match r {
        Ok(()) => "ok".into(),
        Err(t) => format!("failed ({t})"),
    }
}

pub async fn run_with<P: Probes>(cfg: &Config, env: &Env, probes: &P) -> Report {
    let mut o = String::new();
    let mut verdicts = Vec::new();
    let w = &mut o;
    let _ = writeln!(w, "ac-bar diagnose (plain-text log, not localized)");
    let _ = writeln!(w);
    let _ = writeln!(w, "Interfaces (IPv4):");
    for i in env.ifaces.iter().filter(|i| i.addr.is_ipv4() && i.up) {
        let cidr = format!("{}/{}", i.addr, i.prefix_len);
        let _ = writeln!(w, "  {:<10} {cidr:<20} {}", i.name, kind_label(i));
    }
    let default = env
        .default_iface
        .as_deref()
        .and_then(|n| env.ifaces.iter().find(|i| i.name == n));
    let _ = match default {
        Some(i) if net::is_tunnel_or_virtual(i) => writeln!(
            w,
            "Default route: {} (tunnel: a full-tunnel VPN is likely carrying all traffic)",
            i.name
        ),
        Some(i) => writeln!(
            w,
            "Default route: {} (physical: VPN, if any, is split-tunnel)",
            i.name
        ),
        None => writeln!(w, "Default route: unknown"),
    };
    let p = &env.proxy;
    let none = || "none".to_string();
    let _ = writeln!(
        w,
        "System proxy: HTTPS {}, HTTP {}, PAC/auto-discovery {}, env {}",
        p.https.clone().unwrap_or_else(none),
        p.http.clone().unwrap_or_else(none),
        if p.pac {
            "ON (not evaluated by ac-bar: it connects directly unless a fixed proxy is set)"
        } else {
            "off"
        },
        p.env.clone().unwrap_or_else(none),
    );
    let _ = writeln!(
        w,
        "Note: tools run from Terminal are exempt from macOS Local Network privacy. If the LAN probes \
         pass here but the app fails, allow ac-bar in System Settings > Privacy & Security > Local Network."
    );

    if cfg.acs.is_empty() {
        let _ = writeln!(w);
        let _ = writeln!(w, "No air conditioners are configured.");
        return Report { text: o, ok: true };
    }

    let mut tuya: Option<HttpsProbe> = None;
    for ac in &cfg.acs {
        let _ = writeln!(w);
        let verdict: Result<(), Token> = match &ac.kind {
            Kind::Midea { host, .. } => match host.parse::<IpAddr>() {
                Err(_) => {
                    let _ = writeln!(w, "[{}] Midea: host is not an IP address", ac.name);
                    Err("setup_needed")
                }
                Ok(ip) => {
                    let addr = SocketAddr::new(ip, crate::drivers::midea::PORT);
                    let _ = writeln!(
                        w,
                        "[{}] Midea {addr} (TCP connect and close, no handshake; each probe briefly \
                         uses the unit's single connection)",
                        ac.name
                    );
                    match net::interface_for(ip, &env.ifaces) {
                        Some(i) => {
                            let bound = probes.tcp(addr, Some(i.index)).await;
                            let _ = writeln!(
                                w,
                                "  bound to {} (what the app does): {}",
                                i.name,
                                outcome(&bound)
                            );
                            let plain = probes.tcp(addr, None).await;
                            let _ = writeln!(
                                w,
                                "  via default route (comparison): {}",
                                outcome(&plain)
                            );
                            bound
                        }
                        None => {
                            let r = probes.tcp(addr, None).await;
                            let _ = writeln!(
                                w,
                                "  no physical interface owns this subnet; via default route: {}",
                                outcome(&r)
                            );
                            r
                        }
                    }
                }
            },
            Kind::TuyaIr { .. } => {
                if tuya.is_none() {
                    tuya = Some(probes.https(&cfg.tuya.base_url).await);
                }
                let t = tuya.as_ref().expect("probed above");
                let _ = writeln!(w, "[{}] Tuya IR via {}", ac.name, cfg.tuya.base_url);
                let issuer = |i: &Option<String>| i.clone().unwrap_or_else(|| "unknown".into());
                let tls = match &t.tls {
                    Tls::Trusted { issuer: i } => {
                        format!("certificate chain trusted (issuer CN: {})", issuer(i))
                    }
                    Tls::Untrusted { issuer: i } => format!(
                        "certificate chain NOT trusted (issuer CN: {}); likely TLS inspection",
                        issuer(i)
                    ),
                    Tls::NotReached => "TLS not reached".into(),
                };
                let via = match p.https.as_ref().or(p.env.as_ref()) {
                    Some(hp) => format!("via proxy {hp}"),
                    None => "direct".into(),
                };
                let status = match t.result {
                    Ok(s) => format!("HTTP {s}"),
                    Err(tok) => format!("failed ({tok})"),
                };
                let _ = writeln!(w, "  {status}; {tls}; {via}");
                // Any HTTP status means the cloud was reached; auth is not checked here.
                t.result.map(|_| ())
            }
        };
        verdicts.push((ac.name.clone(), verdict));
    }

    let _ = writeln!(w);
    for (name, v) in &verdicts {
        let _ = writeln!(w, "VERDICT {name}: {}", v.err().unwrap_or("ok"));
    }
    let ok = verdicts.iter().all(|(_, v)| v.is_ok());
    Report { text: o, ok }
}

/// Blocking entry for the CLI.
pub fn run(cfg: &Config) -> Report {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    rt.block_on(run_with(cfg, &Env::gather(), &RealProbes))
}

/// `ac-bar diagnose`: prints the report, returns the exit code.
pub fn main() -> i32 {
    let loaded = Config::default_path().and_then(|p| Config::load(&p));
    let cfg = match loaded {
        Ok(c) => c,
        Err(e) if e.is_not_found() => Config::default(),
        Err(e) => {
            println!("ac-bar diagnose: could not load the config ({e})");
            return 1;
        }
    };
    let r = run(&cfg);
    print!("{}", r.text);
    r.exit_code()
}
