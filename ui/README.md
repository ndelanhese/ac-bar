# UI notes

Run the JS tests (Node 20+, no dependencies): `node --test tests/js/*.test.mjs`

## Files

| File | Role |
|---|---|
| `index.html` | Markup, inline SVG icon sprite, card `<template>`. Script order: `i18n.js`, `logic.js`, `setup.js`, `onboarding.js`, `mock.js`, `app.js`. |
| `app.css` | Tokens (top of file) and components. |
| `i18n.js` | `window.i18n` (Task 6). |
| `logic.js` | Pure logic (`window.acbarLogic`): clamp, per-AC temperature debounce, optimistic apply, overlay, row variants. Unit tested. |
| `setup.js` | Setup screen controller (`window.acbarSetup.create`), the second view of the popover. |
| `onboarding.js` | First-run welcome controller (`window.acbarOnboarding.create`) and the Settings "Start at login" row. |
| `app.js` | DOM controller, defines `window.acbar`, switches between the list and setup views. |
| `mock.js` | Fake host for a plain browser. Strict no-op when `window.ipc` exists (inside wry). |

The app (`src/main.rs`) embeds all of them except `mock.js` and serves them from `acbar://localhost/` with a restrictive CSP; `mock.js` gets a 404 there.

## Host contract

- JS posts `{type:"get_state"}` once on load. The host answers with `onInit({locale, dict, fallbackDict, solidSurface})` and `onState(views)`, in any order (both are order-agnostic; a skeleton shows until the first `onState`).
- After successful commands the host pushes `onState` built from its cache (no device read, so no extra Midea session), once no command is in flight (so another AC's optimistic edit is never reverted) and no snapshot is in flight; live reads happen on `get_state` (load, `onShow`, Retry).
- If the WebKit content process dies the host reloads the page: the new page posts `get_state` and gets `onInit` again, plus `onShow` if the popover is visible.
- `onError(acId, errorInfo)` shows an inline notice with retry (posts `get_state`) on that AC's card and rolls the card back to the last `onState` value (drops the optimistic edit). A following `onState` is not required.
- `window.acbar.onShow()` (required): the host calls it each time the window is shown; replays the entrance and posts `get_state`.
- JS posts `{type:"resize", height}` (integer CSS px, once per animation frame at most, only when it changes) with the popover's natural content height; the host clamps it to 200..=min(700, screen - 80) and resizes the window (width stays 340). The popover is capped at `100vh` with a scrolling list, so the value is `popover.offsetHeight - list.clientHeight + list.scrollHeight`, observed on the popover and on every card.
- `window.acbar.onHide()` (required): the host calls it each time it hides the window (blur, Esc, `hide`). It flushes a pending temperature and stops the 30 s "sent X ago" refresh (restarted by `onShow`).
- `window.acbar.setSolidSurface(bool)`: the host turns on the opaque surface (`html.solid`) when native vibrancy failed or macOS "Reduce transparency" is on (WKWebView may not report `prefers-reduced-transparency`). Also carried as `onInit.solidSurface`.
- `onState([])` (no ACs configured) shows an empty state whose button opens setup. Inline errors from `onError` clear when a `get_state` sent after the error returns a healthy row. `auth` and `setup_needed` errors offer "Open Settings" instead of "Try again".
- Setup (gear button, setup-needed/auth row action, empty state): JS posts `{type:"setup_get"}` and the host answers `onSetup({config:{tuya_base_url, midea:{name,host,device_id}|null, tuya:[{name,hub_id,remote_id}]}, secrets:{midea_token,midea_key,tuya_access_id,tuya_secret: "set"|"unset"|"unknown"}, regions:[{id,url}], config_error, keychain_error, demo})`. "Load remotes" posts `{type:"setup_load_remotes", base_url, hub_ids, access_id?, access_secret?}` -> `onRemotes({ok:[{hub_id,id,name}]} | {err})`. Save posts `{type:"setup_save", tuya_base_url, midea?, tuya:[...], secrets:{only typed ones}}` -> `onSetupResult({ok:true} | {err})`; on success the host rebuilds the service and pushes `onState`. Leaving setup posts `{type:"setup_close"}`; while setup is open (and after `onShow` re-posts `setup_get`), the host re-sends `onSetup` whenever a service build finishes. Secret values only travel JS -> host; blank secret fields mean "keep the saved one". `unknown` (Keychain denied or not read yet) is never treated as missing by the UI: a blank field is sent blank and the host answers with `setup_needed` or `<field>_missing` if it cannot keep a stored value. Error `detail` tokens map to `error.detail.<token>`.
- Find (setup screen): `{type:"discover_midea", id}` (`id` a request number, no other field) -> `onDiscovered({id, ok:[{host,port,device_id,device_type,version}]} | {id, err})`. A short UDP broadcast scan of about 3 s; never a TCP connection to a unit; `device_id` is a string. Picking a unit fills the IP and device ID fields; serial and access-point name are never sent. `{type:"tuya_list_hubs", id, base_url, access_id?, access_secret?}` -> `onHubs({id, ok:[{id,name,online}]} | {id, err})` (credentials as in Load remotes, never sent back; the host gives up after 12 s). Replies echo the request `id`; the UI takes only the reply to the request in flight. One of each at a time: a request that arrives while one runs gets `{id, err:{code:"io", detail:"scan_busy"}}` at once, and the UI keeps its own 15 s timeout in case a reply is lost (a late reply is then dropped). Reopening setup with no unsaved edits clears old results.
- Get token and key (setup screen): `{type:"midea_cloud_fetch", id, host, device_id, region?, account?, password?}` (`id`, `host`, `device_id` required, no other field; under the 4 KB cap) -> `onMideaCloud({id, ok:true} | {id, err, lan})`. Without account and password the host uses msmart-ng's public default account for `region` (`US` default, `DE`, `KR`; else `midea_cloud_region_invalid`); with both, the user's own Midea SmartHome account (one alone is `midea_cloud_account_missing` / `_password_missing`). It fetches the unit's token and key and confirms them with one handshake with the unit; `lan: true` means that last check failed (LAN hints apply). The reply never carries the keys: they wait in the host's memory for `setup_save` with `midea_cloud_keys: true` (and blank Midea secrets), which writes them to the Keychain; the slot is cleared on a successful save, `setup_close`, a page reload, a new fetch and after 10 minutes (Save then answers `midea_cloud_expired`). Same one-at-a-time, `scan_busy`, id-echo and 15 s UI timeout rules as Find; the host gives up after 13 s. The UI empties the password field as soon as it sends it.
- Onboarding (first run; `ui/onboarding.js`, steps in `logic.js` `onboardingReduce`): on load JS also posts `{type:"onboarding_get"}` -> `onOnboarding({done})`; `done: false` shows the welcome view (the host also opens the popover on the very first launch, since there is no Dock icon). Finishing or skipping posts `{type:"onboarding_complete"}` (persisted in `~/.config/ac-bar/prefs.json`). "Run welcome again" in Settings shows it again without touching the file until it is finished.
- Start at login: `{type:"login_item_get"}` (sent every time Settings or the welcome opens: the user can change it in System Settings, so it is never cached) and `{type:"login_item_set", enabled}` -> `onLoginItem({status: "enabled"|"not_registered"|"requires_approval"|"not_found", err})`, the status always read back from the system. `{type:"login_item_open_settings"}` opens System Settings > General > Login Items. Errors are `error.detail.login_item_*`.
- `{type:"local_network_probe"}` -> `onProbe({ok:"asked"} | {err})`: one harmless local network operation so macOS shows its Local Network alert: one small mDNS question sent to the multicast group 224.0.0.251:5353 out of a physical interface (the first send that goes out ends it). Never a connection to a device (the Midea unit accepts only one). `asked` means the alert could be shown; the answer is unknowable (no API), and reachability of an AC is only judged by the normal refresh. One probe per click; the UI never retries by itself. The alert takes focus, so the popover may blur-hide; the result is kept and shown when it reopens.
- `Esc` plays a 180 ms exit, then posts `{type:"hide"}`.
- Temperature: optimistic and debounced 400 ms per AC; one `set_temp` with the final value. Values not yet sent override `temp_c` in incoming `onState` (same semantics as the Service overlay).
- Size: 340 px wide. Measured popover height with 3 ACs (Chromium): 234 px collapsed, 528 px with a Tuya card expanded, 642 px tallest in pt-BR (Tuya expanded + an unreachable notice), 674 px with the +40% pseudo-locale. The list scrolls inside `100vh` if the window is shorter.

## Preview in a browser

```
python3 -m http.server 8765   # from the repo root
open "http://127.0.0.1:8765/ui/index.html?lang=pt-BR"
```

Params: `lang=en|pt-BR`, `pseudo=1` (strings ~40% longer, accented), `scenario=loading|setup|unreachable|fail|empty|auth`, `view=setup`, `config=fresh`, `remotes=slow|fail|auth|none`, `save=fail|keychain|slow`, `banner=demo|config|keychain`, `onboarding=1`, `login=enabled|requires_approval|denied|unbundled`, `probe=asked|denied|timeout|nolan|slow` (see the header of `mock.js`). `window.__mock.sent` lists every posted message.

## Design decisions

- **Material.** The popover is one translucent layer (`--surface` + `backdrop-filter`); the expanded card is a lighter fill, never a second glass. Native vibrancy (Task 8) does the real blur. Reduced transparency and increased contrast switch to `--surface-solid`.
- **Color.** OKLCH, neutrals tinted toward hue 255. Restrained: color appears only as the mode accent (cool blue, heat orange, dry teal, fan gray, auto violet), on the icon tile, the selected mode, and the power switch. Always paired with an icon and a label. Dark tokens are separate values, not an inversion. Secondary text measured >= 4.7:1 composited over white, black and mid-gray backdrops. `--surface` is now a tint over the native `NSVisualEffectView` (Popover material, set up by the app): alpha 0.55 light / 0.6 dark (was 0.8 / 0.88 before vibrancy, which hid the glass). It is the knob to turn if text over a busy wallpaper looks weak (raise it) or the glass looks flat (lower it); the >= 4.7:1 measurement above was taken at the old values and must be rechecked on the Mac. In a plain browser the CSS `backdrop-filter` still stands in for the blur.
- **Type.** `system-ui` (SF). One family, weight carries hierarchy. Size-specific tracking: 46 px display -0.02em, 15-17 px -0.01em, 11-12 px +0.005..0.01em. Tabular numerals for every number.
- **Space.** 4 px base, 8 px rhythm (`--s1`..`--s6`). Radii: popover 14, card 11 (concentric with the 8 px inset), control 8, pill.
- **Motion.** Springs precomputed as CSS `linear()` (cubic-bezier fallback): critically damped 0.35 s for layout and 0.25 s for the number roll; damping 0.72 only on the power switch. CSS transitions retarget from the current value, so every animation is interruptible. Accordion = `grid-template-rows` + opacity. Press = scale 0.97 on `:active` (100 ms). Entrance scale 0.96 -> 1 from the top center (tray icon), exit 180 ms. Reduced motion: crossfades only.
- **Honesty.** Tuya rows say "Command sent X ago" plus a one-line explanation that IR cannot report state; `at_unix: 0` hides the time.
