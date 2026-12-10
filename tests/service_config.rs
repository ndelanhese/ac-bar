//! `Service::from_config` talks to the Tuya data center named in the config. Own test binary:
//! it points HOME at a temp dir (state.json lives under it) and installs the mock Keychain.
use ac_bar::config::{AcConfig, Config, Kind, TuyaSettings};
use ac_bar::model::Command;
use ac_bar::secrets;
use ac_bar::service::Service;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn from_config_uses_configured_tuya_base_url() {
    let home = tempfile::tempdir().unwrap();
    std::env::set_var("HOME", home.path());
    keyring_core::set_default_store(keyring_core::mock::Store::new().unwrap());
    secrets::set(secrets::TUYA_ACCESS_ID, "id").unwrap();
    secrets::set(secrets::TUYA_SECRET, "secret").unwrap();

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true, "t": 1,
            "result": {"access_token": "tok", "expire_time": 7200, "refresh_token": "r", "uid": "u"}
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"success": true, "result": true, "t": 1})),
        )
        .mount(&server)
        .await;

    let cfg = Config {
        tuya: TuyaSettings {
            base_url: server.uri(),
        },
        acs: vec![AcConfig {
            id: "bed".into(),
            name: "Bedroom".into(),
            kind: Kind::TuyaIr {
                hub_id: "hub1".into(),
                remote_id: "rem1".into(),
            },
        }],
    };
    let svc = Service::from_config(&cfg).unwrap();
    svc.command("bed", Command::SetPower(true)).await.unwrap();
    let paths: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| r.url.path().to_string())
        .collect();
    assert!(paths.contains(&"/v1.0/token".to_string()), "{paths:?}");
    assert!(home.path().join(".config/ac-bar/state.json").exists());
}
