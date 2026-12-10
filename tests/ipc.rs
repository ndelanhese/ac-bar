use ac_bar::ipc::{self, js_call, IpcMsg, LoginItemSet, MAX_MESSAGE_LEN, MAX_SETUP_MESSAGE_LEN};
use ac_bar::model::{Command, FanSpeed, Mode};
use serde_json::json;

#[test]
fn ipc_parses_all_message_kinds() {
    assert_eq!(
        ipc::parse(r#"{"type":"get_state"}"#).unwrap(),
        IpcMsg::GetState
    );
    assert_eq!(
        ipc::parse(r#"{"type":"setup_get"}"#).unwrap(),
        IpcMsg::SetupGet
    );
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
    let ok = format!(
        r#"{{"type":"get_state","_":"{}"}}"#,
        "x".repeat(MAX_MESSAGE_LEN - 40)
    );
    assert!(ok.len() <= MAX_MESSAGE_LEN);
    assert_eq!(ipc::parse(&ok).unwrap(), IpcMsg::GetState);
}

#[test]
fn js_call_builder_escapes_line_separators_and_quotes() {
    let evil = "a\"b'c</script>\u{2028}d\u{2029}e\\f";
    let js = js_call(
        "onError",
        &[json!(evil), json!({"code": "remote", "detail": evil})],
    );
    assert!(
        js.starts_with("window.acbar&&window.acbar.onError("),
        "{js}"
    );
    assert!(js.ends_with(");"), "{js}");
    assert!(
        !js.contains('\u{2028}') && !js.contains('\u{2029}'),
        "raw line separators: {js}"
    );
    assert!(js.contains("\\u2028") && js.contains("\\u2029"));
    // the argument list is still valid JSON once wrapped in brackets
    let inner = &js["window.acbar&&window.acbar.onError(".len()..js.len() - 2];
    let back: serde_json::Value = serde_json::from_str(&format!("[{inner}]")).unwrap();
    assert_eq!(back[0], json!(evil));
    assert_eq!(back[1]["detail"], json!(evil));
    assert_eq!(
        js_call("onShow", &[]),
        "window.acbar&&window.acbar.onShow();"
    );
}

const SAVE: &str = r#"{"type":"setup_save","tuya_base_url":"https://openapi.tuyaus.com",
  "midea":{"name":"Living","host":"192.168.1.5","device_id":"151732605164864"},
  "tuya":[{"name":"Bed","hub_id":"h1","remote_id":"r1"}],
  "secrets":{"midea_token":"ab","tuya_secret":"s3cr3t-value"}}"#;

#[test]
fn ipc_parses_setup_messages() {
    match ipc::parse(SAVE).unwrap() {
        IpcMsg::SetupSave(req) => {
            assert_eq!(req.midea.as_ref().unwrap().device_id, "151732605164864");
            assert_eq!(req.tuya[0].hub_id, "h1");
            assert!(req.secrets.midea_key.is_none());
            // Debug of a parsed message never shows a secret.
            let dbg = format!("{req:?}");
            assert!(!dbg.contains("s3cr3t-value"), "{dbg}");
        }
        other => panic!("{other:?}"),
    }
    // Minimal save: everything optional except the region.
    let min = ipc::parse(r#"{"type":"setup_save","tuya_base_url":"https://openapi.tuyaus.com"}"#);
    assert!(matches!(min, Ok(IpcMsg::SetupSave(r)) if r.midea.is_none() && r.tuya.is_empty()));
    match ipc::parse(r#"{"type":"setup_load_remotes","base_url":"https://openapi.tuyaus.com","hub_ids":["h1","h2"]}"#).unwrap() {
        IpcMsg::SetupLoadRemotes(r) => {
            assert_eq!(r.hub_ids, ["h1", "h2"]);
            assert!(r.access_id.is_none());
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn ipc_rejects_bad_setup_payloads() {
    for bad in [
        // missing fields
        r#"{"type":"setup_save"}"#,
        r#"{"type":"setup_save","tuya_base_url":"https://x","midea":{"name":"a","host":"1.2.3.4"}}"#,
        r#"{"type":"setup_save","tuya_base_url":"https://x","tuya":[{"name":"a","remote_id":"r"}]}"#,
        r#"{"type":"setup_load_remotes","base_url":"https://x"}"#,
        // wrong types
        r#"{"type":"setup_save","tuya_base_url":7}"#,
        r#"{"type":"setup_save","tuya_base_url":"u","midea":{"name":"a","host":"h","device_id":151732605164864}}"#,
        r#"{"type":"setup_save","tuya_base_url":"u","tuya":{"name":"a"}}"#,
        r#"{"type":"setup_save","tuya_base_url":"u","secrets":{"midea_token":123}}"#,
        r#"{"type":"setup_load_remotes","base_url":"u","hub_ids":"h1"}"#,
        // unknown fields (a typo must not silently drop a secret)
        r#"{"type":"setup_save","tuya_base_url":"u","secrets":{"midea_tokn":"ab"}}"#,
        r#"{"type":"setup_save","tuya_base_url":"u","extra":1}"#,
    ] {
        assert!(ipc::parse(bad).is_err(), "accepted: {bad}");
    }
}

#[test]
fn ipc_setup_messages_get_a_larger_cap_only() {
    // A setup message between the two caps parses...
    let pad = "x".repeat(MAX_MESSAGE_LEN);
    let save = format!(
        r#"{{"type":"setup_save","tuya_base_url":"u","tuya":[{{"name":"{pad}","hub_id":"h","remote_id":"r"}}]}}"#
    );
    assert!(save.len() > MAX_MESSAGE_LEN && save.len() < MAX_SETUP_MESSAGE_LEN);
    assert!(matches!(ipc::parse(&save), Ok(IpcMsg::SetupSave(_))));
    // ...but any other message that size is still rejected.
    let cmd = format!(r#"{{"type":"command","ac":"{pad}","cmd":{{"set_power":true}}}}"#);
    assert_eq!(
        ipc::parse(&cmd).unwrap_err().detail.as_deref(),
        Some("ipc_too_large")
    );
    let get = format!(r#"{{"type":"setup_get","_":"{pad}"}}"#);
    assert_eq!(
        ipc::parse(&get).unwrap_err().detail.as_deref(),
        Some("ipc_too_large")
    );
    // And nothing passes the hard cap, setup included.
    let huge = format!(
        r#"{{"type":"setup_save","tuya_base_url":"{}"}}"#,
        "x".repeat(MAX_SETUP_MESSAGE_LEN)
    );
    assert_eq!(
        ipc::parse(&huge).unwrap_err().detail.as_deref(),
        Some("ipc_too_large")
    );
}

#[test]
fn setup_close_parses() {
    let msg = ipc::parse(r#"{"type":"setup_close"}"#).unwrap();
    assert_eq!(msg, IpcMsg::SetupClose);
    assert_eq!(msg.kind(), "setup_close");
    // Not a setup form: the small cap applies.
    let pad = "x".repeat(ipc::MAX_MESSAGE_LEN);
    let big = format!(r#"{{"type":"setup_close","_":"{pad}"}}"#);
    assert!(ipc::parse(&big).is_err());
}

#[test]
fn onboarding_ipc_messages_validated() {
    for (raw, want, kind) in [
        (
            r#"{"type":"login_item_get"}"#,
            IpcMsg::LoginItemGet,
            "login_item_get",
        ),
        (
            r#"{"type":"login_item_set","enabled":true}"#,
            IpcMsg::LoginItemSet(LoginItemSet { enabled: true }),
            "login_item_set",
        ),
        (
            r#"{"type":"login_item_set","enabled":false}"#,
            IpcMsg::LoginItemSet(LoginItemSet { enabled: false }),
            "login_item_set",
        ),
        (
            r#"{"type":"login_item_open_settings"}"#,
            IpcMsg::LoginItemOpenSettings,
            "login_item_open_settings",
        ),
        (
            r#"{"type":"onboarding_get"}"#,
            IpcMsg::OnboardingGet,
            "onboarding_get",
        ),
        (
            r#"{"type":"onboarding_complete"}"#,
            IpcMsg::OnboardingComplete,
            "onboarding_complete",
        ),
        (
            r#"{"type":"local_network_probe"}"#,
            IpcMsg::LocalNetworkProbe,
            "local_network_probe",
        ),
    ] {
        let msg = ipc::parse(raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
        assert_eq!(msg, want);
        assert_eq!(msg.kind(), kind);
    }
    for bad in [
        r#"{"type":"login_item_set"}"#,
        r#"{"type":"login_item_set","enabled":"true"}"#,
        r#"{"type":"login_item_set","enabled":1}"#,
        r#"{"type":"login_item_set","enabled":null}"#,
        r#"{"type":"login_item_set","enabled":true,"path":"/tmp/x.app"}"#,
        r#"{"type":"onboarding_reset"}"#,
        r#"{"type":"login_item"}"#,
    ] {
        assert!(ipc::parse(bad).is_err(), "accepted: {bad}");
    }
    // Same size cap as every other non-setup message (whitespace padding is valid JSON, so
    // only the cap can reject it).
    for msg in [
        r#"{"type":"login_item_set","enabled":true"#,
        r#"{"type":"local_network_probe""#,
    ] {
        let big = format!("{msg}{}}}", " ".repeat(MAX_MESSAGE_LEN));
        let err = ipc::parse(&big).unwrap_err();
        assert_eq!(err.detail.as_deref(), Some("ipc_too_large"), "{msg}");
    }
}

#[test]
fn discovery_messages_are_strictly_parsed() {
    use ac_bar::ipc::ScanId;
    use ac_bar::setup::HubsRequest;
    assert_eq!(
        ipc::parse(r#"{"type":"discover_midea","id":7}"#).unwrap(),
        IpcMsg::DiscoverMidea(ScanId { id: 7 })
    );
    // The request id is required, and nothing else is accepted.
    assert!(ipc::parse(r#"{"type":"discover_midea"}"#).is_err());
    assert!(ipc::parse(r#"{"type":"discover_midea","id":7,"target":"10.0.0.1"}"#).is_err());
    assert!(ipc::parse(r#"{"type":"discover_midea","id":-1}"#).is_err());
    let m = ipc::parse(
        r#"{"type":"tuya_list_hubs","id":3,"base_url":"https://openapi.tuyaus.com","access_id":"a","access_secret":"s3cr3t-value"}"#,
    )
    .unwrap();
    assert_eq!(
        m,
        IpcMsg::TuyaListHubs(HubsRequest {
            id: 3,
            base_url: "https://openapi.tuyaus.com".into(),
            access_id: Some("a".into()),
            access_secret: Some("s3cr3t-value".into()),
        })
    );
    assert_eq!(m.kind(), "tuya_list_hubs");
    let dbg = format!("{m:?}");
    assert!(!dbg.contains("s3cr3t-value"), "secret in Debug: {dbg}");
    assert!(dbg.contains("<redacted>"), "no redaction marker: {dbg}");
    // Credentials are optional (Keychain), the region and id are not; unknown fields rejected.
    assert!(ipc::parse(r#"{"type":"tuya_list_hubs","id":1,"base_url":"u"}"#).is_ok());
    assert!(ipc::parse(r#"{"type":"tuya_list_hubs","base_url":"u"}"#).is_err());
    assert!(ipc::parse(r#"{"type":"tuya_list_hubs","id":1}"#).is_err());
    assert!(ipc::parse(r#"{"type":"tuya_list_hubs","id":1,"base_url":"u","hub_ids":[]}"#).is_err());
    // Not a setup form: the normal 4 KB cap applies.
    let big = format!(
        r#"{{"type":"tuya_list_hubs","id":1,"base_url":"u","access_id":"{}"}}"#,
        "a".repeat(MAX_MESSAGE_LEN)
    );
    assert!(big.len() < MAX_SETUP_MESSAGE_LEN);
    assert!(ipc::parse(&big).is_err());
}

#[test]
fn scan_replies_echo_the_request_id() {
    use ac_bar::model::{ErrorCode, ErrorInfo};
    assert_eq!(
        ipc::scan_reply(4, Ok(vec![1, 2])),
        json!({"id": 4, "ok": [1, 2]})
    );
    let e: Result<Vec<u8>, _> = Err(ErrorInfo {
        code: ErrorCode::Unreachable,
        detail: Some("no_route".into()),
    });
    assert_eq!(
        ipc::scan_reply(5, e),
        json!({"id": 5, "err": {"code": "unreachable", "detail": "no_route"}})
    );
    // A request that arrives while one runs gets its own answer, never the running one's.
    assert_eq!(
        ipc::scan_busy(6),
        json!({"id": 6, "err": {"code": "io", "detail": "scan_busy"}})
    );
    assert!(ipc::DETAIL_TOKENS.contains(&"scan_busy"));
}

#[test]
fn midea_cloud_fetch_is_strictly_parsed_and_never_logged() {
    let raw = r#"{"type":"midea_cloud_fetch","id":4,"host":"192.168.1.50","device_id":"20015998343868","account":"someone@example.com","password":"dummy-pass-123"}"#;
    let m = ipc::parse(raw).unwrap();
    assert_eq!(m.kind(), "midea_cloud_fetch");
    let IpcMsg::MideaCloudFetch(req) = &m else {
        panic!("not a cloud fetch: {m:?}");
    };
    assert_eq!(req.id, 4);
    let dbg = format!("{m:?}");
    assert!(
        !dbg.contains("dummy-pass") && !dbg.contains("someone@"),
        "{dbg}"
    );
    // No account: just the unit and the region (optional).
    for ok in [
        r#"{"type":"midea_cloud_fetch","id":5,"host":"h","device_id":"1"}"#,
        r#"{"type":"midea_cloud_fetch","id":5,"host":"h","device_id":"1","region":"DE"}"#,
    ] {
        assert!(ipc::parse(ok).is_ok(), "refused: {ok}");
    }
    // id, host and device_id are required, types are strict, nothing else is accepted.
    for bad in [
        r#"{"type":"midea_cloud_fetch","host":"h","device_id":"1","account":"a","password":"p"}"#,
        r#"{"type":"midea_cloud_fetch","id":4,"device_id":"1","account":"a","password":"p"}"#,
        r#"{"type":"midea_cloud_fetch","id":4,"host":"h"}"#,
        r#"{"type":"midea_cloud_fetch","id":4,"host":"h","device_id":1,"account":"a","password":"p"}"#,
        r#"{"type":"midea_cloud_fetch","id":4,"host":"h","device_id":"1","region":1}"#,
        r#"{"type":"midea_cloud_fetch","id":4,"host":"h","device_id":"1","password":5}"#,
        r#"{"type":"midea_cloud_fetch","id":4,"host":"h","device_id":"1","token":"t"}"#,
        r#"{"type":"midea_cloud_fetch","id":-4,"host":"h","device_id":"1","account":"a","password":"p"}"#,
    ] {
        assert!(ipc::parse(bad).is_err(), "accepted: {bad}");
    }
    // Not a setup form: the 4 KB cap applies. Anything over 16 KB is refused before parsing;
    // between 4 and 16 KB the message is parsed first (to learn its kind), then refused.
    let big = format!(
        r#"{{"type":"midea_cloud_fetch","id":4,"host":"h","device_id":"1","account":"a","password":"{}"}}"#,
        "x".repeat(MAX_MESSAGE_LEN)
    );
    assert_eq!(
        ipc::parse(&big).unwrap_err().detail.as_deref(),
        Some("ipc_too_large")
    );
}

#[test]
fn setup_save_accepts_the_cloud_keys_flag_only_as_a_bool() {
    let ok = r#"{"type":"setup_save","tuya_base_url":"u","midea_cloud_keys":true}"#;
    assert!(ipc::parse(ok).is_ok());
    let bad = r#"{"type":"setup_save","tuya_base_url":"u","midea_cloud_keys":"yes"}"#;
    assert!(ipc::parse(bad).is_err());
}
