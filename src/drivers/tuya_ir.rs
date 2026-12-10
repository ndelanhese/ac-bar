// Tuya IR AC driver over the Tuya cloud OpenAPI.
//
// Research (confirmed 2026-12-10 against Tuya official docs):
// - Signing: https://developer.tuya.com/en/docs/iot/new-singnature?id=Kbw0q34cs2e5g
//   token request : sign = HMAC-SHA256(client_id + t + nonce + stringToSign, secret), uppercase hex
//   business req  : sign = HMAC-SHA256(client_id + access_token + t + nonce + stringToSign, secret), uppercase hex
//   stringToSign  = METHOD "\n" hex(SHA256(body)) "\n" signature-headers-block "\n" path[?sorted query]
//   (empty body hashes to e3b0c442...b855; `nonce` and Signature-Headers are optional; `t` = 13-digit ms).
//   Headers: client_id, sign, sign_method=HMAC-SHA256, t, access_token (not for token calls).
// - Token: GET /v1.0/token?grant_type=1 -> {success, result:{access_token, expire_time (seconds), refresh_token}}.
//   Same signing doc (example request). We re-fetch instead of using refresh_token.
//   Global error codes (https://developer.tuya.com/en/docs/iot/error-code?id=K989ruxx88swc):
//   1010 token is expired, 1011 token invalid (both: drop the token, retry once), 1004 sign invalid,
//   1013 request time is invalid (the `t` header is too far from Tuya's clock: the Mac's clock is off).
// - Region base URLs: https://developer.tuya.com/en/docs/iot/api-request?id=Ka4a8uuo1j4t4
//   Western America https://openapi.tuyaus.com, Central Europe https://openapi.tuyaeu.com,
//   Eastern America https://openapi-ueaz.tuyaus.com, Western Europe https://openapi-weaz.tuyaeu.com,
//   China https://openapi.tuyacn.com, India https://openapi.tuyain.com, Singapore https://openapi-sg.iotbing.com.
//   A Brazilian account is typically Western America (tuyaus) or Central Europe (tuyaeu): configurable.
// - IR APIs: https://developer.tuya.com/en/docs/cloud/universal-infrared?id=K9jgsgd7buln4
//   GET  /v1.0/infrareds/{infrared_id}/remotes -> result:[{remote_id, remote_name, category_id, brand_id, ...}]
//   POST /v1.0/infrareds/{infrared_id}/air-conditioners/{remote_id}/scenes/command
//        body {"power":1,"mode":2,"temp":20,"wind":1}; power 0 off/1 on; temp 16-30;
//        mode 0 cool/1 heat/2 auto/3 fan/4 dry; wind 0 auto/1 low/2 mid/3 high.
//        (single-key variant: POST .../air-conditioners/{remote_id}/command {"code":"temp","value":26}).
//   We always send the full state via scenes/command, since IR AC remotes transmit the whole state.
// - Hub listing ("Find my hubs"): GET /v2.0/cloud/thing/device ("Query Devices in Project", IoT Core
//   service; https://developer.tuya.com/en/docs/cloud/734e8088a6?id=Kcspwthd1f5tb). Query
//   `categories` (up to 5), `last_id` (cursor: last device id of the previous page), `page_size`
//   (required, max 20). `result` is a bare array of {id, name, customName, category, isOnline, ...}.
//   IR hubs are category `wnykq` (undocumented by Tuya; Home Assistant's tuya integration lists it
//   as "Smart WiFi IR Remote"). Errors 28841101 / 28841105 (API not subscribed / not authorized)
//   and 1106 (permission deny) map to detail tokens the setup screen explains.
// Doc sign vectors are used in tests/tuya_ir.rs (copied from the doc, via `sign_with_headers`).
use crate::model::{AcState, Command, ErrorCode, ErrorInfo, FanSpeed, Mode, Source};
use crate::store::StateStore;
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone)]
pub struct TuyaCreds {
    pub access_id: String,
    pub access_secret: String,
    /// Region data center, e.g. `https://openapi.tuyaus.com`.
    pub base_url: String,
}

// Never print the credentials.
impl std::fmt::Debug for TuyaCreds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TuyaCreds")
            .field("access_id", &"<redacted>")
            .field("access_secret", &"<redacted>")
            .field("base_url", &self.base_url)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteInfo {
    pub id: String,
    pub name: String,
}

const CODE_TOKEN_EXPIRED: i64 = 1010;
const CODE_TOKEN_INVALID: i64 = 1011;
const CODE_SIGN_INVALID: i64 = 1004;
const CODE_REQUEST_TIME_INVALID: i64 = 1013;
const CODE_PERMISSION_DENY: i64 = 1106;
const CODE_API_NOT_SUBSCRIBED: i64 = 28841101;
const CODE_API_NOT_AUTHORIZED: i64 = 28841105;

/// Not `Auth`: the credentials are fine, so the UI must not send the user to Settings.
fn clock_skew() -> ErrorInfo {
    err(ErrorCode::Remote, crate::net::CLOCK_SKEW)
}
const TOKEN_MARGIN: Duration = Duration::from_secs(60);

fn err(code: ErrorCode, detail: impl Into<String>) -> ErrorInfo {
    ErrorInfo {
        code,
        detail: Some(detail.into()),
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn now_unix() -> i64 {
    now_ms() / 1000
}

/// Sign with an explicit Signature-Headers block (already formatted as `key:value\n` lines).
#[allow(clippy::too_many_arguments)]
pub fn sign_with_headers(
    method: &str,
    path: &str,
    body: &str,
    t_ms: i64,
    nonce: &str,
    client_id: &str,
    secret: &str,
    token: Option<&str>,
    signature_headers: &str,
) -> String {
    let string_to_sign = format!(
        "{method}\n{}\n{signature_headers}\n{path}",
        hex::encode(Sha256::digest(body.as_bytes()))
    );
    let msg = format!(
        "{client_id}{}{t_ms}{nonce}{string_to_sign}",
        token.unwrap_or("")
    );
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac accepts any key length");
    mac.update(msg.as_bytes());
    hex::encode(mac.finalize().into_bytes()).to_uppercase()
}

/// `path` includes the query string (params already sorted). No Signature-Headers are used.
#[allow(clippy::too_many_arguments)]
pub fn sign(
    method: &str,
    path: &str,
    body: &str,
    t_ms: i64,
    nonce: &str,
    client_id: &str,
    secret: &str,
    token: Option<&str>,
) -> String {
    sign_with_headers(
        method, path, body, t_ms, nonce, client_id, secret, token, "",
    )
}

#[derive(Deserialize)]
struct Envelope {
    success: bool,
    #[serde(default)]
    code: Option<i64>,
    #[serde(default)]
    msg: Option<String>,
    #[serde(default)]
    result: Value,
}

struct Token {
    value: String,
    expires_at: Instant,
}

type HttpFactory = Arc<dyn Fn() -> reqwest::Result<reqwest::Client> + Send + Sync>;

/// Signed HTTP client with an in-memory token.
struct Client {
    creds: TuyaCreds,
    /// Called once per request (see `net::http_client`); tests inject a fixed client.
    http: HttpFactory,
    token: tokio::sync::Mutex<Option<Token>>,
}

impl Client {
    fn new(creds: TuyaCreds) -> Self {
        Self {
            creds,
            http: Arc::new(crate::net::http_client),
            token: tokio::sync::Mutex::new(None),
        }
    }

    async fn raw(
        &self,
        method: &str,
        path: &str,
        body: &str,
        token: Option<&str>,
    ) -> Result<Envelope, ErrorInfo> {
        let t = now_ms();
        let sig = sign(
            method,
            path,
            body,
            t,
            "",
            &self.creds.access_id,
            &self.creds.access_secret,
            token,
        );
        let url = format!("{}{}", self.creds.base_url.trim_end_matches('/'), path);
        let http = (self.http)().map_err(|_| err(ErrorCode::Io, "http_client"))?;
        let mut req = match method {
            "POST" => http
                .post(url)
                .header("Content-Type", "application/json")
                .body(body.to_string()),
            _ => http.get(url),
        }
        .header("client_id", &self.creds.access_id)
        .header("sign", sig)
        .header("sign_method", "HMAC-SHA256")
        .header("t", t.to_string());
        if let Some(tok) = token {
            req = req.header("access_token", tok);
        }
        let resp = req.send().await.map_err(|e| ErrorInfo {
            code: ErrorCode::Unreachable,
            // A stable token the UI turns into a hint; unclassified failures carry none.
            detail: crate::net::classify_http_error(&e).map(String::from),
        })?;
        let status = resp.status();
        resp.json::<Envelope>().await.map_err(|e| {
            err(
                ErrorCode::Remote,
                format!("http {status}: {}", e.without_url()),
            )
        })
    }

    async fn fetch_token(&self) -> Result<Token, ErrorInfo> {
        let env = self
            .raw("GET", "/v1.0/token?grant_type=1", "", None)
            .await?;
        if !env.success {
            if env.code == Some(CODE_REQUEST_TIME_INVALID) {
                return Err(clock_skew());
            }
            return Err(err(
                ErrorCode::Auth,
                env.code.map(|c| c.to_string()).unwrap_or_default(),
            ));
        }
        let value = env.result["access_token"]
            .as_str()
            .ok_or_else(|| err(ErrorCode::Auth, "no_token"))?
            .to_string();
        let secs = env.result["expire_time"].as_u64().unwrap_or(0);
        let ttl = Duration::from_secs(secs).saturating_sub(TOKEN_MARGIN);
        Ok(Token {
            value,
            expires_at: Instant::now() + ttl,
        })
    }

    async fn token(&self) -> Result<String, ErrorInfo> {
        let mut guard = self.token.lock().await;
        match &*guard {
            Some(t) if t.expires_at > Instant::now() => Ok(t.value.clone()),
            _ => {
                let t = self.fetch_token().await?;
                let v = t.value.clone();
                *guard = Some(t);
                Ok(v)
            }
        }
    }

    /// Business call. A token-expired reply drops the token and retries exactly once; a second one is `Auth`.
    async fn call(&self, method: &str, path: &str, body: &Value) -> Result<Value, ErrorInfo> {
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        for attempt in 0..2 {
            let tok = self.token().await?;
            let env = self.raw(method, path, &body, Some(&tok)).await?;
            if env.success {
                return Ok(env.result);
            }
            let code = env.code.unwrap_or(0);
            let detail = format!("{code}: {}", env.msg.unwrap_or_default());
            match code {
                // 1004 is what a skewed `t` produces: retry once too (`raw` regenerates `t` and the sign).
                CODE_TOKEN_INVALID | CODE_TOKEN_EXPIRED | CODE_SIGN_INVALID if attempt == 0 => {
                    // Compare-and-clear: only drop the token that just failed, never a fresher one.
                    let mut g = self.token.lock().await;
                    if g.as_ref().is_some_and(|t| t.value == tok) {
                        *g = None;
                    }
                }
                CODE_TOKEN_INVALID | CODE_TOKEN_EXPIRED | CODE_SIGN_INVALID => {
                    return Err(err(ErrorCode::Auth, detail))
                }
                // A retry would carry the same skewed `t`.
                CODE_REQUEST_TIME_INVALID => return Err(clock_skew()),
                CODE_API_NOT_SUBSCRIBED | CODE_API_NOT_AUTHORIZED => {
                    return Err(err(ErrorCode::Remote, SERVICE_NOT_SUBSCRIBED))
                }
                CODE_PERMISSION_DENY => return Err(err(ErrorCode::Remote, PERMISSION_DENIED)),
                _ => return Err(err(ErrorCode::Remote, detail)),
            }
        }
        unreachable!("second attempt always returns")
    }
}

pub async fn list_remotes(creds: &TuyaCreds, hub_id: &str) -> Result<Vec<RemoteInfo>, ErrorInfo> {
    let client = Client::new(creds.clone());
    let res = client
        .call(
            "GET",
            &format!("/v1.0/infrareds/{hub_id}/remotes"),
            &Value::Null,
        )
        .await?;
    Ok(res
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|r| {
                    Some(RemoteInfo {
                        id: r["remote_id"].as_str()?.to_string(),
                        name: r["remote_name"].as_str().unwrap_or_default().to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default())
}

/// Overall budget of one hub listing (token + every page), below the setup screen's own 15 s.
pub const HUB_LIST_TIMEOUT: Duration = Duration::from_secs(12);

/// Tuya category codes of IR hubs (universal remotes).
pub const IR_HUB_CATEGORIES: &[&str] = &["wnykq"];

/// Detail tokens of the Tuya permission errors; each has an `error.detail.<token>` locale key.
pub const DETAIL_TOKENS: &[&str] = &[SERVICE_NOT_SUBSCRIBED, PERMISSION_DENIED];
/// 28841101 "API is not subscribed", 28841105 "Project is not authorized to use this API".
const SERVICE_NOT_SUBSCRIBED: &str = "tuya_service_not_subscribed";
/// 1106 "permission deny" (e.g. the device is not in the project).
const PERMISSION_DENIED: &str = "tuya_permission_denied";
/// `/v2.0/cloud/thing/device` page size (documented maximum) and our page cap (200 devices).
const HUB_PAGE: usize = 20;
const MAX_HUB_PAGES: usize = 10;

/// One IR hub (blaster) of the cloud project.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HubInfo {
    pub id: String,
    pub name: String,
    pub online: bool,
}

pub async fn list_hubs(creds: &TuyaCreds) -> Result<Vec<HubInfo>, ErrorInfo> {
    within(HUB_LIST_TIMEOUT, hubs(Client::new(creds.clone()))).await
}

/// `fut` bounded by `limit`; running out is `Unreachable` / `timeout`.
async fn within<T>(
    limit: Duration,
    fut: impl std::future::Future<Output = Result<T, ErrorInfo>>,
) -> Result<T, ErrorInfo> {
    tokio::time::timeout(limit, fut)
        .await
        .unwrap_or_else(|_| Err(err(ErrorCode::Unreachable, "timeout")))
}

/// Same as [`list_hubs`] over a given HTTP client (tests use a `no_proxy` one).
pub async fn list_hubs_with_client(
    creds: &TuyaCreds,
    http: reqwest::Client,
    limit: Duration,
) -> Result<Vec<HubInfo>, ErrorInfo> {
    let mut c = Client::new(creds.clone());
    c.http = Arc::new(move || Ok(http.clone()));
    within(limit, hubs(c)).await
}

/// Pages through the project's devices (cursor `last_id`, filtered to IR hub categories by the
/// cloud and again here) until a short page, a cursor that does not move, or `MAX_HUB_PAGES`.
async fn hubs(client: Client) -> Result<Vec<HubInfo>, ErrorInfo> {
    let categories = IR_HUB_CATEGORIES.join(",");
    let mut out: Vec<HubInfo> = vec![];
    let mut last: Option<String> = None;
    for _ in 0..MAX_HUB_PAGES {
        // Query keys in sorted order: the signature covers the path as sent.
        let cursor = last
            .as_deref()
            .map(|l| format!("&last_id={l}"))
            .unwrap_or_default();
        let path = format!(
            "/v2.0/cloud/thing/device?categories={categories}{cursor}&page_size={HUB_PAGE}"
        );
        let res = client.call("GET", &path, &Value::Null).await?;
        let page = res.as_array().map(Vec::as_slice).unwrap_or_default();
        for d in page {
            if let Some(h) = hub(d) {
                if !out.iter().any(|o| o.id == h.id) {
                    out.push(h);
                }
            }
        }
        let next = page.last().and_then(|d| d["id"].as_str());
        match next {
            Some(n)
                if page.len() >= HUB_PAGE
                    && crate::config::is_valid_tuya_id(n)
                    && last.as_deref() != Some(n) =>
            {
                last = Some(n.to_string())
            }
            _ => break,
        }
    }
    Ok(out)
}

/// An IR hub from one device object, or `None` (other category, bad id). Only id, name and the
/// online flag are kept: never the local key or IP the cloud also returns.
/// Bidi embedding/override/isolate controls and LRM/RLM: they could reorder what the setup screen
/// shows around a hub name.
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}')
}

fn hub(d: &Value) -> Option<HubInfo> {
    let id = d["id"]
        .as_str()
        .filter(|i| crate::config::is_valid_tuya_id(i))?;
    if !IR_HUB_CATEGORIES.contains(&d["category"].as_str()?) {
        return None;
    }
    let pick = |k: &str| {
        d[k].as_str()
            .map(|s| {
                s.chars()
                    .filter(|c| !c.is_control() && !is_bidi_control(*c))
                    .take(64)
                    .collect::<String>()
            })
            .filter(|s| !s.trim().is_empty())
    };
    Some(HubInfo {
        id: id.to_string(),
        name: pick("customName")
            .or_else(|| pick("name"))
            .unwrap_or_else(|| id.to_string()),
        online: d["isOnline"]
            .as_bool()
            .or(d["online"].as_bool())
            .unwrap_or(false),
    })
}

fn mode_code(m: Mode) -> u8 {
    match m {
        Mode::Cool => 0,
        Mode::Heat => 1,
        Mode::Auto => 2,
        Mode::Fan => 3,
        Mode::Dry => 4,
    }
}

fn wind_code(f: FanSpeed) -> u8 {
    match f {
        FanSpeed::Auto => 0,
        FanSpeed::Low => 1,
        FanSpeed::Mid => 2,
        FanSpeed::High => 3,
    }
}

pub struct TuyaIrDriver {
    client: Client,
    hub_id: String,
    remote_id: String,
    store: Arc<StateStore>,
    clock: fn() -> i64,
}

impl TuyaIrDriver {
    /// State is keyed by `remote_id` in the store (unique per AC).
    pub fn new(
        creds: TuyaCreds,
        hub_id: String,
        remote_id: String,
        store: Arc<StateStore>,
    ) -> Self {
        Self {
            client: Client::new(creds),
            hub_id,
            remote_id,
            store,
            clock: now_unix,
        }
    }

    /// Replace how the per-request HTTP client is built (tests count the builds).
    pub fn with_http_factory(
        mut self,
        f: impl Fn() -> reqwest::Client + Send + Sync + 'static,
    ) -> Self {
        self.client.http = Arc::new(move || Ok(f()));
        self
    }

    /// Replace the HTTP client (tests use `net::client_builder().no_proxy()` so a system proxy on
    /// the test machine cannot intercept loopback requests).
    /// The same client is then reused for every request.
    pub fn with_http_client(self, http: reqwest::Client) -> Self {
        self.with_http_factory(move || http.clone())
    }

    /// Inject the clock used for `Source::LastSent` (tests).
    pub fn with_clock(mut self, clock: fn() -> i64) -> Self {
        self.clock = clock;
        self
    }

    fn current(&self) -> AcState {
        self.store
            .get(&self.remote_id)
            .unwrap_or_else(AcState::default_off)
    }

    /// No network: IR is one-way, so this is only the last command sent.
    pub async fn get(&self) -> Result<AcState, ErrorInfo> {
        let mut s = self.current();
        if !matches!(s.source, Source::LastSent { .. }) {
            s.source = Source::LastSent { at_unix: 0 };
        }
        Ok(s)
    }

    /// Sends the full resulting state; persists it only after the API confirms.
    pub async fn send(&self, cmd: Command) -> Result<AcState, ErrorInfo> {
        let mut next = self.current().apply(&cmd);
        let body = json!({
            "power": u8::from(next.power),
            "mode": mode_code(next.mode),
            "temp": next.temp_c,
            "wind": wind_code(next.fan),
        });
        let path = format!(
            "/v1.0/infrareds/{}/air-conditioners/{}/scenes/command",
            self.hub_id, self.remote_id
        );
        self.client.call("POST", &path, &body).await?;
        next.source = Source::LastSent {
            at_unix: (self.clock)(),
        };
        self.store.put(&self.remote_id, &next)?;
        Ok(next)
    }
}
