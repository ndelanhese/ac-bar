# ac-bar — design

A macOS menu bar app, written in Rust, that controls the three air conditioners in the house from one place.

## Intent

Changing an AC's temperature today means picking up the phone and opening one of two apps (Midea SmartHome or Smart Life). The user wants to click an icon in the Mac menu bar and adjust any AC in two clicks, through a beautiful, modern interface.

## Devices

| AC | Controlled today via | How ac-bar controls it |
|---|---|---|
| Midea (AI) | Midea SmartHome app | Local LAN (msmart V3 protocol) |
| Philco | Tuya IR blaster, Smart Life app | Tuya cloud API (virtual remote under the blaster) |
| Samsung | Tuya IR blaster, Smart Life app | Tuya cloud API (virtual remote under the blaster) |

User assumptions: both blasters are in the same Smart Life account; all three ACs and the Mac are on the same Wi-Fi network.

## Goals

- Power, temperature, mode and fan speed for any AC, from the menu bar.
- All three ACs visible at a glance (power + temperature) without switching screens.
- Modern, translucent UI, automatic light/dark, spring-physics animation.
- Internationalized: English and Brazilian Portuguese at launch, picked automatically from the system language, with an easy path to add more locales.
- Single binary, no Dock icon, no runtime dependency.
- Everything in the repository (code, comments, docs, commit messages) is written in English.

## Non-goals

HomeKit/Matter, scheduling, history/charts, other device types, Windows/Linux, a mobile app, reverse engineering the vendor APKs (documented APIs cover everything), right-to-left layouts (not needed for the launch locales), in-app language switcher (v1 follows the system language).

## Anti-goals (a failure even if it "works")

- An interface that looks like a generic system menu.
- Showing Tuya AC state as if it were a real reading. IR is one-way; the UI must say "last command sent".
- Fighting the Midea phone app for the single local connection and leaving that app broken.
- Secrets in plain text in the repo or in the config file.
- User-visible text hardcoded in code (every string goes through i18n, including errors).

## Constraints

- Midea V3 needs a `token` + `key`, obtained once from the Midea cloud; after that it is 100% local. Only one local connection at a time: connect, command, close. Never hold a socket open.
- Tuya IR only has a viable cloud API. It requires a free account at iot.tuya.com, a cloud project, and linking the Smart Life account by QR code. The free quota is enough for home use, but it depends on internet access.
- There is no ready-made Rust crate for Midea V3: port from msmart-ng (Python, used as reference).
- On macOS the tray icon and window must live on the main thread inside the event loop.
- **Must keep working with a corporate VPN connected on the Mac** (user requirement added during implementation). A VPN can break the two paths differently: (1) the Midea LAN connection (a full-tunnel VPN may route or block traffic to the home subnet, or disable "local network access"); (2) the Tuya cloud calls (a corporate proxy, firewall category filtering, or TLS inspection with a company root CA installed in the system Keychain). The app uses a static Midea IP (no mDNS/broadcast discovery), which helps. Required behavior: trust the macOS system certificate store and system proxy settings for cloud calls; for Midea, bind the connection to the physical interface that owns the target subnet when one exists; classify failures so the UI can say what is wrong (LAN blocked vs cloud blocked vs device off) instead of a generic error; ship a diagnostics command so the user can see where it breaks with the VPN on. The app cannot override a VPN policy that blocks local network access: in that case it must say so clearly and tell the user what to ask IT / which VPN setting to enable.

## Approaches considered

1. **Native menu (`tray-icon` + `muda`).** Simplest and lightest. Rejected: no sliders, no custom translucency, no animation. Contradicts the "beautiful, modern UI" request.
2. **Popover in a webview (`tao` + `wry`) with embedded HTML/CSS/JS. ← chosen.** Full visual control, springs and animation are easy in CSS/JS, single binary. Cost: one extra webview (a few MB of RAM) and a JS↔Rust bridge.
3. **Native Rust UI (`egui`/`iced`).** No webview. Rejected: never looks native-modern on macOS, translucency and SF typography are painful, slower design iteration.
4. **Full Tauri.** Same visual result as option 2 with more ceremony (bundler, config, node). Rejected as excessive for one popover.

The user approved the design with the native menu and then asked for a "beautiful, modern" UI. This document replaces approach 1 with approach 2 (Claude's decision to satisfy that request; the rest of the approved design stands).

## Architecture

```
ac-bar (single binary)
├─ main.rs         tao event loop + tray-icon + popover window (wry); IPC bridge
├─ popover.rs      positions the window under the tray icon, hides on blur, vibrancy
├─ model.rs        AcState, Mode, FanSpeed, Command, Source (serde, snake_case)
├─ drivers/
│  ├─ mod.rs       enum Driver { Midea, TuyaIr } + DriverError (machine-readable codes)
│  ├─ midea.rs     LAN V3 protocol: handshake, encode/decode, get/set
│  └─ tuya_ir.rs   cloud API: token, HMAC-SHA256 signing, list remotes, send command
├─ service.rs      snapshot/command orchestration, temperature debounce
├─ config.rs       ~/.config/ac-bar/config.toml (IDs, IPs, names); secrets in Keychain
├─ i18n.rs         locale detection + t(locale, key, params) for Rust-side strings
└─ ui/             index.html, app.css, app.js, i18n.js (embedded with include_str!)
locales/           en.json, pt-BR.json   (single source of truth, shared by Rust and JS)
```

Flow: click the icon → show the popover → JS requests `get_state` → Rust queries Midea (live) and returns the Tuya cache (last-sent) → JS renders. A UI action → IPC message `{ac, command}` → matching driver → `ok|error` reply → JS updates. Network work runs on `tokio` off the main thread and returns to the event loop through an `EventLoopProxy`.

Tuya local state (last command) is persisted to `~/.config/ac-bar/state.json` so it survives restarts.

## Internationalization

- **Locales at launch:** `en` (default and fallback) and `pt-BR`. Adding a locale = adding one JSON file under `locales/`.
- **Detection:** the system language, read once at startup (`sys-locale` crate on the Rust side) and sent to the UI; matching by full tag, then by language prefix (`pt` → `pt-BR`), then `en`.
- **One source of truth:** `locales/<tag>.json`, flat keys (`"ac.power.on"`), `{name}`-style placeholders. The UI loads it as JSON; Rust embeds the same files with `include_str!` for the few Rust-side strings (tray tooltip, Quit item).
- **Rust never sends prose to the UI.** Errors travel as codes (`unreachable`, `auth`, `remote`, `setup_needed`, …) plus optional detail; the UI maps `error.<code>` to translated text. Config-time errors shown in Rust-side dialogs use `i18n::t`.
- **Formatting:** numbers, relative time ("sent 3 min ago") and dates use `Intl.NumberFormat` / `Intl.RelativeTimeFormat` with the active locale, never string concatenation. Temperature unit is °C in both launch locales.
- **Plurals and word order:** handled with whole-sentence keys and `Intl.PluralRules` where counts appear, never by gluing fragments.
- **Layout:** no fixed-width labels; the popover must survive text ~40% longer than English (German-length rule of thumb) without clipping or overflow.
- **Guard rails:** a test fails the build when a key exists in one locale but not another, or when placeholders differ between locales; a lint test fails when code contains user-visible string literals outside the locale files (allowlist for logs).
- **Language of the repo:** code, identifiers, comments, docs, commit messages — all English. Only `locales/pt-BR.json` contains Portuguese.

## UI (design decisions)

**Shape.** A popover about 340 px wide, 14 px corner radius, anchored under the menu bar icon, dismissed on blur or `Esc`.

**Material.** Transparent window with native macOS vibrancy (`NSVisualEffectView` via the `window-vibrancy` crate; CSS `backdrop-filter` alone does not blur what is behind the window). A 1 px light inner border on top, large system shadow. Honors `prefers-color-scheme`, `prefers-reduced-transparency` (becomes a solid surface) and `prefers-contrast`.

**Layout: accordion, one card per AC.**

```
┌──────────────────────────────────┐
│ Home                        ⚙︎   │   header: title + settings
├──────────────────────────────────┤
│ ❄ Living room (Midea)  24°  [●─]│   compact row: mode icon, name,
│                                  │   temperature, power switch
├──────────────────────────────────┤
│ ❄ Bedroom (Philco)     22°  [●─]│
│ ┌──────────────────────────────┐ │   expanded on click
│ │        −   22°   +           │ │   large stepper, tabular numerals
│ │  Cool · Heat · Dry · Fan ·Auto│ │   mode chips (icon + text)
│ │  Fan: Auto · ▂ · ▄ · █       │ │   fan segmented control
│ │  sent 3 min ago              │ │   Tuya only: honesty about IR
│ └──────────────────────────────┘ │
├──────────────────────────────────┤
│ ❄ Office (Samsung)     off [─ ○]│
└──────────────────────────────────┘
```

Only one card is expanded at a time; opening another collapses the previous one. Room names come from the config (user-provided text, not translated). Sketch glyphs above are placeholders; the real UI uses SVG icons.

**Typography.** `system-ui` (SF on macOS), `font-variant-numeric: tabular-nums`, large temperature with negative tracking (−0.02em), small labels with slightly positive tracking.

**Color.** Semantic tokens (`--surface`, `--text`, `--text-2`, `--accent`, `--danger`) with separate light and dark values (not inverted). Accent per mode (cool blue, heat orange, dry teal, fan gray, auto violet), always paired with icon and text (color is never the only signal). Text contrast ≥ 4.5:1 in both themes.

**Icons.** Inline SVG, a single set (1.75 px stroke, Lucide style). No emoji.

**Motion.** Critically damped springs (damping 1.0) by default; slight bounce only on the power switch. Expand/collapse animates height via `grid-template-rows` plus `opacity`; the temperature number does a short crossfade/roll. Everything is interruptible: clicking during an animation redirects it, never blocks. Popover entrance: scale 0.96→1 plus opacity, origin at the tray icon; exit faster than entrance (~60%). Press feedback on `pointerdown` (scale 0.97, 100 ms). `prefers-reduced-motion` swaps everything for a short crossfade.

**Interaction.** Click targets ≥ 32 px. Visible focus on everything, full keyboard support (Tab, arrow keys for ± temperature, Space on the switch), `aria-label` on icon-only controls, `role="switch"` on power. Rapid ± clicks are coalesced (≈ 400 ms debounce) before sending; the UI updates optimistically at once.

**States.** Loading: skeleton row. Midea unreachable: dimmed row with a "No response" message and a retry button. Tuya error: inline notice with cause and retry (never a silent failure). First run with no config: guided setup screen (see Setup).

## Setup (once)

1. Midea: run `msmart-ng` (Python, outside the app) with `--auto` to discover IP/ID and fetch `token` + `key` through the Midea SmartHome account. The user pastes them into the setup screen; the app stores token/key in the Keychain.
2. Tuya: create a cloud project at iot.tuya.com, link the Smart Life account by QR, enter Access ID/Secret (Keychain), and pick which listed remotes are the Philco and the Samsung.
3. Name the rooms.

The plan's README must contain this step-by-step guide.

## Claude's decisions (marked, not confirmed by the user)

- Webview popover plus vibrancy (above).
- Accordion with one AC expanded at a time.
- JS↔Rust bridge through the `wry` IPC handler / `evaluate_script`; vanilla HTML/CSS/JS frontend, no build step, embedded in the binary.
- 400 ms debounce on temperature adjustments.
- Tuya state persisted in `state.json`.
- No launch-at-login in v1 (add later via a LaunchAgent if wanted).
- Tray icon as a template image (adapts to light/dark) with a subtle count of ACs that are on.
- i18n scope: `en` + `pt-BR`, system-language detection only, no in-app switcher, shared JSON locale files.

## Left to the implementer

- Confirm current versions and exact APIs of `tao`, `wry`, `tray-icon`, `window-vibrancy`, `keyring`, `sys-locale`, `tokio`, `reqwest` before coding (read the docs; do not rely on memory).
- Midea V3 handshake details (use msmart-ng as an executable reference; validate against the real device).
- Exact command endpoint for the Tuya IR virtual remote in the API Explorer (the initial research found `GET /v2.0/infrareds/{id}/remotes` but not the AC command endpoint).
- Hosting the popover without stealing focus from the active app in an odd way (NSPanel / `Accessory` activation policy).
