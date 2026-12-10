use ac_bar::ipc::{self, js_call, IpcMsg, MAX_MESSAGE_LEN};
use ac_bar::model::{Command, FanSpeed, Mode};
use serde_json::json;

#[test]
fn ipc_parses_all_message_kinds() {
    assert_eq!(ipc::parse(r#"{"type":"get_state"}"#).unwrap(), IpcMsg::GetState);
    assert_eq!(ipc::parse(r#"{"type":"open_settings"}"#).unwrap(), IpcMsg::OpenSettings);
    assert_eq!(ipc::parse(r#"{"type":"hide"}"#).unwrap(), IpcMsg::Hide);
    assert_eq!(
        ipc::parse(r#"{"type":"resize","height":412}"#).unwrap(),
        IpcMsg::Resize { height: 412.0 }
    );
    let cmd = |s: &str| match ipc::parse(s).unwrap() {
        IpcMsg::Command { ac, cmd } => (ac, cmd),
        other => panic!("not a command: {other:?}"),
    };
    let ac = || "living".to_string();
    assert_eq!(
        cmd(r#"{"type":"command","ac":"living","cmd":{"set_power":true}}"#),
        (ac(), Command::SetPower(true))
    );
    assert_eq!(
        cmd(r#"{"type":"command","ac":"living","cmd":{"set_temp":22}}"#),
        (ac(), Command::SetTemp(22))
    );
    assert_eq!(
        cmd(r#"{"type":"command","ac":"living","cmd":{"set_mode":"heat"}}"#),
        (ac(), Command::SetMode(Mode::Heat))
    );
    assert_eq!(
        cmd(r#"{"type":"command","ac":"living","cmd":{"set_fan":"high"}}"#),
        (ac(), Command::SetFan(FanSpeed::High))
    );
}

#[test]
fn ipc_rejects_unknown_type() {
    assert!(ipc::parse(r#"{"type":"reboot"}"#).is_err());
    assert!(ipc::parse(r#"{"kind":"get_state"}"#).is_err());
    assert!(ipc::parse("get_state").is_err());
    assert!(ipc::parse("").is_err());
}

#[test]
fn ipc_rejects_bad_command_payloads() {
    for bad in [
        r#"{"type":"command","ac":"living","cmd":{"set_temp":"22"}}"#,
        r#"{"type":"command","ac":"living","cmd":{"set_temp":22.5}}"#,
        r#"{"type":"command","ac":"living","cmd":{"set_temp":999}}"#,
        r#"{"type":"command","cmd":{"set_power":true}}"#,
        r#"{"type":"command","ac":7,"cmd":{"set_power":true}}"#,
        r#"{"type":"command","ac":"living","cmd":{"set_mode":"turbo"}}"#,
        r#"{"type":"command","ac":"living","cmd":{"self_destruct":true}}"#,
        r#"{"type":"command","ac":"living"}"#,
        r#"{"type":"resize","height":"tall"}"#,
        r#"{"type":"resize"}"#,
    ] {
        assert!(ipc::parse(bad).is_err(), "accepted: {bad}");
    }
}

#[test]
fn ipc_ignores_oversized_message() {
    let pad = "x".repeat(MAX_MESSAGE_LEN);
    let big = format!(r#"{{"type":"command","ac":"{pad}","cmd":{{"set_power":true}}}}"#);
    let err = ipc::parse(&big).unwrap_err();
    assert_eq!(err.detail.as_deref(), Some("ipc_too_large"));
    // just under the cap still parses
    let ok = format!(r#"{{"type":"get_state","_":"{}"}}"#, "x".repeat(MAX_MESSAGE_LEN - 40));
    assert!(ok.len() <= MAX_MESSAGE_LEN);
    assert_eq!(ipc::parse(&ok).unwrap(), IpcMsg::GetState);
}

#[test]
fn js_call_builder_escapes_line_separators_and_quotes() {
    let evil = "a\"b'c</script>\u{2028}d\u{2029}e\\f";
    let js = js_call("onError", &[json!(evil), json!({"code": "remote", "detail": evil})]);
    assert!(js.starts_with("window.acbar&&window.acbar.onError("), "{js}");
    assert!(js.ends_with(");"), "{js}");
    assert!(!js.contains('\u{2028}') && !js.contains('\u{2029}'), "raw line separators: {js}");
    assert!(js.contains("\\u2028") && js.contains("\\u2029"));
    // the argument list is still valid JSON once wrapped in brackets
    let inner = &js["window.acbar&&window.acbar.onError(".len()..js.len() - 2];
    let back: serde_json::Value = serde_json::from_str(&format!("[{inner}]")).unwrap();
    assert_eq!(back[0], json!(evil));
    assert_eq!(back[1]["detail"], json!(evil));
    assert_eq!(js_call("onShow", &[]), "window.acbar&&window.acbar.onShow();");
}
