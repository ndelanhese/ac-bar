use ac_bar::drivers::tuya_ir::{sign, sign_with_headers, TuyaCreds, TuyaIrDriver};
use ac_bar::model::{AcState, Command, ErrorCode, FanSpeed, Mode, Source};
use ac_bar::store::StateStore;
use serde_json::json;
use std::sync::Arc;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CMD_PATH: &str = "/v1.0/infrareds/hub1/air-conditioners/rem1/scenes/command";
const NOW: i64 = 1_700_000_000;

fn token_ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "success": true, "t": 1,
        "result": {"access_token": "tok", "expire_time": 7200, "refresh_token": "r", "uid": "u"}
    }))
}
fn api_ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"success": true, "result": true, "t": 1}))
}
fn token_invalid() -> ResponseTemplate {
    ResponseTemplate::new(200)
        .set_body_json(json!({"success": false, "code": 1010, "msg": "token invalid", "t": 1}))
}

fn driver(base: &str, dir: &tempfile::TempDir) -> (TuyaIrDriver, Arc<StateStore>) {
    let store = Arc::new(StateStore::load(&dir.path().join("state.json")).unwrap());
    let creds = TuyaCreds {
        access_id: "id".into(),
        access_secret: "secret".into(),
        base_url: base.into(),
    };
    let d = TuyaIrDriver::new(creds, "hub1".into(), "rem1".into(), store.clone())
        .with_clock(|| NOW)
        .with_http_client(ac_bar::net::client_builder().no_proxy().build().unwrap());
    (d, store)
}

async fn mount_token(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/v1.0/token"))
        .respond_with(token_ok())
        .mount(server)
        .await;
}

async fn count(server: &MockServer, p: &str) -> usize {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == p)
        .count()
}

#[test]
fn sign_matches_tuya_doc_vector() {
    // Worked examples from https://developer.tuya.com/en/docs/iot/new-singnature?id=Kbw0q34cs2e5g
    let hdrs = "area_id:29a33e8796834b1efa6\ncall_id:8afdb70ab2ed11eb85290242ac130003\n";
    let (cid, secret) = ("1KAD46OrT9HafiKdsXeg", "4OHBOnWOqaEC1mWXOpVL3yV50s0qGSRC");
    let nonce = "5138cc3a9033d69856923fd07b491173";
    assert_eq!(
        sign_with_headers(
            "GET",
            "/v1.0/token?grant_type=1",
            "",
            1588925778000,
            nonce,
            cid,
            secret,
            None,
            hdrs
        ),
        "9E48A3E93B302EEECC803C7241985D0A34EB944F40FB573C7B5C2A82158AF13E"
    );
    assert_eq!(
        sign_with_headers(
            "GET",
            "/v2.0/apps/schema/users?page_no=1&page_size=50",
            "",
            1588925778000,
            nonce,
            cid,
            secret,
            Some("3f4eda2bdec17232f67c0b188af3eec1"),
            hdrs
        ),
        "AE4481C692AA80B25F3A7E12C3A5FD9BBF6251539DD78E565A1A72A508A88784"
    );
    // No-headers path (the one used on the wire). Inputs: the doc's client_id, secret, t=1588925778000 and
    // nonce, with an EMPTY Signature-Headers block, i.e. stringToSign = "GET\n<sha256(empty)>\n\n<path>".
    // Expected values were not published by the doc: computed independently with Python hmac/hashlib
    // (HMAC-SHA256(client_id + [token] + t + nonce + stringToSign, secret).hexdigest().upper()), and also
    // recomputed by the reviewer for the token case.
    assert_eq!(
        sign(
            "GET",
            "/v1.0/token?grant_type=1",
            "",
            1588925778000,
            nonce,
            cid,
            secret,
            None
        ),
        "3206F74CBFC2869794FD3013C44F18166BE22AB1FB5FF66F513212264F67F681"
    );
    assert_eq!(
        sign(
            "GET",
            "/v2.0/apps/schema/users?page_no=1&page_size=50",
            "",
            1588925778000,
            nonce,
            cid,
            secret,
            Some("3f4eda2bdec17232f67c0b188af3eec1")
        ),
        "F858D3153DBD4FFA94D59D56B00E2945430F33F0403B8BE575F3A13B1F2D3B47"
    );
}

#[tokio::test]
async fn expired_token_triggers_single_refresh_then_retry() {
    let server = MockServer::start().await;
    mount_token(&server).await;
    Mock::given(method("POST"))
        .and(path(CMD_PATH))
        .respond_with(token_invalid())
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(CMD_PATH))
        .respond_with(api_ok())
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (d, _) = driver(&server.uri(), &dir);
    let st = d.send(Command::SetPower(true)).await.unwrap();
    assert!(st.power);
    assert_eq!(count(&server, "/v1.0/token").await, 2); // initial + one refresh
    assert_eq!(count(&server, CMD_PATH).await, 2);
}

#[tokio::test]
async fn second_token_failure_becomes_auth() {
    let server = MockServer::start().await;
    mount_token(&server).await;
    Mock::given(method("POST"))
        .and(path(CMD_PATH))
        .respond_with(token_invalid())
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (d, store) = driver(&server.uri(), &dir);
    let err = d.send(Command::SetPower(true)).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Auth);
    assert_eq!(count(&server, "/v1.0/token").await, 2); // exactly one refresh
    assert_eq!(count(&server, CMD_PATH).await, 2);
    assert!(store.get("rem1").is_none()); // nothing persisted on failure
}

#[tokio::test]
async fn get_returns_last_sent_source() {
    let dir = tempfile::tempdir().unwrap();
    let (d, store) = driver("http://127.0.0.1:1", &dir); // no network
    let saved = AcState {
        power: true,
        temp_c: 22,
        mode: Mode::Heat,
        fan: FanSpeed::Low,
        source: Source::LastSent { at_unix: 42 },
    };
    store.put("rem1", &saved).unwrap();
    assert_eq!(d.get().await.unwrap(), saved);
    let dir2 = tempfile::tempdir().unwrap();
    let (d2, _) = driver("http://127.0.0.1:1", &dir2);
    assert!(matches!(
        d2.get().await.unwrap().source,
        Source::LastSent { .. }
    ));
}

#[tokio::test]
async fn send_persists_state_after_ok() {
    let server = MockServer::start().await;
    mount_token(&server).await;
    Mock::given(method("POST"))
        .and(path(CMD_PATH))
        .and(body_json(
            json!({"power": 0, "mode": 0, "temp": 30, "wind": 0}),
        ))
        .respond_with(api_ok())
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (d, store) = driver(&server.uri(), &dir);
    let st = d.send(Command::SetTemp(99)).await.unwrap(); // clamped to 30, body must carry 30
    assert_eq!(st.temp_c, 30);
    assert_eq!(st.source, Source::LastSent { at_unix: NOW });
    // reload from disk
    let reloaded = StateStore::load(&dir.path().join("state.json")).unwrap();
    assert_eq!(reloaded.get("rem1").unwrap(), st);
    assert_eq!(store.get("rem1").unwrap(), st);
}

fn token_n(tok: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "success": true, "t": 1,
        "result": {"access_token": tok, "expire_time": 7200, "refresh_token": "r", "uid": "u"}
    }))
}

fn sign_invalid() -> ResponseTemplate {
    ResponseTemplate::new(200)
        .set_body_json(json!({"success": false, "code": 1004, "msg": "sign invalid", "t": 1}))
}

#[tokio::test]
async fn retry_uses_new_token_and_requests_are_signed() {
    let server = MockServer::start().await;
    // first token fetch -> tok1, refresh -> tok2
    Mock::given(method("GET"))
        .and(path("/v1.0/token"))
        .respond_with(token_n("tok1"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1.0/token"))
        .respond_with(token_n("tok2"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(CMD_PATH))
        .and(header("access_token", "tok1"))
        .respond_with(token_invalid())
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(CMD_PATH))
        .and(header("access_token", "tok2"))
        .respond_with(api_ok())
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (d, _) = driver(&server.uri(), &dir);
    d.send(Command::SetPower(true)).await.unwrap();

    let reqs = server.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 4);
    let mut signs = Vec::new();
    for r in &reqs {
        let h = |k: &str| r.headers.get(k).map(|v| v.to_str().unwrap().to_string());
        assert_eq!(h("client_id").as_deref(), Some("id"));
        assert_eq!(h("sign_method").as_deref(), Some("HMAC-SHA256"));
        assert!(h("t").unwrap().len() == 13 && h("t").unwrap().chars().all(|c| c.is_ascii_digit()));
        let sig = h("sign").unwrap();
        assert_eq!(sig.len(), 64);
        assert_eq!(sig, sig.to_uppercase());
        signs.push(sig);
        if r.url.path() == "/v1.0/token" {
            assert!(h("access_token").is_none());
        } else {
            assert!(h("access_token").is_some());
        }
    }
    // retried command carries a new sign (new token is part of the signed message)
    assert_ne!(signs[1], signs[3]);
}

#[tokio::test]
async fn sign_invalid_is_retried_once_then_auth() {
    let server = MockServer::start().await;
    mount_token(&server).await;
    Mock::given(method("POST"))
        .and(path(CMD_PATH))
        .respond_with(sign_invalid())
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(CMD_PATH))
        .respond_with(api_ok())
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (d, _) = driver(&server.uri(), &dir);
    d.send(Command::SetPower(true)).await.unwrap();
    assert_eq!(count(&server, CMD_PATH).await, 2);

    let server = MockServer::start().await;
    mount_token(&server).await;
    Mock::given(method("POST"))
        .and(path(CMD_PATH))
        .respond_with(sign_invalid())
        .mount(&server)
        .await;
    let (d, _) = driver(&server.uri(), &dir);
    assert_eq!(
        d.send(Command::SetPower(true)).await.unwrap_err().code,
        ErrorCode::Auth
    );
    assert_eq!(count(&server, CMD_PATH).await, 2);
}

#[tokio::test]
async fn concurrent_expired_token_refreshes_once() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/token"))
        .respond_with(token_n("tok1"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1.0/token"))
        .respond_with(token_n("tok2"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(CMD_PATH))
        .and(header("access_token", "tok1"))
        .respond_with(token_invalid())
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(CMD_PATH))
        .and(header("access_token", "tok2"))
        .respond_with(api_ok())
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (d, _) = driver(&server.uri(), &dir);
    let (a, b) = tokio::join!(
        d.send(Command::SetPower(true)),
        d.send(Command::SetTemp(20))
    );
    a.unwrap();
    b.unwrap();
    assert_eq!(count(&server, "/v1.0/token").await, 2); // initial + exactly one refresh
}

#[tokio::test]
async fn unreachable_cloud_carries_a_hint_token() {
    // [RF 6] Transport failures carry a stable token (here: nobody listening on the port).
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = tempfile::tempdir().unwrap();
    let (d, _) = driver(&format!("http://127.0.0.1:{port}"), &dir);
    let e = d.send(Command::SetPower(true)).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Unreachable);
    assert_eq!(e.detail.as_deref(), Some("connection_refused"));
}

#[tokio::test]
async fn every_request_builds_a_fresh_http_client() {
    // reqwest reads the system proxy only when a client is built, and pooled connections go
    // stale across sleep / VPN toggles: each Tuya request gets its own client.
    use std::sync::atomic::{AtomicUsize, Ordering};
    let server = MockServer::start().await;
    mount_token(&server).await;
    Mock::given(method("POST"))
        .and(path(CMD_PATH))
        .respond_with(api_ok())
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(StateStore::load(&dir.path().join("state.json")).unwrap());
    let creds = TuyaCreds {
        access_id: "id".into(),
        access_secret: "secret".into(),
        base_url: server.uri(),
    };
    let built = Arc::new(AtomicUsize::new(0));
    let b = built.clone();
    let d = TuyaIrDriver::new(creds, "hub1".into(), "rem1".into(), store).with_http_factory(
        move || {
            b.fetch_add(1, Ordering::SeqCst);
            ac_bar::net::client_builder().no_proxy().build().unwrap()
        },
    );
    d.send(Command::SetPower(true)).await.unwrap(); // token fetch + command
    d.send(Command::SetPower(false)).await.unwrap(); // command (token cached)
    assert_eq!(
        count(&server, "/v1.0/token").await + count(&server, CMD_PATH).await,
        3
    );
    assert_eq!(built.load(Ordering::SeqCst), 3, "one client per request");
}

#[tokio::test]
async fn request_time_invalid_maps_to_clock_skew() {
    // Tuya global error 1013 "request time is invalid": the Mac's clock is off. Not an
    // auth failure (the credentials are fine) and the UI hints at the date and time.
    let skew = || {
        ResponseTemplate::new(200).set_body_json(
            json!({"success": false, "code": 1013, "msg": "request time is invalid", "t": 1}),
        )
    };
    // On the token request (where a skewed clock fails first) ...
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/token"))
        .respond_with(skew())
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (d, _) = driver(&server.uri(), &dir);
    let e = d.send(Command::SetPower(true)).await.unwrap_err();
    assert_eq!(
        (e.code, e.detail.as_deref()),
        (ErrorCode::Remote, Some("clock_skew"))
    );
    // ... and on a business call.
    let server = MockServer::start().await;
    mount_token(&server).await;
    Mock::given(method("POST"))
        .and(path(CMD_PATH))
        .respond_with(skew())
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (d, _) = driver(&server.uri(), &dir);
    let e = d.send(Command::SetPower(true)).await.unwrap_err();
    assert_eq!(
        (e.code, e.detail.as_deref()),
        (ErrorCode::Remote, Some("clock_skew"))
    );
}

#[test]
fn creds_debug_redacts_access_id_and_secret() {
    let c = TuyaCreds {
        access_id: "my-access-id-123".into(),
        access_secret: "my-secret-456".into(),
        base_url: "https://openapi.tuyaus.com".into(),
    };
    let s = format!("{c:?}");
    assert!(!s.contains("my-access-id-123"), "{s}");
    assert!(!s.contains("my-secret-456"), "{s}");
    assert!(s.contains("openapi.tuyaus.com"));
}
