# UI notes

Run the JS tests (Node 20+, no dependencies): `node --test tests/js/*.test.mjs`

## Files

| File | Role |
|---|---|
| `index.html` | Markup, inline SVG icon sprite, card `<template>`. Script order: `i18n.js`, `logic.js`, `mock.js`, `app.js`. |
| `app.css` | Tokens (top of file) and components. |
| `i18n.js` | `window.i18n` (Task 6). |
| `logic.js` | Pure logic (`window.acbarLogic`): clamp, per-AC temperature debounce, optimistic apply, overlay, row variants. Unit tested. |
| `app.js` | DOM controller, defines `window.acbar`. |
| `mock.js` | Fake host for a plain browser. Strict no-op when `window.ipc` exists (inside wry). |

The app (`src/main.rs`) embeds all of them except `mock.js` and serves them from `acbar://localhost/` with a restrictive CSP; `mock.js` gets a 404 there.

## Host contract

- JS posts `{type:"get_state"}` once on load. The host answers with `onInit({locale, dict, fallbackDict})` and `onState(views)`, in any order (both are order-agnostic; a skeleton shows until the first `onState`).
- `onError(acId, errorInfo)` shows an inline notice with retry (posts `get_state`) on that AC's card and rolls the card back to the last `onState` value (drops the optimistic edit). A following `onState` is not required.
- `window.acbar.onShow()` (required): the host calls it each time the window is shown; replays the entrance and posts `get_state`.
- JS posts `{type:"resize", height}` (integer CSS px, once per animation frame at most, only when it changes) with the popover's natural content height; the host clamps it to 200..=min(700, screen - 80) and resizes the window (width stays 340). The popover is capped at `100vh` with a scrolling list, so the value is `popover.offsetHeight - list.clientHeight + list.scrollHeight`, observed on the popover and on every card.
- `Esc` plays a 180 ms exit, then posts `{type:"hide"}`.
- Temperature: optimistic and debounced 400 ms per AC; one `set_temp` with the final value. Values not yet sent override `temp_c` in incoming `onState` (same semantics as the Service overlay).
- Size: 340 px wide. Measured popover height with 3 ACs (Chromium): 234 px collapsed, 528 px with a Tuya card expanded, 642 px tallest in pt-BR (Tuya expanded + an unreachable notice), 674 px with the +40% pseudo-locale. The list scrolls inside `100vh` if the window is shorter.

## Preview in a browser

```
python3 -m http.server 8765   # from the repo root
open "http://127.0.0.1:8765/ui/index.html?lang=pt-BR"
```

Params: `lang=en|pt-BR`, `pseudo=1` (strings ~40% longer, accented), `scenario=loading|setup|unreachable|fail`. `window.__mock.sent` lists every posted message.

## Design decisions

- **Material.** The popover is one translucent layer (`--surface` + `backdrop-filter`); the expanded card is a lighter fill, never a second glass. Native vibrancy (Task 8) does the real blur. Reduced transparency and increased contrast switch to `--surface-solid`.
- **Color.** OKLCH, neutrals tinted toward hue 255. Restrained: color appears only as the mode accent (cool blue, heat orange, dry teal, fan gray, auto violet), on the icon tile, the selected mode, and the power switch. Always paired with an icon and a label. Dark tokens are separate values, not an inversion. Secondary text measured >= 4.7:1 composited over white, black and mid-gray backdrops. `--surface` is now a tint over the native `NSVisualEffectView` (Popover material, set up by the app): alpha 0.55 light / 0.6 dark (was 0.8 / 0.88 before vibrancy, which hid the glass). It is the knob to turn if text over a busy wallpaper looks weak (raise it) or the glass looks flat (lower it); the >= 4.7:1 measurement above was taken at the old values and must be rechecked on the Mac. In a plain browser the CSS `backdrop-filter` still stands in for the blur.
- **Type.** `system-ui` (SF). One family, weight carries hierarchy. Size-specific tracking: 46 px display -0.02em, 15-17 px -0.01em, 11-12 px +0.005..0.01em. Tabular numerals for every number.
- **Space.** 4 px base, 8 px rhythm (`--s1`..`--s6`). Radii: popover 14, card 11 (concentric with the 8 px inset), control 8, pill.
- **Motion.** Springs precomputed as CSS `linear()` (cubic-bezier fallback): critically damped 0.35 s for layout and 0.25 s for the number roll; damping 0.72 only on the power switch. CSS transitions retarget from the current value, so every animation is interruptible. Accordion = `grid-template-rows` + opacity. Press = scale 0.97 on `:active` (100 ms). Entrance scale 0.96 -> 1 from the top center (tray icon), exit 180 ms. Reduced motion: crossfades only.
- **Honesty.** Tuya rows say "Command sent X ago" plus a one-line explanation that IR cannot report state; `at_unix: 0` hides the time.
