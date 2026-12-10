//! JS <-> Rust bridge: parsing of messages posted by the UI and safe building of the
//! `window.acbar.*` calls evaluated in the webview.
use crate::model::{Command, ErrorCode, ErrorInfo};
use crate::setup::{HubsRequest, RemotesRequest, SaveRequest};
use serde::Deserialize;
use serde_json::Value;

/// Longer messages are dropped; the largest legit one is well under 200 bytes.
pub const MAX_MESSAGE_LEN: usize = 4096;
/// Hard cap, checked before parsing. Only setup forms (names, ids, pasted secrets) may be
/// larger than [`MAX_MESSAGE_LEN`]; a full one is about 1.5 KB.
pub const MAX_SETUP_MESSAGE_LEN: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcMsg {
    GetState,
    Command {
        ac: String,
        cmd: Command,
    },
    Hide,
    /// Natural content height of the popover, in CSS pixels.
    Resize {
        height: f64,
    },
    /// Setup screen opened: reply `onSetup` (non-secret config + per-secret set/unset/unknown).
    SetupGet,
    /// Setup screen left: stop re-sending `onSetup` after service builds.
    SetupClose,
    /// Reply `onRemotes`.
    SetupLoadRemotes(RemotesRequest),
    /// Reply `onSetupResult`; on success the service is rebuilt and `onState` follows.
    SetupSave(SaveRequest),
    /// Settings / onboarding: reply `onLoginItem({status, err})`, read from the system now.
    LoginItemGet,
    /// Reply `onLoginItem({status, err})` with the status read back after the change.
    LoginItemSet(LoginItemSet),
    /// Opens System Settings > General > Login Items (no reply).
    LoginItemOpenSettings,
    /// Reply `onOnboarding({done})`.
    OnboardingGet,
    /// Welcome finished or skipped: persist it (no reply).
    OnboardingComplete,
    /// Reply `onProbe({ok: "reachable"|"asked"} | {err})`.
    LocalNetworkProbe,
    /// Setup "Find my air conditioner": reply `onDiscovered({ok: [unit]} | {err})`. One scan at a
    /// time; a second request while one runs is ignored.
    DiscoverMidea(NoPayload),
    /// Setup "Find my hubs": reply `onHubs({ok: [hub]} | {err})`. Carries the typed Tuya
    /// credentials once (blank: use the Keychain); they are never sent back.
    TuyaListHubs(HubsRequest),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginItemSet {
    pub enabled: bool,
}

/// A message that carries nothing: any field besides `type` is rejected (a unit variant would
/// silently accept them).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoPayload {}

impl IpcMsg {
    /// Kind only, for logs: never the payload (setup messages carry secrets).
    pub fn kind(&self) -> &'static str {
        match self {
            IpcMsg::GetState => "get_state",
            IpcMsg::Command { .. } => "command",
            IpcMsg::Hide => "hide",
            IpcMsg::Resize { .. } => "resize",
            IpcMsg::SetupGet => "setup_get",
            IpcMsg::SetupClose => "setup_close",
            IpcMsg::SetupLoadRemotes(_) => "setup_load_remotes",
            IpcMsg::SetupSave(_) => "setup_save",
            IpcMsg::LoginItemGet => "login_item_get",
            IpcMsg::LoginItemSet(_) => "login_item_set",
            IpcMsg::LoginItemOpenSettings => "login_item_open_settings",
            IpcMsg::OnboardingGet => "onboarding_get",
            IpcMsg::OnboardingComplete => "onboarding_complete",
            IpcMsg::LocalNetworkProbe => "local_network_probe",
            IpcMsg::DiscoverMidea(_) => "discover_midea",
            IpcMsg::TuyaListHubs(_) => "tuya_list_hubs",
        }
    }
}

fn bad(detail: &str) -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::Io,
        detail: Some(detail.into()),
    }
}

pub fn parse(raw: &str) -> Result<IpcMsg, ErrorInfo> {
    if raw.len() > MAX_SETUP_MESSAGE_LEN {
        return Err(bad("ipc_too_large"));
    }
    let msg: IpcMsg = serde_json::from_str(raw).map_err(|_| bad("ipc_bad_message"))?;
    let setup_form = matches!(msg, IpcMsg::SetupSave(_) | IpcMsg::SetupLoadRemotes(_));
    if raw.len() > MAX_MESSAGE_LEN && !setup_form {
        return Err(bad("ipc_too_large"));
    }
    Ok(msg)
}

/// `window.acbar&&window.acbar.<func>(<args>);` with every argument emitted by serde_json.
/// U+2028/U+2029 are valid in JSON strings but were line terminators in older JS, so they
/// are escaped too. `func` is always a constant from this crate, never input.
pub fn js_call(func: &str, args: &[Value]) -> String {
    let args = args
        .iter()
        .map(|a| {
            serde_json::to_string(a)
                .unwrap_or_else(|_| "null".into())
                .replace('\u{2028}', "\\u2028")
                .replace('\u{2029}', "\\u2029")
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("window.acbar&&window.acbar.{func}({args});")
}
