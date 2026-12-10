use ac_bar::config::{Config, ConfigError, Kind};
use std::path::Path;

const SAMPLE: &str = r#"
[[ac]]
id = "living"
name = "Living room"
kind = "midea"
host = "192.168.1.50"
device_id = 151732605164864

[[ac]]
id = "bedroom"
name = "Bedroom"
kind = "tuya_ir"
hub_id = "hub1"
remote_id = "remote1"

[[ac]]
id = "office"
name = "Office"
kind = "tuya_ir"
hub_id = "hub1"
remote_id = "remote2"
"#;

fn write(dir: &tempfile::TempDir, body: &str) -> std::path::PathBuf {
    let p = dir.path().join("config.toml");
    std::fs::write(&p, body).unwrap();
    p
}

#[test]
fn parses_midea_and_two_tuya() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::load(&write(&dir, SAMPLE)).unwrap();
    assert_eq!(cfg.acs.len(), 3);
    assert_eq!(cfg.acs[0].id, "living");
    assert_eq!(cfg.acs[0].name, "Living room");
    assert_eq!(
        cfg.acs[0].kind,
        Kind::Midea {
            host: "192.168.1.50".into(),
            device_id: 151732605164864
        }
    );
    assert_eq!(
        cfg.acs[1].kind,
        Kind::TuyaIr {
            hub_id: "hub1".into(),
            remote_id: "remote1".into()
        }
    );
    assert!(matches!(cfg.acs[2].kind, Kind::TuyaIr { .. }));
}

#[test]
fn missing_file_is_error_not_panic() {
    let r = Config::load(Path::new("/nonexistent/ac-bar/config.toml"));
    assert!(matches!(r, Err(ConfigError::Io(_))));
}

#[test]
fn malformed_toml_is_error() {
    let dir = tempfile::tempdir().unwrap();
    let r = Config::load(&write(&dir, "[[ac]\nid = "));
    assert!(matches!(r, Err(ConfigError::Parse(_))));
}

#[test]
fn duplicate_ids_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let body = SAMPLE.replace("\"bedroom\"", "\"living\"");
    let r = Config::load(&write(&dir, &body));
    assert!(matches!(r, Err(ConfigError::DuplicateId(id)) if id == "living"));
}

#[test]
fn default_path_is_under_dot_config() {
    let p = Config::default_path();
    assert!(p.ends_with(".config/ac-bar/config.toml"));
}
