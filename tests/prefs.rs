use ac_bar::prefs::Prefs;
use std::os::unix::fs::PermissionsExt;

#[test]
fn onboarding_prefs_roundtrip_and_corrupt_quarantine() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ac-bar/prefs.json");

    // Missing file: first run, onboarding not done.
    assert!(!Prefs::load(&path).unwrap().onboarding_done);

    Prefs {
        onboarding_done: true,
    }
    .save(&path)
    .unwrap();
    assert!(Prefs::load(&path).unwrap().onboarding_done);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "prefs file must be private");
    assert!(
        !path.with_extension("json.tmp").exists(),
        "atomic write leaves no temp file"
    );

    // Unknown keys from a newer version are ignored, missing ones default.
    std::fs::write(&path, r#"{"onboarding_done":true,"future":1}"#).unwrap();
    assert!(Prefs::load(&path).unwrap().onboarding_done);
    std::fs::write(&path, "{}").unwrap();
    assert!(!Prefs::load(&path).unwrap().onboarding_done);

    // Corrupt: moved aside, defaults used, never an error.
    std::fs::write(&path, "{not json").unwrap();
    assert!(!Prefs::load(&path).unwrap().onboarding_done);
    assert!(!path.exists());
    assert_eq!(
        std::fs::read_to_string(path.with_extension("json.corrupt")).unwrap(),
        "{not json"
    );
    // And the next save works again.
    Prefs {
        onboarding_done: true,
    }
    .save(&path)
    .unwrap();
    assert!(Prefs::load(&path).unwrap().onboarding_done);
}

#[test]
fn prefs_live_next_to_state_json() {
    assert_eq!(
        Prefs::default_path().parent(),
        ac_bar::store::StateStore::default_path().parent()
    );
    assert!(Prefs::default_path().ends_with(".config/ac-bar/prefs.json"));
}

#[test]
fn file_errors_carry_a_fixed_token_never_os_text() {
    use ac_bar::store::StateStore;
    let dir = tempfile::tempdir().unwrap();
    // Unreadable files (another user's, or a broken chmod): a stable token for logs and the UI.
    let locked = dir.path().join("prefs.json");
    std::fs::write(&locked, "{}").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let e = Prefs::load(&locked).unwrap_err();
    assert_eq!(e.code, ac_bar::model::ErrorCode::Io);
    assert_eq!(e.detail.as_deref(), Some("io_permission_denied"));
    let e = StateStore::load(&locked).err().unwrap();
    assert_eq!(e.detail.as_deref(), Some("io_permission_denied"));
    // Anything else (here: the path is a directory) is the generic token, not the OS message.
    let e = Prefs::load(dir.path()).unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("io_failed"));
    let e = StateStore::load(dir.path()).err().unwrap();
    assert_eq!(e.detail.as_deref(), Some("io_failed"));
    // Saving into a read-only folder.
    let ro = dir.path().join("ro");
    std::fs::create_dir(&ro).unwrap();
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o500)).unwrap();
    let e = Prefs::default().save(&ro.join("prefs.json")).unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("io_permission_denied"));
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o700)).unwrap();
}
