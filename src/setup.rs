//! Guided setup: validates what the setup screen sends, writes secrets to the Keychain and
//! everything else to `config.toml`. Secrets travel JS -> Rust once and are never sent back,
//! logged or written to the config. Errors are `ErrorInfo` with a fixed detail token (the UI
//! maps it to `error.detail.<token>`); no token ever contains user input.
//!
//! Every function here may touch the Keychain (and so block on an access prompt): call them
//! off the main thread.
use crate::config::{is_valid_tuya_id, AcConfig, Config, Kind, TuyaSettings, TUYA_REGIONS};
use crate::drivers::tuya_ir::{self, TuyaCreds};
use crate::model::{ErrorCode, ErrorInfo};
use crate::secrets::{self, HexIssue};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::IpAddr;
use std::path::Path;

/// Every `detail` token this module emits for `Invalid`, plus the Keychain ones from
/// `secrets`. Each has an `error.detail.<token>` locale key (tests/i18n.rs).
pub const DETAIL_TOKENS: &[&str] = &[
    "region_invalid",
    "name_missing",
    "name_too_long",
    "host_invalid",
    "device_id_invalid",
    "token_missing",
    "token_not_hex",
    "token_length",
    "key_missing",
    "key_not_hex",
    "key_length",
    "access_id_missing",
    "access_id_invalid",
    "access_secret_missing",
    "access_secret_invalid",
    "hub_id_invalid",
    "remote_id_invalid",
    "remote_duplicate",
    "config_invalid",
    "demo_mode",
    "config_io",
    "config_no_home",
    "no_entry",
    "no_storage_access",
    "no_default_store",
    "platform_failure",
    "keychain_error",
];

pub const MAX_NAME_CHARS: usize = 64;
const MAX_CRED_LEN: usize = 256;
/// Midea V3 token and key sizes in bytes (stored as hex: 128 and 64 characters).
pub const TOKEN_BYTES: usize = 64;
pub const KEY_BYTES: usize = 32;

/// A secret typed by the user. `Debug` never prints it.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

impl From<&str> for Secret {
    fn from(s: &str) -> Self {
        Secret(s.into())
    }
}

impl Secret {
    /// Trimmed value, or `None` when blank (blank = keep the one in the Keychain).
    fn value(&self) -> Option<&str> {
        Some(self.0.trim()).filter(|s| !s.is_empty())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretsIn {
    #[serde(default)]
    pub midea_token: Option<Secret>,
    #[serde(default)]
    pub midea_key: Option<Secret>,
    #[serde(default)]
    pub tuya_access_id: Option<Secret>,
    #[serde(default)]
    pub tuya_secret: Option<Secret>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MideaIn {
    pub name: String,
    pub host: String,
    /// A string: Midea ids can exceed JavaScript's safe integer range.
    pub device_id: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TuyaIn {
    pub name: String,
    /// Per AC: each virtual remote lives under its own IR hub (there may be two blasters).
    pub hub_id: String,
    pub remote_id: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveRequest {
    pub tuya_base_url: String,
    #[serde(default)]
    pub midea: Option<MideaIn>,
    #[serde(default)]
    pub tuya: Vec<TuyaIn>,
    #[serde(default)]
    pub secrets: SecretsIn,
    /// Use the token and key that "Get token and key" left in the host's pending slot
    /// ([`use_cloud_keys`]); the UI never holds them.
    #[serde(default)]
    pub midea_cloud_keys: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemotesRequest {
    pub base_url: String,
    pub hub_ids: Vec<String>,
    /// Blank or absent: use the ones already in the Keychain.
    #[serde(default)]
    pub access_id: Option<Secret>,
    #[serde(default)]
    pub access_secret: Option<Secret>,
}

/// "Find my hubs": the Tuya region and, when typed, the credentials (else the Keychain ones).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HubsRequest {
    /// Echoed in the reply (stale replies are dropped by the UI).
    pub id: u32,
    pub base_url: String,
    #[serde(default)]
    pub access_id: Option<Secret>,
    #[serde(default)]
    pub access_secret: Option<Secret>,
}

/// What the setup screen may know about one Keychain item; never its value.
/// `Unknown`: the Keychain failed on it (or on an earlier item) or was not read yet; a blank
/// field then means "keep what is stored" and the host decides on Save.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretState {
    Set,
    Unset,
    #[default]
    Unknown,
}

/// Per-secret state for the setup screen. Defaults to all `Unknown` (no Keychain pass yet).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct SecretStatus {
    pub midea_token: SecretState,
    pub midea_key: SecretState,
    pub tuya_access_id: SecretState,
    pub tuya_secret: SecretState,
}

impl SecretStatus {
    pub fn all(state: SecretState) -> Self {
        SecretStatus {
            midea_token: state,
            midea_key: state,
            tuya_access_id: state,
            tuya_secret: state,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RemoteOut {
    pub hub_id: String,
    pub id: String,
    pub name: String,
}

fn invalid(detail: &str) -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::Invalid,
        detail: Some(detail.into()),
    }
}

fn io_error(detail: &str) -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::Io,
        detail: Some(detail.into()),
    }
}

/// One pass over the four secrets (see [`secrets::Snapshot::read`]): their states plus the
/// first Keychain failure, if any.
pub fn secret_status() -> (SecretStatus, Option<ErrorInfo>) {
    let snap = secrets::Snapshot::read();
    (status_of(&snap), snap.error())
}

pub fn status_of(snap: &secrets::Snapshot) -> SecretStatus {
    let state = |name| match snap.stored(name) {
        Some(true) => SecretState::Set,
        Some(false) => SecretState::Unset,
        None => SecretState::Unknown,
    };
    SecretStatus {
        midea_token: state(secrets::MIDEA_TOKEN),
        midea_key: state(secrets::MIDEA_KEY),
        tuya_access_id: state(secrets::TUYA_ACCESS_ID),
        tuya_secret: state(secrets::TUYA_SECRET),
    }
}

/// Endpoint must be an official data center, or the one already in the user's config file.
fn check_base_url(url: &str, current: Option<&str>) -> Result<String, ErrorInfo> {
    let url = url.trim();
    if TUYA_REGIONS.iter().any(|(_, u)| *u == url) || current == Some(url) {
        Ok(url.into())
    } else {
        Err(invalid("region_invalid"))
    }
}

/// Tuya ids go into URL paths: plain ASCII alphanumerics, `_` and `-` only.
fn check_id(id: &str, token: &str) -> Result<String, ErrorInfo> {
    let id = id.trim();
    is_valid_tuya_id(id)
        .then(|| id.to_string())
        .ok_or_else(|| invalid(token))
}

fn check_name(name: &str) -> Result<String, ErrorInfo> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid("name_missing"));
    }
    if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(invalid("name_too_long"));
    }
    Ok(name.into())
}

/// Hex of exactly `bytes` bytes, returned lower-case. Tokens only name the field and issue.
fn check_hex(value: &str, bytes: usize, field: &str) -> Result<String, ErrorInfo> {
    match secrets::decode_hex(value, bytes) {
        Ok(_) => Ok(value.trim().to_ascii_lowercase()),
        Err(HexIssue::NotHex) => Err(invalid(&format!("{field}_not_hex"))),
        Err(HexIssue::Length) => Err(invalid(&format!("{field}_length"))),
    }
}

fn check_cred(value: &str, field: &str) -> Result<String, ErrorInfo> {
    let ok = value.len() <= MAX_CRED_LEN && !value.chars().any(char::is_whitespace);
    ok.then(|| value.to_string())
        .ok_or_else(|| invalid(&format!("{field}_invalid")))
}

/// A typed secret is validated; a blank one keeps the stored value. One existence check: a
/// denied/unavailable Keychain is `SetupNeeded` (no retry), a missing item `<field>_missing`.
/// A blank value is never written.
fn resolve_secret(
    typed: &Option<Secret>,
    name: &'static str,
    field: &str,
    check: impl Fn(&str) -> Result<String, ErrorInfo>,
) -> Result<Option<(&'static str, String)>, ErrorInfo> {
    match typed.as_ref().and_then(Secret::value) {
        Some(v) => Ok(Some((name, check(v)?))),
        None if secrets::exists(name)? => Ok(None),
        None => Err(invalid(&format!("{field}_missing"))),
    }
}

/// Validates the whole request, then writes the Keychain, then the config (atomically).
/// Nothing is written unless everything validates; a Keychain failure stops at once and
/// leaves the config file untouched. Existing AC ids are kept so `state.json` still matches.
pub fn save(path: &Path, req: SaveRequest) -> Result<Config, ErrorInfo> {
    let existing = Config::load(path).ok();
    let current_url = existing.as_ref().map(|c| c.tuya.base_url.as_str());
    let base_url = check_base_url(&req.tuya_base_url, current_url)?;
    let old_id = |pred: &dyn Fn(&Kind) -> bool| {
        existing
            .as_ref()
            .and_then(|c| c.acs.iter().find(|a| pred(&a.kind)).map(|a| a.id.clone()))
    };

    let mut acs = vec![];
    let mut writes = vec![];
    if let Some(m) = &req.midea {
        let name = check_name(&m.name)?;
        let host: IpAddr = m.host.trim().parse().map_err(|_| invalid("host_invalid"))?;
        let device_id: u64 = m
            .device_id
            .trim()
            .parse()
            .ok()
            .filter(|&d| d > 0)
            .ok_or_else(|| invalid("device_id_invalid"))?;
        let token = |v: &str| check_hex(v, TOKEN_BYTES, "token");
        let key = |v: &str| check_hex(v, KEY_BYTES, "key");
        writes.extend(resolve_secret(
            &req.secrets.midea_token,
            secrets::MIDEA_TOKEN,
            "token",
            token,
        )?);
        writes.extend(resolve_secret(
            &req.secrets.midea_key,
            secrets::MIDEA_KEY,
            "key",
            key,
        )?);
        acs.push(AcConfig {
            id: old_id(&|k| matches!(k, Kind::Midea { .. })).unwrap_or_else(|| "midea".into()),
            name,
            kind: Kind::Midea {
                host: host.to_string(),
                device_id,
            },
        });
    }
    let mut remotes = HashSet::new();
    for t in &req.tuya {
        let name = check_name(&t.name)?;
        let hub_id = check_id(&t.hub_id, "hub_id_invalid")?;
        let remote_id = check_id(&t.remote_id, "remote_id_invalid")?;
        if !remotes.insert(remote_id.clone()) {
            return Err(invalid("remote_duplicate"));
        }
        let same = |k: &Kind| matches!(k, Kind::TuyaIr { remote_id: r, .. } if *r == remote_id);
        acs.push(AcConfig {
            id: old_id(&same).unwrap_or_else(|| format!("ir_{remote_id}")),
            name,
            kind: Kind::TuyaIr { hub_id, remote_id },
        });
    }
    if !req.tuya.is_empty() {
        let id = |v: &str| check_cred(v, "access_id");
        let secret = |v: &str| check_cred(v, "access_secret");
        writes.extend(resolve_secret(
            &req.secrets.tuya_access_id,
            secrets::TUYA_ACCESS_ID,
            "access_id",
            id,
        )?);
        writes.extend(resolve_secret(
            &req.secrets.tuya_secret,
            secrets::TUYA_SECRET,
            "access_secret",
            secret,
        )?);
    }
    let cfg = Config {
        tuya: TuyaSettings { base_url },
        acs,
    };
    cfg.validate().map_err(|_| invalid("config_invalid"))?;

    for (name, value) in &writes {
        secrets::set(name, value)?;
    }
    cfg.save(path).map_err(|e| io_error(&e.to_string()))?;
    Ok(cfg)
}

/// Validates the request and resolves the Tuya credentials (typed, else Keychain).
/// Blocking (Keychain): run off the main thread, then call [`list_remotes`].
pub fn remote_creds(
    req: &RemotesRequest,
    current_url: Option<&str>,
) -> Result<(TuyaCreds, Vec<String>), ErrorInfo> {
    let base_url = check_base_url(&req.base_url, current_url)?;
    let mut hubs: Vec<String> = vec![];
    for h in &req.hub_ids {
        let h = check_id(h, "hub_id_invalid")?;
        if !hubs.contains(&h) {
            hubs.push(h);
        }
    }
    if hubs.is_empty() || hubs.len() > 4 {
        return Err(invalid("hub_id_invalid"));
    }
    let creds = tuya_creds(base_url, &req.access_id, &req.access_secret)?;
    Ok((creds, hubs))
}

/// Validates the region and resolves the Tuya credentials for "Find my hubs".
/// Blocking (Keychain): run off the main thread, then call `tuya_ir::list_hubs`.
pub fn hub_creds(req: &HubsRequest, current_url: Option<&str>) -> Result<TuyaCreds, ErrorInfo> {
    let base_url = check_base_url(&req.base_url, current_url)?;
    tuya_creds(base_url, &req.access_id, &req.access_secret)
}

/// Typed credentials are validated; blank ones come from the Keychain.
fn tuya_creds(
    base_url: String,
    access_id: &Option<Secret>,
    access_secret: &Option<Secret>,
) -> Result<TuyaCreds, ErrorInfo> {
    let pick = |typed: &Option<Secret>, name: &str, field: &str| -> Result<String, ErrorInfo> {
        match typed.as_ref().and_then(Secret::value) {
            Some(v) => check_cred(v, field),
            None => secrets::get(name).map_err(|e| match e.detail.as_deref() {
                Some("no_entry") => invalid(&format!("{field}_missing")),
                _ => e,
            }),
        }
    };
    Ok(TuyaCreds {
        access_id: pick(access_id, secrets::TUYA_ACCESS_ID, "access_id")?,
        access_secret: pick(access_secret, secrets::TUYA_SECRET, "access_secret")?,
        base_url,
    })
}

/// Lists the virtual remotes of every hub, each tagged with its hub.
pub async fn list_remotes(creds: &TuyaCreds, hubs: &[String]) -> Result<Vec<RemoteOut>, ErrorInfo> {
    let mut out = vec![];
    for hub in hubs {
        for r in tuya_ir::list_remotes(creds, hub).await? {
            out.push(RemoteOut {
                hub_id: hub.clone(),
                id: r.id,
                name: r.name,
            });
        }
    }
    Ok(out)
}

/// Payload of `onSetup`: the non-secret config, each secret's state (set/unset/unknown), the region
/// choices, and the problems to show on the setup screen (codes only).
pub fn view(
    cfg: &Config,
    config_error: Option<&str>,
    secrets: SecretStatus,
    keychain_error: Option<&ErrorInfo>,
    demo: bool,
) -> serde_json::Value {
    use serde_json::json;
    let midea = cfg.acs.iter().find_map(|a| match &a.kind {
        Kind::Midea { host, device_id } => Some(json!({
            "name": a.name, "host": host, "device_id": device_id.to_string(),
        })),
        _ => None,
    });
    let tuya: Vec<_> = cfg
        .acs
        .iter()
        .filter_map(|a| match &a.kind {
            Kind::TuyaIr { hub_id, remote_id } => Some(json!({
                "name": a.name, "hub_id": hub_id, "remote_id": remote_id,
            })),
            _ => None,
        })
        .collect();
    let regions: Vec<_> = TUYA_REGIONS
        .iter()
        .map(|(id, url)| json!({ "id": id, "url": url }))
        .collect();
    json!({
        "config": { "tuya_base_url": cfg.tuya.base_url, "midea": midea, "tuya": tuya },
        "secrets": secrets,
        "regions": regions,
        "config_error": config_error,
        "keychain_error": keychain_error,
        "demo": demo,
    })
}

/// Save with "Get token and key": copies the pending keys (bound to this Midea device id, still
/// fresh) into the request as if typed, so [`save`] validates and writes them like the manual
/// path. Nothing waiting is `midea_cloud_expired`; the flag next to typed secrets is refused.
/// The slot itself is cleared by the caller once the save succeeded.
pub fn use_cloud_keys(
    req: &mut SaveRequest,
    pending: &crate::midea_cloud::Pending,
    now: std::time::Instant,
) -> Result<(), ErrorInfo> {
    if !req.midea_cloud_keys {
        return Ok(());
    }
    let typed = |s: &Option<Secret>| s.as_ref().and_then(Secret::value).is_some();
    if typed(&req.secrets.midea_token) || typed(&req.secrets.midea_key) {
        return Err(invalid("config_invalid"));
    }
    let keys = req
        .midea
        .as_ref()
        .and_then(|m| m.device_id.trim().parse().ok())
        .and_then(|id| pending.get(id, now))
        .ok_or_else(|| invalid(crate::midea_cloud::EXPIRED))?;
    req.secrets.midea_token = Some(Secret::from(keys.token()));
    req.secrets.midea_key = Some(Secret::from(keys.key()));
    Ok(())
}
