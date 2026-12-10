//! Launch at login through `SMAppService.mainApp` (macOS 13+), behind the [`LoginItem`] seam.
//!
//! The system is the only source of truth: the user can turn the item off in System Settings >
//! General > Login Items at any time, so the state is read again every time Settings opens and
//! never cached. Every call may talk to `backgroundtaskmanagementd` over XPC: run them off the
//! main thread. Tests and `--demo` use [`FakeLoginItem`]; nothing in this crate's tests ever
//! registers a real login item.
use crate::model::{ErrorCode, ErrorInfo};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginItemStatus {
    Enabled,
    NotRegistered,
    /// Registered, but the user must allow it in System Settings > Login Items.
    RequiresApproval,
    /// The framework cannot find the app (or the app is not a usable bundle).
    NotFound,
}

pub trait LoginItem: Send + Sync {
    /// Asks the system now (never a cached value).
    fn status(&self) -> LoginItemStatus;
    /// Registers (`true`) or unregisters the app; returns the status read back afterwards.
    fn set(&self, enabled: bool) -> Result<LoginItemStatus, ErrorInfo>;
    /// Opens System Settings > General > Login Items.
    fn open_settings(&self);
    /// `Err` when login items cannot work for this copy of the app (not in a bundle, run
    /// from the disk image). Checked before any system call.
    fn check(&self) -> Result<(), ErrorInfo> {
        Ok(())
    }
}

pub const NOT_BUNDLED: &str = "login_item_not_bundled";
pub const NOT_INSTALLED: &str = "login_item_not_installed";
pub const DENIED: &str = "login_item_denied";
pub const SIGNATURE: &str = "login_item_signature";
pub const NOT_FOUND: &str = "login_item_not_found";
pub const FAILED: &str = "login_item_failed";
/// Every detail token this module emits; each has an `error.detail.<token>` locale key.
pub const DETAIL_TOKENS: &[&str] = &[
    NOT_BUNDLED,
    NOT_INSTALLED,
    DENIED,
    SIGNATURE,
    NOT_FOUND,
    FAILED,
];

fn err(detail: &str) -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::Io,
        detail: Some(detail.into()),
    }
}

/// `SMAppServiceStatus` raw value -> status. Unknown values (a future SDK) are `NotFound`, never
/// mistaken for enabled.
pub fn status_from_raw(raw: isize) -> LoginItemStatus {
    match raw {
        0 => LoginItemStatus::NotRegistered,
        1 => LoginItemStatus::Enabled,
        2 => LoginItemStatus::RequiresApproval,
        _ => LoginItemStatus::NotFound,
    }
}

/// `NSError.code` from register/unregister -> typed error. Only the code is used, never
/// `localizedDescription` (prose, and localized by the system).
pub fn error_for_code(code: isize) -> ErrorInfo {
    // kSMError* from ServiceManagement/SMErrors.h; 1 = EPERM (the user turned it off).
    err(match code {
        3 => SIGNATURE,
        1 | 4 | 11 => DENIED,
        6 | 8 => NOT_FOUND,
        _ => FAILED,
    })
}

/// Outcome of a register/unregister call given the status read back right after it. A call that
/// failed only because the state was already the wanted one (already registered, not
/// registered) is a success.
pub fn settle(
    enabled: bool,
    call: Result<(), isize>,
    after: LoginItemStatus,
) -> Result<LoginItemStatus, ErrorInfo> {
    let reached = if enabled {
        matches!(
            after,
            LoginItemStatus::Enabled | LoginItemStatus::RequiresApproval
        )
    } else {
        after == LoginItemStatus::NotRegistered
    };
    match call {
        Ok(()) => Ok(after),
        Err(_) if reached => Ok(after),
        Err(code) => Err(error_for_code(code)),
    }
}

/// The executable must be `<name>.app/Contents/MacOS/<exe>` (not `cargo run`), and not run
/// from a mounted disk image or a Gatekeeper translocation (the login item would point at a
/// copy that goes away).
pub fn bundle_check(exe: &Path) -> Result<(), ErrorInfo> {
    let macos = exe.parent();
    let contents = macos.and_then(Path::parent);
    let app = contents.and_then(Path::parent);
    let bundled = macos
        .and_then(Path::file_name)
        .is_some_and(|n| n == "MacOS")
        && contents
            .and_then(Path::file_name)
            .is_some_and(|n| n == "Contents")
        && app.and_then(Path::extension).is_some_and(|e| e == "app");
    if !bundled {
        return Err(err(NOT_BUNDLED));
    }
    let s = exe.to_string_lossy();
    if s.starts_with("/Volumes/") || s.contains("/AppTranslocation/") {
        return Err(err(NOT_INSTALLED));
    }
    Ok(())
}

/// `onLoginItem` payload for Settings: `{status, err}`, read from the system on every call.
pub fn reply(item: &dyn LoginItem) -> Value {
    match item.check() {
        Ok(()) => json!({ "status": item.status(), "err": null }),
        Err(e) => json!({ "status": LoginItemStatus::NotFound, "err": e }),
    }
}

/// `onLoginItem` payload after a change: the status read back, plus the error if it failed.
pub fn set_reply(item: &dyn LoginItem, enabled: bool) -> Value {
    if let Err(e) = item.check() {
        return json!({ "status": LoginItemStatus::NotFound, "err": e });
    }
    match item.set(enabled) {
        Ok(s) => json!({ "status": s, "err": null }),
        Err(e) => json!({ "status": item.status(), "err": e }),
    }
}

/// In-memory login item for tests and `--demo`.
pub struct FakeLoginItem {
    state: Mutex<FakeState>,
}

struct FakeState {
    status: LoginItemStatus,
    unavailable: Option<&'static str>,
    fail_next: Option<isize>,
    status_calls: usize,
    opened: usize,
}

impl FakeLoginItem {
    pub fn new(status: LoginItemStatus) -> Self {
        Self {
            state: Mutex::new(FakeState {
                status,
                unavailable: None,
                fail_next: None,
                status_calls: 0,
                opened: 0,
            }),
        }
    }

    /// A copy of the app where login items cannot work (`check` fails with `token`).
    pub fn unavailable(token: &'static str) -> Self {
        let f = Self::new(LoginItemStatus::NotFound);
        f.state.lock().unwrap().unavailable = Some(token);
        f
    }

    /// The user changed it in System Settings.
    pub fn set_external(&self, status: LoginItemStatus) {
        self.state.lock().unwrap().status = status;
    }

    /// The next `set` fails with this `NSError` code and changes nothing.
    pub fn fail_next(&self, code: isize) {
        self.state.lock().unwrap().fail_next = Some(code);
    }

    pub fn status_calls(&self) -> usize {
        self.state.lock().unwrap().status_calls
    }

    pub fn opened(&self) -> usize {
        self.state.lock().unwrap().opened
    }
}

impl LoginItem for FakeLoginItem {
    fn status(&self) -> LoginItemStatus {
        let mut s = self.state.lock().unwrap();
        s.status_calls += 1;
        s.status
    }

    fn set(&self, enabled: bool) -> Result<LoginItemStatus, ErrorInfo> {
        let mut s = self.state.lock().unwrap();
        let call = match s.fail_next.take() {
            Some(code) => Err(code),
            None => {
                s.status = if enabled {
                    LoginItemStatus::Enabled
                } else {
                    LoginItemStatus::NotRegistered
                };
                Ok(())
            }
        };
        settle(enabled, call, s.status)
    }

    fn open_settings(&self) {
        self.state.lock().unwrap().opened += 1;
    }

    fn check(&self) -> Result<(), ErrorInfo> {
        match self.state.lock().unwrap().unavailable {
            Some(token) => Err(err(token)),
            None => Ok(()),
        }
    }
}

/// The real `SMAppService.mainAppService`.
#[cfg(target_os = "macos")]
pub struct SystemLoginItem {
    exe: std::path::PathBuf,
}

#[cfg(target_os = "macos")]
impl SystemLoginItem {
    pub fn new() -> Self {
        Self {
            exe: std::env::current_exe().unwrap_or_default(),
        }
    }
}

#[cfg(target_os = "macos")]
impl Default for SystemLoginItem {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "macos")]
impl LoginItem for SystemLoginItem {
    fn status(&self) -> LoginItemStatus {
        use objc2_service_management::SMAppService;
        // SAFETY: class method and property getter without arguments; no thread requirement.
        let raw = unsafe { SMAppService::mainAppService().status() };
        status_from_raw(raw.0)
    }

    fn set(&self, enabled: bool) -> Result<LoginItemStatus, ErrorInfo> {
        use objc2_service_management::SMAppService;
        // SAFETY: plain method calls on the shared main-app service; errors come back as NSError.
        let svc = unsafe { SMAppService::mainAppService() };
        let call = unsafe {
            if enabled {
                svc.registerAndReturnError()
            } else {
                svc.unregisterAndReturnError()
            }
        };
        let call = call.map_err(|e| e.code());
        // SAFETY: as above.
        let after = status_from_raw(unsafe { svc.status() }.0);
        settle(enabled, call, after)
    }

    fn open_settings(&self) {
        // SAFETY: class method without arguments.
        unsafe { objc2_service_management::SMAppService::openSystemSettingsLoginItems() }
    }

    fn check(&self) -> Result<(), ErrorInfo> {
        bundle_check(&self.exe)
    }
}
