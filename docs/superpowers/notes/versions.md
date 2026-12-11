# Dependency versions and gotchas (researched 2026-12-10)

Versions from `cargo search`; APIs from Context7 docs. Pin only when a task first adds the crate.

| Crate | Version | Notes |
|---|---|---|
| tao | 0.38 | windowing + event loop |
| wry | 0.58 | webview |
| tray-icon | 0.28 | menu bar icon |
| window-vibrancy | 0.8 | macOS NSVisualEffectView |
| keyring | 4 | see below |
| sys-locale | 0.3 | `sys_locale::get_locale() -> Option<String>` (not covered by Context7; verify at use) |
| tokio | 1 | features: `rt-multi-thread`, `time`, `sync`, `macros` as needed (default = none) |
| reqwest | 0.13 | rustls is the default TLS; `features = ["json"]`; `native-tls` is opt-in |
| serde / toml / thiserror / dirs | 1 / 1 / 2 / 7 | already in use |

## Midea cloud (researched 2026-12-10, feature "Get token and key")

- Oracle: msmart-ng **2026.11.1** `msmart/cloud.py` (`NetHomePlusCloud`, `SmartHomeCloud`, their
  `_Security`), `msmart/lan.py` (`Security.udpid`), `msmart/discover.py` (`_get_cloud`:
  `NetHomePlusCloud(region, account, password)`; `_authenticate_device`: little-endian udpid
  first, big-endian only after the unit rejects the pair with an `AuthenticationError`),
  `msmart/cli.py` (`--region` choices = `CLOUD_CREDENTIALS` keys, default `DEFAULT_CLOUD_REGION`
  "US"). Vectors: `tools/gen_midea_cloud_vectors.py` (synthetic inputs, oracle constants).
- Default path (ruling 2026-12-10): `discover` with no account signs in to NetHome Plus
  (`https://mapp.appsmb.com`, app id 1017) with the public default account of the region
  (`NetHomePlusCloud.CLOUD_CREDENTIALS`, published in the library). Form POSTs; `sign` field =
  sha256(path + sorted `k=v&...` (raw values) + app key); password = sha256(loginId +
  sha256hex(pw) + app key); reply `{errorCode, msg, result}`; session id in later bodies. No
  automatic region fallback in the oracle; ac-bar adds one bounded pass over the other regions
  (see `fetch_keys`) after the shared US account was found locked for hours (2026-12-11), and
  defaults to DE (oracle: US). Deviations: no retries (oracle:
  3 x 10 s on timeouts); an unlisted udpid moves on to the other byte order (oracle aborts).
- Own account (optional): `SmartHomeCloud` (global server `https://mp-prod.appsmb.com`, app id
  1010) with the user's email and password. msmart-ng's `--account` goes to NetHome Plus instead;
  ac-bar uses SmartHome because MSmartHome is the current app (and NetHome Plus accounts can use
  the default path anyway). SmartHome's own `CLOUD_CREDENTIALS` are not ported (`discover`
  never uses them).
- getToken on SmartHome needs `applianceCodes` (else code 3004) and only answers for the account
  that owns the unit (empty tokenlist otherwise; 3201 when bound to another account):
  msmart-ng PR #288, https://github.com/mill1000/midea-msmart/pull/288 (release 2026.8.1,
  https://github.com/mill1000/midea-msmart/releases).
- Error codes: 3101 wrong password, 3102 unknown account, 3106/3144 dead session, 3301 bad app
  key, 7610 account locked (~5 min), 9999 transient, 65027 too many signed-in devices:
  midea-local `midealocal/exceptions.py` (https://github.com/rokam/midea-local) and
  midea-beautiful-air `cloud.py` (https://github.com/nbogojevic/midea-beautiful-air).
  midea-local also returns both endian pairs and lets the device decide, and does a region
  re-route (`/v1/unitcenter/router/user/name`, `/v1/multicloud/platform/user/route`) that
  msmart-ng does not: not ported (region mismatch surfaces as 3102).
- Google/Apple sign-in accounts have no password, so they cannot use the own-account path; the
  default path needs no account (ruling 2026-12-10). No official Midea page on setting a password
  for such accounts was found (searches 2026-12-10).
- Crates: `zeroize` 1 (already in the tree via aws-lc-rs) wraps the password, access token and
  keys; `Zeroizing<T>: Deserialize` needs the `serde` feature, so `Password` deserializes a
  `String` and wraps it. `getrandom` 0.4 (already in Cargo.lock) for request nonces
  (`getrandom::fill`). reqwest 0.13: per-request `RequestBuilder::timeout`, body read with
  `Response::chunk` against a 64 KiB cap (Context7 docs). `.form()` is behind reqwest's `form`
  feature (off here), so NetHome form bodies use `form_urlencoded` 1 (already in the tree via `url`).

## macOS menu-bar popover gotchas

- **Main thread**: tray-icon must be created on the main thread AFTER the event loop is running
  (tao: first at `StartCause::Init`), else `Error::NotMainThread`. The event loop must own the main thread.
- **Template icon**: `TrayIconBuilder::with_icon_templated(icon)` / `TrayIcon::set_icon_templated(Some(icon))`
  (macOS only). Alpha channel only; system recolors for light/dark menu bar.
- **Tray events**: `TrayIconEvent` is `#[non_exhaustive]` (always add `_ =>`). `Click { rect, button, button_state, .. }`
  gives the icon `rect` for positioning the popover; filter on `MouseButtonState::Up` to avoid double fire.
  Events arrive via `TrayIconEvent::receiver()` or `set_event_handler`; forward them into the tao loop with a proxy.
- **EventLoopProxy**: `EventLoopBuilder::<MyEvent>::with_user_event().build()`, `event_loop.create_proxy()`;
  `proxy.send_event(e)` is `Send`/`Clone`, callable from tokio threads, returns `Err(EventLoopClosed)` after exit.
  Events surface as `Event::UserEvent(e)`.
- **Menu-bar-only app**: `use tao::platform::macos::{EventLoopExtMacOS, ActivationPolicy};`
  `event_loop.set_activation_policy(ActivationPolicy::Accessory)` (and/or `set_dock_visibility(false)`),
  before `run`. Needs `mut` event loop.
- **wry**: `WebViewBuilder::new().with_transparent(true).with_html(..)/with_url(..).with_ipc_handler(|req: Request<String>| ..)`.
  JS to Rust: `window.ipc.postMessage("..")`; Rust to JS: `webview.evaluate_script(..)`. Handlers are not `Send`:
  keep them on the main thread and bounce to tokio via channels. `with_accept_first_mouse(true)` helps a popover
  that is not yet key. `with_html` pages have a null origin.
- **Vibrancy on a wry window**: window must be transparent (`WindowBuilder::with_transparent(true)`) AND the
  webview transparent AND page CSS `html, body { background: transparent }`.
  `window_vibrancy::apply_vibrancy(&window, NSVisualEffectMaterial::HudWindow, Some(NSVisualEffectState::Active), Some(radius))`
  must run on the main thread (`Error::NotMainThread`); newer materials silently downgrade on old macOS.
  Use `State::Active` so a non-key popover is not greyed out. tao `Window` implements `HasWindowHandle`.
- **keyring 4**: default feature `v1` provides the legacy-style `Entry::new(service, user)`, `set_password`,
  `get_password`, `delete_credential` (macOS backend: apple-native-keyring-store). Errors include `NoEntry`,
  `NoDefaultStore`, `NoStorageAccess`. Confirm the exact import path (`keyring::Entry` vs `keyring::v1::Entry`) at first use.
- **tokio + tao**: tao owns the main thread, so build a `tokio::runtime::Runtime` (multi-thread) once, keep it
  alive for the process, and `rt.spawn(..)` / `rt.handle().clone()` from UI callbacks; report results back via the proxy.

## VPN resilience (Task 10, researched 2026-12-10)

Sources: crate sources in `~/.cargo/registry` for the locked versions (reqwest 0.13.5, hyper-util
0.1.22, socket2 0.6.5, if-addrs 0.16.0, tokio-rustls 0.26.6), docs.rs, Apple TN3179.

- **System trust store (reqwest 0.13.5).** `default = ["default-tls", "charset", "http2",
  "system-proxy"]`, `default-tls = ["rustls"]`, and `rustls` pulls `rustls-platform-verifier`
  (reqwest `Cargo.toml`). With no custom roots, `async_impl/client.rs` installs
  `rustls_platform_verifier::Verifier::new(provider)`, which on macOS asks Security.framework
  (SecTrust), so admin- and user-installed Keychain roots (a company TLS-inspection CA) are trusted.
  No `rustls-native-certs` / `native-tls` switch needed. We list the features explicitly in
  `Cargo.toml` (`default-features = false` + `json, rustls, system-proxy, charset, http2`) so they
  cannot silently disappear.
- **System proxy.** Feature `system-proxy` = `hyper-util/client-proxy-system`. reqwest adds
  `Matcher::system()` unless `.proxy(..)`/`.no_proxy()` is called. hyper-util `proxy/matcher.rs`
  `from_system()` reads env vars (`HTTP(S)_PROXY`, `ALL_PROXY`, `NO_PROXY`) and then, on macOS,
  `proxy/mac.rs` reads `SCDynamicStore` proxies: only `HTTPEnable/HTTPProxy/HTTPPort` and
  `HTTPSEnable/HTTPSProxy/HTTPSPort`. **Not supported:** PAC (`ProxyAutoConfigURLString`), WPAD,
  `ExceptionsList`. `ac-bar diagnose` reports when PAC is on.
- **Error shapes (verified with a probe against reqwest 0.13.5).** Refused: `reqwest::Error` >
  `hyper_util::client::legacy::Error` ("client error (Connect)") > "tcp connect error" >
  `io::Error` (os error 61). DNS: `is_dns()` true. TLS: tokio-rustls `common/mod.rs` wraps the
  failure as `io::Error::new(InvalidData, rustls::Error)`; `io::Error::source()` does NOT expose a
  wrapped custom error, so the walker also opens `io::Error::get_ref()`. Proxy CONNECT failures are
  hyper-util `TunnelError` (not exported; Display prefix `"tunnel error: "`). `rustls` 0.23 is a
  direct dependency (`default-features = false`, same version) only to downcast
  `rustls::Error::InvalidCertificate(_)`.
- **Interface binding (socket2 0.6.5).** `Socket::bind_device_by_index_v4(Option<NonZeroU32>)` is
  gated on feature `all` and `target_os = "macos"` (among others) and sets `IPPROTO_IP/IP_BOUND_IF`
  on Apple platforms (`src/sys/unix.rs`). Tokio integration: `socket2::Socket::new(Domain::for_address,
  Type::STREAM, Some(Protocol::TCP))`, bind, `set_nonblocking(true)`, then
  `tokio::net::TcpSocket::from_std_stream(sock.into()).connect(addr).await` (tokio docs show this
  exact socket2 pattern on `from_std_stream`).
- **Interface enumeration: `if-addrs` 0.16.** Safe wrapper over `getifaddrs` exposing `name`,
  `addr` (`Ifv4Addr { ip, netmask, prefixlen, broadcast }`), `index` (via `if_nametoindex`),
  `is_p2p()` (IFF_POINTOPOINT) and `is_oper_up()` (IFF_RUNNING) on all POSIX targets. Chosen over
  `nix` (bigger, needs features and manual netmask math) and raw `libc::getifaddrs` (unsafe code
  for no gain).
- **Local Network privacy (Apple TN3179, rev. 2026-10-06).** macOS 15+: outgoing TCP to a local
  network address (an address on a broadcast-capable interface's network; VPN and cellular are not
  local networks) needs the Local Network privilege. Apps should set
  `NSLocalNetworkUsageDescription` (already emitted by `scripts/bundle.sh`, localized via
  `InfoPlist.strings` for en and pt-BR since Task 9). Exempt: launchd daemons, root, and
  **command-line tools run from Terminal or SSH** (so `ac-bar diagnose` from Terminal can pass
  while the `.app` is denied). Identity is tracked by code signature + main executable UUID;
  ad-hoc signing makes tracking unreliable across rebuilds. The first operation may be denied
  before the user answers the alert (retry). TN3179 does not name the errno a denied BSD socket
  gets; "No route to host" (EHOSTUNREACH) is commonly reported but unconfirmed, so it folds into
  `no_route` and the hint mentions the permission. Reset buttons in System Settings since macOS
  27.2.
- **Tuya global error codes (final review wave, 2026-12-10).** Official table
  https://developer.tuya.com/en/docs/iot/error-code?id=K989ruxx88swc (also
  https://developer.tuya.com/en/docs/iot/global-error-code?id=Kaa7xrmxyveaf), fetched via Context7
  (`/websites/developer_tuya_en`): 1004 `sign invalid`, 1010 `token is expired`, 1011 `token
  invalid`, 1013 `request time is invalid` ("The request timestamp has expired... quite different
  from the current time"). The driver maps 1013 to `Remote` + detail `clock_skew` (hint
  `error.hint.clock_skew`: check the Mac's date and time), never to `Auth`.
- **wry 0.58.2 (crate source, `src/lib.rs`).** `WebViewBuilder::with_on_page_load_handler(Fn(PageLoadEvent,
  String))` with `PageLoadEvent::{Started, Finished}`; `WebViewBuilderExtDarwin::with_on_web_content_process_terminate_handler(Fn())`
  (macOS/iOS trait, must be imported); `WebView::reload() -> wry::Result<()>`.

## DMG release, start at login, onboarding (researched 2026-12-10)

- **`objc2-service-management` 0.3.2** (crates.io; same objc2 0.6 / objc2-foundation 0.3.2 family
  as tao/wry, so no second objc2 in the tree). Chosen over `smappservice-rs` 0.1.3 (small
  third-party wrapper) and a hand-written `msg_send!` (more `unsafe` for no gain). Generated
  source (`~/.cargo/registry/.../objc2-service-management-0.3.2/src/generated/SMAppService.rs`):
  `SMAppService::mainAppService()`, `registerAndReturnError()` / `unregisterAndReturnError()`
  (`Result<(), Retained<NSError>>`, feature `objc2-foundation`), `status() -> SMAppServiceStatus`
  (`NotRegistered=0, Enabled=1, RequiresApproval=2, NotFound=3`, feature `objc2`),
  `openSystemSettingsLoginItems()`. Default features off; we enable `std, objc2,
  objc2-foundation, SMAppService, SMErrors`. Error codes from `SMErrors.rs` (`kSMError*`:
  2 internal, 3 invalid signature, 4 authorization, 6 job not found, 8 plist not found,
  11 launch denied by user, 12 already registered). Status semantics from Apple's
  ServiceManagement docs via Context7 (`/websites/developer_apple_servicemanagement`):
  `requiresApproval` is also returned when the user revokes consent in System Settings, so the
  state is re-read on every Settings open. Calls go to `backgroundtaskmanagementd` over XPC:
  run them on a blocking thread.
- **Triggering the Local Network alert (Apple TN3179, rev. 2026-10-06, fetched as
  `.../tn3179-understanding-local-network-privacy.md`).** "Making an outgoing TCP connection"
  and "Connecting a UDP socket" to a local network address both require local network access;
  the checks are deep in the stack and apply to BSD sockets. "There's no API to explicitly bring
  up the local network alert (FB8711182) ... One approach that works well is to connect a UDP
  socket to a local network address. This triggers the local network alert without generating
  any network traffic" (their sample: link-local IPv6 of broadcast-capable interfaces, port 9,
  random host part). "There's no general API that returns whether the current process has local
  network access." The system "may deny the operation immediately, before the user has
  responded to the alert" (add retry logic). macOS fails to show the alert for very short-lived
  processes (FB16131937).
  **Probe, revised in the fix wave (2026-12-10):** the review ruled that the probe must never
  open a TCP connection to the Midea unit (it accepts one connection) and must actually send.
  TN3179's "Local network operations" table lists "Sending a UDP multicast" as requiring local
  network access, and states that "all multicast addresses (224.0.0.0/4, ff00::/8) ... are local
  network addresses"; "The multicast entitlement isn't required on macOS". So one datagram to the
  mDNS group 224.0.0.251:5353 is a documented local network operation and triggers the alert.
  (TN3179 also says a UDP `connect()` alone triggers it "without generating any network
  traffic", so the earlier connect-only variant was documented too; the send is kept per the
  ruling.) Our probe: a 42-byte mDNS PTR question for `_ac-bar-probe._udp.local` (a service type
  nobody advertises, so no device answers; no reply is read), sent with `IP_MULTICAST_IF` set to
  a physical interface's IPv4 address (so a VPN cannot capture it) and TTL 1, stopping at the
  first send that goes out. Result `asked` only; it never claims an AC is reachable. EPERM (what
  a denied socket is expected to get; TN3179 does not name the errno) and EHOSTUNREACH map to
  `no_route`. Not verified on a real first run (it would trigger the real alert on this Mac).
- **Gatekeeper.** Apple Mac User Guide "Open a Mac app from an unknown developer" (mh40616):
  System Settings > Privacy & Security > Security > Open Anyway, confirm, login password;
  "available for about an hour after you try to open the app". The page does not state which
  macOS versions it covers. Apple developer news "Updates to runtime protection in macOS
  Sequoia" (https://developer.apple.com/news/?id=saqachfa): Control-click > Open no longer
  bypasses Gatekeeper on macOS 15+. This Mac runs macOS 27.2.1, newer than those pages.
- **Release actions** (latest tags via `gh api repos/<r>/releases/latest`, 2026-12-10):
  `actions/checkout` v7.0.1, `actions/upload-artifact` v7.0.2, `actions/download-artifact`
  v8.0.2, `actions/attest-build-provenance` v4.2.2 (v4 is a wrapper over `actions/attest`;
  needs `id-token: write` and `attestations: write`; `actions/attest` also lists
  `artifact-metadata: write` for an artifact storage record, not requested here).
- **hdiutil** on macOS 27 prints a deprecation warning for `create`/`attach`/`detach` (use
  `diskutil image ...`); still functional. GitHub `macos-latest` images are older.

## Discovery: Midea LAN scan and Tuya hub listing (researched 2026-12-10)

**Midea UDP discovery** (oracle: msmart-ng 2026.11.1 in `tools/.venv`, `msmart/discover.py`,
`msmart/const.py`, `msmart/lan.py`; upstream test shapes in
[`msmart/tests/test_discover.py`](https://github.com/mill1000/midea-msmart/blob/main/msmart/tests/test_discover.py)).

- Request: the fixed 72-byte `DISCOVERY_MSG` (a V2 `5A5A` packet), sent `discovery_packets` (3)
  times to UDP **6445** and **20086**, to 255.255.255.255 with `SO_BROADCAST` (or to one host).
- Version: XML parses -> V1 (needs a TCP device-info query: ac-bar ignores V1); `5A5A` -> V2;
  `8370` -> V3. V3 replies are a V2 packet wrapped in an 8-byte header and a **16-byte** trailer
  (msmart strips `[8:-16]`, not the 32-byte tag of session packets).
- V2 part: device id = 6 bytes little-endian at `[20:26]`; encrypted body = `[40:-16]`,
  AES-128-ECB + PKCS7 under md5(`SIGN_KEY`) (`Security.decrypt_aes`). The MD5 signature and the
  length field are **not** checked by msmart for discovery, so ac-bar does not check them either.
- Body: IP reversed `[0:4]` (msmart logs a mismatch and uses the sender address), port u16le
  `[4:6]`, serial `[8:40]`, name length `[40]`, name (`net_ac_XXXX`, the unit's AP SSID; the
  device type is the hex after the first `_`, `0xAC` = air conditioner).
- **`msmart-ng discover` (CLI) is not broadcast-only**: it runs `Discover.discover` with the default
  `auto_connect=True`, which logs in to the Midea cloud, fetches the token/key and opens a TCP
  session to each unit. For a side-effect-free comparison use
  `Discover.discover(auto_connect=False)` from Python.
- macOS: `IP_BOUND_IF` (socket2 `bind_device_by_index_v4`) pins each socket to a physical
  interface; Apple TN3179 lists broadcast/multicast sends as local network operations, so the
  first scan can show the Local Network alert; a denied permission surfaces as a send error
  (`EHOSTUNREACH`/`EPERM`), mapped to the existing `no_route` LAN hint.

**Tuya hub listing** (Context7 `/websites/developer_tuya_en` and the pages below).

- Chosen: `GET /v2.0/cloud/thing/device`, "Query Devices in Project", **IoT Core** service
  ([doc](https://developer.tuya.com/en/docs/cloud/734e8088a6?id=Kcspwthd1f5tb)). Query
  `product_ids` (<= 5), `categories` (<= 5, comma-separated), `last_id` (cursor: last device id
  of the previous page, omitted on the first), `page_size` (**required, max 20**). `result` is a
  bare array of `{id, name, customName, category, isOnline, productName, localKey, ip, ...}`.
  End of list is undocumented: ac-bar stops on a short page, a repeated cursor or 10 pages.
- Alternatives: `GET /v1.3/iot-03/devices` (filters `category`, cursor `last_row_key`,
  `{list, has_more, total}`; [doc](https://developer.tuya.com/en/docs/cloud/dc413408fe?id=Kc09y2ons2i3b))
  and `GET /v1.0/iot-01/associated-users/devices` (linked app users; part of the separate Smart
  Home Basic Service, [doc](https://developer.tuya.com/en/docs/cloud/smart-home-basic-service?id=Kconis1yii4be)).
  Both kept as fallbacks if the v2.0 call turns out not to cover linked Smart Life devices.
- IR hub category: **`wnykq`** is not in Tuya's
  [standard category list](https://developer.tuya.com/en/docs/iot/standarddescription?id=K9i5ql6waswzq)
  (which only has `ykq`, a handheld remote). Home Assistant's tuya integration
  (`homeassistant/components/tuya/const.py`) lists `WNYKQ = "wnykq"` as "Smart WiFi IR Remote
  (undocumented)", and user device dumps show IR blasters as `wnykq` (e.g.
  [home-assistant/core#116023](https://github.com/home-assistant/core/issues/116023)). Virtual
  remotes under a hub (e.g. `infrared_ac`) are excluded. **Pending real verification.**
- Errors ([error codes](https://developer.tuya.com/en/docs/iot/error-code?id=K989ruxx88swc)):
  `28841101` API is not subscribed, `28841105` project is not authorized to use this API ->
  `tuya_service_not_subscribed`; `1106` permission deny -> `tuya_permission_denied`. Both are
  `Remote` (credentials are fine) and apply to every Tuya call, Load remotes included.
