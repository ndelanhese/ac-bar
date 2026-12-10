## What and why

<!-- What does this change, and why? Link the issue if there is one (Fixes #123). -->

## How it was tested

<!-- Tests added or updated; manual checks (demo mode, real hardware, VPN on/off). -->

## Checklist

- [ ] `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and
      `node --test tests/js/*.test.mjs` pass
- [ ] New behavior has tests (hermetic: no real network, Keychain or `~/.config`)
- [ ] User-visible text lives in `locales/*.json`, in every locale
- [ ] No secrets, real device IDs, IPs, MAC addresses or personal data
- [ ] Docs (README, `ui/README.md`, CHANGELOG) updated if behavior changed
