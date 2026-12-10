use ac_bar::login_item::{
    self, bundle_check, error_for_code, settle, status_from_raw, FakeLoginItem, LoginItem,
    LoginItemStatus,
};
use ac_bar::model::ErrorCode;
use std::path::Path;

#[test]
fn login_item_status_maps_all_smapp_states() {
    // SMAppServiceStatus raw values (ServiceManagement/SMAppService.h).
    assert_eq!(status_from_raw(0), LoginItemStatus::NotRegistered);
    assert_eq!(status_from_raw(1), LoginItemStatus::Enabled);
    assert_eq!(status_from_raw(2), LoginItemStatus::RequiresApproval);
    assert_eq!(status_from_raw(3), LoginItemStatus::NotFound);
    // A value from a future SDK is never mistaken for "enabled".
    assert_eq!(status_from_raw(4), LoginItemStatus::NotFound);
    assert_eq!(status_from_raw(-1), LoginItemStatus::NotFound);
    // Wire names the UI switches on.
    let wire = |s| serde_json::to_value(s).unwrap();
    assert_eq!(wire(LoginItemStatus::Enabled), "enabled");
    assert_eq!(wire(LoginItemStatus::NotRegistered), "not_registered");
    assert_eq!(wire(LoginItemStatus::RequiresApproval), "requires_approval");
    assert_eq!(wire(LoginItemStatus::NotFound), "not_found");
}

#[test]
fn login_item_set_failure_returns_typed_error_with_locale_key() {
    // kSMError* codes (ServiceManagement/SMErrors.h) and EPERM.
    let detail = |code| error_for_code(code).detail.unwrap();
    assert_eq!(detail(3), "login_item_signature");
    assert_eq!(detail(1), "login_item_denied");
    assert_eq!(detail(4), "login_item_denied");
    assert_eq!(detail(11), "login_item_denied");
    assert_eq!(detail(6), "login_item_not_found");
    assert_eq!(detail(8), "login_item_not_found");
    assert_eq!(detail(2), "login_item_failed");
    assert_eq!(detail(9999), "login_item_failed");
    assert_eq!(error_for_code(2).code, ErrorCode::Io);

    // A failed register whose read-back is not enabled is an error...
    let e = settle(true, Err(11), LoginItemStatus::NotRegistered).unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("login_item_denied"));
    // ...but "already registered" / "not registered" races settle on the state read back.
    assert_eq!(
        settle(true, Err(12), LoginItemStatus::Enabled),
        Ok(LoginItemStatus::Enabled)
    );
    assert_eq!(
        settle(true, Err(1), LoginItemStatus::RequiresApproval),
        Ok(LoginItemStatus::RequiresApproval)
    );
    assert_eq!(
        settle(false, Err(6), LoginItemStatus::NotRegistered),
        Ok(LoginItemStatus::NotRegistered)
    );
    assert_eq!(
        settle(false, Ok(()), LoginItemStatus::NotRegistered),
        Ok(LoginItemStatus::NotRegistered)
    );

    // Every token has a message in every locale.
    for tag in ["en", "pt-BR"] {
        let path = format!("{}/locales/{tag}.json", env!("CARGO_MANIFEST_DIR"));
        let dict: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        for token in login_item::DETAIL_TOKENS {
            let key = format!("error.detail.{token}");
            assert!(dict.get(&key).is_some(), "{tag}: missing {key}");
        }
    }
}

#[test]
fn login_item_requires_an_installed_app_bundle() {
    let ok = Path::new("/Applications/ac-bar.app/Contents/MacOS/ac-bar");
    assert_eq!(bundle_check(ok), Ok(()));
    let home = Path::new("/Users/me/Applications/ac-bar.app/Contents/MacOS/ac-bar");
    assert_eq!(bundle_check(home), Ok(()));
    let token = |p: &str| bundle_check(Path::new(p)).unwrap_err().detail.unwrap();
    // `cargo run`: no bundle at all.
    assert_eq!(
        token("/src/ac-bar/target/debug/ac-bar"),
        "login_item_not_bundled"
    );
    assert_eq!(token("/x/ac-bar.app/ac-bar"), "login_item_not_bundled");
    assert_eq!(token("/x/Contents/MacOS/ac-bar"), "login_item_not_bundled");
    // Opened straight from the disk image, or translocated by Gatekeeper: move it first.
    assert_eq!(
        token("/Volumes/ac-bar 0.1.0/ac-bar.app/Contents/MacOS/ac-bar"),
        "login_item_not_installed"
    );
    assert_eq!(
        token("/private/var/folders/xy/T/AppTranslocation/1234/d/ac-bar.app/Contents/MacOS/ac-bar"),
        "login_item_not_installed"
    );
}

#[test]
fn settings_reads_real_login_item_state_each_open() {
    let fake = FakeLoginItem::new(LoginItemStatus::Enabled);
    let first = login_item::reply(&fake);
    assert_eq!(first["status"], "enabled");
    // The user turns it off in System Settings > General > Login Items between two opens.
    fake.set_external(LoginItemStatus::NotRegistered);
    assert_eq!(login_item::reply(&fake)["status"], "not_registered");
    fake.set_external(LoginItemStatus::RequiresApproval);
    assert_eq!(login_item::reply(&fake)["status"], "requires_approval");
    assert_eq!(fake.status_calls(), 3, "every open asks the system again");
}

#[test]
fn set_reply_carries_status_and_typed_error() {
    let fake = FakeLoginItem::new(LoginItemStatus::NotRegistered);
    let r = login_item::set_reply(&fake, true);
    assert_eq!(r["status"], "enabled");
    assert!(r["err"].is_null());
    assert_eq!(fake.status(), LoginItemStatus::Enabled);

    fake.fail_next(11);
    let r = login_item::set_reply(&fake, false);
    assert_eq!(r["err"]["detail"], "login_item_denied");
    // The status is read back after a failure too: the switch shows the truth.
    assert_eq!(r["status"], "enabled");

    let unbundled = FakeLoginItem::unavailable("login_item_not_bundled");
    let r = login_item::reply(&unbundled);
    assert_eq!(r["status"], "not_found");
    assert_eq!(r["err"]["detail"], "login_item_not_bundled");
    let r = login_item::set_reply(&unbundled, true);
    assert_eq!(r["err"]["detail"], "login_item_not_bundled");
}
