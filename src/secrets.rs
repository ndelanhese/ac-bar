//! Secrets live only in the macOS Keychain (via keyring-core). Never logged, never in `ErrorInfo.detail`.
use crate::model::{ErrorCode, ErrorInfo};
use keyring_core::{Entry, Error};
use std::sync::Once;

pub const SERVICE: &str = "ac-bar";
pub const MIDEA_TOKEN: &str = "midea_token";
pub const MIDEA_KEY: &str = "midea_key";
pub const TUYA_ACCESS_ID: &str = "tuya_access_id";
pub const TUYA_SECRET: &str = "tuya_secret";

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
