# Contributing to ac-bar

Thanks for your interest! Bug reports, hardware test results, translations and code are all
welcome. Please follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Development setup

- macOS 13 or later, Xcode Command Line Tools (`xcode-select --install`).
- Rust 1.92 or later via [rustup](https://rustup.rs), with `clippy` and `rustfmt`.
- Node.js 20 or later (UI tests only; no npm dependencies).

```sh
git clone https://github.com/ndelanhese/ac-bar.git && cd ac-bar
cargo run -- --demo        # three fake ACs, no hardware, Keychain or config file
```

[AGENTS.md](AGENTS.md) describes the layout and the architecture invariants (per-AC locking,
the debounce overlay, secrets only in the Keychain, i18n rules). Read it before larger changes.

## Tests

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
node --test tests/js/*.test.mjs
scripts/bundle.sh          # optional: builds target/bundle/ac-bar.app
```

Tests must be hermetic: no real network beyond loopback, no real Keychain (use the
`keyring-core` mock store), no real `~/.config`. Write the failing test first. Checks against
real devices belong in `examples/midea_smoke.rs` / `examples/tuya_smoke.rs`, never in CI.

## Pull request checklist

- [ ] One logical change; [Conventional Commits](https://www.conventionalcommits.org/)
      messages in English (`feat:`, `fix:`, `docs:`, ...).
- [ ] `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and the
      Node tests pass.
- [ ] New behavior has tests; user-visible text is in `locales/*.json` (both locales).
- [ ] No secrets, real device IDs, IPs, MAC addresses or personal data in code, tests,
      fixtures, screenshots or logs. Use `192.168.1.50`, `example.com` and fake IDs.
- [ ] README / `ui/README.md` / CHANGELOG updated when behavior changes.

## Adding a language

1. Copy `locales/en.json` to `locales/<tag>.json` and translate every value. Keep the keys and
   `{placeholders}` unchanged.
2. Register it in the embedded locale list in `src/i18n.rs`.
3. Add the tag to `scripts/bundle.sh` (`CFBundleLocalizations` and the `.lproj` loop).
4. Run `cargo test` and `node --test tests/js/*.test.mjs`: they fail on missing keys,
   mismatched placeholders or empty values. Preview with
   `python3 -m http.server 8765` and `http://127.0.0.1:8765/ui/index.html?lang=<tag>`.

## Adding a device driver

1. Add `src/drivers/<name>.rs` with `async fn get(&self)` and `async fn send(&self, cmd)`
   returning `Result<AcState, ErrorInfo>`. Errors are `ErrorCode` plus a snake_case `detail`
   token, never prose; add matching `error.detail.<token>` keys to every locale.
2. Add a variant to `Driver` in `src/drivers/mod.rs` and a `kind` to `Kind` in
   `src/config.rs` (with validation), then build it in `src/service.rs`.
3. Secrets go through `src/secrets.rs` (Keychain only). Never put them in the config, logs or
   IPC.
4. Respect the device's connection limits; the service already serializes I/O per AC.
5. Test with fixtures or a local mock server, plus a manual `examples/<name>_smoke.rs`.

## Reporting bugs

Use the issue templates. For network problems, include the output of `ac-bar diagnose`
(it prints no secrets, but check and redact IPs or IDs you consider private).
Security issues: see [SECURITY.md](SECURITY.md), not public issues.
