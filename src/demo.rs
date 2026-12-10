//! `ac-bar --demo`: in-memory fake ACs so the popover can be exercised without hardware or
//! config. One Midea-style live AC, two Tuya-IR-style "last sent" ACs; the "Garage" one
//! rejects every command so the error states can be seen.
use crate::config::{AcConfig, Config, Kind};
use crate::model::{AcState, Command, ErrorCode, ErrorInfo, FanSpeed, Mode, Source};
use crate::service::{AcBackend, Service};
use futures_util::future::BoxFuture;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const LATENCY: Duration = Duration::from_millis(350);

struct FakeAc {
    state: Mutex<AcState>,
    fails: bool,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl AcBackend for FakeAc {
    fn get(&self) -> BoxFuture<'_, Result<AcState, ErrorInfo>> {
        Box::pin(async move {
            tokio::time::sleep(LATENCY).await;
            Ok(self.state.lock().unwrap().clone())
        })
    }

    fn send(&self, cmd: Command) -> BoxFuture<'_, Result<AcState, ErrorInfo>> {
        Box::pin(async move {
            tokio::time::sleep(LATENCY).await;
            if self.fails {
                return Err(ErrorInfo {
                    code: ErrorCode::Remote,
                    detail: Some("demo_failure".into()),
                });
            }
            let mut s = self.state.lock().unwrap();
            *s = s.apply(&cmd);
            if let Source::LastSent { at_unix } = &mut s.source {
                *at_unix = now_unix();
            }
            Ok(s.clone())
        })
    }
}

/// The demo's config (also shown, read-only, on the setup screen in demo mode).
pub fn config() -> Config {
    let tuya = |id: &str, name: &str| AcConfig {
        id: id.into(),
        name: name.into(),
        kind: Kind::TuyaIr {
            hub_id: "demo-hub".into(),
            remote_id: format!("demo-{id}"),
        },
    };
    Config {
        acs: vec![
            AcConfig {
                id: "living".into(),
                name: "Living room".into(),
                kind: Kind::Midea {
                    host: "192.0.2.10".into(),
                    device_id: 1,
                },
            },
            tuya("bedroom", "Bedroom"),
            tuya("garage", "Garage (always fails)"),
        ],
        ..Default::default()
    }
}

/// Remotes "found" by the demo's Load remotes (never touches the network).
pub fn remotes() -> Vec<crate::setup::RemoteOut> {
    let r = |id: &str, name: &str| crate::setup::RemoteOut {
        hub_id: "demo-hub".into(),
        id: id.into(),
        name: name.into(),
    };
    vec![
        r("demo-bedroom", "Philco AC"),
        r("demo-garage", "Samsung AC"),
        r("demo-tv", "TV"),
    ]
}

/// Units "found" by the demo's Find (never touches the network): the configured one and a new one.
pub fn discovered() -> Vec<crate::discovery::MideaFound> {
    let unit = |host: [u8; 4], device_id| crate::discovery::MideaFound {
        host: std::net::IpAddr::from(host),
        port: 6444,
        device_id,
        sn: None,
        name: None,
        device_type: Some(0xAC),
        version: 3,
    };
    vec![
        unit([192, 0, 2, 10], 1),
        unit([192, 0, 2, 11], 151_732_605_164_864),
    ]
}

/// Hubs "found" by the demo's Find my hubs.
pub fn hubs() -> Vec<crate::drivers::tuya_ir::HubInfo> {
    vec![crate::drivers::tuya_ir::HubInfo {
        id: "demo-hub".into(),
        name: "IR hub".into(),
        online: true,
    }]
}

pub fn service() -> Service {
    let cfg = config();
    let ac = |state: AcState, fails: bool| -> Arc<dyn AcBackend> {
        Arc::new(FakeAc {
            state: Mutex::new(state),
            fails,
        })
    };
    let backends = HashMap::from([
        (
            "living".to_string(),
            ac(
                AcState {
                    power: true,
                    temp_c: 23,
                    mode: Mode::Cool,
                    fan: FanSpeed::Auto,
                    source: Source::Live,
                },
                false,
            ),
        ),
        (
            "bedroom".to_string(),
            ac(
                AcState {
                    power: false,
                    temp_c: 22,
                    mode: Mode::Cool,
                    fan: FanSpeed::Low,
                    source: Source::LastSent {
                        at_unix: now_unix() - 600,
                    },
                },
                false,
            ),
        ),
        ("garage".to_string(), ac(AcState::default_off(), true)),
    ]);
    Service::with_backends(cfg, backends)
}
