use ac_bar::config::{Config, ConfigError, Kind, TuyaSettings, DEFAULT_TUYA_BASE_URL};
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
    assert!(matches!(r, Err(ConfigError::Io { .. })));
}

#[test]
fn malformed_toml_is_error() {
    let dir = tempfile::tempdir().unwrap();
    let r = Config::load(&write(&dir, "[[ac]\nid = "));
    assert!(matches!(r, Err(ConfigError::Parse { .. })));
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
    let p = Config::path_in(Some(Path::new("/Users/me"))).unwrap();
    assert_eq!(p, Path::new("/Users/me/.config/ac-bar/config.toml"));
}

#[test]
fn config_default_path_requires_home() {
    // No home dir: an error, never a path relative to the working directory.
    assert!(matches!(Config::path_in(None), Err(ConfigError::NoHome)));
}

#[test]
fn config_unknown_kind_is_error() {
    let dir = tempfile::tempdir().unwrap();
    let body = SAMPLE.replace("kind = \"midea\"", "kind = \"daikin\"");
    assert!(matches!(
        Config::load(&write(&dir, &body)),
        Err(ConfigError::Parse { .. })
    ));
}

#[test]
fn config_rejects_empty_id() {
    let dir = tempfile::tempdir().unwrap();
    let body = SAMPLE.replace("id = \"living\"", "id = \"  \"");
    assert!(matches!(
        Config::load(&write(&dir, &body)),
        Err(ConfigError::EmptyId)
    ));
}

#[test]
fn io_and_parse_errors_carry_the_path() {
    let missing = Path::new("/nonexistent/ac-bar/config.toml");
    match Config::load(missing) {
        Err(ConfigError::Io { path, .. }) => assert_eq!(path, missing),
        other => panic!("{other:?}"),
    }
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "[[ac]\nid = ");
    match Config::load(&p) {
        Err(ConfigError::Parse { path, .. }) => assert_eq!(path, p),
        other => panic!("{other:?}"),
    }
}

#[test]
fn empty_ac_list_is_valid() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::load(&write(&dir, "")).unwrap();
    assert!(cfg.acs.is_empty());
}

#[test]
fn tuya_base_url_defaults_and_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::load(&write(&dir, SAMPLE)).unwrap();
    assert_eq!(cfg.tuya.base_url, DEFAULT_TUYA_BASE_URL);
    assert_eq!(DEFAULT_TUYA_BASE_URL, "https://openapi.tuyaus.com");
    let body = format!("[tuya]\nbase_url = \"https://openapi.tuyaeu.com\"\n{SAMPLE}");
    let cfg = Config::load(&write(&dir, &body)).unwrap();
    assert_eq!(cfg.tuya.base_url, "https://openapi.tuyaeu.com");
}

#[test]
fn config_roundtrip_save_load() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::load(&write(&dir, SAMPLE)).unwrap();
    cfg.tuya = TuyaSettings {
        base_url: "https://openapi.tuyain.com".into(),
    };
    // Parent dir does not exist yet (first run).
    let p = dir.path().join("nested/ac-bar/config.toml");
    cfg.save(&p).unwrap();
    assert_eq!(Config::load(&p).unwrap(), cfg);
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    // No temp file left behind.
    let names: Vec<_> = std::fs::read_dir(p.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("config.toml")]);
}

#[test]
fn hand_edited_bad_tuya_ids_are_rejected_without_panic() {
    // Tuya ids go into URL paths: same rule as the setup screen ([A-Za-z0-9_-]{1,64}).
    let dir = tempfile::tempdir().unwrap();
    for (hub, remote) in [
        ("hub/../x", "r1"),
        ("hub1", "r 1"),
        ("", "r1"),
        ("hub1", &"r".repeat(65)[..]),
    ] {
        let body = format!(
            "[[ac]]\nid = \"a\"\nname = \"A\"\nkind = \"tuya_ir\"\nhub_id = \"{hub}\"\nremote_id = \"{remote}\"\n"
        );
        let e = Config::load(&write(&dir, &body)).unwrap_err();
        assert!(
            matches!(e, ConfigError::InvalidTuyaId),
            "{hub:?}/{remote:?}: {e:?}"
        );
        assert_eq!(e.to_string(), "config_invalid_tuya_id");
    }
    let ok = "[[ac]]\nid = \"a\"\nname = \"A\"\nkind = \"tuya_ir\"\nhub_id = \"Hub_1-x\"\nremote_id = \"r1\"\n";
    assert!(Config::load(&write(&dir, ok)).is_ok());
}

#[test]
fn tuya_base_url_must_be_https() {
    let dir = tempfile::tempdir().unwrap();
    for url in [
        "http://openapi.tuyaus.com",
        "openapi.tuyaus.com",
        "ftp://x",
        "",
    ] {
        let body = format!("[tuya]\nbase_url = \"{url}\"\n");
        let e = Config::load(&write(&dir, &body)).unwrap_err();
        assert!(matches!(e, ConfigError::InsecureBaseUrl), "{url:?}: {e:?}");
        assert_eq!(e.to_string(), "config_insecure_base_url");
    }
    assert!(Config::load(&write(
        &dir,
        "[tuya]\nbase_url = \"https://openapi.tuyaeu.com\"\n"
    ))
    .is_ok());
}
