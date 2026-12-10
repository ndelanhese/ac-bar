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
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEBOUNCE: Duration = Duration::from_millis(400);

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
    /// Last known state (snapshot or send result), always with `pending_temp` overlaid.
    last: Option<AcState>,
    /// Temp of a SetTemp still inside its window or in flight; overrides `temp_c` of every
    /// state cached or returned for this AC so a stale device read never reverts it.
    pending_temp: Option<u8>,
    /// What the UI was last told for this AC: the last snapshot result (`Ok` or `Err`), or the
    /// last successful command result. A failed command leaves it alone (the UI rolls back to
    /// it). Read by `cached_views`, with `pending_temp` overlaid on read.
    view: Option<Result<AcState, ErrorInfo>>,
}

impl Slot {
    fn overlay(&self, s: AcState) -> AcState {
        match self.pending_temp {
            Some(t) => s.apply(&Command::SetTemp(t)),
            None => s,
        }
    }
}

/// State shared with the detached send task. No std lock is ever held across an await.
#[derive(Default)]
struct Shared {
    slot: Mutex<Slot>,
    /// Held around every `backend.send` and `backend.get` of this AC: I/O on one AC never
    /// overlaps and results apply in order. Never held across the debounce sleep.
    send_lock: tokio::sync::Mutex<()>,
}

struct Entry {
    cfg: AcConfig,
    /// `Err` = this AC could not be built (e.g. missing secret); it reports that in the snapshot.
    backend: BackendResult,
    shared: Arc<Shared>,
}

impl Entry {
    fn view(&self, state: Result<AcState, ErrorInfo>) -> AcView {
        AcView {
            id: self.cfg.id.clone(),
            name: self.cfg.name.clone(),
            kind: match self.cfg.kind {
                Kind::Midea { .. } => KindTag::Midea,
                Kind::TuyaIr { .. } => KindTag::TuyaIr,
            },
            state,
        }
    }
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

/// The per-AC I/O lock of one configured AC, for work outside `Service` that talks to the unit
/// (the "Get token and key" handshake check): it then never overlaps the AC's own get/send.
pub struct AcLock(Arc<Shared>);

impl AcLock {
    pub async fn lock(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.0.send_lock.lock().await
    }
}

impl Service {
    /// The lock of the configured Midea AC with this device id, if any (a unit not saved yet
    /// has no slot, and nothing else talks to it).
    pub fn midea_lock(&self, device_id: u64) -> Option<AcLock> {
        self.entries
            .iter()
            .find(|e| matches!(e.cfg.kind, Kind::Midea { device_id: d, .. } if d == device_id))
            .map(|e| AcLock(e.shared.clone()))
    }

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
                    shared: Arc::default(),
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
    /// Only an unreadable `state.json` fails the whole build (a corrupt one is quarantined).
    pub fn from_config(cfg: &Config) -> Result<Service, ErrorInfo> {
        Self::from_config_with(cfg, &secrets::Snapshot::read())
    }

    /// Same, with secrets already read (one Keychain pass shared with the setup screen).
    pub fn from_config_with(cfg: &Config, keys: &secrets::Snapshot) -> Result<Service, ErrorInfo> {
        Self::from_parts(cfg, keys, &StateStore::default_path(), None)
    }

    /// Same, with an explicit `state.json` path and, for tests, a fixed HTTP client for the
    /// Tuya drivers (`None`: a fresh system-proxy client per request).
    pub fn from_parts(
        cfg: &Config,
        keys: &secrets::Snapshot,
        state_path: &Path,
        http: Option<reqwest::Client>,
    ) -> Result<Service, ErrorInfo> {
        let store = Arc::new(StateStore::load(state_path)?);
        let results = cfg
            .acs
            .iter()
            .map(|ac| {
                (
                    ac.clone(),
                    build_backend(ac, &cfg.tuya.base_url, keys, &store, http.as_ref()),
                )
            })
            .collect();
        Ok(Self::from_results(results))
    }

    pub async fn snapshot(&self) -> Vec<AcView> {
        join_all(self.entries.iter().map(|e| async move {
            let state = match &e.backend {
                // send_lock: a get never overlaps a send on the same AC (Midea allows one
                // local connection); other ACs are independent.
                Ok(b) => {
                    let _guard = e.shared.send_lock.lock().await;
                    b.get().await
                }
                Err(err) => Err(err.clone()),
            };
            let state = state.map(|s| {
                let mut slot = e.shared.slot.lock().unwrap();
                let s = slot.overlay(s);
                slot.last = Some(s.clone());
                s
            });
            if e.backend.is_ok() {
                e.shared.slot.lock().unwrap().view = Some(state.clone());
            }
            e.view(state)
        }))
        .await
    }

    /// Every AC with the same error (a snapshot task that failed as a whole).
    pub fn failed_views(&self, err: &ErrorInfo) -> Vec<AcView> {
        self.entries
            .iter()
            .map(|e| e.view(Err(err.clone())))
            .collect()
    }

    /// Every AC's last known view, with no I/O (after a command: no extra Midea session).
    /// `None` when some AC has never been read: the caller takes a live `snapshot` instead.
    pub fn cached_views(&self) -> Option<Vec<AcView>> {
        self.entries
            .iter()
            .map(|e| {
                let state = match &e.backend {
                    Err(err) => Err(err.clone()),
                    Ok(_) => {
                        let slot = e.shared.slot.lock().unwrap();
                        slot.view.clone()?.map(|s| slot.overlay(s))
                    }
                };
                Some(e.view(state))
            })
            .collect()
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
        let backend = e.backend.as_ref().map_err(Clone::clone)?.clone();
        let shared = e.shared.clone();
        if !matches!(cmd, Command::SetTemp(_)) {
            let _guard = shared.send_lock.lock().await;
            let result = backend.send(cmd).await?;
            let mut slot = shared.slot.lock().unwrap();
            let result = slot.overlay(result);
            slot.last = Some(result.clone());
            slot.view = Some(Ok(result.clone()));
            return Ok(result);
        }
        let cached = shared.slot.lock().unwrap().last.clone();
        let base = match cached {
            Some(s) => s,
            // Lock only for the get; it is released before the debounce sleep below.
            None => {
                let _guard = shared.send_lock.lock().await;
                backend.get().await?
            }
        };
        let optimistic = base.apply(&cmd);
        let mine = {
            let mut slot = shared.slot.lock().unwrap();
            slot.generation += 1;
            slot.pending_temp = Some(optimistic.temp_c);
            slot.last = Some(optimistic.clone());
            slot.generation
        };
        let window = self.debounce;
        // Detached: dropping the caller must not cancel a command earlier callers already got Ok for.
        let task = tokio::spawn(async move {
            tokio::time::sleep(window).await;
            let superseded = || shared.slot.lock().unwrap().generation != mine;
            if superseded() {
                return Ok(optimistic.clone());
            }
            let _guard = shared.send_lock.lock().await;
            if superseded() {
                return Ok(optimistic);
            }
            let result = backend.send(cmd).await;
            let mut slot = shared.slot.lock().unwrap();
            let own = slot.generation == mine;
            if own {
                slot.pending_temp = None;
            }
            match result {
                Ok(s) => {
                    let s = slot.overlay(s);
                    slot.last = Some(s.clone());
                    slot.view = Some(Ok(s.clone()));
                    Ok(s)
                }
                Err(err) => {
                    // Superseded callers already returned Ok(optimistic): known limitation,
                    // the UI is corrected by the next snapshot. Never cache the optimistic state.
                    slot.last = None;
                    Err(err)
                }
            }
        });
        task.await.unwrap_or_else(|_| {
            Err(ErrorInfo {
                code: ErrorCode::Io,
                detail: Some("send_task_failed".into()),
            })
        })
    }
}

/// Runs `fut` as its own task: a panic inside it becomes `Io` + `task_failed` instead of a reply
/// that never comes (the host waits for one before it takes the next snapshot).
pub async fn guarded<T: Send + 'static>(
    fut: impl std::future::Future<Output = T> + Send + 'static,
) -> Result<T, ErrorInfo> {
    tokio::spawn(fut).await.map_err(|_| ErrorInfo {
        code: ErrorCode::Io,
        detail: Some("task_failed".into()),
    })
}

fn build_backend(
    ac: &AcConfig,
    tuya_base_url: &str,
    keys: &secrets::Snapshot,
    store: &Arc<StateStore>,
    http: Option<&reqwest::Client>,
) -> BackendResult {
    let driver = match &ac.kind {
        Kind::TuyaIr { hub_id, remote_id } => {
            let creds = TuyaCreds {
                access_id: keys.get(secrets::TUYA_ACCESS_ID)?,
                access_secret: keys.get(secrets::TUYA_SECRET)?,
                base_url: tuya_base_url.into(),
            };
            let d = TuyaIrDriver::new(creds, hub_id.clone(), remote_id.clone(), store.clone());
            Driver::TuyaIr(match http {
                Some(c) => d.with_http_client(c.clone()),
                None => d,
            })
        }
        Kind::Midea { host, device_id } => {
            let token = hex_secret::<64>(keys, secrets::MIDEA_TOKEN)?;
            let key = hex_secret::<32>(keys, secrets::MIDEA_KEY)?;
            let host: IpAddr = host.parse().map_err(|_| setup_needed("bad_host"))?;
            Driver::Midea(MideaDriver::new(host, *device_id, token, key))
        }
    };
    Ok(Arc::new(driver))
}

/// Keychain holds the msmart-ng token/key as hex; wrong length counts as not set up.
fn hex_secret<const N: usize>(keys: &secrets::Snapshot, name: &str) -> Result<[u8; N], ErrorInfo> {
    secrets::decode_hex(&keys.get(name)?, N)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| setup_needed("bad_secret_format"))
}
