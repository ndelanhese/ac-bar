//! Setup save/validation. Uses the keyring-core mock store (never the real Keychain). The
//! default store is process-global, so every test installs a fresh mock under one lock.
use ac_bar::config::{Config, Kind};
use ac_bar::model::ErrorCode;
use ac_bar::secrets;
use ac_bar::setup::{self, SaveRequest, SecretState, SecretStatus};
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

static KEYCHAIN: Mutex<()> = Mutex::new(());

fn mock_keychain() -> MutexGuard<'static, ()> {
    let g = KEYCHAIN.lock().unwrap_or_else(|e| e.into_inner());
    keyring_core::set_default_store(keyring_core::mock::Store::new().unwrap());
    g
}

const TOKEN: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
const KEY: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0";
const ACCESS_ID: &str = "accessidSECRETxyz123";
const ACCESS_SECRET: &str = "accesssecretSECRETabc456";

fn request(token: &str) -> SaveRequest {
    let body = serde_json::json!({
        "tuya_base_url": "https://openapi.tuyaeu.com",
        "midea": { "name": "Living room", "host": "192.168.1.50", "device_id": "151732605164864" },
        "tuya": [
            { "name": "Bedroom", "hub_id": "hubA", "remote_id": "remote1" },
            { "name": "Office", "hub_id": "hubB", "remote_id": "remote2" }
        ],
        "secrets": {
            "midea_token": token,
            "midea_key": KEY,
            "tuya_access_id": ACCESS_ID,
            "tuya_secret": ACCESS_SECRET
        }
    });
    serde_json::from_value(body).unwrap()
}

#[test]
fn setup_writes_config_without_secrets() {
    let _k = mock_keychain();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ac-bar/config.toml");
    let cfg = setup::save(&path, request(TOKEN)).unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    for secret in [
        TOKEN,
        KEY,
        ACCESS_ID,
        ACCESS_SECRET,
        "SECRET",
        &TOKEN[..16],
        &KEY[..16],
    ] {
        assert!(
            !text.contains(secret),
            "config.toml contains a secret: {secret}"
        );
    }
    assert!(!text.to_lowercase().contains("token") && !text.to_lowercase().contains("secret"));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // Secrets went to the Keychain (normalized hex), config holds the rest.
    assert_eq!(secrets::get(secrets::MIDEA_TOKEN).unwrap(), TOKEN);
    assert_eq!(secrets::get(secrets::MIDEA_KEY).unwrap(), KEY);
    assert_eq!(secrets::get(secrets::TUYA_ACCESS_ID).unwrap(), ACCESS_ID);
    assert_eq!(secrets::get(secrets::TUYA_SECRET).unwrap(), ACCESS_SECRET);
    assert_eq!(Config::load(&path).unwrap(), cfg);
    assert_eq!(cfg.tuya.base_url, "https://openapi.tuyaeu.com");
    assert_eq!(cfg.acs.len(), 3);
    assert_eq!(
        cfg.acs[0].kind,
        Kind::Midea {
            host: "192.168.1.50".into(),
            device_id: 151732605164864
        }
    );
    assert_eq!(
        cfg.acs[2].kind,
        Kind::TuyaIr {
            hub_id: "hubB".into(),
            remote_id: "remote2".into()
        }
    );
}

#[test]
fn keychain_denied_returns_actionable_error() {
    // [RF 5] Denied Keychain: one typed error with a detail token the UI can translate,
    // no retry (later secrets are not attempted), and no config written.
    let _k = mock_keychain();
    let entry = keyring_core::Entry::new(secrets::SERVICE, secrets::MIDEA_TOKEN).unwrap();
    let mock: &keyring_core::mock::Cred = entry.as_any().downcast_ref().unwrap();
    mock.set_error(keyring_core::Error::NoStorageAccess("denied".into()));

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let err = setup::save(&path, request(TOKEN)).unwrap_err();
    assert_eq!(err.code, ErrorCode::SetupNeeded);
    let detail = err.detail.clone().unwrap();
    assert_eq!(detail, "no_storage_access");
    assert!(!path.exists(), "config written after a Keychain failure");
    assert!(
        secrets::get(secrets::TUYA_ACCESS_ID).is_err(),
        "kept going after a denial"
    );

    for locale in [
        include_str!("../locales/en.json"),
        include_str!("../locales/pt-BR.json"),
    ] {
        let m: BTreeMap<String, String> = serde_json::from_str(locale).unwrap();
        assert!(
            m.contains_key(&format!("error.detail.{detail}")),
            "no locale key for {detail}"
        );
    }
}

#[test]
fn hex_secret_validation_never_echoes_value() {
    let _k = mock_keychain();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let cases = [
        (format!("zz{}", &TOKEN[2..]), "token_not_hex"),
        (TOKEN[..126].to_string(), "token_length"),
        (format!("{TOKEN}00"), "token_length"),
    ];
    for (bad, token) in cases {
        let req = request(&bad);
        let shown = format!("{req:?}");
        assert!(
            !shown.contains(&bad[4..40]),
            "request Debug leaks the secret"
        );
        let err = setup::save(&path, req).unwrap_err();
        assert_eq!(err.code, ErrorCode::Invalid);
        assert_eq!(err.detail.as_deref(), Some(token));
        let all = format!("{err:?} {err}");
        assert!(!all.contains(&bad[4..40]), "error echoes the secret: {all}");
        assert!(!path.exists());
    }
    // Whitespace around a pasted value and upper case are accepted and normalized.
    setup::save(&path, request(&format!("  {}\n", TOKEN.to_uppercase()))).unwrap();
    assert_eq!(secrets::get(secrets::MIDEA_TOKEN).unwrap(), TOKEN);
}

#[test]
fn missing_secrets_fall_back_to_keychain_or_fail_typed() {
    let _k = mock_keychain();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut req = request(TOKEN);
    req.secrets = Default::default();
    // Nothing in the Keychain and nothing typed: the first missing secret is reported.
    let err = setup::save(&path, req).unwrap_err();
    assert_eq!(
        (err.code, err.detail.as_deref()),
        (ErrorCode::Invalid, Some("token_missing"))
    );

    // Saved once, then saved again with blank secret fields: the stored ones are kept.
    setup::save(&path, request(TOKEN)).unwrap();
    let mut req = request(TOKEN);
    req.secrets = Default::default();
    req.tuya[0].name = "Kids".into();
    let cfg = setup::save(&path, req).unwrap();
    assert_eq!(cfg.acs[1].name, "Kids");
    assert_eq!(secrets::get(secrets::MIDEA_TOKEN).unwrap(), TOKEN);
}

#[test]
fn validation_rejects_bad_fields_with_tokens() {
    let _k = mock_keychain();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let check = |edit: &dyn Fn(&mut SaveRequest), want: &str| {
        let mut req = request(TOKEN);
        edit(&mut req);
        let err = setup::save(&path, req).unwrap_err();
        assert_eq!(err.detail.as_deref(), Some(want));
        assert!(!path.exists());
    };
    check(
        &|r| r.tuya_base_url = "https://evil.example.com".into(),
        "region_invalid",
    );
    check(
        &|r| r.midea.as_mut().unwrap().host = "living.local".into(),
        "host_invalid",
    );
    check(
        &|r| r.midea.as_mut().unwrap().device_id = "12a".into(),
        "device_id_invalid",
    );
    check(
        &|r| r.midea.as_mut().unwrap().device_id = "0".into(),
        "device_id_invalid",
    );
    check(
        &|r| r.midea.as_mut().unwrap().name = "   ".into(),
        "name_missing",
    );
    check(&|r| r.tuya[0].name = "x".repeat(65), "name_too_long");
    check(
        &|r| r.tuya[0].hub_id = "../v1.0/devices".into(),
        "hub_id_invalid",
    );
    check(&|r| r.tuya[1].remote_id = "a b".into(), "remote_id_invalid");
    check(
        &|r| r.tuya[1].remote_id = "remote1".into(),
        "remote_duplicate",
    );
    check(&|r| r.secrets.midea_key = Some("abc".into()), "key_length");
}

#[test]
fn partial_setup_and_stable_ids() {
    let _k = mock_keychain();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    // Midea only: Tuya secrets are not required.
    let mut req = request(TOKEN);
    req.tuya.clear();
    req.secrets.tuya_access_id = None;
    req.secrets.tuya_secret = None;
    let cfg = setup::save(&path, req).unwrap();
    assert_eq!(cfg.acs.len(), 1);
    let midea_id = cfg.acs[0].id.clone();

    // Ids of existing ACs survive a re-save (state.json and the UI key on them).
    let cfg = setup::save(&path, request(TOKEN)).unwrap();
    assert_eq!(cfg.acs[0].id, midea_id);
    let again = setup::save(&path, request(TOKEN)).unwrap();
    assert_eq!(cfg, again);
}

fn deny(name: &str) {
    let entry = keyring_core::Entry::new(secrets::SERVICE, name).unwrap();
    let mock: &keyring_core::mock::Cred = entry.as_any().downcast_ref().unwrap();
    mock.set_error(keyring_core::Error::NoStorageAccess("denied".into()));
}

#[test]
fn secret_status_reports_states_only() {
    let _k = mock_keychain();
    secrets::set(secrets::MIDEA_KEY, KEY).unwrap();
    let (status, err) = setup::secret_status();
    assert!(err.is_none());
    assert_eq!(
        status,
        SecretStatus {
            midea_token: SecretState::Unset,
            midea_key: SecretState::Set,
            tuya_access_id: SecretState::Unset,
            tuya_secret: SecretState::Unset,
        }
    );
    let json = serde_json::to_value(status).unwrap();
    assert_eq!(json["midea_key"], "set");
    assert_eq!(json["midea_token"], "unset");
    assert!(!json.to_string().contains(KEY));
}

#[test]
fn secret_status_is_unknown_after_keychain_denial() {
    let _k = mock_keychain();
    // Nothing has been read yet (before the first service build): every item is unknown.
    let none = SecretStatus::default();
    assert!([
        none.midea_token,
        none.midea_key,
        none.tuya_access_id,
        none.tuya_secret
    ]
    .iter()
    .all(|s| *s == SecretState::Unknown));

    // midea_token: really missing; midea_key: denied; the rest are not attempted (one prompt,
    // no loop), so even a stored tuya_secret is unknown, never "unset".
    secrets::set(secrets::TUYA_SECRET, ACCESS_SECRET).unwrap();
    deny(secrets::MIDEA_KEY);
    let (status, err) = setup::secret_status();
    assert_eq!(err.unwrap().detail.as_deref(), Some("no_storage_access"));
    assert_eq!(
        status,
        SecretStatus {
            midea_token: SecretState::Unset,
            midea_key: SecretState::Unknown,
            tuya_access_id: SecretState::Unknown,
            tuya_secret: SecretState::Unknown,
        }
    );
    let v = setup::view(&Config::default(), None, status, None, false);
    assert_eq!(v["secrets"]["midea_key"], "unknown");
    assert_eq!(v["secrets"]["midea_token"], "unset");
}

#[test]
fn blank_secrets_keep_stored_values_on_save() {
    let _k = mock_keychain();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    setup::save(&path, request(TOKEN)).unwrap();

    // What the UI sends after a Keychain denial: blank (or absent) secret fields.
    let mut req = request(TOKEN);
    req.secrets.midea_token = Some("   ".into());
    req.secrets.midea_key = Some("".into());
    req.secrets.tuya_access_id = None;
    req.secrets.tuya_secret = Some("".into());
    req.midea.as_mut().unwrap().name = "Lounge".into();
    let cfg = setup::save(&path, req).unwrap();
    assert_eq!(cfg.acs[0].name, "Lounge");
    assert_eq!(secrets::get(secrets::MIDEA_TOKEN).unwrap(), TOKEN);
    assert_eq!(secrets::get(secrets::MIDEA_KEY).unwrap(), KEY);
    assert_eq!(secrets::get(secrets::TUYA_ACCESS_ID).unwrap(), ACCESS_ID);
    assert_eq!(secrets::get(secrets::TUYA_SECRET).unwrap(), ACCESS_SECRET);
}

#[test]
fn blank_secret_with_denied_keychain_returns_setup_needed() {
    let _k = mock_keychain();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    setup::save(&path, request(TOKEN)).unwrap();
    let before = std::fs::read_to_string(&path).unwrap();

    deny(secrets::MIDEA_TOKEN);
    let mut req = request(TOKEN);
    req.secrets = Default::default();
    req.midea.as_mut().unwrap().name = "Lounge".into();
    let err = setup::save(&path, req).unwrap_err();
    assert_eq!(
        (err.code, err.detail.as_deref()),
        (ErrorCode::SetupNeeded, Some("no_storage_access"))
    );
    // Nothing written: the config is untouched and the stored secret is not overwritten.
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    assert_eq!(secrets::get(secrets::MIDEA_TOKEN).unwrap(), TOKEN);
}

#[test]
fn blank_secret_with_nothing_stored_returns_missing_code() {
    let _k = mock_keychain();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut req = request(TOKEN);
    req.secrets.midea_token = Some("".into());
    let err = setup::save(&path, req).unwrap_err();
    assert_eq!(
        (err.code, err.detail.as_deref()),
        (ErrorCode::Invalid, Some("token_missing"))
    );
    let mut req = request(TOKEN);
    req.secrets.tuya_access_id = Some("  ".into());
    let err = setup::save(&path, req).unwrap_err();
    assert_eq!(
        (err.code, err.detail.as_deref()),
        (ErrorCode::Invalid, Some("access_id_missing"))
    );
    assert!(!path.exists());
}

#[test]
fn setup_view_carries_config_and_states_only() {
    let _k = mock_keychain();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let cfg = setup::save(&path, request(TOKEN)).unwrap();
    let (status, err) = setup::secret_status();
    let v = setup::view(&cfg, None, status, err.as_ref(), false);
    assert_eq!(v["config"]["tuya_base_url"], "https://openapi.tuyaeu.com");
    assert_eq!(v["config"]["midea"]["device_id"], "151732605164864");
    assert_eq!(v["config"]["tuya"][1]["hub_id"], "hubB");
    assert_eq!(v["secrets"]["midea_token"], "set");
    assert_eq!(
        v["regions"].as_array().unwrap().len(),
        ac_bar::config::TUYA_REGIONS.len()
    );
    let text = v.to_string();
    for secret in [TOKEN, KEY, ACCESS_ID, ACCESS_SECRET] {
        assert!(!text.contains(secret));
    }
}

#[test]
fn hub_creds_validates_region_and_typed_credentials() {
    use ac_bar::setup::{hub_creds, HubsRequest};
    let req = |url: &str, id: &str| HubsRequest {
        id: 1,
        base_url: url.into(),
        access_id: Some(id.into()),
        access_secret: Some("secret".into()),
    };
    let us = "https://openapi.tuyaus.com";
    let e = hub_creds(&req("https://evil.example.com", "id"), None).unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("region_invalid"));
    let e = hub_creds(&req(us, "has space"), None).unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("access_id_invalid"));
    let c = hub_creds(&req(us, "id"), None).unwrap();
    assert_eq!((c.base_url.as_str(), c.access_id.as_str()), (us, "id"));
}

// ---------- Keys fetched from the Midea cloud (pending slot) ----------

fn cloud_request(device_id: &str, typed: bool) -> SaveRequest {
    let mut secrets = serde_json::json!({});
    if typed {
        secrets = serde_json::json!({ "midea_token": TOKEN, "midea_key": KEY });
    }
    serde_json::from_value(serde_json::json!({
        "tuya_base_url": "https://openapi.tuyaeu.com",
        "midea": { "name": "Living room", "host": "192.168.1.50", "device_id": device_id },
        "midea_cloud_keys": true,
        "secrets": secrets,
    }))
    .unwrap()
}

fn pending_for(device_id: u64) -> ac_bar::midea_cloud::Pending {
    let mut p = ac_bar::midea_cloud::Pending::default();
    let keys = ac_bar::midea_cloud::Keys::new(TOKEN, KEY).unwrap();
    p.put(device_id, keys, std::time::Instant::now());
    p
}

#[test]
fn cloud_keys_are_saved_to_the_keychain_and_never_to_the_config() {
    let _k = mock_keychain();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut req = cloud_request("151732605164864", false);
    setup::use_cloud_keys(
        &mut req,
        &pending_for(151732605164864),
        std::time::Instant::now(),
    )
    .unwrap();
    setup::save(&path, req).unwrap();
    assert_eq!(secrets::get(secrets::MIDEA_TOKEN).unwrap(), TOKEN);
    assert_eq!(secrets::get(secrets::MIDEA_KEY).unwrap(), KEY);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains(&TOKEN[..16]) && !text.contains(&KEY[..16]));
}

#[test]
fn cloud_keys_missing_expired_or_for_another_unit_is_expired() {
    let now = std::time::Instant::now();
    for (pending, at) in [
        (ac_bar::midea_cloud::Pending::default(), now),
        (pending_for(42), now),
        (
            pending_for(151732605164864),
            now + ac_bar::midea_cloud::PENDING_TTL + std::time::Duration::from_secs(1),
        ),
    ] {
        let mut req = cloud_request("151732605164864", false);
        let e = setup::use_cloud_keys(&mut req, &pending, at).unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid);
        assert_eq!(e.detail.as_deref(), Some("midea_cloud_expired"));
        assert!(req.secrets.midea_token.is_none(), "nothing injected");
    }
}

#[test]
fn without_the_cloud_flag_the_three_state_rules_are_unchanged() {
    let _k = mock_keychain();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    // Flag off, blank secrets, Keychain empty: still token_missing, the slot is ignored.
    let mut req = cloud_request("151732605164864", false);
    req.midea_cloud_keys = false;
    setup::use_cloud_keys(
        &mut req,
        &pending_for(151732605164864),
        std::time::Instant::now(),
    )
    .unwrap();
    assert!(req.secrets.midea_token.is_none());
    let e = setup::save(&path, req).unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("token_missing"));
}

#[test]
fn cloud_flag_with_typed_secrets_is_refused() {
    let mut req = cloud_request("151732605164864", true);
    let e = setup::use_cloud_keys(
        &mut req,
        &pending_for(151732605164864),
        std::time::Instant::now(),
    )
    .unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("config_invalid"));
}
