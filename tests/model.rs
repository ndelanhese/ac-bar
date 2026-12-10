use ac_bar::model::*;

#[test]
fn temp_clamped_to_16_30() {
    let s = AcState::default_off();
    assert_eq!(s.apply(&Command::SetTemp(10)).temp_c, 16);
    assert_eq!(s.apply(&Command::SetTemp(40)).temp_c, 30);
    assert_eq!(s.apply(&Command::SetTemp(22)).temp_c, 22);
}

#[test]
fn apply_power_only_changes_power() {
    let s = AcState::default_off();
    let on = s.apply(&Command::SetPower(true));
    assert!(on.power);
    assert_eq!(AcState { power: false, ..on }, s);
}

#[test]
fn serde_roundtrip_snake_case() {
    assert_eq!(serde_json::to_string(&Mode::Cool).unwrap(), "\"cool\"");
    assert_eq!(
        serde_json::from_str::<Mode>("\"cool\"").unwrap(),
        Mode::Cool
    );
    assert_eq!(
        serde_json::to_string(&ErrorCode::SetupNeeded).unwrap(),
        "\"setup_needed\""
    );
    assert_eq!(
        serde_json::from_str::<ErrorCode>("\"setup_needed\"").unwrap(),
        ErrorCode::SetupNeeded
    );
    assert_eq!(
        serde_json::to_string(&Command::SetPower(true)).unwrap(),
        "{\"set_power\":true}"
    );
    assert_eq!(
        serde_json::to_string(&Source::LastSent { at_unix: 5 }).unwrap(),
        "{\"last_sent\":{\"at_unix\":5}}"
    );
}
