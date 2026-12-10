//! JS <-> Rust bridge: parsing of messages posted by the UI and safe building of the
//! `window.acbar.*` calls evaluated in the webview.
use crate::model::{Command, ErrorCode, ErrorInfo};
use serde::Deserialize;
use serde_json::Value;

/// Longer messages are dropped unparsed; the largest legit one is well under 200 bytes.
pub const MAX_MESSAGE_LEN: usize = 4096;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcMsg {
    GetState,
    Command { ac: String, cmd: Command },
    OpenSettings,
    Hide,
    /// Natural content height of the popover, in CSS pixels.
    Resize { height: f64 },
}

fn bad(detail: &str) -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::Io,
        detail: Some(detail.into()),
    }
}

pub fn parse(raw: &str) -> Result<IpcMsg, ErrorInfo> {
    if raw.len() > MAX_MESSAGE_LEN {
        return Err(bad("ipc_too_large"));
    }
    serde_json::from_str(raw).map_err(|_| bad("ipc_bad_message"))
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
