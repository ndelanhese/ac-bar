//! Secrets live only in the macOS Keychain (via keyring-core). Never logged, never in `ErrorInfo.detail`.
use crate::model::{ErrorCode, ErrorInfo};
use keyring_core::{Entry, Error};
use std::collections::HashMap;
use std::sync::Once;

pub const SERVICE: &str = "ac-bar";
pub const MIDEA_TOKEN: &str = "midea_token";
pub const MIDEA_KEY: &str = "midea_key";
pub const TUYA_ACCESS_ID: &str = "tuya_access_id";
pub const TUYA_SECRET: &str = "tuya_secret";
pub const ALL: [&str; 4] = [MIDEA_TOKEN, MIDEA_KEY, TUYA_ACCESS_ID, TUYA_SECRET];

/// Installs the platform store once, unless the app/test already set a default store.
fn ensure_store() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        if keyring_core::get_default_store().is_some() {
            return;
        }
        #[cfg(target_os = "macos")]
        if let Ok(store) = apple_native_keyring_store::keychain::Store::new() {
            keyring_core::set_default_store(store);
        }
        // Elsewhere / on failure: no default store -> `NoDefaultStore` -> SetupNeeded.
    });
}

/// Missing entry and denied/unavailable store both mean the user must (re)do setup.
/// Only the error kind goes into `detail`; the secret never appears in it.
fn map_err(e: Error) -> ErrorInfo {
    let kind = match e {
        Error::NoEntry => "no_entry",
        Error::NoStorageAccess(_) => "no_storage_access",
        Error::NoDefaultStore => "no_default_store",
        Error::PlatformFailure(_) => "platform_failure",
        _ => "keychain_error",
    };
    ErrorInfo {
        code: ErrorCode::SetupNeeded,
        detail: Some(kind.into()),
    }
}

fn entry(name: &str) -> Result<Entry, ErrorInfo> {
    ensure_store();
    Entry::new(SERVICE, name).map_err(map_err)
}

/// Single attempt, no retry: a denied Keychain surfaces as `SetupNeeded` once.
pub fn get(name: &str) -> Result<String, ErrorInfo> {
    entry(name)?.get_password().map_err(map_err)
}

pub fn set(name: &str, value: &str) -> Result<(), ErrorInfo> {
    entry(name)?.set_password(value).map_err(map_err)
}

/// `Ok(false)` when the item is simply not there; a denied/unavailable Keychain is an error.
/// The value read is dropped at once.
pub fn exists(name: &str) -> Result<bool, ErrorInfo> {
    match entry(name)?.get_password() {
        Ok(_) => Ok(true),
        Err(Error::NoEntry) => Ok(false),
        Err(e) => Err(map_err(e)),
    }
}

/// All secrets read in one pass, so a service build asks the Keychain at most once per item
/// and stops at the first denial (RF 5: one prompt, never a loop). Items after a failure are
/// not attempted and report that same failure (their state is unknown, not "missing"). No `Debug`: it holds secret values.
pub struct Snapshot(HashMap<&'static str, Result<String, ErrorInfo>>);

impl Snapshot {
    pub fn read() -> Self {
        let mut map = HashMap::new();
        let mut failure: Option<ErrorInfo> = None;
        for name in ALL {
            let r = match &failure {
                Some(e) => Err(e.clone()),
                None => get(name),
            };
            if let Err(e) = &r {
                if e.detail.as_deref() != Some("no_entry") {
                    failure = Some(e.clone());
                }
            }
            map.insert(name, r);
        }
        Snapshot(map)
    }

    /// Empty snapshot: every secret reports `no_entry` (demo mode, tests).
    pub fn empty() -> Self {
        Snapshot(HashMap::new())
    }

    pub fn get(&self, name: &str) -> Result<String, ErrorInfo> {
        self.0
            .get(name)
            .cloned()
            .unwrap_or_else(|| Err(map_err(Error::NoEntry)))
    }

    /// `Some(true)`: stored. `Some(false)`: read, and really not there. `None`: not known
    /// (the Keychain failed on it or on an earlier item, or it was never read).
    pub fn stored(&self, name: &str) -> Option<bool> {
        match self.0.get(name)? {
            Ok(_) => Some(true),
            Err(e) if e.detail.as_deref() == Some("no_entry") => Some(false),
            Err(_) => None,
        }
    }

    /// The Keychain failure (denied/unavailable) that stopped the pass, if any.
    pub fn error(&self) -> Option<ErrorInfo> {
        ALL.iter()
            .filter_map(|n| self.0.get(n)?.as_ref().err())
            .find(|e| e.detail.as_deref() != Some("no_entry"))
            .cloned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HexIssue {
    NotHex,
    Length,
}

/// Decodes trimmed hex of exactly `bytes` bytes. The issue never carries the input (hex's
/// own errors quote the offending character).
pub fn decode_hex(value: &str, bytes: usize) -> Result<Vec<u8>, HexIssue> {
    let v = value.trim();
    if !v.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(HexIssue::NotHex);
    }
    if v.len() != bytes * 2 {
        return Err(HexIssue::Length);
    }
    hex::decode(v).map_err(|_| HexIssue::NotHex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denied_and_platform_errors_map_to_setup_needed_with_kind_only() {
        let denied = map_err(Error::NoStorageAccess("secret-value".into()));
        assert_eq!(denied.code, ErrorCode::SetupNeeded);
        assert_eq!(denied.detail.as_deref(), Some("no_storage_access"));
        assert_eq!(map_err(Error::NoEntry).detail.as_deref(), Some("no_entry"));
    }
}
