//! Tuya hub listing (`list_hubs`) against wiremock: pagination, category filter, error mapping.
use ac_bar::drivers::tuya_ir::{list_hubs_with_client, HubInfo, TuyaCreds, DETAIL_TOKENS};
use ac_bar::model::ErrorCode;
use serde_json::{json, Value};
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

const DEVICES: &str = "/v2.0/cloud/thing/device";
const LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

fn creds(base: &str) -> TuyaCreds {
    TuyaCreds {
        access_id: "id".into(),
        access_secret: "secret".into(),
        base_url: base.into(),
    }
}

fn http() -> reqwest::Client {
    ac_bar::net::client_builder().no_proxy().build().unwrap()
}

async fn server() -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true, "t": 1,
            "result": {"access_token": "tok", "expire_time": 7200, "refresh_token": "r", "uid": "u"}
        })))
        .mount(&s)
        .await;
    s
}

fn ok(result: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"success": true, "t": 1, "result": result}))
}

fn dev(id: &str, category: &str, name: &str, online: bool) -> Value {
    json!({"id": id, "category": category, "name": name, "customName": "", "isOnline": online,
           "productName": "IR", "localKey": "must-not-leak", "ip": "203.0.113.9"})
}

#[tokio::test]
async fn lists_ir_hubs_with_name_and_online_flag() {
    let s = server().await;
    Mock::given(method("GET"))
        .and(path(DEVICES))
        .and(query_param("categories", "wnykq"))
        .and(query_param("page_size", "20"))
        .and(query_param_is_missing("last_id"))
        .respond_with(ok(json!([
            dev("ebhub0001", "wnykq", "Living room IR", true),
            {"id": "ebhub0002", "category": "wnykq", "name": "x", "customName": "Bedroom IR", "isOnline": false},
        ])))
        .expect(1)
        .mount(&s)
        .await;
    let hubs = list_hubs_with_client(&creds(&s.uri()), http(), LIMIT)
        .await
        .unwrap();
    assert_eq!(
        hubs,
        vec![
            HubInfo {
                id: "ebhub0001".into(),
                name: "Living room IR".into(),
                online: true
            },
            HubInfo {
                id: "ebhub0002".into(),
                name: "Bedroom IR".into(),
                online: false
            },
        ]
    );
}

#[tokio::test]
async fn keeps_only_ir_hub_categories_and_valid_ids() {
    let s = server().await;
    Mock::given(method("GET"))
        .and(path(DEVICES))
        .respond_with(ok(json!([
            dev("ebhub0001", "wnykq", "IR hub", true),
            dev("ebac0001", "infrared_ac", "Virtual AC remote", true),
            dev("eblight01", "dj", "Light", true),
            {"id": "ebnocat01", "name": "No category"},
            dev("../../evil", "wnykq", "Bad id", true),
        ])))
        .mount(&s)
        .await;
    let hubs = list_hubs_with_client(&creds(&s.uri()), http(), LIMIT)
        .await
        .unwrap();
    let ids: Vec<_> = hubs.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, vec!["ebhub0001"]);
}

#[tokio::test]
async fn follows_last_id_pagination_until_a_short_page() {
    let s = server().await;
    let page1: Vec<Value> = (0..20)
        .map(|i| dev(&format!("ebhub{i:04}"), "wnykq", &format!("Hub {i}"), true))
        .collect();
    Mock::given(method("GET"))
        .and(path(DEVICES))
        .and(query_param_is_missing("last_id"))
        .respond_with(ok(Value::Array(page1)))
        .expect(1)
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path(DEVICES))
        .and(query_param("last_id", "ebhub0019"))
        .respond_with(ok(json!([dev("ebhub0020", "wnykq", "Hub 20", false)])))
        .expect(1)
        .mount(&s)
        .await;
    let hubs = list_hubs_with_client(&creds(&s.uri()), http(), LIMIT)
        .await
        .unwrap();
    assert_eq!(hubs.len(), 21);
    assert_eq!(hubs[20].id, "ebhub0020");
}

#[tokio::test]
async fn pagination_is_bounded_when_the_cursor_never_ends() {
    let s = server().await;
    let page: Vec<Value> = (0..20)
        .map(|i| dev(&format!("ebhub{i:04}"), "wnykq", "Hub", true))
        .collect();
    // Always a full page with the same last id: must stop, not loop.
    Mock::given(method("GET"))
        .and(path(DEVICES))
        .respond_with(ok(Value::Array(page)))
        .mount(&s)
        .await;
    let hubs = list_hubs_with_client(&creds(&s.uri()), http(), LIMIT)
        .await
        .unwrap();
    assert_eq!(hubs.len(), 20, "deduped");
    let calls = s
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == DEVICES)
        .count();
    assert_eq!(calls, 2, "stops when the cursor does not move");
}

#[tokio::test]
async fn empty_project_is_an_empty_list() {
    let s = server().await;
    Mock::given(method("GET"))
        .and(path(DEVICES))
        .respond_with(ok(json!([])))
        .mount(&s)
        .await;
    assert!(list_hubs_with_client(&creds(&s.uri()), http(), LIMIT)
        .await
        .unwrap()
        .is_empty());
}

async fn failing(code: i64) -> ac_bar::model::ErrorInfo {
    let s = server().await;
    Mock::given(method("GET"))
        .and(path(DEVICES))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"success": false, "code": code, "msg": "nope", "t": 1})),
        )
        .mount(&s)
        .await;
    list_hubs_with_client(&creds(&s.uri()), http(), LIMIT)
        .await
        .unwrap_err()
}

#[tokio::test]
async fn api_not_subscribed_or_not_authorized_maps_to_a_hint_token() {
    for code in [28841101, 28841105] {
        let e = failing(code).await;
        assert_eq!(
            e.code,
            ErrorCode::Remote,
            "{code}: not a credentials problem"
        );
        assert_eq!(
            e.detail.as_deref(),
            Some("tuya_service_not_subscribed"),
            "{code}"
        );
    }
    let e = failing(1106).await;
    assert_eq!(e.code, ErrorCode::Remote);
    assert_eq!(e.detail.as_deref(), Some("tuya_permission_denied"));
    for t in ["tuya_service_not_subscribed", "tuya_permission_denied"] {
        assert!(DETAIL_TOKENS.contains(&t), "{t}");
    }
}

#[tokio::test]
async fn reply_never_carries_device_secrets() {
    let s = server().await;
    Mock::given(method("GET"))
        .and(path(DEVICES))
        .respond_with(ok(json!([dev("ebhub0001", "wnykq", "IR", true)])))
        .mount(&s)
        .await;
    let hubs = list_hubs_with_client(&creds(&s.uri()), http(), LIMIT)
        .await
        .unwrap();
    let out = serde_json::to_string(&hubs).unwrap();
    assert!(
        !out.contains("must-not-leak") && !out.contains("203.0.113.9"),
        "{out}"
    );
}

#[tokio::test]
async fn query_keys_stay_sorted_with_the_cursor() {
    // The signature covers the path as sent: categories < last_id < page_size.
    let s = server().await;
    let page1: Vec<Value> = (0..20)
        .map(|i| dev(&format!("ebhub{i:04}"), "wnykq", "Hub", true))
        .collect();
    Mock::given(method("GET"))
        .and(path(DEVICES))
        .and(query_param_is_missing("last_id"))
        .respond_with(ok(Value::Array(page1)))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path(DEVICES))
        .and(query_param("last_id", "ebhub0019"))
        .respond_with(ok(json!([])))
        .mount(&s)
        .await;
    list_hubs_with_client(&creds(&s.uri()), http(), LIMIT)
        .await
        .unwrap();
    let queries: Vec<String> = s
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == DEVICES)
        .map(|r| r.url.query().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        queries,
        vec![
            "categories=wnykq&page_size=20".to_string(),
            "categories=wnykq&last_id=ebhub0019&page_size=20".to_string(),
        ]
    );
}

#[tokio::test]
async fn hub_names_lose_bidi_and_control_characters() {
    let s = server().await;
    Mock::given(method("GET"))
        .and(path(DEVICES))
        .respond_with(ok(json!([dev(
            "ebhub0001",
            "wnykq",
            "\u{202E}evil\u{2066}name\u{200F}\u{0007}\u{2069}\u{202A}x\u{200E}",
            true
        )])))
        .mount(&s)
        .await;
    let hubs = list_hubs_with_client(&creds(&s.uri()), http(), LIMIT)
        .await
        .unwrap();
    assert_eq!(hubs[0].name, "evilnamex");
}

#[tokio::test]
async fn a_slow_cloud_is_cut_off_by_the_overall_limit() {
    let s = server().await;
    Mock::given(method("GET"))
        .and(path(DEVICES))
        .respond_with(ok(json!([])).set_delay(std::time::Duration::from_secs(3)))
        .mount(&s)
        .await;
    let start = std::time::Instant::now();
    let e = list_hubs_with_client(
        &creds(&s.uri()),
        http(),
        std::time::Duration::from_millis(300),
    )
    .await
    .unwrap_err();
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(e.code, ErrorCode::Unreachable);
    assert_eq!(e.detail.as_deref(), Some("timeout"));
    assert!(ac_bar::drivers::tuya_ir::HUB_LIST_TIMEOUT < std::time::Duration::from_secs(15));
}
