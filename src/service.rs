//! State orchestration: concurrent snapshot, command routing, per-AC temperature debounce.
use crate::config::{AcConfig, Config, Kind};
use crate::drivers::midea::MideaDriver;
use crate::drivers::tuya_ir::{TuyaCreds, TuyaIrDriver};
use crate::drivers::Driver;
use crate::model::{AcState, Command, ErrorCode, ErrorInfo};
use crate::secrets;
use crate::store::StateStore;
use futures_util::future::{join_all, BoxFuture};
use serde::ser::{SerializeMap, Serializer};
use serde::Serialize;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEBOUNCE: Duration = Duration::from_millis(400);
// ponytail: fixed Tuya data center; make it a config field if the account is not on the US DC.
const TUYA_BASE_URL: &str = "https://openapi.tuyaus.com";

/// Object-safe seam over `Driver` so tests can inject fakes.
pub trait AcBackend: Send + Sync {
    fn get(&self) -> BoxFuture<'_, Result<AcState, ErrorInfo>>;
    fn send(&self, cmd: Command) -> BoxFuture<'_, Result<AcState, ErrorInfo>>;
}

impl AcBackend for Driver {
    fn get(&self) -> BoxFuture<'_, Result<AcState, ErrorInfo>> {
        Box::pin(Driver::get(self))
    }
    fn send(&self, cmd: Command) -> BoxFuture<'_, Result<AcState, ErrorInfo>> {
        Box::pin(Driver::send(self, cmd))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KindTag {
    Midea,
    TuyaIr,
}

/// `state` serializes as `{"ok": {...}}` or `{"err": {...}}` (serde's default `Result`
/// shape is capitalized `Ok`/`Err`, so it is spelled out here).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AcView {
    pub id: String,
    pub name: String,
    pub kind: KindTag,
    #[serde(serialize_with = "ser_state")]
    pub state: Result<AcState, ErrorInfo>,
}

fn ser_state<S: Serializer>(r: &Result<AcState, ErrorInfo>, s: S) -> Result<S::Ok, S::Error> {
    let mut m = s.serialize_map(Some(1))?;
    match r {
        Ok(v) => m.serialize_entry("ok", v)?,
        Err(e) => m.serialize_entry("err", e)?,
    }
    m.end()
}

type BackendResult = Result<Arc<dyn AcBackend>, ErrorInfo>;

#[derive(Default)]
struct Slot {
    /// Bumped on every SetTemp; only the call holding the latest value sends.
    generation: u64,
    /// Last known state (snapshot, send result, or optimistic).
    last: Option<AcState>,
}

struct Entry {
    cfg: AcConfig,
    /// `Err` = this AC could not be built (e.g. missing secret); it reports that in the snapshot.
    backend: BackendResult,
    slot: Mutex<Slot>,
}

pub struct Service {
    entries: Vec<Entry>,
    debounce: Duration,
}

fn setup_needed(detail: &str) -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::SetupNeeded,
        detail: Some(detail.into()),
    }
}

impl Service {
    pub fn new(cfg: Config, drivers: HashMap<String, Driver>) -> Self {
        let backends = drivers
            .into_iter()
            .map(|(k, d)| (k, Arc::new(d) as Arc<dyn AcBackend>))
            .collect();
        Self::with_backends(cfg, backends)
    }

    /// An AC in `cfg` without a backend reports `SetupNeeded` in the snapshot.
    pub fn with_backends(cfg: Config, mut backends: HashMap<String, Arc<dyn AcBackend>>) -> Self {
        let results = cfg
            .acs
            .into_iter()
            .map(|ac| {
                let b = backends
                    .remove(&ac.id)
                    .ok_or_else(|| setup_needed("no_driver"));
                (ac, b)
            })
            .collect();
        Self::from_results(results)
    }

    fn from_results(results: Vec<(AcConfig, BackendResult)>) -> Self {
        Self {
            entries: results
                .into_iter()
                .map(|(cfg, backend)| Entry {
                    cfg,
                    backend,
                    slot: Mutex::new(Slot::default()),
                })
                .collect(),
            debounce: DEBOUNCE,
        }
    }

    /// Injectable debounce window (tests run with paused tokio time).
    pub fn with_debounce(mut self, window: Duration) -> Self {
        self.debounce = window;
        self
    }

    /// Builds real drivers from config + Keychain. Secrets are read per AC kind: a missing
    /// secret makes only that AC `SetupNeeded` (shown in its snapshot row), never the service.
    /// Only a corrupt `state.json` fails the whole build.
    pub fn from_config(cfg: &Config) -> Result<Service, ErrorInfo> {
        let store = Arc::new(StateStore::load(&StateStore::default_path())?);
        let results = cfg
            .acs
            .iter()
            .map(|ac| (ac.clone(), build_backend(ac, &store)))
            .collect();
        Ok(Self::from_results(results))
    }

    pub async fn snapshot(&self) -> Vec<AcView> {
        join_all(self.entries.iter().map(|e| async move {
            let state = match &e.backend {
                Ok(b) => b.get().await,
                Err(err) => Err(err.clone()),
            };
            if let Ok(s) = &state {
                e.slot.lock().unwrap().last = Some(s.clone());
            }
            AcView {
                id: e.cfg.id.clone(),
                name: e.cfg.name.clone(),
                kind: match e.cfg.kind {
                    Kind::Midea { .. } => KindTag::Midea,
                    Kind::TuyaIr { .. } => KindTag::TuyaIr,
                },
                state,
            }
        }))
        .await
    }

    /// Only `SetTemp` is debounced: a superseded call returns the optimistic state without
    /// sending; the last call in the window sends once and returns the driver's result.
    pub async fn command(&self, ac_id: &str, cmd: Command) -> Result<AcState, ErrorInfo> {
        let e = self
            .entries
            .iter()
            .find(|e| e.cfg.id == ac_id)
            // No dedicated code for this; `Remote` + `unknown_ac` detail.
            .ok_or_else(|| ErrorInfo {
                code: ErrorCode::Remote,
                detail: Some("unknown_ac".into()),
            })?;
        let backend = e.backend.as_ref().map_err(Clone::clone)?;
        let result = if matches!(cmd, Command::SetTemp(_)) {
            let cached = e.slot.lock().unwrap().last.clone();
            let base = match cached {
                Some(s) => s,
                None => backend.get().await?,
            };
            let optimistic = base.apply(&cmd);
            let mine = {
                let mut slot = e.slot.lock().unwrap();
                slot.generation += 1;
                slot.last = Some(optimistic.clone());
                slot.generation
            };
            tokio::time::sleep(self.debounce).await;
            if e.slot.lock().unwrap().generation != mine {
                return Ok(optimistic);
            }
            backend.send(cmd).await
        } else {
            backend.send(cmd).await
        };
        if let Ok(s) = &result {
            e.slot.lock().unwrap().last = Some(s.clone());
        }
        result
    }
}

fn build_backend(ac: &AcConfig, store: &Arc<StateStore>) -> BackendResult {
    let driver = match &ac.kind {
        Kind::TuyaIr { hub_id, remote_id } => {
            let creds = TuyaCreds {
                access_id: secrets::get(secrets::TUYA_ACCESS_ID)?,
                access_secret: secrets::get(secrets::TUYA_SECRET)?,
                base_url: TUYA_BASE_URL.into(),
            };
            Driver::TuyaIr(TuyaIrDriver::new(
                creds,
                hub_id.clone(),
                remote_id.clone(),
                store.clone(),
            ))
        }
        Kind::Midea { host, device_id } => {
            let token = hex_secret::<64>(secrets::MIDEA_TOKEN)?;
            let key = hex_secret::<32>(secrets::MIDEA_KEY)?;
            let host: IpAddr = host.parse().map_err(|_| setup_needed("bad_host"))?;
            Driver::Midea(MideaDriver::new(host, *device_id, token, key))
        }
    };
    Ok(Arc::new(driver))
}

/// Keychain holds the msmart-ng token/key as hex; wrong length counts as not set up.
fn hex_secret<const N: usize>(name: &str) -> Result<[u8; N], ErrorInfo> {
    let bytes =
        hex::decode(secrets::get(name)?.trim()).map_err(|_| setup_needed("bad_secret_format"))?;
    bytes
        .try_into()
        .map_err(|_| setup_needed("bad_secret_format"))
}
