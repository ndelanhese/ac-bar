# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this
project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0] - 2026-12-10

### Added

- macOS menu bar app with a translucent popover (tao, wry, tray-icon, window-vibrancy) to
  control several air conditioners: power, temperature, mode and fan speed.
- Midea V3 LAN driver (token and key from msmart-ng), one short connection per exchange with
  a 3 s budget, tested against vectors generated from msmart-ng.
- Tuya cloud IR driver for ACs behind a Tuya IR blaster, with request signing, token caching,
  remote listing and a persisted "last command sent" state.
- Service layer with per-AC serialization, debounced optimistic temperature and a pending
  temperature overlay.
- Guided in-app setup with validation, Tuya data center selection and "Load remotes";
  secrets stored only in the macOS Keychain, settings in `~/.config/ac-bar/config.toml`.
- Corporate VPN resilience: physical-interface binding for Midea, system trust store and
  proxy for Tuya, classified network errors with hints, and the `ac-bar diagnose` command.
- English and Brazilian Portuguese UI with locale parity and hardcoded-string lint tests.
- `--demo` mode with three fake ACs; `scripts/bundle.sh` to build an ad-hoc signed `.app`.
- First-run welcome in the popover (opens by itself on the very first launch): what the app
  does, Start at login, a Local Network access request with VPN-aware hints, and a hand-off to
  setup. Skippable, and available again from Settings > Run welcome again.
- Start at login through `SMAppService` (macOS 13+), with a Settings switch that always shows
  the state from macOS, a link to Login Items & Extensions when approval is needed, and typed errors.
- App icon, universal (Apple silicon + Intel) app bundle and `scripts/make-dmg.sh` for a
  drag-to-Applications disk image with a SHA-256 file.
- Install, first-open and uninstall steps in the README; local release process in
  `docs/RELEASING.md` (DMG built on the maintainer's Mac, uploaded to GitHub Releases).

- Setup: **Find my air conditioner** finds Midea units on the local network (msmart-ng's UDP
  discovery, about 3 s, no connection to the unit) and fills in their IP address and device ID;
  several units, "already set up" marker, actionable empty state, manual entry kept.
- Setup: **Find my hubs** lists the Tuya IR hubs of the cloud project (IoT Core *Query Devices
  in Project*) so the hub ID no longer has to be copied; clear errors when the API is not
  subscribed or access is denied.
- `cargo run --example discover`: the same Midea scan from a terminal (redacted output).

### Changed

- `state.json` is now written with `0600` permissions, like `config.toml` and `prefs.json`.
