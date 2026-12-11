//! Midea cloud: fetches the token and key of one Midea V3 unit, so nobody has to run msmart-ng in
//! a terminal. Two ways in, both ports of msmart-ng 2026.11.1 (`msmart/cloud.py`, `discover.py`):
//!
//! - **Default (no account):** what `msmart-ng discover` does with no `--account`: the NetHome
//!   Plus cloud, signed in with msmart-ng's public default account for a region (DE, ac-bar's
//!   default, unless the user picks US or KR; see [`DEFAULT_ACCOUNTS`] and [`fetch_keys`] for the
//!   fallback to the other regions). Form POSTs to `<base><endpoint>`, a `sign`
//!   field (sha256 of path + sorted fields + app key), replies `{errorCode, msg, result}`.
//! - **Own account (optional):** the user's Midea SmartHome (MSmartHome) email and password on
//!   the SmartHome global server (`SmartHomeCloud`): JSON POSTs to
//!   `<base>/mas/v5/app/proxy?alias=<endpoint>` signed with a `sign` header, replies
//!   `{code, msg, data}`.
//!
//! Both: login id, login (password hashed against it), then `/v1/iot/secure/getToken` with
//! `udpid` (sha256 of the 6-byte device id, halves XORed) and `applianceCodes` (the device id).
//! The little-endian udpid goes first; only when the unit itself rejects that pair (handshake
//! answer, never a guess) is the big-endian one tried (`discover.py` `_authenticate_device`).
//! Deviations, on purpose: one attempt per request (msmart-ng retries a timeout up to 3 times,
//! 10 s each), and a udpid the cloud does not list moves on to the other byte order instead of
//! aborting. No region is tried automatically (msmart-ng does not either).
//!
//! Secrets: the user's password, the session/access token and the keys are `Zeroizing` and
//! redacted in every `Debug`. Limits: the raw IPC string and the JS heap that carried the
//! password are not ours to wipe, and reqwest copies the request body. Errors are fixed detail
//! tokens; the cloud's `msg` is never copied (it can echo input).
use crate::drivers::midea::timestamp;
use crate::model::{ErrorCode, ErrorInfo};
use crate::net;
use hmac::{Hmac, KeyInit, Mac};
use md5::Md5;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

// ---------- msmart-ng public defaults (the "no account" path) ----------
//
// Copied verbatim from msmart-ng 2026.11.1: `NetHomePlusCloud.BASE_URL`, `.APP_ID`,
// `._Security.APP_KEY` and `.CLOUD_CREDENTIALS` (msmart/cloud.py). `DEFAULT_REGION` and
// `HOP_ORDER` are ac-bar's own choices, not msmart-ng's (see their docs). The accounts are
// public throwaway accounts the msmart-ng authors publish in the library for exactly this use
// (`msmart-ng discover` with no `--account` signs in with them); they are nobody's private
// account and hold no user data. Checked against the oracle by `tests/midea_cloud.rs` (fixture
// from `tools/gen_midea_cloud_vectors.py`). Keep them only here.

/// NetHome Plus server (msmart-ng `NetHomePlusCloud.BASE_URL`).
pub const NETHOME_BASE_URL: &str = "https://mapp.appsmb.com";
pub const NETHOME_APP_ID: &str = "1017";
pub const NETHOME_APP_KEY: &str = "3742e9e5842d4ad59c2db887e12449f9";
/// ac-bar's own default, NOT msmart-ng's (`DEFAULT_CLOUD_REGION` is "US"): on 2026-12-11 the
/// shared US account answered 7610 (too many failed logins) for hours, while DE and KR signed in.
pub const DEFAULT_REGION: &str = "DE";
/// ac-bar's ring for the region fallback (one pass, starting at the chosen region).
pub const HOP_ORDER: [&str; 3] = ["US", "DE", "KR"];
/// msmart-ng `NetHomePlusCloud.CLOUD_CREDENTIALS`: region, account, password.
pub const DEFAULT_ACCOUNTS: &[(&str, &str, &str)] = &[
    ("DE", "nethome+de@mailinator.com", "password1"),
    ("KR", "nethome+sea@mailinator.com", "password1"),
    ("US", "nethome+us@mailinator.com", "password1"),
];

// ---------- SmartHome (the "own account" path) ----------

/// SmartHome global server (msmart-ng `SmartHomeCloud.BASE_URL`).
pub const BASE_URL: &str = "https://mp-prod.appsmb.com";
const APP_ID: &str = "1010";
const CLIENT_TYPE: u8 = 1; // Android
const FORMAT: u8 = 2; // JSON
const LANGUAGE: &str = "en_US";
const HMAC_KEY: &[u8] = b"PROD_VnoClJI9aikS8dyy";
const IOT_KEY: &str = "meicloud";
const LOGIN_KEY: &str = "ac21b9f9cbfe4ca5a88562ef25e2b768";

/// One request; the whole fetch is bounded by the caller's limit as well.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Overall budget of one fetch (cloud + unit check), below the setup screen's 15 s.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(13);
/// Larger replies are refused (a real one is well under 2 KB).
pub const MAX_BODY: usize = 64 * 1024;
/// How long fetched keys wait for Save in the host's memory.
pub const PENDING_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_ACCOUNT_CHARS: usize = 254;
const MAX_PASSWORD_LEN: usize = 256;

const WRONG_PASSWORD: &str = "midea_cloud_wrong_password";
const UNKNOWN_ACCOUNT: &str = "midea_cloud_unknown_account";
const DEVICE_NOT_FOUND: &str = "midea_cloud_device_not_found";
const RATE_LIMITED: &str = "midea_cloud_rate_limited";
const UNAVAILABLE: &str = "midea_cloud_unavailable";
const CLOUD_ERROR: &str = "midea_cloud_error";
const BAD_REPLY: &str = "midea_cloud_bad_reply";
const KEYS_REJECTED: &str = "midea_cloud_keys_rejected";
const ACCOUNT_MISSING: &str = "midea_cloud_account_missing";
const PASSWORD_MISSING: &str = "midea_cloud_password_missing";
/// msmart-ng encodes passwords as ASCII (and raises on anything else): not sent.
const PASSWORD_UNSUPPORTED: &str = "midea_cloud_password_unsupported";
const PASSWORD_TOO_LONG: &str = "midea_cloud_password_too_long";
/// The public default account was refused (Midea may have changed or locked it).
const DEFAULT_REFUSED: &str = "midea_cloud_default_refused";
const REGION_INVALID: &str = "midea_cloud_region_invalid";
/// Save asked for the fetched keys, but none are waiting (expired, cleared or another unit).
pub const EXPIRED: &str = "midea_cloud_expired";

/// Every detail token of this module; each has an `error.detail.<token>` locale key.
pub const DETAIL_TOKENS: &[&str] = &[
    WRONG_PASSWORD,
    UNKNOWN_ACCOUNT,
    DEVICE_NOT_FOUND,
    RATE_LIMITED,
    UNAVAILABLE,
    CLOUD_ERROR,
    BAD_REPLY,
    KEYS_REJECTED,
    ACCOUNT_MISSING,
    PASSWORD_MISSING,
    PASSWORD_UNSUPPORTED,
    PASSWORD_TOO_LONG,
    DEFAULT_REFUSED,
    REGION_INVALID,
    EXPIRED,
];

fn err(code: ErrorCode, detail: &str) -> ErrorInfo {
    ErrorInfo {
        code,
        detail: Some(detail.into()),
    }
}

fn bad_reply() -> ErrorInfo {
    err(ErrorCode::Remote, BAD_REPLY)
}

/// Mapped cloud error codes. Sources: msmart-ng PR #288 (3102, 3201 on SmartHome);
/// midea-beautiful-air and midea-local `exceptions.py` (3101, 7610, 9999, 65027). 3102 is also
/// what an account on another Midea server (region) gets: no separate signal exists, so one
/// message covers both. Every other code (3004, session or app-key errors, ...) is the generic
/// `midea_cloud_error`: one attempt per fetch, so there is nothing to recover by telling them
/// apart.
pub fn error_for_code(code: i64) -> ErrorInfo {
    match code {
        3101 => err(ErrorCode::Auth, WRONG_PASSWORD),
        3102 => err(ErrorCode::Auth, UNKNOWN_ACCOUNT),
        3201 => err(ErrorCode::Remote, DEVICE_NOT_FOUND),
        7610 | 65027 => err(ErrorCode::Remote, RATE_LIMITED),
        9999 => err(ErrorCode::Remote, UNAVAILABLE),
        _ => err(ErrorCode::Remote, CLOUD_ERROR),
    }
}

// ---------- Signing and hashing ----------

fn hex_sha256(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// SmartHome: HMAC-SHA256 (key `HMAC_KEY`) of `IOT_KEY + data + random`, lower-case hex.
pub fn sign(data: &str, random: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(HMAC_KEY).expect("hmac accepts any key length");
    mac.update(IOT_KEY.as_bytes());
    mac.update(data.as_bytes());
    mac.update(random.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// NetHome Plus (`NetHomePlusCloud._Security.sign`): sha256 hex of the URL path + the fields
/// sorted by name as `k=v&k=v` (raw values: msmart-ng url-encodes, then `unquote_plus` undoes
/// it) + `NETHOME_APP_KEY`. Computed before `sign` itself is added.
pub fn nethome_sign(path: &str, fields: &BTreeMap<&str, String>) -> String {
    let query: Vec<String> = fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
    hex_sha256(format!("{path}{}{NETHOME_APP_KEY}", query.join("&")).as_bytes())
}

/// sha256(login_id + sha256hex(password) + app_key). msmart-ng encodes the password as ASCII;
/// `FetchRequest::check` refuses anything else, so these are the same bytes.
fn login_hash(login_id: &str, password: &str, app_key: &str) -> String {
    let inner = Zeroizing::new(hex_sha256(password.as_bytes()));
    let msg = Zeroizing::new(format!("{login_id}{}{app_key}", *inner));
    hex_sha256(msg.as_bytes())
}

/// SmartHome login field `password`.
pub fn password_hash(login_id: &str, password: &str) -> String {
    login_hash(login_id, password, LOGIN_KEY)
}

/// NetHome Plus login field `password` (`NetHomePlusCloud._Security.encrypt_password`).
pub fn nethome_password_hash(login_id: &str, password: &str) -> String {
    login_hash(login_id, password, NETHOME_APP_KEY)
}

/// SmartHome login field `iampwd`: sha256(login_id + md5hex(md5hex(password)) + LOGIN_KEY).
pub fn iam_password(login_id: &str, password: &str) -> String {
    let m1 = Zeroizing::new(hex::encode(Md5::digest(password.as_bytes())));
    let m2 = Zeroizing::new(hex::encode(Md5::digest(m1.as_bytes())));
    hex_sha256(format!("{login_id}{}{LOGIN_KEY}", *m2).as_bytes())
}

/// msmart-ng `Security.udpid(device_id.to_bytes(6, endian)).hex()`. `None` above 6 bytes
/// (Python would raise `OverflowError`).
pub fn udpid(device_id: u64, big_endian: bool) -> Option<String> {
    if device_id >> 48 != 0 {
        return None;
    }
    let bytes = if big_endian {
        device_id.to_be_bytes()[2..].to_vec()
    } else {
        device_id.to_le_bytes()[..6].to_vec()
    };
    let h = Sha256::digest(&bytes);
    let x: Vec<u8> = h[..16].iter().zip(&h[16..]).map(|(a, b)| a ^ b).collect();
    Some(hex::encode(x))
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    // ponytail: nonces only (deviceId, reqId, random, pushToken); the OS RNG never fails on macOS.
    let _ = getrandom::fill(&mut buf);
    hex::encode(buf)
}

/// UTC `YYYYMMDDhhmmss` (msmart-ng `_timestamp`).
fn stamp() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let t = timestamp(ms); // [cs, s, min, h, day, month, yy, cc]
    format!(
        "{:02}{:02}{:02}{:02}{:02}{:02}{:02}",
        t[7], t[6], t[5], t[4], t[3], t[2], t[1]
    )
}

// ---------- Secrets ----------

/// The account password, typed once in setup. Wiped from this process's copy on drop.
#[derive(Clone)]
pub struct Password(Zeroizing<String>);

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

impl From<&str> for Password {
    fn from(s: &str) -> Self {
        Password(Zeroizing::new(s.into()))
    }
}

impl<'de> Deserialize<'de> for Password {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d).map(|s| Password(Zeroizing::new(s)))
    }
}

/// A unit's token (64 bytes) and key (32 bytes) as lower-case hex, the form the Keychain holds.
#[derive(Clone)]
pub struct Keys {
    token: Zeroizing<String>,
    key: Zeroizing<String>,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keys(<redacted>)")
    }
}

impl Keys {
    /// `None` unless both are hex of the exact V3 sizes.
    pub fn new(token: &str, key: &str) -> Option<Self> {
        let ok = |v: &str, n| crate::secrets::decode_hex(v, n).is_ok();
        (ok(token, crate::setup::TOKEN_BYTES) && ok(key, crate::setup::KEY_BYTES)).then(|| Keys {
            token: Zeroizing::new(token.trim().to_ascii_lowercase()),
            key: Zeroizing::new(key.trim().to_ascii_lowercase()),
        })
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// Raw bytes for the driver's handshake check.
    pub fn bytes(&self) -> ([u8; 64], [u8; 32]) {
        let mut t = [0u8; 64];
        let mut k = [0u8; 32];
        // Lengths and hex were checked in `new`.
        let _ = hex::decode_to_slice(self.token(), &mut t);
        let _ = hex::decode_to_slice(self.key(), &mut k);
        (t, k)
    }
}

/// Which way in a fetch uses.
#[derive(Clone, Copy)]
pub enum Login<'a> {
    /// msmart-ng's public default account for this region (a key of [`DEFAULT_ACCOUNTS`]).
    Default(&'static str),
    /// The user's own Midea SmartHome account.
    Own {
        account: &'a str,
        password: &'a Password,
    },
}

impl std::fmt::Debug for Login<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Login::Default(r) => write!(f, "Default({r})"),
            Login::Own { .. } => f.write_str("Own(<redacted>)"),
        }
    }
}

/// The region key of [`DEFAULT_ACCOUNTS`] matching `r` (case-insensitive), as a `'static` str.
pub fn region(r: &str) -> Option<&'static str> {
    DEFAULT_ACCOUNTS
        .iter()
        .find(|(k, _, _)| k.eq_ignore_ascii_case(r.trim()))
        .map(|(k, _, _)| *k)
}

// ---------- IPC request ----------

/// `midea_cloud_fetch`: sent once by setup's "Get token and key". With no account and password
/// it uses msmart-ng's public default account for `region` (default DE, our choice); with
/// both, the user's own SmartHome account. The reply never carries keys.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FetchRequest {
    /// Echoed in the reply (stale replies are dropped by the UI).
    pub id: u32,
    /// The unit, to confirm the keys with a handshake (as msmart-ng does).
    pub host: String,
    /// A string: Midea ids can exceed JavaScript's safe integer range.
    pub device_id: String,
    /// Picks the default account: one of [`DEFAULT_ACCOUNTS`]' regions.
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub password: Option<Password>,
}

impl std::fmt::Debug for FetchRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FetchRequest")
            .field("id", &self.id)
            .field("region", &self.region)
            .field("account", &self.account.as_ref().map(|_| "<redacted>"))
            .field("password", &self.password)
            .finish_non_exhaustive()
    }
}

impl PartialEq for FetchRequest {
    /// Ids only (tests compare parsed messages); secrets are never compared or printed.
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl FetchRequest {
    /// The unit's address, its id and the way in, once every field is valid. Account and
    /// password go together (msmart-ng refuses one without the other).
    pub fn check(&self) -> Result<(IpAddr, u64, Login<'_>), ErrorInfo> {
        let invalid = |t: &str| err(ErrorCode::Invalid, t);
        let account = self.account.as_deref().map(str::trim).unwrap_or("");
        let pw = self.password.as_ref().map(|p| p.0.as_str()).unwrap_or("");
        let login = match (account.is_empty(), pw.is_empty()) {
            (true, true) => {
                let r = self.region.as_deref().unwrap_or(DEFAULT_REGION);
                Login::Default(region(r).ok_or_else(|| invalid(REGION_INVALID))?)
            }
            (true, false) => return Err(invalid(ACCOUNT_MISSING)),
            (false, true) => return Err(invalid(PASSWORD_MISSING)),
            (false, false) => {
                if account.chars().count() > MAX_ACCOUNT_CHARS
                    || account.chars().any(char::is_control)
                {
                    return Err(invalid(ACCOUNT_MISSING));
                }
                if !pw.is_ascii() {
                    return Err(invalid(PASSWORD_UNSUPPORTED));
                }
                if pw.len() > MAX_PASSWORD_LEN {
                    return Err(invalid(PASSWORD_TOO_LONG));
                }
                Login::Own {
                    account,
                    password: self.password.as_ref().expect("non-empty above"),
                }
            }
        };
        let host = self
            .host
            .trim()
            .parse()
            .map_err(|_| invalid("host_invalid"))?;
        let id = self
            .device_id
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|&d| d > 0 && d >> 48 == 0)
            .ok_or_else(|| invalid("device_id_invalid"))?;
        Ok((host, id, login))
    }
}

// ---------- HTTP ----------

/// `{<code_field>, msg, <data_field>}`; code 0 (number or string) -> the data field.
fn parse_with(body: &[u8], code_field: &str, data_field: &str) -> Result<Value, ErrorInfo> {
    let v: Value = serde_json::from_slice(body).map_err(|_| bad_reply())?;
    let code = match &v[code_field] {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .ok_or_else(bad_reply)?;
    if code != 0 {
        return Err(error_for_code(code));
    }
    match v.get(data_field) {
        Some(d) if !d.is_null() => Ok(d.clone()),
        _ => Err(bad_reply()),
    }
}

/// Parses a SmartHome reply `{code, msg, data}`.
pub fn parse_envelope(body: &[u8]) -> Result<Value, ErrorInfo> {
    parse_with(body, "code", "data")
}

/// Parses a NetHome Plus reply `{errorCode, msg, result}`.
pub fn parse_nethome(body: &[u8]) -> Result<Value, ErrorInfo> {
    parse_with(body, "errorCode", "result")
}

type HttpFactory = Arc<dyn Fn() -> reqwest::Result<reqwest::Client> + Send + Sync>;

/// The two cloud endpoints plus how to get an HTTP client (one per request, like Tuya: system
/// trust store and proxy re-read each time).
pub struct Cloud {
    base_url: String,
    nethome_url: String,
    http: HttpFactory,
}

impl Default for Cloud {
    fn default() -> Self {
        Cloud {
            base_url: BASE_URL.into(),
            nethome_url: NETHOME_BASE_URL.into(),
            http: Arc::new(net::cloud_http_client),
        }
    }
}

fn unreachable(e: &reqwest::Error) -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::Unreachable,
        detail: net::classify_http_error(e).map(String::from),
    }
}

/// A signed-in session for one fetch: `(token, deviceId)`. The deviceId is one per fetch, like
/// msmart-ng's per-process `BaseCloud.DEVICE_ID` (a session may be tied to it).
enum Session {
    NetHome(Zeroizing<String>, String),
    SmartHome(Zeroizing<String>, String),
}

impl Cloud {
    /// Tests: a fixed client (e.g. `no_proxy`) against one local server for both clouds (their
    /// paths differ).
    pub fn with_client(base_url: &str, http: reqwest::Client) -> Self {
        let base = base_url.trim_end_matches('/');
        Cloud {
            base_url: base.into(),
            nethome_url: base.into(),
            http: Arc::new(move || Ok(http.clone())),
        }
    }

    /// One POST, bounded and size-capped; returns the raw body.
    async fn post(
        &self,
        build: impl FnOnce(reqwest::Client) -> reqwest::RequestBuilder,
    ) -> Result<Zeroizing<Vec<u8>>, ErrorInfo> {
        let http = (self.http)().map_err(|_| err(ErrorCode::Io, "http_client"))?;
        let mut resp = build(http)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|e| unreachable(&e))?;
        let status = resp.status();
        if status.as_u16() == 429 {
            return Err(err(ErrorCode::Remote, RATE_LIMITED));
        }
        if !status.is_success() {
            return Err(err(ErrorCode::Remote, UNAVAILABLE));
        }
        if resp.content_length().is_some_and(|n| n > MAX_BODY as u64) {
            return Err(bad_reply());
        }
        let mut buf = Zeroizing::new(Vec::new());
        while let Some(chunk) = resp.chunk().await.map_err(|e| unreachable(&e))? {
            if buf.len() + chunk.len() > MAX_BODY {
                return Err(bad_reply());
            }
            buf.extend_from_slice(&chunk);
        }
        Ok(buf)
    }

    // ----- SmartHome -----

    /// One signed SmartHome POST; returns the reply's `data`.
    async fn call(&self, endpoint: &str, body: &Value, access: &str) -> Result<Value, ErrorInfo> {
        let contents = Zeroizing::new(body.to_string());
        let random = random_hex(16);
        let signature = sign(&contents, &random);
        // `format!`, not a URL builder: the alias keeps its slashes unescaped, as msmart-ng
        // sends it.
        let url = format!("{}/mas/v5/app/proxy?alias={endpoint}", self.base_url);
        let buf = self
            .post(|http| {
                http.post(url)
                    .header("Content-Type", "application/json")
                    .header("secretVersion", "1")
                    .header("sign", signature)
                    .header("random", random)
                    .header("accessToken", access)
                    .body(contents.as_str().to_owned())
            })
            .await?;
        parse_envelope(&buf)
    }

    fn body(dev: &str, extra: Value) -> Value {
        let mut b = json!({
            "appId": APP_ID, "src": APP_ID, "format": FORMAT, "clientType": CLIENT_TYPE,
            "language": LANGUAGE, "deviceId": dev, "stamp": stamp(),
            "reqId": random_hex(16),
        });
        if let (Some(b), Some(e)) = (b.as_object_mut(), extra.as_object()) {
            b.extend(e.clone());
        }
        b
    }

    /// SmartHome login id, then login. The access token is kept only for this fetch.
    async fn login_smarthome(
        &self,
        account: &str,
        password: &Password,
        dev: &str,
    ) -> Result<Zeroizing<String>, ErrorInfo> {
        let d = self
            .call(
                "/v1/user/login/id/get",
                &Self::body(dev, json!({ "loginAccount": account })),
                "",
            )
            .await?;
        let login_id = d["loginId"].as_str().ok_or_else(bad_reply)?;
        let pw = password.0.as_str();
        let body = json!({
            "data": { "platform": FORMAT, "deviceId": dev },
            "iotData": {
                "appId": APP_ID, "src": APP_ID, "clientType": CLIENT_TYPE,
                "loginAccount": account,
                "iampwd": iam_password(login_id, pw),
                "password": password_hash(login_id, pw),
                // msmart-ng sends token_urlsafe(120) (160 chars); 80 random bytes as hex match it.
                "pushToken": random_hex(80),
                "stamp": stamp(), "reqId": random_hex(16),
            },
        });
        let d = self.call("/mj/user/login", &body, "").await?;
        d["mdata"]["accessToken"]
            .as_str()
            .map(|s| Zeroizing::new(s.to_string()))
            .ok_or_else(bad_reply)
    }

    // ----- NetHome Plus -----

    /// One signed NetHome Plus form POST; returns the reply's `result`.
    async fn call_nethome(
        &self,
        endpoint: &str,
        session: &str,
        dev: &str,
        extra: &[(&'static str, &str)],
    ) -> Result<Value, ErrorInfo> {
        let mut f: BTreeMap<&str, String> = BTreeMap::new();
        for (k, v) in [
            ("appId", NETHOME_APP_ID),
            ("src", NETHOME_APP_ID),
            ("format", "2"),
            ("clientType", "1"),
            ("language", LANGUAGE),
            ("deviceId", dev),
            ("sessionId", session),
        ] {
            f.insert(k, v.into());
        }
        f.insert("stamp", stamp());
        for (k, v) in extra {
            f.insert(k, (*v).into());
        }
        let signature = nethome_sign(endpoint, &f);
        // The serializer is not `Send`: finish it before any await.
        let form = Zeroizing::new(
            form_urlencoded::Serializer::new(String::new())
                .extend_pairs(f.iter())
                .append_pair("sign", &signature)
                .finish(),
        );
        let url = format!("{}{endpoint}", self.nethome_url);
        let buf = self
            .post(|http| {
                http.post(url)
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .body(form.as_str().to_owned())
            })
            .await?;
        parse_nethome(&buf)
    }

    /// NetHome Plus login id, then login with the region's public default account. The session
    /// id is kept only for this fetch.
    async fn login_nethome(&self, region: &str, dev: &str) -> Result<Zeroizing<String>, ErrorInfo> {
        let (_, account, password) = DEFAULT_ACCOUNTS
            .iter()
            .find(|(r, _, _)| *r == region)
            .ok_or_else(|| err(ErrorCode::Invalid, REGION_INVALID))?;
        let d = self
            .call_nethome(
                "/v1/user/login/id/get",
                "",
                dev,
                &[("loginAccount", account)],
            )
            .await?;
        let login_id = d["loginId"].as_str().ok_or_else(bad_reply)?;
        let hash = nethome_password_hash(login_id, password);
        let d = self
            .call_nethome(
                "/v1/user/login",
                "",
                dev,
                &[("loginAccount", account), ("password", &hash)],
            )
            .await?;
        d["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| Zeroizing::new(s.to_string()))
            .ok_or_else(bad_reply)
    }

    // ----- Both -----

    async fn login(&self, login: Login<'_>) -> Result<Session, ErrorInfo> {
        let dev = random_hex(8);
        match login {
            Login::Default(region) => {
                // A refused public account is not the user's password: say so, never "wrong
                // password" (the UI would point at a field the user did not fill).
                let s = self.login_nethome(region, &dev).await.map_err(|e| {
                    if e.code == ErrorCode::Auth {
                        err(ErrorCode::Remote, DEFAULT_REFUSED)
                    } else {
                        e
                    }
                })?;
                Ok(Session::NetHome(s, dev))
            }
            Login::Own { account, password } => {
                let s = self.login_smarthome(account, password, &dev).await?;
                Ok(Session::SmartHome(s, dev))
            }
        }
    }

    /// The pair for `udp`, or `None` when the cloud does not list it.
    async fn get_token(
        &self,
        session: &Session,
        udp: &str,
        device_id: u64,
    ) -> Result<Option<Keys>, ErrorInfo> {
        let appliance = device_id.to_string();
        let d = match session {
            Session::NetHome(sid, dev) => {
                self.call_nethome(
                    "/v1/iot/secure/getToken",
                    sid,
                    dev,
                    &[("udpid", udp), ("applianceCodes", &appliance)],
                )
                .await?
            }
            Session::SmartHome(access, dev) => {
                let body = Self::body(dev, json!({ "udpid": udp, "applianceCodes": appliance }));
                self.call("/v1/iot/secure/getToken", &body, access).await?
            }
        };
        let list = d["tokenlist"].as_array().ok_or_else(bad_reply)?;
        let Some(entry) = list.iter().find(|t| {
            t["udpId"]
                .as_str()
                .is_some_and(|u| u.eq_ignore_ascii_case(udp))
        }) else {
            return Ok(None);
        };
        let (t, k) = (entry["token"].as_str(), entry["key"].as_str());
        match (t, k) {
            (Some(t), Some(k)) => Keys::new(t, k).map(Some).ok_or_else(bad_reply),
            _ => Err(bad_reply()),
        }
    }
}

/// A failed fetch. `lan`: it failed while checking the keys with the unit (the UI then shows the
/// LAN hints: phone app holding the connection, VPN, Wi-Fi), not while talking to the cloud.
#[derive(Debug)]
pub struct FetchError {
    pub lan: bool,
    pub err: ErrorInfo,
    /// Default path: the regions tried, in order (for the log line; never secrets).
    pub regions: Vec<&'static str>,
}

fn cloud_err(err: ErrorInfo) -> FetchError {
    FetchError {
        lan: false,
        err,
        regions: vec![],
    }
}

/// No new region is started with less than this left of the fetch budget (a sign-in, a
/// getToken and a handshake rarely fit in less).
pub const HOP_MIN_BUDGET: Duration = Duration::from_secs(3);

/// [`HOP_ORDER`] rotated to start at `first`: each region once.
pub fn hop_order(first: &str) -> Vec<&'static str> {
    let i = HOP_ORDER.iter().position(|r| *r == first).unwrap_or(0);
    HOP_ORDER[i..]
        .iter()
        .chain(&HOP_ORDER[..i])
        .copied()
        .collect()
}

/// Errors that belong to the shared account of one region (locked, refused, its cloud busy):
/// another region's account may work. Everything else (the unit, the network, the keys) would
/// fail the same way anywhere, so it never hops. (Handshake errors carry driver tokens, never
/// these.)
fn hops(e: &FetchError) -> bool {
    matches!(
        e.err.detail.as_deref(),
        Some(RATE_LIMITED | DEFAULT_REFUSED | UNAVAILABLE)
    )
}

/// Signs in, fetches the pair and confirms it with `verify` (a handshake with the unit). An
/// `Auth` answer from `verify` means "wrong pair": the other byte order is tried (msmart-ng
/// order: little, then big). Any other `verify` failure stops (the unit is not reachable).
///
/// Default path: if the region's shared account is rate-limited, refused or its cloud
/// unavailable, the next region of [`hop_order`] is tried: one pass, each region at most once,
/// first success wins, else the last error. No new region starts with less than
/// [`HOP_MIN_BUDGET`] left. The own account never hops. Everything is bounded by `limit`.
pub async fn fetch_keys(
    cloud: &Cloud,
    login: Login<'_>,
    device_id: u64,
    verify: impl AsyncFn(&Keys) -> Result<(), ErrorInfo>,
    limit: Duration,
) -> Result<Keys, FetchError> {
    let timeout = || cloud_err(err(ErrorCode::Unreachable, "timeout"));
    let Login::Default(first) = login else {
        return tokio::time::timeout(limit, fetch_once(cloud, login, device_id, &verify))
            .await
            .unwrap_or_else(|_| Err(timeout()));
    };
    let start = tokio::time::Instant::now();
    let mut tried = Vec::new();
    let mut last = None;
    for region in hop_order(first) {
        let left = limit.saturating_sub(start.elapsed());
        if !tried.is_empty() && left < HOP_MIN_BUDGET {
            break;
        }
        tried.push(region);
        let once = fetch_once(cloud, Login::Default(region), device_id, &verify);
        match tokio::time::timeout(left, once).await {
            Ok(Ok(keys)) => return Ok(keys),
            Ok(Err(e)) => {
                let again = hops(&e);
                last = Some(e);
                if !again {
                    break;
                }
            }
            Err(_) => {
                last = Some(timeout());
                break;
            }
        }
    }
    let mut e = last.unwrap_or_else(timeout);
    e.regions = tried;
    Err(e)
}

/// One sign-in and token fetch on one cloud account, unbounded (the caller bounds it).
async fn fetch_once(
    cloud: &Cloud,
    login: Login<'_>,
    device_id: u64,
    verify: &impl AsyncFn(&Keys) -> Result<(), ErrorInfo>,
) -> Result<Keys, FetchError> {
    let udps = [udpid(device_id, false), udpid(device_id, true)];
    let [Some(little), Some(big)] = udps else {
        return Err(cloud_err(err(ErrorCode::Invalid, "device_id_invalid")));
    };
    let session = cloud.login(login).await.map_err(cloud_err)?;
    let mut rejected = false;
    for udp in [little, big] {
        let listed = match cloud.get_token(&session, &udp, device_id).await {
            Ok(k) => k,
            // The unit already refused a pair: that is the real reason, not the cloud's
            // answer for the other byte order.
            Err(_) if rejected => break,
            Err(e) => return Err(cloud_err(e)),
        };
        let Some(keys) = listed else {
            continue;
        };
        match verify(&keys).await {
            Ok(()) => return Ok(keys),
            Err(e) if e.code == ErrorCode::Auth => rejected = true,
            Err(e) => {
                return Err(FetchError {
                    lan: true,
                    err: e,
                    regions: vec![],
                })
            }
        }
    }
    let (code, token) = if rejected {
        (ErrorCode::Auth, KEYS_REJECTED)
    } else {
        (ErrorCode::Remote, DEVICE_NOT_FOUND)
    };
    Err(cloud_err(err(code, token)))
}

/// `{id, ok: true}` / `{id, err, lan}`: the reply to `midea_cloud_fetch`. Never the keys.
pub fn reply(id: u32, r: &Result<(), FetchError>) -> Value {
    match r {
        Ok(()) => json!({ "id": id, "ok": true }),
        Err(e) => json!({ "id": id, "err": e.err, "lan": e.lan }),
    }
}

// ---------- Pending slot ----------

/// Fetched keys waiting for Save, in the host's memory only. Bound to the device id; gone after
/// [`PENDING_TTL`], on `clear` (Save succeeded, setup closed, a new fetch started) and when its
/// expiry timer fires (`expire` with the generation `put` returned).
#[derive(Default)]
pub struct Pending {
    slot: Option<(u64, Keys, Instant)>,
    gen: u64,
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pending(set={}, gen={})", self.slot.is_some(), self.gen)
    }
}

impl Pending {
    /// Replaces whatever was waiting; returns the generation for the expiry timer.
    pub fn put(&mut self, device_id: u64, keys: Keys, now: Instant) -> u64 {
        self.gen += 1;
        self.slot = Some((device_id, keys, now));
        self.gen
    }

    /// The keys for `device_id` if still fresh.
    pub fn get(&self, device_id: u64, now: Instant) -> Option<&Keys> {
        match &self.slot {
            Some((id, k, at)) if *id == device_id && now.duration_since(*at) < PENDING_TTL => {
                Some(k)
            }
            _ => None,
        }
    }

    pub fn clear(&mut self) {
        self.gen += 1;
        self.slot = None;
    }

    /// Expiry timer: clears only the fetch that armed it.
    pub fn expire(&mut self, gen: u64) {
        if gen == self.gen {
            self.slot = None;
        }
    }

    pub fn is_set(&self) -> bool {
        self.slot.is_some()
    }
}

/// `--demo`: zero keys bound to the unit the request names (so Save with any demo unit reaches
/// the host's `demo_mode` answer, never `midea_cloud_expired`). Never the network.
pub fn demo_keys(r: &FetchRequest) -> Option<(u64, Keys)> {
    let id = r.device_id.trim().parse::<u64>().ok()?;
    Some((id, Keys::new(&"0".repeat(128), &"0".repeat(64))?))
}

/// The host's "Get token and key" bookkeeping, kept pure so it can be tested: one fetch at a
/// time, the reply of a disowned fetch dropped, and the pending slot cleared on a new fetch,
/// setup close / page reload (`forget`), a successful save (`saved`) and its expiry timer.
#[derive(Default, Debug)]
pub struct CloudFlow {
    fetching: bool,
    req: Option<u32>,
    pending: Pending,
}

impl CloudFlow {
    /// `false` when a fetch is already running (reply `scan_busy`). Otherwise whatever was
    /// waiting is cleared and `id` becomes the fetch whose reply is wanted.
    pub fn start(&mut self, id: u32) -> bool {
        if self.fetching {
            return false;
        }
        self.pending.clear();
        self.fetching = true;
        self.req = Some(id);
        true
    }

    /// The reply for the UI and, on success, the generation for the expiry timer. `None`: the
    /// fetch was disowned (setup closed or reloaded) or is not the one wanted; say nothing.
    pub fn done(
        &mut self,
        id: u32,
        res: Result<(u64, Keys), FetchError>,
        now: Instant,
    ) -> Option<(Value, Option<u64>)> {
        self.fetching = false;
        if self.req.take() != Some(id) {
            return None;
        }
        Some(match res {
            Ok((device_id, keys)) => {
                let gen = self.pending.put(device_id, keys, now);
                (reply(id, &Ok(())), Some(gen))
            }
            Err(e) => (reply(id, &Err(e)), None),
        })
    }

    /// Setup closed or the page reloaded: drop the keys and disown a fetch still running.
    pub fn forget(&mut self) {
        self.pending.clear();
        self.req = None;
    }

    /// A save succeeded (the keys are in the Keychain now).
    pub fn saved(&mut self) {
        self.pending.clear();
    }

    /// The expiry timer armed by `done`.
    pub fn expire(&mut self, gen: u64) {
        self.pending.expire(gen);
    }

    pub fn pending(&self) -> &Pending {
        &self.pending
    }
}
