# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this
project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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
