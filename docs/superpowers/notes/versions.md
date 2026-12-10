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
