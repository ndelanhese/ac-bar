# AGENTS.md

Guidance for coding agents (and humans) working in this repository.

## Project overview

ac-bar is a macOS menu bar app in Rust that controls air conditioners from one popover:

- **Midea** units over the local network (Midea V3 LAN protocol; token and key fetched once
  with msmart-ng; the unit accepts one local connection at a time).
- **Tuya IR** units (any AC behind a Tuya infrared blaster) through the Tuya cloud API. IR is
  one-way, so the UI shows the last command sent, never a read-back state.

Stack: `tao` (event loop) + `wry` (WKWebView popover) + `tray-icon` + `window-vibrancy` on the
main thread; `tokio` and `reqwest` (rustls with the macOS trust store, system proxy) for I/O.
The UI is plain HTML/CSS/JS in `ui/`, embedded in the binary. English and pt-BR are shipped.
Status: alpha. Unit and integration tested; not yet verified against real hardware.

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
| `src/store.rs` | `~/.config/ac-bar/state.json`: last sent state of IR ACs |
| `src/net.rs`, `src/diagnose.rs` | VPN-aware networking (interface binding, failure classification) and `ac-bar diagnose` |
| `src/i18n.rs`, `locales/*.json` | Locale detection and dictionaries shared by Rust and the UI |
| `src/popover.rs`, `src/ipc.rs`, `src/demo.rs` | Popover placement, IPC message types, demo backend |
| `ui/` | Popover UI; host contract in `ui/README.md` |
| `tests/` | Rust integration tests; `tests/js/` Node UI tests; `tests/fixtures/` dummy vectors |
| `examples/` | Manual smoke tests against real hardware (never run in CI) |
| `scripts/bundle.sh` | Builds `target/bundle/ac-bar.app` (ad-hoc signed) |
| `tools/` | Python generators for test vectors and the tray icon |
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
AC_BAR_EXIT_AFTER_MS=3000 cargo run -- --demo   # launch smoke: quits after 3 s
```

Other env flags: `AC_BAR_DEBUG=1` (logs IPC/focus event kinds, never values),
`AC_BAR_SHOW_ON_START=1` (opens the popover at launch).

Before you finish a change, run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
`cargo test` and the Node tests. CI runs the same plus `scripts/bundle.sh` on `macos-latest`.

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
- Temperatures are whole degrees Celsius, 16 to 30.
- Not yet verified against real Midea/Tuya hardware or a real corporate VPN.
