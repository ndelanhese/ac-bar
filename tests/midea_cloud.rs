//! Midea cloud client (NetHome Plus default path and SmartHome own-account path): vectors from
//! msmart-ng (tools/gen_midea_cloud_vectors.py), response parsing, error mapping, the HTTP flow
//! against wiremock, and the pending-keys slot. Every account, password, id and key here is
//! synthetic, except msmart-ng's public default accounts, checked against the oracle.
use ac_bar::midea_cloud::{
    self, error_for_code, fetch_keys, iam_password, nethome_password_hash, nethome_sign,
    password_hash, sign, udpid, Cloud, Keys, Login, Password, Pending, DETAIL_TOKENS, PENDING_TTL,
};
use ac_bar::model::{ErrorCode, ErrorInfo};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const FIXTURE: &str = include_str!("fixtures/midea_cloud_vectors.json");
const PROXY: &str = "/mas/v5/app/proxy";
const ACCOUNT: &str = "someone@example.com";
const PASSWORD: &str = "not-a-real-password";
const DEVICE: u64 = 0x1234_5678_9ABC;
const LIMIT: Duration = Duration::from_secs(10);
static PW: LazyLock<Password> = LazyLock::new(|| Password::from(PASSWORD));

/// The user's own SmartHome account (synthetic).
fn own() -> Login<'static> {
    Login::Own {
        account: ACCOUNT,
        password: &PW,
    }
}

fn vectors() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

// ---------- Vectors (byte-for-byte with msmart-ng) ----------

#[test]
fn sign_matches_msmart() {
    for v in vectors()["sign"].as_array().unwrap() {
        assert_eq!(sign(s(&v["data"]), s(&v["random"])), s(&v["sign"]), "{v}");
    }
}

#[test]
fn password_hashes_match_msmart() {
    for v in vectors()["password"].as_array().unwrap() {
        let (id, pw) = (s(&v["login_id"]), s(&v["password"]));
        assert_eq!(password_hash(id, pw), s(&v["password_hash"]), "{v}");
        assert_eq!(iam_password(id, pw), s(&v["iampwd"]), "{v}");
    }
}

#[test]
fn udpid_matches_msmart_for_both_byte_orders() {
    for v in vectors()["udpid"].as_array().unwrap() {
        let id: u64 = s(&v["device_id"]).parse().unwrap();
        assert_eq!(udpid(id, false).as_deref(), Some(s(&v["little"])), "{v}");
        assert_eq!(udpid(id, true).as_deref(), Some(s(&v["big"])), "{v}");
    }
}

#[test]
fn udpid_refuses_ids_wider_than_six_bytes() {
    assert_eq!(udpid(1 << 48, false), None);
    assert_eq!(udpid(u64::MAX, true), None);
}

// ---------- Response parsing and error mapping ----------

#[test]
fn envelope_accepts_numeric_and_string_code_zero() {
    let d = midea_cloud::parse_envelope(br#"{"code":0,"msg":"ok","data":{"a":1}}"#).unwrap();
    assert_eq!(d, json!({"a": 1}));
    let d = midea_cloud::parse_envelope(br#"{"code":"0","msg":"ok","data":{"a":2}}"#).unwrap();
    assert_eq!(d, json!({"a": 2}));
}

#[test]
fn envelope_maps_cloud_codes_and_never_copies_msg() {
    let e = midea_cloud::parse_envelope(br#"{"code":"3101","msg":"secret-ish text"}"#).unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("midea_cloud_wrong_password"));
    assert!(!format!("{e:?}").contains("secret-ish"));
    let e = midea_cloud::parse_envelope(br#"{"code":3102,"msg":"x"}"#).unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("midea_cloud_unknown_account"));
}

#[test]
fn malformed_envelopes_are_bad_reply() {
    for body in [
        &b"not json"[..],
        br#"{"msg":"no code"}"#,
        br#"{"code":"zero"}"#,
        br#"{"code":0}"#,
        br#"[]"#,
    ] {
        let e = midea_cloud::parse_envelope(body).unwrap_err();
        assert_eq!(
            e.detail.as_deref(),
            Some("midea_cloud_bad_reply"),
            "{}",
            String::from_utf8_lossy(body)
        );
    }
}

#[test]
fn error_codes_map_to_typed_tokens() {
    let cases: &[(i64, ErrorCode, &str)] = &[
        (3101, ErrorCode::Auth, "midea_cloud_wrong_password"),
        (3102, ErrorCode::Auth, "midea_cloud_unknown_account"),
        (3201, ErrorCode::Remote, "midea_cloud_device_not_found"),
        (7610, ErrorCode::Remote, "midea_cloud_rate_limited"),
        (65027, ErrorCode::Remote, "midea_cloud_rate_limited"),
        (9999, ErrorCode::Remote, "midea_cloud_unavailable"),
        (3004, ErrorCode::Remote, "midea_cloud_error"),
        (3301, ErrorCode::Remote, "midea_cloud_error"),
        (123456, ErrorCode::Remote, "midea_cloud_error"),
    ];
    for (code, want_code, token) in cases {
        let e = error_for_code(*code);
        assert_eq!(e.code, *want_code, "{code}");
        assert_eq!(e.detail.as_deref(), Some(*token), "{code}");
        assert!(DETAIL_TOKENS.contains(token), "{token} not listed");
    }
}

// ---------- Secret redaction ----------

#[test]
fn debug_never_prints_secrets() {
    let pw = Password::from("hunter2-dummy");
    let keys = Keys::new(&"ab".repeat(64), &"cd".repeat(32)).unwrap();
    let req: midea_cloud::FetchRequest = serde_json::from_value(json!({
        "id": 1, "host": "192.168.1.50", "device_id": "20015998343868",
        "account": "private@example.com", "password": "hunter2-dummy",
    }))
    .unwrap();
    let mut pending = Pending::default();
    pending.put(1, keys.clone(), Instant::now());
    let login = req.check().unwrap().2;
    let all = format!("{pw:?} {keys:?} {req:?} {pending:?} {login:?}");
    for secret in ["hunter2", "abab", "cdcd", "private@example.com"] {
        assert!(!all.contains(secret), "{secret} leaked in {all}");
    }
}

#[test]
fn keys_validate_hex_lengths() {
    assert!(Keys::new(&"ab".repeat(64), &"cd".repeat(32)).is_some());
    assert!(Keys::new(&"ab".repeat(63), &"cd".repeat(32)).is_none());
    assert!(Keys::new(&"ab".repeat(64), &"cd".repeat(31)).is_none());
    assert!(Keys::new(&"zz".repeat(64), &"cd".repeat(32)).is_none());
    // Upper case from the cloud is stored lower case.
    let k = Keys::new(&"AB".repeat(64), &"CD".repeat(32)).unwrap();
    assert_eq!(k.token(), "ab".repeat(64));
    assert_eq!(k.key(), "cd".repeat(32));
}

// ---------- Request validation ----------

fn req(v: Value) -> Result<midea_cloud::FetchRequest, serde_json::Error> {
    serde_json::from_value(v)
}

fn base_req() -> Value {
    json!({"id": 7, "host": "192.168.1.50", "device_id": "20015998343868",
           "account": ACCOUNT, "password": PASSWORD})
}

#[test]
fn fetch_request_checks_fields() {
    let r = req(base_req()).unwrap();
    let ok = r.check().unwrap();
    assert_eq!(ok.1, 20015998343868);
    assert!(matches!(ok.2, Login::Own { .. }));
    let bad = |patch: Value, token: &str| {
        let mut v = base_req();
        for (k, x) in patch.as_object().unwrap() {
            v[k] = x.clone();
        }
        let e = req(v).unwrap().check().unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid);
        assert_eq!(e.detail.as_deref(), Some(token), "{patch}");
    };
    bad(json!({"account": "  "}), "midea_cloud_account_missing"); // with a password
    bad(
        json!({"account": "a\nb@example.com"}),
        "midea_cloud_account_missing",
    );
    bad(
        json!({"account": "x".repeat(300)}),
        "midea_cloud_account_missing",
    );
    bad(json!({"password": ""}), "midea_cloud_password_missing");
    bad(
        json!({"password": "x".repeat(300)}),
        "midea_cloud_password_too_long",
    );
    bad(json!({"host": "not-an-ip"}), "host_invalid");
    bad(json!({"device_id": "0"}), "device_id_invalid");
    bad(json!({"device_id": "abc"}), "device_id_invalid");
    bad(
        json!({"device_id": (1u64 << 48).to_string()}),
        "device_id_invalid",
    );
}

// ---------- HTTP flow (wiremock) ----------

fn http() -> reqwest::Client {
    ac_bar::net::client_builder().no_proxy().build().unwrap()
}

fn ok_body(data: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"code": "0", "msg": "ok", "data": data}))
}

fn fail_body(code: i64) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"code": code, "msg": "nope"}))
}

/// Every request must carry `sign` = HMAC over the exact raw body plus `random`.
struct Signed;
impl wiremock::Match for Signed {
    fn matches(&self, r: &Request) -> bool {
        let h = |n: &str| {
            r.headers
                .get(n)
                .and_then(|v| v.to_str().ok())
                .map(String::from)
        };
        let (Some(sig), Some(random)) = (h("sign"), h("random")) else {
            return false;
        };
        let body = String::from_utf8_lossy(&r.body);
        h("secretVersion").as_deref() == Some("1") && sign(&body, &random) == sig
    }
}

/// Matches requests whose JSON body has `field` == `value` at a JSON pointer.
struct BodyAt(&'static str, Value);
impl wiremock::Match for BodyAt {
    fn matches(&self, r: &Request) -> bool {
        serde_json::from_slice::<Value>(&r.body)
            .ok()
            .and_then(|b| b.pointer(self.0).cloned())
            == Some(self.1.clone())
    }
}

fn alias(a: &str) -> wiremock::MockBuilder {
    Mock::given(method("POST"))
        .and(path(PROXY))
        .and(query_param("alias", a))
        .and(Signed)
}

async fn login_ok(s: &MockServer) {
    alias("/v1/user/login/id/get")
        .and(BodyAt("/loginAccount", json!(ACCOUNT)))
        .and(BodyAt("/appId", json!("1010")))
        .respond_with(ok_body(json!({"loginId": "dummy-login-id"})))
        .expect(1)
        .mount(s)
        .await;
    alias("/mj/user/login")
        .and(BodyAt("/iotData/loginAccount", json!(ACCOUNT)))
        .and(BodyAt(
            "/iotData/password",
            json!(password_hash("dummy-login-id", PASSWORD)),
        ))
        .and(BodyAt(
            "/iotData/iampwd",
            json!(iam_password("dummy-login-id", PASSWORD)),
        ))
        .respond_with(ok_body(json!({"mdata": {"accessToken": "dummy-access"}})))
        .expect(1)
        .mount(s)
        .await;
}

fn token_entry(udp: &str, t: &str, k: &str) -> Value {
    json!({"udpId": udp, "token": t.repeat(64), "key": k.repeat(32)})
}

async fn token_ok(s: &MockServer, big: bool, t: &str, k: &str) {
    let udp = udpid(DEVICE, big).unwrap();
    alias("/v1/iot/secure/getToken")
        .and(BodyAt("/udpid", json!(udp)))
        .and(BodyAt("/applianceCodes", json!(DEVICE.to_string())))
        .and(wiremock::matchers::header("accessToken", "dummy-access"))
        .respond_with(ok_body(json!({"tokenlist": [token_entry(&udp, t, k)]})))
        .expect(1)
        .mount(s)
        .await;
}

fn cloud(s: &MockServer) -> Cloud {
    Cloud::with_client(&s.uri(), http())
}

async fn accept(_: &Keys) -> Result<(), ErrorInfo> {
    Ok(())
}

async fn fetch(s: &MockServer) -> Result<Keys, midea_cloud::FetchError> {
    fetch_keys(&cloud(s), own(), DEVICE, accept, LIMIT).await
}

#[tokio::test]
async fn fetches_token_and_key_with_little_endian_udpid() {
    let s = MockServer::start().await;
    login_ok(&s).await;
    token_ok(&s, false, "a1", "b2").await;
    let keys = fetch(&s).await.unwrap();
    assert_eq!(keys.token(), "a1".repeat(64));
    assert_eq!(keys.key(), "b2".repeat(32));
}

#[tokio::test]
async fn falls_back_to_big_endian_when_the_unit_rejects_the_first_pair() {
    let s = MockServer::start().await;
    login_ok(&s).await;
    token_ok(&s, false, "a1", "b2").await;
    token_ok(&s, true, "c3", "d4").await;
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let verify = async move |k: &Keys| {
        c.fetch_add(1, Ordering::SeqCst);
        if k.token().starts_with("a1") {
            Err(ErrorInfo {
                code: ErrorCode::Auth,
                detail: Some("handshake_failed".into()),
            })
        } else {
            Ok(())
        }
    };
    let keys = fetch_keys(&cloud(&s), own(), DEVICE, verify, LIMIT)
        .await
        .unwrap();
    assert_eq!(keys.token(), "c3".repeat(64));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn both_pairs_rejected_by_the_unit_is_keys_rejected() {
    let s = MockServer::start().await;
    login_ok(&s).await;
    token_ok(&s, false, "a1", "b2").await;
    token_ok(&s, true, "c3", "d4").await;
    let reject = async |_: &Keys| {
        Err(ErrorInfo {
            code: ErrorCode::Auth,
            detail: Some("handshake_failed".into()),
        })
    };
    let e = fetch_keys(&cloud(&s), own(), DEVICE, reject, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_keys_rejected"));
    assert!(!e.lan);
}

#[tokio::test]
async fn unit_unreachable_is_a_lan_error_and_stops() {
    let s = MockServer::start().await;
    login_ok(&s).await;
    token_ok(&s, false, "a1", "b2").await;
    let down = async |_: &Keys| {
        Err(ErrorInfo {
            code: ErrorCode::Unreachable,
            detail: Some("connect_timeout".into()),
        })
    };
    let e = fetch_keys(&cloud(&s), own(), DEVICE, down, LIMIT)
        .await
        .unwrap_err();
    assert!(e.lan);
    assert_eq!(e.err.code, ErrorCode::Unreachable);
    assert_eq!(e.err.detail.as_deref(), Some("connect_timeout"));
}

#[tokio::test]
async fn wrong_password() {
    let s = MockServer::start().await;
    alias("/v1/user/login/id/get")
        .respond_with(ok_body(json!({"loginId": "dummy-login-id"})))
        .mount(&s)
        .await;
    alias("/mj/user/login")
        .respond_with(fail_body(3101))
        .mount(&s)
        .await;
    let e = fetch(&s).await.unwrap_err();
    assert_eq!(e.err.code, ErrorCode::Auth);
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_wrong_password"));
}

#[tokio::test]
async fn unknown_account() {
    let s = MockServer::start().await;
    alias("/v1/user/login/id/get")
        .respond_with(fail_body(3102))
        .expect(1)
        .mount(&s)
        .await;
    let e = fetch(&s).await.unwrap_err();
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_unknown_account"));
}

#[tokio::test]
async fn device_not_found_by_code_or_by_empty_tokenlist() {
    let s = MockServer::start().await;
    login_ok(&s).await;
    alias("/v1/iot/secure/getToken")
        .respond_with(fail_body(3201))
        .expect(1)
        .mount(&s)
        .await;
    let e = fetch(&s).await.unwrap_err();
    assert_eq!(
        e.err.detail.as_deref(),
        Some("midea_cloud_device_not_found")
    );

    let s = MockServer::start().await;
    login_ok(&s).await;
    alias("/v1/iot/secure/getToken")
        .respond_with(ok_body(
            json!({"tokenlist": [token_entry("ffff", "a1", "b2")]}),
        ))
        .expect(2) // both byte orders asked, neither listed
        .mount(&s)
        .await;
    let e = fetch(&s).await.unwrap_err();
    assert_eq!(
        e.err.detail.as_deref(),
        Some("midea_cloud_device_not_found")
    );
}

#[tokio::test]
async fn malformed_token_entries_are_bad_reply() {
    let s = MockServer::start().await;
    login_ok(&s).await;
    let udp = udpid(DEVICE, false).unwrap();
    alias("/v1/iot/secure/getToken")
        .respond_with(ok_body(
            json!({"tokenlist": [{"udpId": udp, "token": "short", "key": "b2".repeat(32)}]}),
        ))
        .mount(&s)
        .await;
    let e = fetch(&s).await.unwrap_err();
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_bad_reply"));
}

#[tokio::test]
async fn malformed_json_is_bad_reply() {
    let s = MockServer::start().await;
    alias("/v1/user/login/id/get")
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>"))
        .mount(&s)
        .await;
    let e = fetch(&s).await.unwrap_err();
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_bad_reply"));
}

#[tokio::test]
async fn oversize_body_is_refused() {
    let s = MockServer::start().await;
    let huge = format!(
        r#"{{"code":"0","data":{{"loginId":"{}"}}}}"#,
        "x".repeat(midea_cloud::MAX_BODY + 1)
    );
    alias("/v1/user/login/id/get")
        .respond_with(ResponseTemplate::new(200).set_body_string(huge))
        .mount(&s)
        .await;
    let e = fetch(&s).await.unwrap_err();
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_bad_reply"));
}

#[tokio::test]
async fn http_errors_map_to_unavailable_or_rate_limited() {
    for (status, token) in [
        (500, "midea_cloud_unavailable"),
        (503, "midea_cloud_unavailable"),
        (404, "midea_cloud_unavailable"),
        (429, "midea_cloud_rate_limited"),
    ] {
        let s = MockServer::start().await;
        alias("/v1/user/login/id/get")
            .respond_with(ResponseTemplate::new(status))
            .expect(1) // no retry
            .mount(&s)
            .await;
        let e = fetch(&s).await.unwrap_err();
        assert_eq!(e.err.code, ErrorCode::Remote, "{status}");
        assert_eq!(e.err.detail.as_deref(), Some(token), "{status}");
    }
}

#[tokio::test]
async fn connection_refused_is_unreachable_with_a_hint_token() {
    // A port nothing listens on.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let c = Cloud::with_client(&format!("http://127.0.0.1:{port}"), http());
    let e = fetch_keys(&c, own(), DEVICE, accept, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(e.err.code, ErrorCode::Unreachable);
    assert!(!e.lan);
    assert_eq!(e.err.detail.as_deref(), Some("connection_refused"));
}

#[tokio::test]
async fn overall_limit_bounds_the_whole_fetch() {
    let s = MockServer::start().await;
    alias("/v1/user/login/id/get")
        .respond_with(ok_body(json!({"loginId": "x"})).set_delay(Duration::from_secs(5)))
        .mount(&s)
        .await;
    let t = Instant::now();
    let e = fetch_keys(
        &cloud(&s),
        own(),
        DEVICE,
        accept,
        Duration::from_millis(300),
    )
    .await
    .unwrap_err();
    assert!(t.elapsed() < Duration::from_secs(3));
    assert_eq!(e.err.code, ErrorCode::Unreachable);
    assert_eq!(e.err.detail.as_deref(), Some("timeout"));
}

#[tokio::test]
async fn reply_carries_id_and_never_the_keys() {
    let ok = midea_cloud::reply(9, &Ok(()));
    assert_eq!(ok, json!({"id": 9, "ok": true}));
    let err = midea_cloud::reply(
        9,
        &Err(midea_cloud::FetchError {
            lan: true,
            err: ErrorInfo {
                code: ErrorCode::Unreachable,
                detail: Some("no_route".into()),
            },
            regions: vec!["DE"],
        }),
    );
    assert_eq!(
        err,
        json!({"id": 9, "err": {"code": "unreachable", "detail": "no_route"}, "lan": true})
    );
}

// ---------- Default path: NetHome Plus with msmart-ng's public accounts ----------

#[test]
fn public_defaults_match_msmart() {
    let n = &vectors()["nethome"];
    assert_eq!(midea_cloud::NETHOME_BASE_URL, s(&n["base_url"]));
    assert_eq!(midea_cloud::NETHOME_APP_ID, s(&n["app_id"]));
    assert_eq!(midea_cloud::NETHOME_APP_KEY, s(&n["app_key"]));
    // msmart-ng defaults to US; ac-bar starts with DE (the shared US account is locked out by
    // overuse, 2026-12-11), so ours is deliberately different.
    assert_eq!(s(&n["default_region"]), "US");
    assert_eq!(midea_cloud::DEFAULT_REGION, "DE");
    let want = n["default_accounts"].as_object().unwrap();
    assert_eq!(midea_cloud::DEFAULT_ACCOUNTS.len(), want.len());
    for (r, a, p) in midea_cloud::DEFAULT_ACCOUNTS {
        assert_eq!(want[*r], json!([a, p]), "{r}");
    }
}

#[test]
fn nethome_sign_and_password_match_msmart() {
    let n = &vectors()["nethome"];
    for v in n["sign"].as_array().unwrap() {
        let url = s(&v["url"]);
        // urlparse(url).path
        let path = match url.split_once("://") {
            Some((_, rest)) => &rest[rest.find('/').unwrap()..],
            None => url,
        };
        let fields: BTreeMap<&str, String> = v["body"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, x)| (k.as_str(), s(x).to_string()))
            .collect();
        assert_eq!(nethome_sign(path, &fields), s(&v["sign"]), "{v}");
    }
    for v in n["password"].as_array().unwrap() {
        let (id, pw) = (s(&v["login_id"]), s(&v["password"]));
        assert_eq!(nethome_password_hash(id, pw), s(&v["password_hash"]), "{v}");
    }
}

#[test]
fn nethome_envelope_parses_and_maps_codes() {
    let d = midea_cloud::parse_nethome(br#"{"errorCode":"0","msg":"ok","result":{"a":1}}"#);
    assert_eq!(d.unwrap(), json!({"a": 1}));
    let d = midea_cloud::parse_nethome(br#"{"errorCode":0,"result":{"a":2}}"#);
    assert_eq!(d.unwrap(), json!({"a": 2}));
    let e = midea_cloud::parse_nethome(br#"{"errorCode":"3201","msg":"echo"}"#).unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("midea_cloud_device_not_found"));
    for body in [
        &br#"{"errorCode":0}"#[..],
        br#"{"code":0,"data":{}}"#,
        b"<html>",
    ] {
        let e = midea_cloud::parse_nethome(body).unwrap_err();
        assert_eq!(e.detail.as_deref(), Some("midea_cloud_bad_reply"));
    }
}

#[test]
fn request_without_account_uses_the_default_region() {
    let v = json!({"id": 1, "host": "192.168.1.50", "device_id": "20015998343868"});
    let r = req(v.clone()).unwrap();
    assert!(matches!(r.check().unwrap().2, Login::Default("DE")));
    let mut d = v.clone();
    d["region"] = json!("de");
    let d = req(d).unwrap();
    assert!(matches!(d.check().unwrap().2, Login::Default("DE")));
    // Empty strings count as "not given" (the UI sends blanks for the closed disclosure).
    let mut b = v.clone();
    b["account"] = json!(" ");
    b["password"] = json!("");
    let b = req(b).unwrap();
    assert!(matches!(b.check().unwrap().2, Login::Default("DE")));
    let mut bad = v.clone();
    bad["region"] = json!("BR");
    let e = req(bad).unwrap().check().unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("midea_cloud_region_invalid"));
    // Account and password go together, as in msmart-ng.
    let mut a = v.clone();
    a["account"] = json!(ACCOUNT);
    let e = req(a).unwrap().check().unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("midea_cloud_password_missing"));
    let mut p = v;
    p["password"] = json!(PASSWORD);
    let e = req(p).unwrap().check().unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("midea_cloud_account_missing"));
}

fn form(r: &Request) -> BTreeMap<String, String> {
    form_urlencoded::parse(&r.body).into_owned().collect()
}

/// NetHome requests: a form whose `sign` is the oracle's signature over every other field.
struct NetSigned;
impl wiremock::Match for NetSigned {
    fn matches(&self, r: &Request) -> bool {
        let mut f = form(r);
        let Some(sig) = f.remove("sign") else {
            return false;
        };
        let fields: BTreeMap<&str, String> =
            f.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        f.get("appId").map(String::as_str) == Some("1017")
            && nethome_sign(r.url.path(), &fields) == sig
    }
}

struct FormAt(&'static str, String);
impl wiremock::Match for FormAt {
    fn matches(&self, r: &Request) -> bool {
        form(r).get(self.0) == Some(&self.1)
    }
}

/// Records every request's `deviceId` (one per fetch, like msmart-ng's per-process id).
struct DeviceIds(Arc<Mutex<Vec<String>>>);
impl wiremock::Match for DeviceIds {
    fn matches(&self, r: &Request) -> bool {
        if let Some(d) = form(r).get("deviceId") {
            self.0.lock().unwrap().push(d.clone());
        }
        true
    }
}

fn net_ok(result: Value) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .set_body_json(json!({"errorCode": "0", "msg": "ok", "result": result}))
}

fn net_fail(code: i64) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"errorCode": code.to_string(), "msg": "x"}))
}

fn net(p: &str) -> wiremock::MockBuilder {
    Mock::given(method("POST")).and(path(p)).and(NetSigned)
}

fn default_account(region: &str) -> (&'static str, &'static str) {
    let (_, a, p) = midea_cloud::DEFAULT_ACCOUNTS
        .iter()
        .find(|(r, _, _)| *r == region)
        .unwrap();
    (a, p)
}

async fn net_login_ok(s: &MockServer, region: &str, ids: &Arc<Mutex<Vec<String>>>) {
    let (account, password) = default_account(region);
    net("/v1/user/login/id/get")
        .and(FormAt("loginAccount", account.into()))
        .and(FormAt("sessionId", String::new()))
        .and(DeviceIds(ids.clone()))
        .respond_with(net_ok(json!({"loginId": "dummy-login-id"})))
        .expect(1)
        .mount(s)
        .await;
    net("/v1/user/login")
        .and(FormAt("loginAccount", account.into()))
        .and(FormAt(
            "password",
            nethome_password_hash("dummy-login-id", password),
        ))
        .and(DeviceIds(ids.clone()))
        .respond_with(net_ok(json!({"sessionId": "dummy-session"})))
        .expect(1)
        .mount(s)
        .await;
}

async fn net_token_ok(s: &MockServer, big: bool, t: &str, k: &str, ids: &Arc<Mutex<Vec<String>>>) {
    let udp = udpid(DEVICE, big).unwrap();
    net("/v1/iot/secure/getToken")
        .and(FormAt("udpid", udp.clone()))
        .and(FormAt("applianceCodes", DEVICE.to_string()))
        .and(FormAt("sessionId", "dummy-session".into()))
        .and(DeviceIds(ids.clone()))
        .respond_with(net_ok(json!({"tokenlist": [token_entry(&udp, t, k)]})))
        .expect(1)
        .mount(s)
        .await;
}

#[tokio::test]
async fn default_path_fetches_with_the_public_us_account_and_one_device_id() {
    let s = MockServer::start().await;
    let ids = Arc::new(Mutex::new(Vec::new()));
    net_login_ok(&s, "US", &ids).await;
    net_token_ok(&s, false, "a1", "b2", &ids).await;
    let keys = fetch_keys(&cloud(&s), Login::Default("US"), DEVICE, accept, LIMIT)
        .await
        .unwrap();
    assert_eq!(keys.token(), "a1".repeat(64));
    assert_eq!(keys.key(), "b2".repeat(32));
    let ids = ids.lock().unwrap();
    assert!(ids.len() >= 3, "{ids:?}");
    assert!(ids.iter().all(|d| d == &ids[0] && d.len() == 16), "{ids:?}");
}

#[tokio::test]
async fn default_path_uses_the_chosen_region_and_falls_back_to_big_endian() {
    let s = MockServer::start().await;
    let ids = Arc::new(Mutex::new(Vec::new()));
    net_login_ok(&s, "DE", &ids).await;
    net_token_ok(&s, false, "a1", "b2", &ids).await;
    net_token_ok(&s, true, "c3", "d4", &ids).await;
    let verify = async |k: &Keys| {
        if k.token().starts_with("a1") {
            Err(ErrorInfo {
                code: ErrorCode::Auth,
                detail: Some("handshake_failed".into()),
            })
        } else {
            Ok(())
        }
    };
    let keys = fetch_keys(&cloud(&s), Login::Default("DE"), DEVICE, verify, LIMIT)
        .await
        .unwrap();
    assert_eq!(keys.token(), "c3".repeat(64));
}

#[tokio::test]
async fn refused_public_account_is_never_wrong_password() {
    for code in [3101, 3102] {
        let s = MockServer::start().await;
        net("/v1/user/login/id/get")
            .respond_with(net_ok(json!({"loginId": "dummy-login-id"})))
            .mount(&s)
            .await;
        net("/v1/user/login")
            .respond_with(net_fail(code))
            .expect(3) // every region refused once, none twice
            .mount(&s)
            .await;
        let e = fetch_keys(&cloud(&s), Login::Default("US"), DEVICE, accept, LIMIT)
            .await
            .unwrap_err();
        assert_eq!(e.err.code, ErrorCode::Remote, "{code}");
        assert_eq!(
            e.err.detail.as_deref(),
            Some("midea_cloud_default_refused"),
            "{code}"
        );
    }
}

#[tokio::test]
async fn default_path_device_not_found_and_rate_limit() {
    let s = MockServer::start().await;
    let ids = Arc::new(Mutex::new(Vec::new()));
    net_login_ok(&s, "US", &ids).await;
    net("/v1/iot/secure/getToken")
        .respond_with(net_fail(3201))
        .expect(1)
        .mount(&s)
        .await;
    let e = fetch_keys(&cloud(&s), Login::Default("US"), DEVICE, accept, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(
        e.err.detail.as_deref(),
        Some("midea_cloud_device_not_found")
    );
    assert_eq!(e.regions, ["US"], "device_not_found never hops");

    let s = MockServer::start().await;
    net("/v1/user/login/id/get")
        .respond_with(net_fail(7610))
        .expect(3) // US, DE, KR once each
        .mount(&s)
        .await;
    let e = fetch_keys(&cloud(&s), Login::Default("US"), DEVICE, accept, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_rate_limited"));
}

#[tokio::test]
async fn default_path_http_errors_are_not_retried() {
    let s = MockServer::start().await;
    net("/v1/user/login/id/get")
        .respond_with(ResponseTemplate::new(502))
        .expect(3) // one attempt per region, never a retry of the same one
        .mount(&s)
        .await;
    let e = fetch_keys(&cloud(&s), Login::Default("US"), DEVICE, accept, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_unavailable"));
}

/// A chunked reply with no Content-Length: the cap must hold while streaming.
#[tokio::test]
async fn oversize_chunked_body_without_length_is_refused() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = sock.read(&mut buf).await;
        let _ = sock
            .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
            .await;
        // Valid JSON over the cap: only the cap can refuse it (without it, login would go on).
        let body = format!(
            r#"{{"errorCode":"0","result":{{"loginId":"{}"}}}}"#,
            "x".repeat(96 * 1024)
        );
        for chunk in body.as_bytes().chunks(16 * 1024) {
            let _ = sock
                .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                .await;
            let _ = sock.write_all(chunk).await;
            let _ = sock.write_all(b"\r\n").await;
        }
        let _ = sock.write_all(b"0\r\n\r\n").await;
    });
    let c = Cloud::with_client(&format!("http://{addr}"), http());
    let e = fetch_keys(&c, Login::Default("US"), DEVICE, accept, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_bad_reply"));
}

// ---------- Pending slot lifecycle ----------

fn keys() -> Keys {
    Keys::new(&"a1".repeat(64), &"b2".repeat(32)).unwrap()
}

#[test]
fn pending_returns_keys_for_the_same_device_within_the_ttl() {
    let now = Instant::now();
    let mut p = Pending::default();
    p.put(42, keys(), now);
    assert_eq!(
        p.get(42, now + Duration::from_secs(60)).unwrap().token(),
        keys().token()
    );
    assert!(p.get(43, now).is_none(), "bound to the device id");
    assert!(p.get(42, now + PENDING_TTL).is_none(), "expired");
}

#[test]
fn pending_clear_and_new_put_replace_the_slot() {
    let now = Instant::now();
    let mut p = Pending::default();
    p.put(42, keys(), now);
    p.clear();
    assert!(p.get(42, now).is_none());
    assert!(!p.is_set());
    p.put(42, keys(), now);
    p.put(
        7,
        Keys::new(&"c3".repeat(64), &"d4".repeat(32)).unwrap(),
        now,
    );
    assert!(p.get(42, now).is_none());
    assert!(p.get(7, now).is_some());
}

#[test]
fn pending_timer_clears_only_its_own_generation() {
    let now = Instant::now();
    let mut p = Pending::default();
    let old = p.put(42, keys(), now);
    let new = p.put(42, keys(), now);
    assert_ne!(old, new);
    p.expire(old);
    assert!(p.is_set(), "a stale timer must not clear a newer fetch");
    p.expire(new);
    assert!(!p.is_set());
}

#[test]
fn every_detail_token_has_locale_copy() {
    let en: Value = serde_json::from_str(include_str!("../locales/en.json")).unwrap();
    for t in DETAIL_TOKENS {
        assert!(en.get(format!("error.detail.{t}")).is_some(), "{t}");
    }
}

// ---------- Fix wave ----------

/// The production policy minus `https_only` (wiremock speaks plain http).
fn strict_http() -> reqwest::Client {
    ac_bar::net::cloud_client_builder()
        .https_only(false)
        .no_proxy()
        .build()
        .unwrap()
}

#[tokio::test]
async fn redirects_are_never_followed_and_are_unavailable() {
    for status in [302u16, 307, 308] {
        let s = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/user/login/id/get"))
            .respond_with(
                ResponseTemplate::new(status)
                    .insert_header("Location", format!("{}/elsewhere", s.uri())),
            )
            .expect(3) // unavailable: each region once
            .mount(&s)
            .await;
        Mock::given(path("/elsewhere"))
            .respond_with(net_ok(json!({"loginId": "x"})))
            .expect(0) // the login body (hashes, session) is never resent
            .mount(&s)
            .await;
        let c = Cloud::with_client(&s.uri(), strict_http());
        let e = fetch_keys(&c, Login::Default("US"), DEVICE, accept, LIMIT)
            .await
            .unwrap_err();
        assert_eq!(e.err.code, ErrorCode::Remote, "{status}");
        assert_eq!(
            e.err.detail.as_deref(),
            Some("midea_cloud_unavailable"),
            "{status}"
        );
    }
}

#[tokio::test]
async fn production_cloud_client_refuses_plain_http() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(net_ok(json!({"loginId": "x"})))
        .expect(0)
        .mount(&s)
        .await;
    let c = Cloud::with_client(
        &s.uri(),
        ac_bar::net::cloud_client_builder()
            .no_proxy()
            .build()
            .unwrap(),
    );
    let e = fetch_keys(&c, Login::Default("US"), DEVICE, accept, LIMIT)
        .await
        .unwrap_err();
    assert!(!e.lan);
}

#[tokio::test]
async fn cloud_error_after_the_unit_rejected_the_first_pair_is_keys_rejected() {
    let s = MockServer::start().await;
    login_ok(&s).await;
    token_ok(&s, false, "a1", "b2").await;
    alias("/v1/iot/secure/getToken")
        .and(BodyAt("/udpid", json!(udpid(DEVICE, true).unwrap())))
        .respond_with(fail_body(3201))
        .expect(1)
        .mount(&s)
        .await;
    let reject = async |_: &Keys| {
        Err(ErrorInfo {
            code: ErrorCode::Auth,
            detail: Some("handshake_failed".into()),
        })
    };
    let e = fetch_keys(&cloud(&s), own(), DEVICE, reject, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(e.err.code, ErrorCode::Auth);
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_keys_rejected"));
}

#[test]
fn demo_keys_are_bound_to_the_requested_unit() {
    let r = req(json!({"id": 1, "host": "192.168.1.50", "device_id": " 2 "})).unwrap();
    let (id, _) = midea_cloud::demo_keys(&r).unwrap();
    assert_eq!(id, 2);
    let bad = req(json!({"id": 1, "host": "192.168.1.50", "device_id": "x"})).unwrap();
    assert!(midea_cloud::demo_keys(&bad).is_none());
}

#[test]
fn passwords_must_be_ascii_and_fit() {
    let check = |pw: &str| {
        let mut v = base_req();
        v["password"] = json!(pw);
        req(v).unwrap().check().err().and_then(|e| e.detail)
    };
    // msmart-ng encodes the password as ASCII and raises on anything else.
    assert_eq!(
        check("senha-çã").as_deref(),
        Some("midea_cloud_password_unsupported")
    );
    assert_eq!(
        check("pässword").as_deref(),
        Some("midea_cloud_password_unsupported")
    );
    assert_eq!(
        check(&"x".repeat(257)).as_deref(),
        Some("midea_cloud_password_too_long")
    );
    assert_eq!(check(&"x".repeat(256)), None);
    assert_eq!(check("p@ss word!~").as_deref(), None);
}

// ---------- CloudFlow: the host's fetch bookkeeping (pure) ----------

fn ok_done() -> Result<(u64, Keys), midea_cloud::FetchError> {
    Ok((42, keys()))
}

#[test]
fn flow_one_fetch_at_a_time_and_a_new_fetch_clears_waiting_keys() {
    let now = Instant::now();
    let mut f = midea_cloud::CloudFlow::default();
    assert!(f.start(1));
    assert!(!f.start(2), "busy");
    let (reply, gen) = f.done(1, ok_done(), now).unwrap();
    assert_eq!(reply, json!({"id": 1, "ok": true}));
    assert!(gen.is_some());
    assert!(f.pending().get(42, now).is_some());
    assert!(f.start(3));
    assert!(f.pending().get(42, now).is_none(), "a new fetch clears");
}

#[test]
fn flow_drops_stale_results_after_close_or_reload() {
    let now = Instant::now();
    let mut f = midea_cloud::CloudFlow::default();
    assert!(f.start(1));
    f.forget(); // setup closed / page reloaded while fetching
    assert!(f.done(1, ok_done(), now).is_none(), "disowned reply");
    assert!(f.pending().get(42, now).is_none());
    assert!(f.start(2), "no longer busy");
    assert!(f.done(9, ok_done(), now).is_none(), "other id");
    assert!(f.pending().get(42, now).is_none());
}

#[test]
fn flow_errors_reply_without_keys_and_saved_or_timer_clear() {
    let now = Instant::now();
    let mut f = midea_cloud::CloudFlow::default();
    f.start(1);
    let e = midea_cloud::FetchError {
        lan: false,
        err: ErrorInfo {
            code: ErrorCode::Remote,
            detail: Some("midea_cloud_unavailable".into()),
        },
        regions: vec![],
    };
    let (reply, gen) = f.done(1, Err(e), now).unwrap();
    assert_eq!(reply["err"]["detail"], json!("midea_cloud_unavailable"));
    assert!(gen.is_none());
    f.start(2);
    let (_, gen) = f.done(2, ok_done(), now).unwrap();
    f.saved();
    assert!(
        f.pending().get(42, now).is_none(),
        "cleared after a successful save"
    );
    f.start(3);
    let (_, g3) = f.done(3, ok_done(), now).unwrap();
    f.expire(gen.unwrap());
    assert!(f.pending().get(42, now).is_some(), "old timer");
    f.expire(g3.unwrap());
    assert!(f.pending().get(42, now).is_none());
}

// ---------- Region fallback (bounded single pass) ----------

/// `/v1/user/login/id/get` for one region's public account answering `t`, called `n` times.
async fn region_login(s: &MockServer, region: &str, t: ResponseTemplate, n: u64) {
    net("/v1/user/login/id/get")
        .and(FormAt("loginAccount", default_account(region).0.into()))
        .respond_with(t)
        .expect(n)
        .mount(s)
        .await;
}

#[tokio::test]
async fn rate_limited_us_falls_back_to_de() {
    let s = MockServer::start().await;
    let ids = Arc::new(Mutex::new(Vec::new()));
    region_login(&s, "US", net_fail(7610), 1).await;
    net_login_ok(&s, "DE", &ids).await;
    net_token_ok(&s, false, "d1", "e2", &ids).await;
    region_login(&s, "KR", net_fail(7610), 0).await;
    let keys = fetch_keys(&cloud(&s), Login::Default("US"), DEVICE, accept, LIMIT)
        .await
        .unwrap();
    assert_eq!(keys.token(), "d1".repeat(64), "DE's pair");
}

#[tokio::test]
async fn http_429_then_refused_then_kr_succeeds() {
    let s = MockServer::start().await;
    let ids = Arc::new(Mutex::new(Vec::new()));
    region_login(&s, "US", ResponseTemplate::new(429), 1).await;
    region_login(&s, "DE", net_ok(json!({"loginId": "dummy-login-id"})), 1).await;
    net("/v1/user/login")
        .and(FormAt("loginAccount", default_account("DE").0.into()))
        .respond_with(net_fail(3101)) // default_refused
        .expect(1)
        .mount(&s)
        .await;
    net_login_ok(&s, "KR", &ids).await;
    net_token_ok(&s, false, "f3", "a4", &ids).await;
    let keys = fetch_keys(&cloud(&s), Login::Default("US"), DEVICE, accept, LIMIT)
        .await
        .unwrap();
    assert_eq!(keys.token(), "f3".repeat(64));
}

#[tokio::test]
async fn all_regions_rate_limited_returns_the_last_error_after_one_pass() {
    let s = MockServer::start().await;
    net("/v1/user/login/id/get")
        .respond_with(net_fail(7610))
        .expect(3)
        .mount(&s)
        .await;
    let e = fetch_keys(&cloud(&s), Login::Default("DE"), DEVICE, accept, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_rate_limited"));
    // Ring order from the chosen region, each exactly once.
    assert_eq!(e.regions, ["DE", "KR", "US"]);
}

#[test]
fn hop_order_starts_at_the_chosen_region_and_never_repeats() {
    assert_eq!(midea_cloud::hop_order("US"), ["US", "DE", "KR"]);
    assert_eq!(midea_cloud::hop_order("DE"), ["DE", "KR", "US"]);
    assert_eq!(midea_cloud::hop_order("KR"), ["KR", "US", "DE"]);
}

#[tokio::test]
async fn own_account_never_hops() {
    for code in [3101, 7610] {
        let s = MockServer::start().await;
        alias("/v1/user/login/id/get")
            .respond_with(ok_body(json!({"loginId": "dummy-login-id"})))
            .expect(1)
            .mount(&s)
            .await;
        alias("/mj/user/login")
            .respond_with(fail_body(code))
            .expect(1)
            .mount(&s)
            .await;
        // No NetHome request at all.
        Mock::given(path("/v1/user/login/id/get"))
            .respond_with(net_ok(json!({"loginId": "x"})))
            .expect(0)
            .mount(&s)
            .await;
        let e = fetch(&s).await.unwrap_err();
        assert!(e.regions.is_empty(), "{code}");
    }
}

#[tokio::test]
async fn network_errors_never_hop() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let c = Cloud::with_client(&format!("http://127.0.0.1:{port}"), http());
    let e = fetch_keys(&c, Login::Default("US"), DEVICE, accept, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(e.err.detail.as_deref(), Some("connection_refused"));
    assert_eq!(e.regions, ["US"]);
}

#[tokio::test]
async fn no_new_hop_when_the_budget_is_nearly_spent() {
    let s = MockServer::start().await;
    region_login(
        &s,
        "US",
        net_fail(7610).set_delay(Duration::from_millis(1200)),
        1,
    )
    .await;
    region_login(&s, "DE", net_fail(7610), 0).await;
    region_login(&s, "KR", net_fail(7610), 0).await;
    let budget = midea_cloud::HOP_MIN_BUDGET + Duration::from_millis(600);
    let e = fetch_keys(&cloud(&s), Login::Default("US"), DEVICE, accept, budget)
        .await
        .unwrap_err();
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_rate_limited"));
    assert_eq!(e.regions, ["US"]);
}

#[tokio::test]
async fn a_different_error_per_region_returns_the_last_one() {
    let s = MockServer::start().await;
    region_login(&s, "US", net_fail(7610), 1).await; // rate_limited
    region_login(&s, "DE", ResponseTemplate::new(502), 1).await; // unavailable
    region_login(&s, "KR", net_ok(json!({"loginId": "dummy-login-id"})), 1).await;
    net("/v1/user/login")
        .and(FormAt("loginAccount", default_account("KR").0.into()))
        .respond_with(net_fail(3101)) // default_refused
        .expect(1)
        .mount(&s)
        .await;
    let e = fetch_keys(&cloud(&s), Login::Default("US"), DEVICE, accept, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_default_refused"));
    assert_eq!(e.regions, ["US", "DE", "KR"]);
}

#[tokio::test]
async fn keys_rejected_by_the_unit_after_a_hop_stops_there() {
    let s = MockServer::start().await;
    let ids = Arc::new(Mutex::new(Vec::new()));
    region_login(&s, "US", net_fail(7610), 1).await;
    net_login_ok(&s, "DE", &ids).await;
    net_token_ok(&s, false, "a1", "b2", &ids).await;
    net_token_ok(&s, true, "c3", "d4", &ids).await;
    region_login(&s, "KR", net_ok(json!({"loginId": "x"})), 0).await;
    let reject = async |_: &Keys| {
        Err(ErrorInfo {
            code: ErrorCode::Auth,
            detail: Some("handshake_failed".into()),
        })
    };
    let e = fetch_keys(&cloud(&s), Login::Default("US"), DEVICE, reject, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(e.err.detail.as_deref(), Some("midea_cloud_keys_rejected"));
    assert_eq!(
        e.regions,
        ["US", "DE"],
        "the unit, not the account: never hop"
    );
}
