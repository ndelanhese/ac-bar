# AGENTS.md

Guidance for coding agents (and humans) working in this repository.

## Project overview

ac-bar is a macOS menu bar app in Rust that controls air conditioners from one popover:

- **Midea** units over the local network (Midea V3 LAN protocol; token and key fetched once in
  setup with one click: msmart-ng's public method, no account, own account optional, msmart-ng
  in a terminal as a fallback; the unit accepts one local connection at a time).
- **Tuya IR** units (any AC behind a Tuya infrared blaster) through the Tuya cloud API. IR is
  one-way, so the UI shows the last command sent, never a read-back state.

Stack: `tao` (event loop) + `wry` (WKWebView popover) + `tray-icon` + `window-vibrancy` on the
main thread; `tokio` and `reqwest` (rustls with the macOS trust store, system proxy) for I/O.
The UI is plain HTML/CSS/JS in `ui/`, embedded in the binary. English and pt-BR are shipped.
Status: alpha. Unit and integration tested; Midea discovery found a unit on a real LAN (same
result as msmart-ng). Midea control, Tuya control, the Tuya hub listing and the Midea cloud
"Get token and key" are still unverified on real hardware / a real account.

## Repository layout

| Path | What |
|---|---|
| `src/main.rs` | App entry: tray, popover window, webview, IPC dispatch, `diagnose` subcommand, `--demo` |
| `src/service.rs` | Orchestration: `AcBackend` seam, per-AC slots, debounce, cache, `pending_temp` overlay |
| `src/drivers/midea.rs` | Midea V3 LAN driver (handshake, AES, frames) |
| `src/drivers/tuya_ir.rs` | Tuya cloud IR driver (signing, token cache, commands, remote listing) |
| `src/drivers/mod.rs` | `Driver` enum dispatch |
| `src/model.rs` | `AcState`, `Command`, `ErrorCode`, `ErrorInfo` |
| `src/config.rs` | `~/.config/ac-bar/config.toml` loader/validator (never holds secrets, written `0600`) |
| `src/secrets.rs` | Keychain access via `keyring-core` (service `ac-bar`) |
| `src/setup.rs` | Guided setup backend (validation, save, load remotes) |
| `src/store.rs` | `~/.config/ac-bar/state.json`: last sent state of IR ACs; `write_private` (atomic, `0600`) |
| `src/prefs.rs` | `~/.config/ac-bar/prefs.json`: app preferences (`onboarding_done`); never settings or secrets |
| `src/login_item.rs` | Start at login: `LoginItem` seam over `SMAppService.mainApp`, `FakeLoginItem` for tests/demo |
| `src/midea_cloud.rs` | Midea cloud (NetHome Plus defaults, SmartHome own account): token/key fetch, pending-keys slot |
| `src/discovery.rs` | Midea UDP discovery ("Find my air conditioner"): reply parser, scan loop, UDP transport |
| `src/net.rs`, `src/diagnose.rs` | VPN-aware networking (interface binding, failure classification) and `ac-bar diagnose` |
| `src/i18n.rs`, `locales/*.json` | Locale detection and dictionaries shared by Rust and the UI |
| `src/popover.rs`, `src/ipc.rs`, `src/demo.rs` | Popover placement, IPC message types, demo backend |
| `ui/` | Popover UI; host contract in `ui/README.md` |
| `tests/` | Rust integration tests; `tests/js/` Node UI tests; `tests/fixtures/` dummy vectors |
| `examples/` | Manual smoke tests against real hardware (never run in CI) |
| `scripts/bundle.sh` | Builds `target/bundle/ac-bar.app` (ad-hoc signed; `TARGETS=...` for a universal binary) |
| `scripts/make-dmg.sh` | Universal ad-hoc signed DMG + SHA-256, built locally; see `docs/RELEASING.md` |
| `tools/` | Python generators for test vectors, the tray icon and the app icon (`assets/AppIcon.icns`) |
| `docs/` | Design spec, plan, UI screenshots |

## Commands

```sh
cargo build                                  # debug build
cargo run -- --demo                          # three fake ACs: no hardware, Keychain or config file
cargo run -- diagnose                        # network report for VPN troubleshooting, no GUI
cargo test                                   # all Rust tests (hermetic)
cargo clippy --all-targets -- -D warnings    # must be clean
cargo fmt --check                            # must be clean
node --test tests/js/*.test.mjs              # UI logic tests (Node 20+, no npm deps)
scripts/bundle.sh                            # release .app in target/bundle/
TARGETS=aarch64-apple-darwin scripts/make-dmg.sh   # DMG for the host arch (universal needs both targets)
AC_BAR_EXIT_AFTER_MS=3000 cargo run -- --demo   # launch smoke: quits after 3 s
```

Other env flags: `AC_BAR_DEBUG=1` (logs IPC/focus event kinds, never values),
`AC_BAR_SHOW_ON_START=1` (opens the popover at launch).

Before you finish a change, run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
`cargo test` and the Node tests. CI runs the same plus a host-arch `scripts/make-dmg.sh` smoke and
a workflow lint on `macos-latest`.

## Architecture invariants (do not break)

- **`AcBackend` seam.** `Service` talks to devices only through the `AcBackend` trait
  (`get`, `send`). Tests use fake backends. New device kinds go behind it, via `Driver`.
- **Per-AC send lock.** Each AC slot has a `send_lock`: a `get` never overlaps a `send` on the
  same AC, and sends on the same AC are serialized. Different ACs never block each other (no
  global network gate).
- **Temperature debounce and `pending_temp` overlay.** `SetTemp` is debounced (`DEBOUNCE`,
  400 ms) per AC; until it is sent, the pending value overlays every view (snapshots and cached
  views), so an optimistic edit is never reverted by a refresh. A failed final send clears it
  and resets the cache.
- **Midea: one connection, 3 s budget.** Connect, handshake, exchange and disconnect right
  away; the whole exchange is bounded by `TIMEOUT` (3 s) in `src/drivers/midea.rs`. Never keep
  a persistent connection: the unit accepts only one, and the phone app needs it too.
- **Secrets only in the Keychain.** The Midea token/key and Tuya Access ID/Secret live only in
  the macOS Keychain (`src/secrets.rs`). Never write them to `config.toml`, `state.json`, logs,
  `ErrorInfo.detail`, IPC replies or test output. IPC only reports `"set" | "unset" | "unknown"`.
  Secret values travel JS -> host only.
- **Errors are codes plus detail tokens.** Rust returns `ErrorInfo { code, detail }` with a
  machine-readable `ErrorCode` and an optional snake_case `detail` token; the UI maps them to
  `error.<code>` / `error.detail.<token>` locale keys. No prose in Rust errors.
- **VPN awareness.** Midea sockets bind to the physical interface owning the unit's subnet
  (`IP_BOUND_IF`), chosen per connection; Tuya uses the system trust store and system proxy,
  re-read per request. Keep classification of failures (`no_route`, `connect_timeout`, ...)
  consistent between the app and `diagnose`.
- **Main thread.** tray-icon and the webview are created on the main thread after the tao
  event loop starts. Do not block the main thread on I/O.
- **Login item seam.** Start at login goes only through the `LoginItem` trait
  (`src/login_item.rs`). The status is read from macOS on every `login_item_get` (Settings or the
  welcome opening), never cached: the user can change it in System Settings. Calls run on a
  blocking thread (XPC). Errors are `ErrorInfo` with `login_item_*` detail tokens
  (`login_item::DETAIL_TOKENS`), never `NSError` text. `bundle_check` refuses `cargo run` and
  copies running from a disk image or App Translocation. **Tests and `--demo` must never
  register a real login item**: use `FakeLoginItem`; do not run the real bundle's Start at login
  on a development Mac.
- **Onboarding prefs.** "Welcome finished" lives in `prefs.json` (`src/prefs.rs`), not in
  `config.toml` and never with secrets: `0600`, atomic write, a corrupt file is moved to
  `prefs.json.corrupt`. An unreadable file counts as done (never trap the user in the welcome).
  `--demo` keeps it in memory. The step logic is pure (`onboardingReduce` in `ui/logic.js`).
- **Local network probe.** `net::local_network_probe` sends one small mDNS question to
  224.0.0.251:5353 out of a physical IPv4 interface (`IP_MULTICAST_IF`; the first send that goes
  out ends it) per user click, so macOS shows its Local
  Network alert (Apple TN3179: sending a UDP multicast is a local network operation). It must
  **never** connect to a device (the Midea unit accepts one connection), reads no reply, and its
  result (`asked`) never claims an AC is reachable. Never loop or retry on a timer; `--demo`
  never probes.
- **Midea discovery is informational and bounded.** `discovery::scan_lan` only sends msmart-ng's
  fixed `DISCOVERY_MSG` to UDP 6445/20086 (directed broadcast and 255.255.255.255, out of each
  physical IPv4 interface, `IP_BOUND_IF`) and reads replies for at most `discovery::WINDOW`
  (3 s), `MAX_DATAGRAMS` replies and `MAX_DEVICES` units. It **never** opens a TCP connection to
  a unit (it accepts only one) and never needs a secret; V1 (XML) replies are ignored because
  reading them would take TCP. `parse_reply` takes untrusted bytes: size-capped, every slice
  checked, no panics (fuzz-style test in `tests/discovery.rs`). The host is the sender address;
  replies from outside the receiving interface's subnet are dropped, units are deduped by id and
  host, and a socket error waits out its read slice (no busy loop).
  Serial and access-point name contain the MAC: they never go to IPC or logs, and `MideaFound`'s
  `Debug` redacts host and id; logs carry counts and error codes only. One scan at a time
  (`App::discovering`; an overlapping request gets `scan_busy`), on a blocking thread; replies
  echo the request id; `--demo` returns canned units.
- **Tuya hub listing.** `tuya_ir::list_hubs` pages `GET /v2.0/cloud/thing/device` (cursor
  `last_id`, `page_size` 20, at most `MAX_HUB_PAGES`, stops on a short page or a cursor that does
  not move) and keeps category `wnykq` only; it returns id, name and online flag, never the local
  key or IP. API-not-subscribed/permission codes are `Remote` with `tuya_*` detail tokens
  (`tuya_ir::DETAIL_TOKENS`), not `Auth`. Bounded by `HUB_LIST_TIMEOUT` (12 s, below the UI's
  15 s); names lose control and bidi characters. One listing at a time (`App::listing_hubs`).
- **Midea cloud ("Get token and key").** Default path = what `msmart-ng discover` does with no
  account: NetHome Plus cloud, msmart-ng's **public default account** for the chosen region
  (DE default: ac-bar's choice, msmart-ng defaults to US; US and KR selectable). Region
  fallback is **one bounded pass** (`fetch_keys`, `hop_order`): the chosen region, then the
  others of `HOP_ORDER` (US, DE, KR ring), each at most once, only on `rate_limited`,
  `default_refused` or `unavailable` (never on wrong password, unknown account,
  `device_not_found`, keys or network errors), no new region with less than `HOP_MIN_BUDGET`
  left, last error returned, the failure log line lists the regions tried; the own account
  never hops. Those defaults (base URL, app id/key, accounts, default region, hop order) are the
  public msmart-ng library constants (plus ac-bar's region choices) and live **only** in the
  one commented constant block at the top of `src/midea_cloud.rs`, checked against the oracle
  fixture; never copy them elsewhere (UI, mock, docs examples, logs). A refused default account
  is `midea_cloud_default_refused`, never "wrong password". Optional own account = the user's
  SmartHome email + password: the password arrives once in `midea_cloud_fetch`, is a `Zeroizing`
  `Password`, is never logged, persisted, put in `ErrorInfo.detail` or echoed, and drops when
  the fetch ends; non-ASCII passwords are refused (`midea_cloud_password_unsupported`, as
  msmart-ng), never sent as a UTF-8 hash. The HTTP client is `net::cloud_http_client`: never
  follows redirects (a 3xx is `midea_cloud_unavailable`; bodies carry login hashes and session
  ids) and is https-only. One attempt per request (no retry loops), `REQUEST_TIMEOUT` per call,
  `FETCH_TIMEOUT` (13 s, below the UI's 15 s) overall, bodies capped at `MAX_BODY` while
  streaming, the cloud's `msg` never copied (fixed `midea_cloud_*` tokens,
  `midea_cloud::DETAIL_TOKENS`). The pair is confirmed with `MideaDriver::check_auth` (one
  handshake, msmart-ng's endian order: little, then big only on an `Auth` rejection; once the
  unit rejected a pair, any later failure is `midea_cloud_keys_rejected`). For a unit already
  configured the handshake holds that AC's `send_lock` (`Service::midea_lock`), so it never
  overlaps a refresh or command; a unit not saved yet has no slot and nothing else talks to it
  (residual: the phone app can still hold the unit's one connection). Host bookkeeping is the
  pure `midea_cloud::CloudFlow` (one fetch at a time, `scan_busy`, replies echo the id, a
  disowned reply is dropped); `--demo` never touches the network (`demo_keys` binds zero keys
  to the requested unit). The UI waits 30 s before another own-account try after
  `wrong_password`/`rate_limited` (`cloudCooldown`) and clears the password on send, error,
  setup close and popover hide.
- **Pending keys slot.** Fetched keys live only in `App::cloud` (`CloudFlow` -> `midea_cloud::Pending`,
  host memory, bound to the device id). Never sent to the UI (`onMideaCloud` says ok or why
  not), never written anywhere but the Keychain by `setup::use_cloud_keys` + `save` (same hex
  checks and single Keychain attempt as typed keys). Cleared on a successful save (`Rebuild` ->
  `CloudFlow::saved`),
  `setup_close`, page reload, a new fetch and after `PENDING_TTL` (10 min, generation-checked
  timer); a popover blur does not clear it. A missing slot on Save is `midea_cloud_expired`.
- **Releases are local.** Built with `scripts/make-dmg.sh` on the maintainer's Mac and uploaded with
  `gh release create` (`docs/RELEASING.md`). No release workflow, no secrets in CI.

## i18n rules

- All code, comments, identifiers, logs and docs are in English. The only non-English file is
  `locales/pt-BR.json`.
- No user-visible prose in Rust or in `ui/*.html|js` literals: every string comes from
  `locales/*.json` via `t(...)` / `data-i18n*`. `tests/no_hardcoded_strings.rs` enforces it;
  `tests/i18n_allowlist.txt` is only for technical constants, never prose.
- Locales must have identical key sets, matching `{placeholders}` and no empty values
  (`tests/i18n.rs`, `tests/js/i18n.test.mjs`). Every `ErrorCode` needs its `error.*` key.
- Adding a locale: copy `locales/en.json` to `locales/<tag>.json` and translate values; register
  it in `src/i18n.rs` (embedded list); add the tag to `scripts/bundle.sh`
  (`CFBundleLocalizations` and the `.lproj` loop); run `cargo test`.

## Testing conventions

- TDD: write the failing test first, then the code.
- Tests are hermetic: no real network beyond loopback (use `wiremock` or local listeners), no
  real Keychain (use `keyring_core::mock::Store`), no real `~/.config` (use `tempfile`), no
  dependency on the system locale. Real hardware checks live in `examples/*_smoke.rs` only.
- Midea protocol tests use `tests/fixtures/midea_vectors.json`, generated by
  `tools/gen_midea_vectors.py` from msmart-ng with dummy token/key (see the script header).
  Midea cloud signing (both clouds), password hashes, udpid and the public default constants come
  from `tools/gen_midea_cloud_vectors.py` (`tests/fixtures/midea_cloud_vectors.json`, synthetic
  inputs only); the HTTP flow is tested with wiremock (`tests/midea_cloud.rs`), never the real
  Midea cloud.
  Discovery replies come from `tools/gen_discovery_vectors.py` (`tests/fixtures/midea_discovery.json`):
  built with msmart-ng's encryptor and decoded by its own discovery code, dummy values only.
- Time-dependent service tests use tokio's paused clock where possible.

## Never commit

`target/`, `.superpowers/`, `.impeccable/`, `.claude*` (except `CLAUDE.md`), `tools/.venv/`,
`.env*`, `*.pem`/`*.p12`/`*.key`, `.DS_Store`, real tokens/keys/Access IDs/secrets, real device
IDs, IPs or MAC addresses, or personal data. Examples use `192.168.1.50`, `example.com` and
obviously fake IDs.

## Commit style

Conventional Commits in English (`feat:`, `fix:`, `docs:`, `test:`, `chore:`, `style:`,
`ci:`), small and logical. One concern per commit.

## Known limitations

- IR has no state read-back; the UI shows the last command sent.
- Midea allows one local connection; the phone app holding it makes the unit look unreachable.
- Tuya control needs the internet (Tuya cloud).
- Proxy auto-configuration (PAC) and proxy exception lists are not evaluated.
- A VPN policy that firewalls local network access cannot be bypassed.
- Ad-hoc signed builds may re-prompt for Keychain and Local Network access after a rebuild.
- Releases are ad-hoc signed and not notarized (no Apple Developer account): users approve the
  first launch once in System Settings > Privacy & Security > Open Anyway.
- Temperatures are whole degrees Celsius, 16 to 30.
- Not yet verified against real Midea/Tuya hardware or a real corporate VPN.
- "Get token and key" relies on Midea's cloud and msmart-ng's public default accounts, which
  Midea can lock or change; own account (SmartHome global server only, no China server or region
  re-routing) and msmart-ng in a terminal are the fallbacks.
